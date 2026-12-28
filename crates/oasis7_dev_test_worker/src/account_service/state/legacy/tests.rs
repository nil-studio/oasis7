use super::*;
use crate::account_service::{
    dynamic::{AdminCommand, AdminMutationRequest},
    dynamic_tests::admin_policy_json,
};
use serde_json::{Value, json};

const ORIGIN: &str = "https://worker.example.test";

fn fixture() -> (String, Config, State) {
    let raw = admin_policy_json().to_string();
    let config = Config::parse(&raw).unwrap();
    let mut state = State::default();
    state
        .reconcile(&config, blake3::hash(raw.as_bytes()).to_hex().as_ref())
        .unwrap();
    let req = serde_json::from_value(
        json!({"method":"open","grant_ref":"grant-A","expires_at_unix":500}),
    )
    .unwrap();
    state
        .dispatch_with_credential(
            &config,
            "caller",
            &req,
            20,
            &format!("{:064x}", 1),
            |_, _, _| true,
        )
        .unwrap();
    (raw, config, state)
}

fn change(state: &mut State, config: &Config, op: &str, command: AdminCommand) {
    let req = AdminMutationRequest {
        operation_id: op.into(),
        expected_generation: state.generation(),
        command,
    };
    state
        .apply_admin(config, Some("test"), "sub:operator", &req, 40, |_, _, _| {
            true
        })
        .unwrap();
}

fn head(raw: &str) -> Checkpoint {
    Checkpoint(*blake3::hash(raw.as_bytes()).as_bytes())
}
fn inspect(raw: &str, policy: &str) -> Result<Legacy, &'static str> {
    Legacy::inspect(raw, Some("1"), &head(raw), policy, "test", ORIGIN)
}

#[test]
fn compatibility_reader_preserves_original_usage_sessions_and_first_receipt() {
    let (policy, config, mut state) = fixture();
    let raw = state.encode().unwrap();
    let old = inspect(&raw, &policy).unwrap();
    assert!(old.migration().is_none());
    assert_eq!(old.state.encode().unwrap(), raw);
    assert_eq!(old.directory().len(), 2);
    assert_eq!(old.state.usage.values().copied().sum::<u64>(), 1);
    assert_eq!(old.state.sessions.len(), 1);
    change(
        &mut state,
        &config,
        "first-migration",
        AdminCommand::Migrate,
    );
    let migrated = state.encode().unwrap();
    let original = inspect(&migrated, &policy).unwrap().migration().unwrap();
    assert_eq!(original.seq, 1);
    assert_eq!(original.action, AuditAction::MigrateFromStatic);
    for n in 0..=MAX_AUDIT_RECEIPTS {
        change(
            &mut state,
            &config,
            &format!("alias-{n}"),
            AdminCommand::UpdateAlias {
                account_ref: "A".into(),
                alias: format!("Label {n}"),
            },
        );
    }
    let raw = state.encode().unwrap();
    let mut shifted = serde_json::to_value(&state).unwrap();
    let dir = &mut shifted["dynamic"];
    let next = dir["next_audit_seq"].as_u64().unwrap();
    dir["next_audit_seq"] = json!(next + 1000);
    for receipt in dir["audit"].as_array_mut().unwrap() {
        receipt["seq"] = json!(receipt["seq"].as_u64().unwrap() + 1000);
    }
    assert!(inspect(&shifted.to_string(), &policy).is_err());
    let view = inspect(&raw, &policy).unwrap();
    assert_eq!(view.migration().unwrap(), original);
    assert!(
        matches!(view.lookup("first-migration").unwrap(),ReceiptLookup::Committed{receipt} if receipt==original)
    );
    assert_eq!(view.state.encode().unwrap(), raw);
    assert_eq!(view.state.usage, old.state.usage);
    assert_eq!(view.state.sessions.len(), 1);
    assert!(Legacy::inspect(&migrated, Some("1"), &head(&raw), &policy, "test", ORIGIN).is_err());
}

#[test]
fn partial_stores_and_configuration_drift_are_never_repaired() {
    let (policy, config, mut state) = fixture();
    let empty = inspect("", &policy);
    assert_eq!(empty.err(), Some(UNKNOWN));
    change(
        &mut state,
        &config,
        "first-migration",
        AdminCommand::Migrate,
    );
    let raw = state.encode().unwrap();
    for marker in [None, Some(""), Some("0")] {
        assert!(Legacy::inspect(&raw, marker, &head(&raw), &policy, "test", ORIGIN).is_err());
    }
    assert!(Legacy::inspect(&raw, Some("1"), &head(&raw), &policy, "production", ORIGIN).is_err());
    assert!(
        Legacy::inspect(
            &raw,
            Some("1"),
            &head(&raw),
            &policy,
            "test",
            "https://other.example.test"
        )
        .is_err()
    );
    assert!(inspect(&raw, &format!("{policy} ")).is_err());
    for (path, value) in [
        ("/dynamic/migration_receipt", Value::Null),
        (
            "/dynamic/migration_receipt/request_digest",
            json!("ab".repeat(32)),
        ),
        ("/dynamic/audit/0/actor", json!("another")),
        ("/dynamic/next_audit_seq", json!(4)),
        ("/usage", json!({})),
        ("/dynamic/accounts/A/environment", json!("production")),
    ] {
        let mut corrupt: Value = serde_json::from_str(&raw).unwrap();
        *corrupt.pointer_mut(path).unwrap() = value;
        assert!(inspect(&corrupt.to_string(), &policy).is_err(), "{path}");
    }
}

#[test]
fn static_grant_set_and_active_dynamic_contracts_must_agree_with_the_ledger() {
    let (policy, config, mut state) = fixture();
    for dynamic in [false, true] {
        if dynamic {
            change(
                &mut state,
                &config,
                "first-migration",
                AdminCommand::Migrate,
            );
        }
        let baseline = serde_json::to_value(&state).unwrap();
        for (path, value) in [
            ("/grants", json!({})),
            ("/grants/grant-A/version", json!(99)),
            ("/grants/grant-A/digest", json!("cc".repeat(32))),
        ] {
            let mut corrupt = baseline.clone();
            *corrupt.pointer_mut(path).unwrap() = value;
            assert!(
                inspect(&corrupt.to_string(), &policy).is_err(),
                "{path}, dynamic={dynamic}"
            );
        }
        let mut extra = baseline.clone();
        extra["grants"]["unknown"] = baseline["grants"]["grant-A"].clone();
        assert!(inspect(&extra.to_string(), &policy).is_err());
    }
}

#[test]
fn retired_grant_keeps_its_last_digest_but_cannot_mask_reserved_credentials() {
    let (policy, config, mut state) = fixture();
    change(
        &mut state,
        &config,
        "first-migration",
        AdminCommand::Migrate,
    );
    change(
        &mut state,
        &config,
        "retire-grant",
        AdminCommand::SetGrantEnabled {
            grant_ref: "grant-A".into(),
            enabled: false,
        },
    );
    let mut data = serde_json::to_value(&state).unwrap();
    data["grants"]["grant-A"]["digest"] = json!("ab".repeat(32));
    assert!(inspect(&data.to_string(), &policy).is_ok());
    for reserved in ["ACCOUNT_SERVICE_CALLER_TOKEN", "ACCOUNT_SERVICE_CRED_KEK"] {
        data["dynamic"]["accounts"]["A"]["credential"]["secret_name"] = json!(reserved);
        assert!(inspect(&data.to_string(), &policy).is_err());
    }
}

#[test]
fn every_surviving_session_needs_a_matching_charge_including_closed_sessions() {
    let (policy, _, state) = fixture();
    let base = serde_json::to_value(&state).unwrap();
    let mut missing = base.clone();
    missing["usage"] = json!({});
    missing["initialized"] = json!([]);
    assert!(inspect(&missing.to_string(), &policy).is_err());
    let mut zero = base.clone();
    *zero["usage"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .next()
        .unwrap() = json!(0);
    assert!(inspect(&zero.to_string(), &policy).is_err());
    let mut session = base["sessions"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .clone();
    session["closed"] = json!(true);
    let mut extra = base;
    extra["sessions"]["ab".repeat(32)] = session;
    assert!(inspect(&extra.to_string(), &policy).is_err());
}

#[test]
fn platform_upgrade_and_caller_retirement_preserve_legitimate_history() {
    let (_, config, mut state) = fixture();
    change(
        &mut state,
        &config,
        "first-migration",
        AdminCommand::Migrate,
    );
    let mut policy = admin_policy_json();
    policy["generation"] = json!(12);
    policy["accounts"] = json!({});
    policy["grants"] = json!([]);
    policy["credentials"].as_array_mut().unwrap().remove(0);
    let raw = policy.to_string();
    let upgraded = Config::parse(&raw).unwrap();
    state
        .reconcile(&upgraded, blake3::hash(raw.as_bytes()).to_hex().as_ref())
        .unwrap();
    change(
        &mut state,
        &upgraded,
        "rename-after-upgrade",
        AdminCommand::UpdateAlias {
            account_ref: "A".into(),
            alias: "After upgrade".into(),
        },
    );
    let image = state.encode().unwrap();
    let view = inspect(&image, &raw).unwrap();
    assert_eq!(view.migration().unwrap().to_generation, 3);
    assert_eq!(view.directory().policy_generation(), 14);
    assert!(view.state.grants.values().all(|high| !high.active));
    assert_eq!(view.state.encode().unwrap(), image);
}
