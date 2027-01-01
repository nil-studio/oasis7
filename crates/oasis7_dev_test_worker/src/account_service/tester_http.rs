//! Non-production Tester Token JSON API (`/accounts/tester/*`).
//! Hard-denied in `production`. Allows a trusted tester holding the independent
//! `ACCOUNT_TESTER_API_TOKEN` secret to self-manage test accounts and retrieve
//! full test credentials without exposing the human Access gateway or weakening
//! `/accounts/mcp` untrusted-model isolation.
use super::{
    admin_http::{PendingSeal, credentials::Credentials, hdr, sec_resp},
    config::{Config, bounded, key as hex_key},
    dynamic::{
        AdminCommand, AdminMutationOutcome, AdminMutationRequest, CredentialSource,
        valid_operation_id,
    },
    managed::{self, Managed},
    platform::{js_admin, kek_hex, now, secret},
    state::State,
};
use crate::store;
use oasis7_agent_api::game::parse_bounded_json;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use wasm_bindgen::JsValue;
use worker::{Env, Method, Request, Response, Url};

const TESTER_ACTOR: &str = "tester-api";
const TESTER_TOKEN_SECRET: &str = "ACCOUNT_TESTER_API_TOKEN";
const TESTER_ENV_VAR: &str = "ACCOUNT_SERVICE_ENVIRONMENT";
const DEFAULT_TESTER_KEK_SECRET: &str = "ACCOUNT_SERVICE_CREDENTIAL_KEK";
const MAX_BODY_BYTES: usize = 16384;
const MAX_REF_LEN: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TesterRoute {
    ListAccounts,
    GetCredential { account_ref: String },
    Migrate,
    CreateAccount,
    UpdateAlias { account_ref: String },
    RotateCredential { account_ref: String },
    SetAccountStatus { account_ref: String },
    UpsertGrant,
    RevokeGrant { grant_ref: String },
    LookupReceipt { operation_id: String },
}

fn valid_segment(seg: &str, max_len: usize) -> bool {
    bounded(seg, max_len)
        && seg.trim() == seg
        && !seg.is_empty()
        && seg != "."
        && seg != ".."
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

pub(super) fn parse_route(method: &str, path: &str) -> Result<TesterRoute, &'static str> {
    let tail = path.strip_prefix("/accounts/tester/").ok_or("not_found")?;
    let parts: Vec<&str> = tail.split('/').collect();
    match (method, parts.as_slice()) {
        ("GET", ["accounts"]) => Ok(TesterRoute::ListAccounts),
        ("POST", ["accounts"]) => Ok(TesterRoute::CreateAccount),
        ("POST", ["migrate"]) => Ok(TesterRoute::Migrate),
        ("GET", ["accounts", account_ref, "credential"])
            if valid_segment(account_ref, MAX_REF_LEN) =>
        {
            Ok(TesterRoute::GetCredential {
                account_ref: (*account_ref).to_owned(),
            })
        }
        ("POST", ["accounts", account_ref, "alias"]) if valid_segment(account_ref, MAX_REF_LEN) => {
            Ok(TesterRoute::UpdateAlias {
                account_ref: (*account_ref).to_owned(),
            })
        }
        ("POST", ["accounts", account_ref, "credential"])
            if valid_segment(account_ref, MAX_REF_LEN) =>
        {
            Ok(TesterRoute::RotateCredential {
                account_ref: (*account_ref).to_owned(),
            })
        }
        ("POST", ["accounts", account_ref, "status"])
            if valid_segment(account_ref, MAX_REF_LEN) =>
        {
            Ok(TesterRoute::SetAccountStatus {
                account_ref: (*account_ref).to_owned(),
            })
        }
        ("POST", ["grants"]) => Ok(TesterRoute::UpsertGrant),
        ("POST", ["grants", grant_ref, "revoke"]) if valid_segment(grant_ref, MAX_REF_LEN) => {
            Ok(TesterRoute::RevokeGrant {
                grant_ref: (*grant_ref).to_owned(),
            })
        }
        ("GET", ["receipts", op_id]) if valid_operation_id(op_id) => {
            Ok(TesterRoute::LookupReceipt {
                operation_id: (*op_id).to_owned(),
            })
        }
        _ => Err("not_found"),
    }
}

fn is_production_label(label: &str) -> bool {
    label.trim().eq_ignore_ascii_case("production")
}

#[allow(clippy::too_many_arguments)]
pub(super) fn verify_tester_gate(
    worker_env: Option<&str>,
    control_env: Option<&str>,
    config: &Config,
    token_secret: Option<&str>,
    auth_header: Option<&str>,
    access_jwt: Option<&str>,
    url_origin: &str,
    origin_header: Option<&str>,
    other_secrets: &[&str],
    at: u64,
) -> Result<String, &'static str> {
    let env_label = match (
        worker_env.map(str::trim).filter(|s| !s.is_empty()),
        control_env.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(w), Some(c)) if w == c => w,
        (Some(_), Some(_)) => return Err("tester_unconfigured"),
        (Some(w), None) => w,
        (None, Some(c)) => c,
        (None, None) => return Err("tester_unconfigured"),
    };
    if is_production_label(env_label) {
        return Err("tester_forbidden");
    }
    let resolved = State::resolve_environment(config, Some(env_label))
        .map_err(|_| "tester_unconfigured")?
        .ok_or("tester_unconfigured")?;
    if is_production_label(resolved) {
        return Err("tester_forbidden");
    }
    let expected_token = token_secret
        .filter(|t| hex_key(t) && !t.bytes().all(|b| b == b'0'))
        .ok_or("tester_unconfigured")?;
    if other_secrets.iter().any(|s| {
        s.as_bytes().len() == expected_token.len()
            && bool::from(s.as_bytes().ct_eq(expected_token.as_bytes()))
    }) {
        return Err("tester_unconfigured");
    }
    if access_jwt.is_some_and(|j| !j.trim().is_empty()) {
        return Err("tester_unauthorized");
    }
    if url_origin != config.origin {
        return Err("origin_denied");
    }
    if origin_header.is_some_and(|o| o != config.origin) {
        return Err("origin_denied");
    }
    let bearer = auth_header
        .and_then(|h| h.strip_prefix("Bearer "))
        .ok_or("tester_unauthorized")?;
    if bearer.len() != expected_token.len()
        || !bool::from(bearer.as_bytes().ct_eq(expected_token.as_bytes()))
    {
        return Err("tester_unauthorized");
    }
    if at >= config.expires_at_unix {
        return Err("tester_unauthorized");
    }
    Ok(resolved.to_owned())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CredentialLookupTarget {
    pub account_ref: String,
    pub account_id: String,
    pub alias: String,
    pub provider: String,
    pub environment: String,
    pub credential: CredentialSource,
    pub credential_version: u64,
    pub disabled: bool,
    pub service_id: String,
}

pub(super) fn resolve_credential_target(
    state: &State,
    config: &Config,
    account_ref: &str,
    resolved_env: &str,
) -> Result<CredentialLookupTarget, &'static str> {
    let (credential, credential_version, account_id, alias, provider, environment, disabled) =
        state
            .account_credential_detail(config, account_ref)
            .ok_or("unknown_account")?;
    if is_production_label(&environment) || environment != resolved_env {
        return Err("tester_forbidden");
    }
    Ok(CredentialLookupTarget {
        account_ref: account_ref.to_owned(),
        account_id,
        alias,
        provider,
        environment,
        credential,
        credential_version,
        disabled,
        service_id: state.service_id_for(config).to_owned(),
    })
}

fn check_allowed_keys(
    obj: &serde_json::Map<String, Value>,
    allowed: &[&str],
) -> Result<(), &'static str> {
    if obj.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err("invalid_arguments");
    }
    Ok(())
}

fn req_str<'a>(
    obj: &'a serde_json::Map<String, Value>,
    key: &str,
) -> Result<&'a str, &'static str> {
    obj.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("invalid_arguments")
}

fn opt_str<'a>(
    obj: &'a serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, &'static str> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.as_str())),
        _ => Err("invalid_arguments"),
    }
}

fn resolve_operation_id(
    obj: &serde_json::Map<String, Value>,
    generated: &str,
) -> Result<String, &'static str> {
    match opt_str(obj, "operation_id")? {
        Some(op) if valid_operation_id(op) => Ok(op.to_owned()),
        Some(_) => Err("invalid_arguments"),
        None if valid_operation_id(generated) => Ok(generated.to_owned()),
        None => Err("invalid_arguments"),
    }
}

fn resolve_expected_generation(
    obj: &serde_json::Map<String, Value>,
    state: &State,
    config: &Config,
) -> Result<u64, &'static str> {
    match obj.get("expected_generation") {
        None | Some(Value::Null) => Ok(state.directory_snapshot(config).policy_generation()),
        Some(v) => v.as_u64().ok_or("invalid_arguments"),
    }
}

pub(super) fn build_mutation_request(
    route: &TesterRoute,
    body: &Value,
    state: &State,
    config: &Config,
    resolved_env: &str,
    generated_op_id: &str,
) -> Result<(AdminMutationRequest, Option<PendingSeal>), &'static str> {
    let obj = body.as_object().ok_or("invalid_arguments")?;
    let operation_id = resolve_operation_id(obj, generated_op_id)?;
    let expected_generation = resolve_expected_generation(obj, state, config)?;
    let mut pending_seal: Option<PendingSeal> = None;

    let command = match route {
        TesterRoute::Migrate => {
            check_allowed_keys(obj, &["operation_id", "expected_generation"])?;
            AdminCommand::Migrate
        }
        TesterRoute::CreateAccount => {
            check_allowed_keys(
                obj,
                &[
                    "operation_id",
                    "expected_generation",
                    "account_ref",
                    "account_id",
                    "alias",
                    "provider",
                    "environment",
                    "material",
                ],
            )?;
            let account_ref = req_str(obj, "account_ref")?;
            if !valid_segment(account_ref, MAX_REF_LEN) {
                return Err("invalid_arguments");
            }
            let account_id = req_str(obj, "account_id")?;
            let alias = req_str(obj, "alias")?;
            let provider = req_str(obj, "provider")?;
            let environment = opt_str(obj, "environment")?.unwrap_or(resolved_env);
            if is_production_label(environment) || environment != resolved_env {
                return Err("tester_forbidden");
            }
            let material = req_str(obj, "material")?;
            let credential = CredentialSource::sealed_for_operation(
                state.service_id_for(config),
                &operation_id,
                material.as_bytes(),
            )?;
            if let CredentialSource::SealedVault { record_id } = &credential {
                pending_seal = Some((record_id.clone(), 1, material.to_owned()));
            }
            AdminCommand::CreateAccount {
                account_ref: account_ref.to_owned(),
                account_id: account_id.to_owned(),
                alias: alias.to_owned(),
                provider: provider.to_owned(),
                environment: environment.to_owned(),
                credential,
            }
        }
        TesterRoute::UpdateAlias { account_ref } => {
            check_allowed_keys(obj, &["operation_id", "expected_generation", "alias"])?;
            AdminCommand::UpdateAlias {
                account_ref: account_ref.clone(),
                alias: req_str(obj, "alias")?.to_owned(),
            }
        }
        TesterRoute::RotateCredential { account_ref } => {
            check_allowed_keys(obj, &["operation_id", "expected_generation", "material"])?;
            let material = req_str(obj, "material")?;
            let next_ver = state
                .account_credential(account_ref)
                .and_then(|(_, v)| v.checked_add(1))
                .unwrap_or(0);
            let credential = CredentialSource::sealed_for_operation(
                state.service_id_for(config),
                &operation_id,
                material.as_bytes(),
            )?;
            if let CredentialSource::SealedVault { record_id } = &credential {
                pending_seal = Some((record_id.clone(), next_ver, material.to_owned()));
            }
            AdminCommand::RotateCredential {
                account_ref: account_ref.clone(),
                credential,
            }
        }
        TesterRoute::SetAccountStatus { account_ref } => {
            check_allowed_keys(obj, &["operation_id", "expected_generation", "disabled"])?;
            let disabled = obj
                .get("disabled")
                .and_then(Value::as_bool)
                .ok_or("invalid_arguments")?;
            AdminCommand::SetAccountDisabled {
                account_ref: account_ref.clone(),
                disabled,
            }
        }
        TesterRoute::UpsertGrant => {
            check_allowed_keys(
                obj,
                &[
                    "operation_id",
                    "expected_generation",
                    "grant_ref",
                    "caller_id",
                    "account_ref",
                    "expires_at_unix",
                ],
            )?;
            let grant_ref = req_str(obj, "grant_ref")?;
            if !valid_segment(grant_ref, MAX_REF_LEN) {
                return Err("invalid_arguments");
            }
            let expires_at_unix = obj
                .get("expires_at_unix")
                .and_then(Value::as_u64)
                .ok_or("invalid_expiry")?;
            AdminCommand::UpsertGrant {
                grant_ref: grant_ref.to_owned(),
                caller_id: req_str(obj, "caller_id")?.to_owned(),
                account_ref: req_str(obj, "account_ref")?.to_owned(),
                expires_at_unix,
                enabled: true,
            }
        }
        TesterRoute::RevokeGrant { grant_ref } => {
            check_allowed_keys(obj, &["operation_id", "expected_generation"])?;
            AdminCommand::SetGrantEnabled {
                grant_ref: grant_ref.clone(),
                enabled: false,
            }
        }
        TesterRoute::ListAccounts
        | TesterRoute::GetCredential { .. }
        | TesterRoute::LookupReceipt { .. } => return Err("request_denied"),
    };

    Ok((
        AdminMutationRequest {
            operation_id,
            expected_generation,
            command,
        },
        pending_seal,
    ))
}

fn json_resp(body: &Value, status: u16) -> Result<Response, &'static str> {
    sec_resp(
        Response::from_json(body).map_err(|_| "response_unavailable")?,
        status,
        false,
    )
}

fn rejection_status(code: &str) -> u16 {
    if code == "tester_forbidden" {
        return 403;
    }
    if code == "unknown_account" || code == "unknown_grant" {
        return 404;
    }
    if matches!(
        code,
        "version_conflict"
            | "operation_conflict"
            | "duplicate_account"
            | "migration_already_completed"
            | "migration_source_state_missing"
            | "migration_required"
            | "account_grant_retired"
            | "account_policy_retired"
            | "unchanged"
    ) {
        409
    } else {
        400
    }
}

fn tester_kek_name(config: &Config) -> &str {
    config
        .admin
        .as_ref()
        .and_then(|a| a.credential_kek_secret.as_deref())
        .unwrap_or(DEFAULT_TESTER_KEK_SECRET)
}

fn tester_kek_hex(env: &Env, config: &Config) -> Option<String> {
    kek_hex(env, config).or_else(|| secret(env, DEFAULT_TESTER_KEK_SECRET).filter(|k| hex_key(k)))
}

fn collect_other_secrets(env: &Env, config: &Config) -> Vec<String> {
    let mut vals = Vec::new();
    for cred in &config.credentials {
        if let Some(v) = secret(env, &cred.token_secret) {
            vals.push(v);
        }
    }
    if let Some(kek) = tester_kek_hex(env, config) {
        vals.push(kek);
    }
    for name in [
        "ACCOUNT_GATEWAY_CSRF_KEY",
        "ACCOUNT_DIRECTORY_KEY",
        "ACCOUNT_PLATFORM_KEY",
        "ACCOUNT_ISSUANCE_KEY",
        "ACCOUNT_SITE_AUTHORITY",
        "ACCOUNT_SITE_CONTROL",
        DEFAULT_TESTER_KEK_SECRET,
    ] {
        if let Some(v) = secret(env, name) {
            vals.push(v);
        }
    }
    vals
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn handle(
    raw: &JsValue,
    env: &Env,
    policy: &str,
    config: &Config,
    settings: Option<String>,
    control_env: Option<String>,
    url: &Url,
    request: Request,
) -> Result<Response, &'static str> {
    if url.query().is_some() {
        return Err("request_denied");
    }
    let method_str = match request.method() {
        Method::Get => "GET",
        Method::Post => "POST",
        _ => return Err("request_denied"),
    };
    let route = parse_route(method_str, url.path())?;
    let worker_env = match js_sys::Reflect::get(env, &JsValue::from_str(TESTER_ENV_VAR)) {
        Ok(v) if v.is_undefined() => None,
        Ok(v) => Some(v.as_string().ok_or("tester_unconfigured")?),
        Err(_) => return Err("tester_unconfigured"),
    };
    let token_secret = secret(env, TESTER_TOKEN_SECRET);
    let other_owned = collect_other_secrets(env, config);
    let other_refs: Vec<&str> = other_owned.iter().map(String::as_str).collect();
    let url_origin = url.origin().ascii_serialization();
    let origin_header = hdr(&request, "Origin")?;
    let auth_header = hdr(&request, "Authorization")?;
    let access_jwt = hdr(&request, "Cf-Access-Jwt-Assertion")?;

    let resolved_env = verify_tester_gate(
        worker_env.as_deref(),
        control_env.as_deref(),
        config,
        token_secret.as_deref(),
        auth_header.as_deref(),
        access_jwt.as_deref(),
        &url_origin,
        origin_header.as_deref(),
        &other_refs,
        now(),
    )?;

    let mut bound = settings
        .map(|data| Managed::load(raw, env, data, policy))
        .transpose()?;
    let (mut state, baseline) = if let Some(m) = &bound {
        (m.view()?.0.clone(), String::new())
    } else {
        managed::legacy_guard(raw)?;
        let previous = store::load(raw, "policy-meta").map_err(|_| "account_state_unknown")?;
        let mut st = State::load(&previous)?;
        st.reconcile(config, blake3::hash(policy.as_bytes()).to_hex().as_ref())?;
        let next_base = st.encode()?;
        if next_base != previous {
            store::commit(raw, "policy-meta", &previous, &next_base)
                .map_err(|_| "account_state_unknown")?;
        }
        (st, next_base)
    };

    // Enforce directory-wide environment isolation before any read or write.
    let directory = state.directory_snapshot(config);
    if !directory.belongs_to(&resolved_env) {
        return Err("tester_forbidden");
    }

    match &route {
        TesterRoute::ListAccounts => {
            let grants = state.non_secret_grants(config);
            return json_resp(
                &json!({
                    "status": "ok",
                    "environment": resolved_env,
                    "service_id": state.service_id_for(config),
                    "dynamic_active": state.is_dynamic(),
                    "policy_generation": directory.policy_generation(),
                    "accounts": directory.accounts(),
                    "grants": grants,
                }),
                200,
            );
        }
        TesterRoute::LookupReceipt { operation_id } => {
            let lookup = state.lookup_receipt(operation_id)?;
            return json_resp(
                &json!({
                    "status": "ok",
                    "operation_id": operation_id,
                    "lookup": lookup,
                }),
                200,
            );
        }
        TesterRoute::GetCredential { account_ref } => {
            let target = match resolve_credential_target(&state, config, account_ref, &resolved_env)
            {
                Ok(t) => t,
                Err(code) => {
                    return json_resp(
                        &json!({"status": "rejected", "code": code}),
                        rejection_status(code),
                    );
                }
            };
            let material = match &target.credential {
                CredentialSource::SealedVault { record_id } => {
                    let kek = tester_kek_hex(env, config).ok_or("credential_unavailable")?;
                    let key = CredentialSource::sealed_record_key(record_id);
                    let aad = CredentialSource::sealed_aad(
                        &target.service_id,
                        &target.account_ref,
                        target.credential_version,
                        record_id,
                    );
                    js_admin::unseal_cred(raw, &kek, &key, &aad)
                        .await
                        .as_string()
                        .ok_or("credential_unavailable")?
                }
                CredentialSource::WorkerSecret { secret_name } => {
                    let caller_tokens: Vec<&str> = config
                        .credentials
                        .iter()
                        .map(|c| c.token_secret.as_str())
                        .collect();
                    let kek_name = Some(tester_kek_name(config));
                    if !target.credential.valid(&caller_tokens, kek_name) {
                        return Err("credential_unavailable");
                    }
                    secret(env, secret_name)
                        .filter(|s| !s.is_empty() && s.len() <= 5120)
                        .ok_or("credential_unavailable")?
                }
            };
            if now() >= config.expires_at_unix {
                return Err("tester_unauthorized");
            }
            if let Some(m) = &bound {
                m.recheck(raw, env)?;
            }
            return json_resp(
                &json!({
                    "status": "ok",
                    "account_ref": target.account_ref,
                    "account_id": target.account_id,
                    "alias": target.alias,
                    "provider": target.provider,
                    "environment": target.environment,
                    "credential_version": target.credential_version,
                    "disabled": target.disabled,
                    "material": material,
                }),
                200,
            );
        }
        _ => {}
    }

    // Write endpoints require application/json and bounded body.
    if hdr(&request, "Content-Type")?
        .is_none_or(|v| v.split(';').next().map(str::trim) != Some("application/json"))
    {
        return Err("request_denied");
    }
    let deadline = js_sys::Date::now() + 5000.0;
    let text = crate::platform::bounded(request.inner(), MAX_BODY_BYTES, deadline)
        .await
        .map_err(|_| "request_bound_or_deadline")?
        .as_string()
        .ok_or("request_denied")?;
    if js_sys::Date::now() >= deadline {
        return Err("request_bound_or_deadline");
    }
    let body: Value = if text.trim().is_empty() {
        json!({})
    } else {
        parse_bounded_json(text.as_bytes(), MAX_BODY_BYTES).map_err(|_| "request_denied")?
    };
    let generated_op_id = format!("tester-{}", &crate::native::nonce()?[..16]);
    let (mutation_req, pending_seal) = match build_mutation_request(
        &route,
        &body,
        &state,
        config,
        &resolved_env,
        &generated_op_id,
    ) {
        Ok(pair) => pair,
        Err(code) => {
            return json_resp(
                &json!({
                    "status": "rejected",
                    "code": code,
                    "policy_generation": state.directory_snapshot(config).policy_generation(),
                }),
                rejection_status(code),
            );
        }
    };

    let credentials = match Credentials::stage_with_kek(
        raw,
        config,
        &state,
        &mutation_req,
        pending_seal,
        tester_kek_hex(env, config),
    )
    .await
    {
        Ok(c) => c,
        Err(code) => {
            return json_resp(
                &json!({
                    "status": "rejected",
                    "code": code,
                    "operation_id": mutation_req.operation_id,
                    "policy_generation": state.directory_snapshot(config).policy_generation(),
                }),
                rejection_status(code),
            );
        }
    };

    // Revalidate expiry and managed site baseline after async awaits.
    let commit_ts = now();
    if commit_ts >= config.expires_at_unix {
        return Err("tester_unauthorized");
    }
    if let Some(m) = &bound {
        m.recheck(raw, env)?;
    }

    let ready =
        |source: &CredentialSource, version: u64, _: &str| credentials.ready(env, source, version);
    let outcome = if let Some(m) = &mut bound {
        m.book.administer(
            &m.site,
            policy,
            TESTER_ACTOR,
            &mutation_req,
            commit_ts,
            ready,
        )
    } else {
        state.apply_admin(
            config,
            Some(resolved_env.as_str()),
            TESTER_ACTOR,
            &mutation_req,
            commit_ts,
            ready,
        )
    };

    match outcome {
        Ok(AdminMutationOutcome::AlreadyCommitted(receipt)) => json_resp(
            &json!({
                "status": "already_committed",
                "receipt": receipt,
            }),
            200,
        ),
        Ok(AdminMutationOutcome::Committed(receipt)) => {
            if let Some(m) = &mut bound {
                m.commit(raw, env, credentials.into_record())?;
            } else {
                let next = state.encode()?;
                credentials
                    .commit(raw, &baseline, &next)
                    .map_err(|_| "account_state_unknown")?;
            }
            json_resp(
                &json!({
                    "status": "committed",
                    "receipt": receipt,
                }),
                200,
            )
        }
        Err("unauthorized") => Err("tester_unauthorized"),
        Err("account_state_unknown") => Err("account_state_unknown"),
        Err("state_capacity_exhausted") => Err("state_capacity_exhausted"),
        Err(code) => json_resp(
            &json!({
                "status": "rejected",
                "code": code,
                "operation_id": mutation_req.operation_id,
                "policy_generation": state.directory_snapshot(config).policy_generation(),
            }),
            rejection_status(code),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER_TOKEN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const ZERO_TOKEN: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    fn sample_config(env: &str) -> Config {
        let raw = json!({
            "version": 1,
            "generation": 1,
            "service_id": "svc-test-1",
            "origin": "https://accounts-test.example.workers.dev",
            "expires_at_unix": 2_000_000_000u64,
            "max_calls": 100,
            "credentials": [{
                "caller_id": "consumer",
                "token_secret": "ACCOUNT_SERVICE_CONSUMER_TOKEN",
                "expires_at_unix": 2_000_000_000u64,
                "revoked": false
            }],
            "accounts": {
                "acc1": {
                    "alias": "Test Account 1",
                    "account_id": "account-1",
                    "provider": "oasis7",
                    "environment": env,
                    "credential_secret": "ACCOUNT_SERVICE_ACC1_SECRET",
                    "credential_version": 1,
                    "disabled": false
                }
            },
            "grants": [{
                "grant_ref": "grant-1",
                "caller_id": "consumer",
                "account_ref": "acc1",
                "authorization_version": 1,
                "expires_at_unix": 2_000_000_000u64,
                "enabled": true
            }]
        })
        .to_string();
        Config::parse(&raw).expect("valid config")
    }

    #[test]
    fn route_parsing_covers_all_endpoints_and_rejects_traversal() {
        assert_eq!(
            parse_route("GET", "/accounts/tester/accounts"),
            Ok(TesterRoute::ListAccounts)
        );
        assert_eq!(
            parse_route("GET", "/accounts/tester/accounts/acc-1/credential"),
            Ok(TesterRoute::GetCredential {
                account_ref: "acc-1".into()
            })
        );
        assert_eq!(
            parse_route("POST", "/accounts/tester/accounts"),
            Ok(TesterRoute::CreateAccount)
        );
        assert_eq!(
            parse_route("POST", "/accounts/tester/accounts/acc-1/alias"),
            Ok(TesterRoute::UpdateAlias {
                account_ref: "acc-1".into()
            })
        );
        assert_eq!(
            parse_route("POST", "/accounts/tester/accounts/acc-1/credential"),
            Ok(TesterRoute::RotateCredential {
                account_ref: "acc-1".into()
            })
        );
        assert_eq!(
            parse_route("POST", "/accounts/tester/accounts/acc-1/status"),
            Ok(TesterRoute::SetAccountStatus {
                account_ref: "acc-1".into()
            })
        );
        assert_eq!(
            parse_route("POST", "/accounts/tester/grants"),
            Ok(TesterRoute::UpsertGrant)
        );
        assert_eq!(
            parse_route("POST", "/accounts/tester/grants/g-1/revoke"),
            Ok(TesterRoute::RevokeGrant {
                grant_ref: "g-1".into()
            })
        );
        assert_eq!(
            parse_route("GET", "/accounts/tester/receipts/op-123456"),
            Ok(TesterRoute::LookupReceipt {
                operation_id: "op-123456".into()
            })
        );
        assert_eq!(
            parse_route("GET", "/accounts/tester/accounts/test:alice/credential"),
            Ok(TesterRoute::GetCredential {
                account_ref: "test:alice".into()
            })
        );
        assert_eq!(
            parse_route("GET", "/accounts/tester/accounts/../credential"),
            Err("not_found")
        );
        assert_eq!(
            parse_route("DELETE", "/accounts/tester/accounts"),
            Err("not_found")
        );
        assert_eq!(
            tester_kek_name(&sample_config("test")),
            DEFAULT_TESTER_KEK_SECRET
        );
    }

    #[test]
    fn tester_gate_hard_denies_production_and_invalid_auth() {
        let cfg = sample_config("test");
        let auth = format!("Bearer {TEST_TOKEN}");
        assert_eq!(
            verify_tester_gate(
                Some("test"),
                None,
                &cfg,
                Some(TEST_TOKEN),
                Some(&auth),
                None,
                &cfg.origin,
                Some(&cfg.origin),
                &[OTHER_TOKEN],
                1_700_000_000,
            ),
            Ok("test".into())
        );

        // Managed site resolving from control_env works when non-production.
        assert_eq!(
            verify_tester_gate(
                None,
                Some("technical-preview-b1"),
                &sample_config("technical-preview-b1"),
                Some(TEST_TOKEN),
                Some(&auth),
                None,
                &cfg.origin,
                None,
                &[],
                1_700_000_000,
            ),
            Ok("technical-preview-b1".into())
        );

        // Conflicting worker_env and control_env fails closed.
        assert_eq!(
            verify_tester_gate(
                Some("test"),
                Some("technical-preview-b1"),
                &cfg,
                Some(TEST_TOKEN),
                Some(&auth),
                None,
                &cfg.origin,
                None,
                &[],
                1_700_000_000,
            ),
            Err("tester_unconfigured")
        );

        // Production worker env is hard-denied.
        assert_eq!(
            verify_tester_gate(
                Some("production"),
                None,
                &sample_config("production"),
                Some(TEST_TOKEN),
                Some(&auth),
                None,
                &cfg.origin,
                None,
                &[],
                1_700_000_000,
            ),
            Err("tester_forbidden")
        );
        // Case-insensitive production check.
        assert_eq!(
            verify_tester_gate(
                Some("PRODUCTION"),
                None,
                &cfg,
                Some(TEST_TOKEN),
                Some(&auth),
                None,
                &cfg.origin,
                None,
                &[],
                1_700_000_000,
            ),
            Err("tester_forbidden")
        );
        // Missing both env labels fails closed.
        assert_eq!(
            verify_tester_gate(
                None,
                None,
                &cfg,
                Some(TEST_TOKEN),
                Some(&auth),
                None,
                &cfg.origin,
                None,
                &[],
                1_700_000_000,
            ),
            Err("tester_unconfigured")
        );
        // All-zero token fails closed.
        assert_eq!(
            verify_tester_gate(
                Some("test"),
                None,
                &cfg,
                Some(ZERO_TOKEN),
                Some(&format!("Bearer {ZERO_TOKEN}")),
                None,
                &cfg.origin,
                None,
                &[],
                1_700_000_000,
            ),
            Err("tester_unconfigured")
        );
        // Reused secret fails closed.
        assert_eq!(
            verify_tester_gate(
                Some("test"),
                None,
                &cfg,
                Some(TEST_TOKEN),
                Some(&auth),
                None,
                &cfg.origin,
                None,
                &[TEST_TOKEN],
                1_700_000_000,
            ),
            Err("tester_unconfigured")
        );
        // Mixed Access JWT is rejected.
        assert_eq!(
            verify_tester_gate(
                Some("test"),
                None,
                &cfg,
                Some(TEST_TOKEN),
                Some(&auth),
                Some("eyJ.eyJ.sig"),
                &cfg.origin,
                None,
                &[],
                1_700_000_000,
            ),
            Err("tester_unauthorized")
        );
        // Wrong bearer token is rejected.
        assert_eq!(
            verify_tester_gate(
                Some("test"),
                None,
                &cfg,
                Some(TEST_TOKEN),
                Some(&format!("Bearer {OTHER_TOKEN}")),
                None,
                &cfg.origin,
                None,
                &[],
                1_700_000_000,
            ),
            Err("tester_unauthorized")
        );
    }

    #[test]
    fn credential_target_enforces_exact_non_production_environment() {
        let cfg = sample_config("test");
        let state = State::load("").unwrap();
        let target = resolve_credential_target(&state, &cfg, "acc1", "test").unwrap();
        assert_eq!(target.account_ref, "acc1");
        assert_eq!(target.environment, "test");
        assert_eq!(
            target.credential,
            CredentialSource::WorkerSecret {
                secret_name: "ACCOUNT_SERVICE_ACC1_SECRET".into()
            }
        );

        // Cross-environment lookup is forbidden.
        assert_eq!(
            resolve_credential_target(&state, &cfg, "acc1", "technical-preview-b1"),
            Err("tester_forbidden")
        );

        let prod_cfg = sample_config("production");
        assert_eq!(
            resolve_credential_target(&state, &prod_cfg, "acc1", "production"),
            Err("tester_forbidden")
        );
    }

    #[test]
    fn create_account_builder_seals_material_and_blocks_production_or_cross_env() {
        let cfg = sample_config("test");
        let mut state = State::load("").unwrap();
        state.reconcile(&cfg, "0".repeat(64).as_str()).unwrap();

        let body = json!({
            "account_ref": "e2e-1",
            "account_id": "acct-e2e-1",
            "alias": "E2E Tester 1",
            "provider": "oasis7",
            "material": "{\"seed\":\"deadbeef\"}"
        });
        let (req, seal) = build_mutation_request(
            &TesterRoute::CreateAccount,
            &body,
            &state,
            &cfg,
            "test",
            "tester-op-0001",
        )
        .unwrap();
        assert_eq!(req.operation_id, "tester-op-0001");
        assert_eq!(req.expected_generation, 1);
        let (record_id, version, raw) = seal.expect("pending seal");
        assert_eq!(version, 1);
        assert_eq!(raw, "{\"seed\":\"deadbeef\"}");
        match req.command {
            AdminCommand::CreateAccount {
                environment,
                credential: CredentialSource::SealedVault { record_id: rid },
                ..
            } => {
                assert_eq!(environment, "test");
                assert_eq!(rid, record_id);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        // Explicitly specifying environment="production" or cross-env is denied.
        for bad_env in ["production", "staging"] {
            let bad_body = json!({
                "account_ref": "e2e-2",
                "account_id": "acct-e2e-2",
                "alias": "Bad Env",
                "provider": "oasis7",
                "environment": bad_env,
                "material": "secret"
            });
            assert_eq!(
                build_mutation_request(
                    &TesterRoute::CreateAccount,
                    &bad_body,
                    &state,
                    &cfg,
                    "test",
                    "tester-op-0002",
                ),
                Err("tester_forbidden")
            );
        }

        // Unknown fields (e.g. credential_secret) are rejected.
        let secret_oracle_body = json!({
            "account_ref": "e2e-3",
            "account_id": "acct-e2e-3",
            "alias": "Oracle",
            "provider": "oasis7",
            "credential_secret": "ACCOUNT_SERVICE_CONSUMER_TOKEN",
            "material": "secret"
        });
        assert_eq!(
            build_mutation_request(
                &TesterRoute::CreateAccount,
                &secret_oracle_body,
                &state,
                &cfg,
                "test",
                "tester-op-0003",
            ),
            Err("invalid_arguments")
        );
    }
}
