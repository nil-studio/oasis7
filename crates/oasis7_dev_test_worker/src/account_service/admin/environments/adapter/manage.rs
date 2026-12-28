//! Only the private management stub can select these routes. A fresh Access
//! decision and a new, short-lived, authenticated RPC are required each time.
use super::super::{
    AdminJwk, DETAIL, DirectoryLocale, Page, ReadScope, Role, Selection,
    write::{self, Post},
};
use super::{
    Gateway, INVALID, NOT_FOUND, OP_REPLY, Outcome, Output, UNAVAILABLE, now, open,
    parse_bounded_json, random_id, required, rpc, seal_operation, secret, site_key,
    target::operations::{Answer, Call, Operation, ResultBody, known_rejection},
};
use crate::account_service::dynamic::{
    AuditAction, AuditReceipt, MAX_ACTIVE_GRANTS, NonSecretManifestExport,
};
use wasm_bindgen::JsValue;
use worker::Env;

mod forms;

pub(super) fn csrf_key(env: &Env, gateway: &Gateway) -> Outcome<String> {
    let key = required(env, "ACCOUNT_GATEWAY_CSRF_KEY")?;
    if gateway
        .catalog
        .0
        .environments
        .iter()
        .any(|site| secret(env, &format!("{}_KEY", site.binding)).as_ref() == Some(&key))
    {
        return Err(INVALID);
    }
    if gateway
        .registry
        .as_ref()
        .is_some_and(|store| store.shares_key(env, &key))
    {
        return Err(INVALID);
    }
    Ok(key)
}

fn route(path: &str) -> Outcome<(&str, Operation)> {
    // Parse the environment first. Both "receipts" and "export" can be IDs.
    let Some((id, suffix)) = path
        .strip_prefix(DETAIL)
        .and_then(|tail| tail.split_once('/'))
    else {
        return Ok((path, Operation::Inspect { maintenance: false }));
    };
    let detail = &path[..DETAIL.len() + id.len()];
    if suffix == "export" {
        return Ok((detail, Operation::Export {}));
    }
    let operation_id = suffix
        .strip_prefix("receipts/")
        .filter(|op| write::valid_operation(op))
        .ok_or(NOT_FOUND)?;
    Ok((
        detail,
        Operation::Receipt {
            operation_id: operation_id.into(),
        },
    ))
}

pub(super) async fn dispatch(
    raw: &JsValue,
    env: &Env,
    gateway: &Gateway,
    post: Post<'_>,
    locale: DirectoryLocale,
    verify: impl FnOnce(&AdminJwk, &[u8], &[u8]) -> bool,
) -> Outcome<Output> {
    let (selection, operation) = if post.context.is_write {
        let (selection, change) = write::authorize(
            &gateway.catalog,
            &gateway.trust,
            post,
            &csrf_key(env, gateway)?,
            now(),
            verify,
        )?;
        (selection, Operation::Change { change })
    } else {
        let (path, mut op) = route(post.path_and_query)?;
        let selection =
            match gateway
                .catalog
                .get(&gateway.trust, post.context, path, now(), verify)?
            {
                Page::Index(index) if matches!(op, Operation::Inspect { .. }) => {
                    return Ok(Output::html(index.render_gateway(
                        locale,
                        gateway.registry.as_ref().map(|s| &s.state),
                    )));
                }
                Page::Index(_) => return Err(NOT_FOUND),
                Page::Detail(selection) => selection,
            };
        if let Operation::Inspect { maintenance } = &mut op {
            *maintenance = selection.role == Role::Maintainer;
        }
        if matches!(op, Operation::Export {})
            && !selection.env.exporters.contains(&selection.subject)
        {
            return Err(NOT_FOUND);
        }
        (selection, op)
    };
    let pending = selection.begin(random_id()?, now())?;
    let (binding, scope) = pending.destination();
    let key = site_key(env, gateway, &pending).await?;
    let call = Call {
        request: super::Read {
            gateway: gateway.catalog.0.origin.clone(),
            scope: scope.clone(),
        },
        operation,
    };
    let payload = serde_json::to_string(&call).map_err(|_| UNAVAILABLE)?;
    let wire = seal_operation(&key, &payload)
        .await
        .map_err(|_| UNAVAILABLE)?;
    let current = Gateway::load(raw, env)?;
    pending.validate(&current.catalog, &current.trust, scope, now())?;
    if now() >= scope.expires_at_unix {
        return Err(UNAVAILABLE);
    }
    // From here on, a lost response may mean the target already committed.
    // Recheck authority even on an invalid reply. Never send a second mutation.
    let answer = exchange(env, binding, &key, &wire).await;
    let current = Gateway::load(raw, env)?;
    let selected = &pending.selection;
    let ts = now();
    if !selected.still_authorized(&current.catalog, &current.trust, ts) {
        return Err(UNAVAILABLE);
    }
    let output = answer.and_then(|response| {
        pending.validate(
            &current.catalog,
            &current.trust,
            &response.request.scope,
            ts,
        )?;
        if response.request.gateway != call.request.gateway {
            return Err(UNAVAILABLE);
        }
        render(selected, &call, response.result, locale, || {
            csrf_key(env, &current)
        })
    });
    match (&call.operation, output) {
        (Operation::Change { change }, Err(_)) => Ok(forms::outcome(
            selected,
            locale,
            change.operation_id(),
            forms::Status::Pending,
        )),
        (_, result) => result,
    }
}

async fn exchange(env: &Env, binding: &str, key: &str, wire: &str) -> Outcome<Answer> {
    let reply = rpc(env, binding, wire, true)
        .await
        .map_err(|_| UNAVAILABLE)?;
    if reply.len() > 131072 {
        return Err(UNAVAILABLE);
    }
    let payload = open(key, OP_REPLY, &reply).await.map_err(|_| UNAVAILABLE)?;
    parse_bounded_json(payload.as_bytes(), 131072).map_err(|_| UNAVAILABLE)
}

fn valid_receipt(scope: &ReadScope, id: &str, receipt: &AuditReceipt) -> Outcome<bool> {
    Ok(receipt.actor
        == write::actor(
            &scope.issuer,
            &scope.subject,
            &scope.environment,
            &scope.service_id,
        )?
        && receipt.operation_id == id
        && receipt.seq > 0
        && receipt.action != AuditAction::MigrateFromStatic
        && super::bounded(&receipt.target_ref, 128)
        && receipt.at_unix > 0
        && receipt.from_generation > 0
        && receipt.from_generation.checked_add(1) == Some(receipt.to_generation))
}

fn valid_grants(grants: &[crate::account_service::dynamic::NonSecretGrantEntry]) -> bool {
    grants.len() <= MAX_ACTIVE_GRANTS
        && grants.iter().all(|g| {
            [&g.grant_ref, &g.account_ref, &g.caller_id]
                .iter()
                .all(|x| super::bounded(x, 128))
                && g.authorization_version > 0
                && g.expires_at_unix > 0
        })
}

fn valid_manifest(scope: &ReadScope, m: &NonSecretManifestExport) -> bool {
    m.schema_version == 1
        && !m.contains_secrets
        && !m.recovery_backup
        && m.environment == scope.environment
        && m.service_id == scope.service_id
        && matches!(m.directory_mode.as_str(), "static" | "dynamic")
        && m.platform_generation > 0
        && m.expires_at_unix >= scope.expires_at_unix
        && m.directory.valid_projection()
        && m.directory.belongs_to(&scope.environment)
        && m.directory.policy_generation() == m.policy_generation
        && valid_grants(&m.grants)
        && m.audit.is_empty()
        && m.migration_receipt.is_none()
}

fn render(
    selection: &Selection<'_>,
    call: &Call,
    result: ResultBody,
    locale: DirectoryLocale,
    key: impl FnOnce() -> Outcome<String>,
) -> Outcome<Output> {
    use forms::Status;
    let scope = &call.request.scope;
    let outcome = |id: &str, status| Ok(forms::outcome(selection, locale, id, status));
    match (&call.operation, result) {
        (
            Operation::Inspect { maintenance },
            ResultBody::Inspected {
                directory,
                grants,
                export,
            },
        ) if directory.valid_projection() && directory.belongs_to(&scope.environment) => {
            let controls = match grants {
                Some(grants)
                    if *maintenance
                        && selection.role == Role::Maintainer
                        && valid_grants(&grants) =>
                {
                    Some((key()?, grants))
                }
                Some(_) => return Err(UNAVAILABLE),
                None => None,
            };
            let export = export && selection.env.exporters.contains(&scope.subject);
            forms::detail(selection, locale, &directory, controls, export).map(Output::html)
        }
        (
            Operation::Change { change },
            ResultBody::Committed { receipt } | ResultBody::AlreadyCommitted { receipt },
        ) if change.matches_receipt(&receipt)
            && valid_receipt(scope, change.operation_id(), &receipt)? =>
        {
            outcome(change.operation_id(), Status::Committed(receipt))
        }
        (Operation::Change { change }, ResultBody::Rejected { operation_id, code })
            if change.operation_id() == operation_id && known_rejection(&code) =>
        {
            outcome(&operation_id, Status::Rejected(code))
        }
        (
            Operation::Receipt { operation_id },
            ResultBody::Lookup {
                operation_id: id,
                receipt,
            },
        ) if *operation_id == id => {
            let status = match receipt {
                Some(r) if valid_receipt(scope, &id, &r)? => Status::Committed(r),
                Some(_) => return Err(UNAVAILABLE),
                None => Status::Pending,
            };
            outcome(&id, status)
        }
        (Operation::Export {}, ResultBody::Exported { manifest })
            if valid_manifest(scope, &manifest) =>
        {
            Ok(Output {
                status: 200,
                body: serde_json::to_string(&manifest).map_err(|_| UNAVAILABLE)?,
                html: false,
            })
        }
        _ => Err(UNAVAILABLE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn operation_names_are_valid_environment_ids() {
        for name in ["export", "receipts"] {
            let path = format!("{DETAIL}{name}");
            assert!(matches!(route(&path),Ok((p,Operation::Inspect{..})) if p==path));
            assert!(
                matches!(route(&format!("{path}/export")),Ok((p,Operation::Export{})) if p==path)
            );
            let op = "gw-0123456789abcdef0123456789abcdef";
            assert!(
                matches!(route(&format!("{path}/receipts/{op}")),Ok((p,Operation::Receipt{operation_id})) if p==path && operation_id==op)
            );
            for extra in ["/", "//export", "/export/export", "/receipts/", "/other"] {
                assert!(route(&format!("{path}{extra}")).is_err());
            }
        }
    }
}
