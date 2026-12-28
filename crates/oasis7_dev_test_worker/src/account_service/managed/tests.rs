use super::*;
use crate::account_service::{
    admin::environments::lifecycle::{
        Action,
        site::tests::{fresh, local, operator, pending, proof, transition},
    },
    dynamic::{AdminCommand, AdminMutationRequest, CredentialSource},
};
use serde_json::{Value, json};

const UNTIL: u64 = 4_000_000_000;

fn policy_json() -> Value {
    json!({
        "version":1, "service_id":"service", "generation":1,
        "origin":"https://one.example.test", "environment":"lab", "expires_at_unix":UNTIL,
        "max_calls":40, "credentials":[{"caller_id":"caller","token_secret":"ACCOUNT_SERVICE_TOKEN",
        "expires_at_unix":UNTIL,"revoked":false}], "accounts":{}, "grants":[]
    })
}

fn start(policy: &str) -> (String, Site, Book) {
    let mut a = local();
    a.expires_at_unix = UNTIL;
    let mut r = pending(0);
    r.intent.command.action = Action::Create {
        name: "Lab".into(),
        max_calls: 40,
        expires_at_unix: UNTIL,
    };
    let p = a
        .first_bind(&operator(), &r.intent, &proof(&r), fresh(&a), 101)
        .unwrap();
    let b = Book::initialize(&p, policy).unwrap();
    let settings = Settings {
        authority: a,
        minimum_version: 1,
        versions: BTreeMap::from([("caller".into(), 1)]),
    };
    (serde_json::to_string(&settings).unwrap(), p.next, b)
}

fn sample() -> Value {
    let policy = policy_json().to_string();
    let (settings, site, b) = start(&policy);
    let versions = BTreeMap::from([("caller".into(), 1)]);
    let deployment = Deployment {
        policy: &policy,
        versions: &versions,
        secret: &|_| Some("98".repeat(32)),
    };
    let mut b = b.issue(&site, &deployment, 102).unwrap();
    let commands = [
        AdminCommand::CreateAccount {
            account_ref: "A".into(),
            account_id: "alice".into(),
            alias: "Lab A".into(),
            provider: "generic".into(),
            environment: "lab".into(),
            credential: CredentialSource::WorkerSecret {
                secret_name: "ACCOUNT_SERVICE_MATERIAL".into(),
            },
        },
        AdminCommand::UpsertGrant {
            grant_ref: "lab-a".into(),
            caller_id: "caller".into(),
            account_ref: "A".into(),
            expires_at_unix: UNTIL,
            enabled: true,
        },
    ];
    for (i, command) in commands.into_iter().enumerate() {
        b.administer(
            &site,
            &policy,
            "sub:operator",
            &AdminMutationRequest {
                operation_id: format!("setup-{i}"),
                expected_generation: 2 + i as u64,
                command,
            },
            103 + i as u64,
            |_, _, _| true,
        )
        .unwrap();
    }
    let active = Rows::snapshot(&site, &b, &settings).unwrap();
    let mut a = local();
    a.expires_at_unix = UNTIL;
    let stop = transition(&site, &a, &pending(1), 111);
    let b = b.transition(&site, &stop).unwrap();
    let stopped = Rows::snapshot(&stop.next, &b, &settings).unwrap();
    let restore = transition(&stop.next, &a, &pending(2), 121);
    let b = b.transition(&stop.next, &restore).unwrap();
    let restored = Rows::snapshot(&restore.next, &b, &settings).unwrap();
    json!({ "settings":settings,"policy":policy,"active":active,"stopped":stopped,"restored":restored })
}

#[test]
fn workerd_rows_are_exact_rust_snapshots() {
    let bytes = serde_json::to_string_pretty(&sample()).unwrap();
    assert_eq!(
        bytes,
        include_str!("../../../tests/fixtures/account-site-rows.json").trim_end()
    );
}

#[test]
fn blank_managed_directory_has_an_initialization_receipt_and_no_migration() {
    let mut p = policy_json();
    p["credentials"] = json!([]);
    let raw = p.to_string();
    assert!(Config::parse(&raw).is_err());
    let (settings, s, b) = start(&raw);
    let rows = Rows::snapshot(&s, &b, &settings).unwrap();
    assert!(State::load(&rows.accounts).is_err());
    let values: Value = serde_json::from_str(&rows.accounts).unwrap();
    assert!(values["dynamic"].get("migration_receipt").is_none());
    assert_eq!(values["dynamic"]["initialization_receipt"]["seq"], 1);
    let m = Managed::open(rows, settings, &raw, "lab", 105).unwrap();
    let (state, version) = m.book.view(&m.site, &raw, 105).unwrap();
    assert_eq!(version, 1);
    let export = state
        .export_non_secret_manifest(&Config::site_policy(&raw).unwrap(), Some("lab"))
        .unwrap();
    assert!(export.migration_receipt.is_none() && export.audit.is_empty());
    assert!(export.grants.is_empty());
    assert_eq!(export.directory.len(), 0);
}

#[test]
fn checked_open_rejects_partial_replaced_and_stale_components() {
    let data = sample();
    let policy = data["policy"].as_str().unwrap();
    let settings = data["settings"].as_str().unwrap();
    let open = |v: Value, authority: &str, env: &str, at: u64| {
        Managed::open(
            serde_json::from_value(v).unwrap(),
            authority.into(),
            policy,
            env,
            at,
        )
    };
    let active = &data["active"];
    assert!(open(active.clone(), settings, "lab", 130).is_ok());
    assert!(open(data["stopped"].clone(), settings, "lab", 130).is_err());
    assert!(open(data["restored"].clone(), settings, "lab", 130).is_ok());
    assert!(open(active.clone(), settings, "lab2", 130).is_err());
    assert!(open(active.clone(), settings, "lab", UNTIL).is_err());
    assert!(open(active.clone(), &format!("{settings} "), "lab", 130).is_err());
    for field in ["anchor", "journal", "accounts", "history"] {
        let mut mixed = active.clone();
        mixed[field] = data["stopped"][field].clone();
        assert!(open(mixed.clone(), settings, "lab", 130).is_err());
        mixed[field] = json!("");
        assert!(open(mixed, settings, "lab", 130).is_err());
    }
}
