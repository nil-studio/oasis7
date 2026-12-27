use super::super::write::{
    self, Change, Form, Post,
    target::{Target, owned_receipt},
};
use super::*;
use crate::account_service::{
    dynamic::{AdminCommand, AdminMutationOutcome, AdminMutationRequest, AuditAction},
    state::State,
};

const ID: &str = "technical-preview-b1";
const ALIAS: &str = "account_ref=A&alias=New";
const FORM: &str = "application/x-www-form-urlencoded";

fn key() -> String {
    "cd".repeat(32)
}

fn sites() -> Catalog {
    let mut data = registry();
    data["environments"][0]["members"]["pat"] = json!("maintainer");
    data["environments"][1]["members"]["alex"] = json!("maintainer");
    catalog(&data)
}

fn form(sites: &Catalog, path: &str, action: AuditAction, n: u8) -> Form {
    select(sites, path)
        .issue_form(&key(), action, 3, [n; 16], 200)
        .unwrap()
}

fn body(f: &Form, args: &str) -> String {
    format!(
        "environment={}&action={}&expected_generation={}&operation_id={}&csrf_token={}&{args}",
        f.environment,
        f.action.as_str(),
        f.expected_generation,
        f.operation_id,
        f.csrf_token
    )
}

fn submit(
    sites: &Catalog,
    subject: &str,
    path: &str,
    text: &str,
) -> Result<(ReadScope, Change), &'static str> {
    let token = jwt(claims(subject));
    let ctx = AdminHttpContext {
        is_write: true,
        origin_header: Some(ORIGIN),
        sec_fetch_site: Some("same-origin"),
        ..context(&token)
    };
    let post = Post {
        context: &ctx,
        path_and_query: path,
        body: text,
        content_type: FORM,
    };
    let (target, change) = write::authorize(sites, &trust(), post, &key(), 201, |_, _, s| {
        s == b"signature"
    })?;
    let pending = target.begin([8; 16], 202)?;
    Ok((pending.destination().1.clone(), change))
}

#[test]
fn form_is_bound_to_one_subject_site_action_generation_operation_and_revision() {
    let sites = sites();
    let f = form(&sites, B1, AuditAction::UpdateAlias, 1);
    let text = body(&f, ALIAS);
    assert!(submit(&sites, "alex", B1, &text).is_ok());
    for sub in ["sam", "pat", "unknown"] {
        assert!(submit(&sites, sub, B1, &text).is_err());
    }
    let Page::Detail(reader) = get(&sites, "sam", B1).unwrap() else {
        panic!()
    };
    assert!(
        reader
            .issue_form(&key(), AuditAction::UpdateAlias, 3, [1; 16], 200)
            .is_err()
    );
    let selection = select(&sites, B1);
    assert!(
        selection
            .issue_form(&key(), AuditAction::MigrateFromStatic, 3, [1; 16], 200)
            .is_err()
    );
    assert!(
        selection
            .issue_form(&key(), AuditAction::UpdateAlias, 3, [0; 16], 200)
            .is_err()
    );
    for path in [
        PROD,
        INDEX,
        "/accounts/admin/environments/technical-preview-b1?env=production",
    ] {
        assert!(submit(&sites, "alex", path, &text).is_err());
    }
    let redirected = text.replace(ID, "production") + "&confirm_environment=production";
    assert_eq!(
        submit(&sites, "alex", PROD, &redirected).err(),
        Some("csrf_denied")
    );
    let altered = text
        .replace("update_alias", "set_account_disabled")
        .replace("alias=New", "disabled=true");
    for invalid in [
        altered,
        text.replace("generation=3", "generation=4"),
        text.replace(
            &f.operation_id,
            &form(&sites, B1, AuditAction::UpdateAlias, 2).operation_id,
        ),
    ] {
        assert_eq!(
            submit(&sites, "alex", B1, &invalid).err(),
            Some("csrf_denied")
        );
    }
    for field in ["revision", "lifecycle_version"] {
        let mut data = registry();
        if field == "revision" {
            data[field] = json!(5);
        } else {
            data["environments"][0][field] = json!(9);
        }
        let changed = Catalog::load(
            data.to_string().as_bytes(),
            data["revision"].as_u64().unwrap(),
        )
        .unwrap();
        assert_eq!(
            submit(&changed, "alex", B1, &text).err(),
            Some("csrf_denied")
        );
    }
    let mut revoked = registry();
    revoked["environments"][0]["members"]["alex"] = json!("reader");
    assert!(submit(&catalog(&revoked), "alex", B1, &text).is_err());
}

#[test]
fn strict_http_and_form_inputs_and_production_confirmation() {
    let sites = sites();
    let text = body(&form(&sites, PROD, AuditAction::UpdateAlias, 2), ALIAS);
    for suffix in [
        "",
        "&confirm_environment=test",
        "&confirm_environment=Production",
    ] {
        assert_eq!(
            submit(&sites, "alex", PROD, &(text.clone() + suffix)).err(),
            Some("confirmation_required")
        );
    }
    let text = text + "&confirm_environment=production";
    assert!(submit(&sites, "alex", PROD, &text).is_ok());
    for extra in [
        "&environment=production",
        "&%61lias=other",
        "&url=https://other.test",
        "&binding=ACCOUNT_ENV_ONE",
        "&caller_id=other",
        "&credential_secret=ACCOUNT_SERVICE_A",
        "&csrf_token=second",
        "&bad=%XX",
    ] {
        assert!(submit(&sites, "alex", PROD, &(text.clone() + extra)).is_err());
    }
    let token = jwt(claims("alex"));
    let ctx = AdminHttpContext {
        is_write: true,
        origin_header: Some(ORIGIN),
        sec_fetch_site: Some("same-origin"),
        ..context(&token)
    };
    let check = |context: &AdminHttpContext<'_>, sig, content_type: &str, now| {
        write::authorize(
            &sites,
            &trust(),
            Post {
                context,
                path_and_query: PROD,
                body: &text,
                content_type,
            },
            &key(),
            now,
            |_, _, _| sig,
        )
        .is_ok()
    };
    assert!(check(&ctx, true, FORM, 201));
    assert!(!check(&ctx, false, FORM, 201));
    assert!(!check(&ctx, true, FORM, 700));
    assert!(!check(&ctx, true, "application/json", 201));
    for invalid in [
        AdminHttpContext {
            is_write: false,
            ..ctx
        },
        AdminHttpContext {
            origin_header: None,
            ..ctx
        },
        AdminHttpContext {
            origin_header: Some("null"),
            ..ctx
        },
        AdminHttpContext {
            sec_fetch_site: None,
            ..ctx
        },
        AdminHttpContext {
            sec_fetch_site: Some("same-site"),
            ..ctx
        },
        AdminHttpContext {
            authorization_header: Some("Bearer consumer"),
            ..ctx
        },
    ] {
        assert!(!check(&invalid, true, FORM, 201));
    }
}

fn directory() -> (Config, State) {
    let mut data = admin_policy_json();
    data["service_id"] = json!("one");
    data["environment"] = json!(ID);
    for account in data["accounts"].as_object_mut().unwrap().values_mut() {
        account["environment"] = json!(ID);
    }
    let raw = data.to_string();
    let cfg = Config::parse(&raw).unwrap();
    let mut st = State::default();
    st.reconcile(&cfg, blake3::hash(raw.as_bytes()).to_hex().as_ref())
        .unwrap();
    st.apply_admin(
        &cfg,
        Some(ID),
        "operator",
        &AdminMutationRequest {
            operation_id: "initial-migration".into(),
            expected_generation: 2,
            command: AdminCommand::Migrate,
        },
        100,
        |_, _, _| true,
    )
    .unwrap();
    assert_eq!(st.generation(), 3);
    (cfg, st)
}

fn target<'a>(config: &'a Config, maintainers: &'a [String]) -> Target<'a> {
    Target {
        config,
        environment: ID,
        revision: 4,
        lifecycle_version: 2,
        issuer: ISSUER,
        maintainers,
        enabled: true,
    }
}

#[test]
fn replays_return_only_the_owners_exact_committed_change_and_reject_stale_tabs() {
    let sites = sites();
    let (cfg, mut state) = directory();
    let allowed = ["alex".into(), "pat".into()];
    let site = target(&cfg, &allowed);
    let f = form(&sites, B1, AuditAction::UpdateAlias, 4);
    let text = body(&f, ALIAS);
    let (scope, change) = submit(&sites, "alex", B1, &text).unwrap();
    let prepared = site.prepare(&state, &scope, change, 203).unwrap();
    let other = body(
        &form(&sites, B1, AuditAction::UpdateAlias, 5),
        "account_ref=A&alias=Other",
    );
    let (other_scope, change) = submit(&sites, "alex", B1, &other).unwrap();
    let stale = site.prepare(&state, &other_scope, change, 203).unwrap();
    let result = prepared
        .apply(&site, &mut state, 204, |_, _, _| false)
        .unwrap();
    assert!(matches!(result, AdminMutationOutcome::Committed(_)));
    let mut state = State::load(&state.encode().unwrap()).unwrap();
    let after = state.encode().unwrap();
    assert_eq!(
        stale.apply(&site, &mut state, 205, |_, _, _| false).err(),
        Some("version_conflict")
    );
    let receipt = owned_receipt(&state, &scope, &f.operation_id)
        .unwrap()
        .unwrap();
    assert_eq!(&receipt, result.receipt());
    assert!(!receipt.actor.contains("alex"));
    let wire = serde_json::to_string(&submit(&sites, "alex", B1, &text).unwrap().1).unwrap();
    assert!(!wire.contains(&f.csrf_token));
    let decode = || parse_bounded_json::<Change>(wire.as_bytes(), 16384).unwrap();
    let retry = site
        .prepare(&state, &scope, decode(), 206)
        .unwrap()
        .apply(&site, &mut state, 207, |_, _, _| false)
        .unwrap();
    assert!(matches!(retry, AdminMutationOutcome::AlreadyCommitted(_)));
    assert_eq!(retry.receipt(), &receipt);
    let mut restored = registry();
    restored["environments"][0]["lifecycle_version"] = json!(4);
    let restored = catalog(&restored);
    let fresh = select(&restored, B1).begin([7; 16], 206).unwrap();
    let current = fresh.destination().1;
    assert_eq!(
        owned_receipt(&state, current, &f.operation_id)
            .unwrap()
            .as_ref(),
        Some(&receipt)
    );
    assert_eq!(
        submit(&restored, "alex", B1, &text).err(),
        Some("csrf_denied")
    );
    let restored_target = Target {
        lifecycle_version: 4,
        ..target(&cfg, &allowed)
    };
    assert!(
        restored_target
            .prepare(&state, &scope, decode(), 207)
            .is_err()
    );
    for foreign in [
        ReadScope {
            subject: "pat".into(),
            ..scope.clone()
        },
        ReadScope {
            issuer: "https://other.example.test".into(),
            ..scope.clone()
        },
        ReadScope {
            environment: "production".into(),
            ..scope.clone()
        },
        ReadScope {
            service_id: "other".into(),
            ..scope.clone()
        },
    ] {
        assert!(
            owned_receipt(&state, &foreign, &f.operation_id)
                .unwrap()
                .is_none()
        );
        assert!(site.prepare(&state, &foreign, decode(), 206).is_err());
    }
    let (_, conflict) = submit(
        &sites,
        "alex",
        B1,
        &text.replace("alias=New", "alias=Other"),
    )
    .unwrap();
    let conflict = site.prepare(&state, &scope, conflict, 206).unwrap();
    assert_eq!(
        conflict
            .apply(&site, &mut state, 207, |_, _, _| false)
            .err(),
        Some("operation_conflict")
    );
    let altered = wire.replace("\"expected_generation\":3", "\"expected_generation\":4");
    assert!(
        site.prepare(&state, &scope, serde_json::from_str(&altered).unwrap(), 208)
            .is_err()
    );
    assert_eq!(state.encode().unwrap(), after);
}

#[test]
fn six_commands_use_site_parsing_and_never_accept_a_caller_selected_secret() {
    use AuditAction::*;
    let sites = sites();
    let (cfg, state) = directory();
    let allowed = ["alex".into()];
    let site = target(&cfg, &allowed);
    for (action, args) in [
        (
            CreateAccount,
            "account_ref=X&alias=New&account_id=123&provider=generic&sealed_material=sample",
        ),
        (UpdateAlias, ALIAS),
        (SetAccountDisabled, "account_ref=A&disabled=true"),
        (RotateCredential, "account_ref=A&sealed_material=sample"),
        (
            UpsertGrant,
            "account_ref=A&grant_ref=G&caller_id=caller&expires_at_unix=500&enabled=true",
        ),
        (SetGrantEnabled, "grant_ref=grant-A&enabled=false"),
    ] {
        let f = form(&sites, B1, action, 6);
        let text = body(&f, args);
        let (scope, change) = submit(&sites, "alex", B1, &text).unwrap();
        assert_eq!(change.operation_id(), f.operation_id);
        assert_eq!(change.action(), action);
        let mut prepared = site.prepare(&state, &scope, change, 203).unwrap();
        assert_eq!(prepared.request().command.action(), action);
        if args.contains("sealed_material") {
            let wrong = text.replace(
                "sealed_material=sample",
                "credential_secret=ACCOUNT_SERVICE_A",
            );
            assert!(submit(&sites, "alex", B1, &wrong).is_err());
            assert!(prepared.take_seal().is_some());
        }
        let mut copy = state.clone();
        prepared
            .apply(&site, &mut copy, 204, |_, _, _| true)
            .unwrap();
        assert_eq!(copy.generation(), 4);
        assert!(!copy.encode().unwrap().contains("sample"));
    }
}

#[test]
fn credential_retries_use_the_existing_slot_and_do_not_reseal_or_accept_changed_material() {
    let sites = sites();
    let (cfg, mut state) = directory();
    let allowed = ["alex".into()];
    let site = target(&cfg, &allowed);
    let f = form(&sites, B1, AuditAction::RotateCredential, 8);
    let text = body(&f, "account_ref=A&sealed_material=original");
    let (scope, change) = submit(&sites, "alex", B1, &text).unwrap();
    let mut untrusted = serde_json::to_value(&change).unwrap();
    untrusted["arguments"]["credential_secret"] = json!("ACCOUNT_SERVICE_A");
    assert!(
        site.prepare(
            &state,
            &scope,
            serde_json::from_value(untrusted).unwrap(),
            203
        )
        .is_err()
    );
    let mut first = site.prepare(&state, &scope, change, 203).unwrap();
    let (_, version, _) = first.take_seal().unwrap();
    assert_eq!(version, 2);
    let committed = first
        .apply(&site, &mut state, 204, |_, v, _| v == version)
        .unwrap();
    let after = state.encode().unwrap();
    assert!(!after.contains("original"));
    for (value, expected) in [("original", true), ("changed", false)] {
        let (mut scope, change) =
            submit(&sites, "alex", B1, &text.replace("original", value)).unwrap();
        scope.request_id = if expected { [9; 16] } else { [10; 16] };
        let mut retry = site.prepare(&state, &scope, change, 205).unwrap();
        assert!(retry.take_seal().is_none());
        let outcome = retry.apply(&site, &mut state, 206, |_, _, _| {
            panic!("must not write a second credential")
        });
        if expected {
            assert_eq!(outcome.unwrap().receipt(), committed.receipt());
        } else {
            assert_eq!(outcome.err(), Some("operation_conflict"));
        }
        assert_eq!(state.encode().unwrap(), after);
    }
}

#[test]
fn overlapping_submissions_recover_the_first_receipt_only_for_identical_commands() {
    let sites = sites();
    let allowed = ["alex".into()];
    for (action, args) in [
        (AuditAction::UpdateAlias, "account_ref=A&alias=original"),
        (
            AuditAction::RotateCredential,
            "account_ref=A&sealed_material=original",
        ),
    ] {
        let (cfg, mut state) = directory();
        let site = target(&cfg, &allowed);
        let text = body(&form(&sites, B1, action, 10), args);
        let prepare = |state: &State, value: &str, nonce: u8| {
            let (mut scope, change) =
                submit(&sites, "alex", B1, &text.replace("original", value)).unwrap();
            scope.request_id = [nonce; 16];
            site.prepare(state, &scope, change, 203).unwrap()
        };
        let mut first = prepare(&state, "original", 1);
        let mut concurrent = prepare(&state, "original", 2);
        let conflicting = prepare(&state, "different", 3);
        let not_yet_sealed = prepare(&state, "original", 4);
        if action == AuditAction::RotateCredential {
            let unsealed = prepare(&state, "original", 6);
            let before = state.encode().unwrap();
            assert_eq!(
                unsealed.apply(&site, &mut state, 203, |_, _, _| true).err(),
                Some("credential_unavailable")
            );
            assert_eq!(state.encode().unwrap(), before);
        }
        // Both copies may have already done asynchronous work before either commits.
        assert_eq!(
            first.take_seal().is_some(),
            action == AuditAction::RotateCredential
        );
        assert_eq!(
            concurrent.take_seal().is_some(),
            action == AuditAction::RotateCredential
        );
        let winner = first.apply(&site, &mut state, 204, |_, _, _| true).unwrap();
        assert!(matches!(winner, AdminMutationOutcome::Committed(_)));
        let after = state.encode().unwrap();
        for duplicate in [concurrent, not_yet_sealed] {
            let outcome = duplicate
                .apply(&site, &mut state, 205, |_, _, _| {
                    panic!("an existing operation must not stage another credential")
                })
                .unwrap();
            assert!(matches!(outcome, AdminMutationOutcome::AlreadyCommitted(_)));
            assert_eq!(outcome.receipt(), winner.receipt());
        }
        assert_eq!(
            conflicting
                .apply(&site, &mut state, 205, |_, _, _| false)
                .err(),
            Some("operation_conflict")
        );
        assert_eq!(state.encode().unwrap(), after);

        // Once a receipt was observed, a missing record must never turn into a fresh write.
        let seen = prepare(&state, "original", 5);
        let (_, mut rollback) = directory();
        assert_eq!(
            seen.apply(&site, &mut rollback, 206, |_, _, _| true).err(),
            Some("version_conflict")
        );
        assert_eq!(rollback.generation(), 3);
    }
}

#[test]
fn local_authority_and_expiry_are_rechecked_after_sealing() {
    let sites = sites();
    let (cfg, mut state) = directory();
    let before = state.encode().unwrap();
    let allowed = ["alex".into()];
    let text = body(
        &form(&sites, B1, AuditAction::RotateCredential, 7),
        "account_ref=A&sealed_material=sample",
    );
    for changed in [
        target(&cfg, &[]),
        Target {
            revision: 5,
            ..target(&cfg, &allowed)
        },
        Target {
            enabled: false,
            ..target(&cfg, &allowed)
        },
        Target {
            environment: "production",
            ..target(&cfg, &allowed)
        },
        Target {
            lifecycle_version: 3,
            ..target(&cfg, &allowed)
        },
    ] {
        let (scope, change) = submit(&sites, "alex", B1, &text).unwrap();
        let mut pending = target(&cfg, &allowed)
            .prepare(&state, &scope, change, 203)
            .unwrap();
        assert!(pending.take_seal().is_some());
        assert!(
            pending
                .apply(&changed, &mut state, 204, |_, _, _| true)
                .is_err()
        );
    }
    let (scope, change) = submit(&sites, "alex", B1, &text).unwrap();
    let site = target(&cfg, &allowed);
    let mut pending = site.prepare(&state, &scope, change, 203).unwrap();
    assert!(pending.take_seal().is_some());
    assert!(
        pending
            .apply(&site, &mut state, scope.expires_at_unix, |_, _, _| true)
            .is_err()
    );
    assert_eq!(state.encode().unwrap(), before);
}
