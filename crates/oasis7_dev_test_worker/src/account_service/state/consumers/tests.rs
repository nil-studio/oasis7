use super::*;
use crate::account_service::{
    admin::environments::lifecycle::site::tests::{
        fresh, local, operator, pending, proof, transition,
    },
    dynamic_tests::admin_policy_json,
};
use serde_json::json;

fn policy() -> Value {
    let mut p = admin_policy_json();
    p["service_id"] = json!("service");
    p["generation"] = json!(1);
    p["origin"] = json!("https://one.example.test");
    p["environment"] = json!("lab");
    p["max_calls"] = json!(4);
    p["expires_at_unix"] = json!(590);
    p["credentials"][0]["expires_at_unix"] = json!(570);
    p["credentials"][1]["expires_at_unix"] = json!(570);
    p["accounts"] = json!({});
    p["grants"] = json!([]);
    p
}

fn bind() -> Proposal {
    let a = local();
    let r = pending(0);
    a.first_bind(&operator(), &r.intent, &proof(&r), fresh(&a), 101)
        .unwrap()
}

fn empty() -> (Site, Book) {
    let p = bind();
    let book = Book::initialize(&p, &policy().to_string()).unwrap();
    (p.next, book)
}

struct Keys {
    policy: String,
    versions: BTreeMap<String, u64>,
    values: BTreeMap<String, String>,
}

impl Keys {
    fn new(n: u64) -> Self {
        Self {
            policy: policy().to_string(),
            versions: BTreeMap::from([("caller".into(), n), ("other".into(), n + 10)]),
            values: BTreeMap::from([
                ("ACCOUNT_SERVICE_CALLER_TOKEN".into(), format!("{n:064x}")),
                (
                    "ACCOUNT_SERVICE_OTHER_TOKEN".into(),
                    format!("{:064x}", n + 100),
                ),
            ]),
        }
    }
    fn deploy<R>(&self, f: impl FnOnce(&Deployment<'_>) -> R) -> R {
        f(&Deployment {
            policy: &self.policy,
            versions: &self.versions,
            secret: &|name| self.values.get(name).cloned(),
        })
    }
    fn issue(&self, site: &Site, book: &Book, at: u64) -> Result<Book> {
        self.deploy(|d| book.issue(site, d, at))
    }
    fn call(&self, site: &Site, book: &mut Book, n: u64, raw: Value, at: u64) -> Result<Value> {
        let req = serde_json::from_value(raw).unwrap();
        self.deploy(|d| {
            book.dispatch(
                site,
                d,
                Call {
                    token: &format!("{n:064x}"),
                    request: &req,
                    now: at,
                    nonce: &format!("{at:064x}"),
                },
                |_, _, _| true,
            )
        })
    }
}

fn admin(
    site: &Site,
    book: &mut Book,
    command: AdminCommand,
    now: u64,
) -> Result<AdminMutationOutcome> {
    let expected_generation = book.state.generation();
    book.administer(
        site,
        &policy().to_string(),
        "sub:operator",
        &AdminMutationRequest {
            operation_id: format!("change-{expected_generation}"),
            expected_generation,
            command,
        },
        now,
        |_, _, _| true,
    )
}

fn grant(caller: &str, reference: &str) -> AdminCommand {
    AdminCommand::UpsertGrant {
        grant_ref: reference.into(),
        caller_id: caller.into(),
        account_ref: "A".into(),
        expires_at_unix: 520,
        enabled: true,
    }
}

fn list() -> Value {
    json!({"method":"accounts"})
}
fn open(reference: &str) -> Value {
    json!({"method":"open","grant_ref":reference,"expires_at_unix":500})
}
fn session(method: &str, n: u64) -> Value {
    json!({"method":method,"session_ref":format!("{n:064x}")})
}

fn running() -> (Site, Book) {
    let (site, book) = empty();
    let keys = Keys::new(1);
    let mut book = keys.issue(&site, &book, 102).unwrap();
    admin(
        &site,
        &mut book,
        AdminCommand::CreateAccount {
            account_ref: "A".into(),
            account_id: "alice".into(),
            alias: "Alice".into(),
            provider: "generic".into(),
            environment: "lab".into(),
            credential: CredentialSource::WorkerSecret {
                secret_name: "ACCOUNT_SERVICE_STATIC_A".into(),
            },
        },
        103,
    )
    .unwrap();
    admin(&site, &mut book, grant("caller", "old-a"), 104).unwrap();
    admin(&site, &mut book, grant("other", "old-b"), 105).unwrap();
    keys.call(&site, &mut book, 1, open("old-a"), 106).unwrap();
    keys.call(&site, &mut book, 101, open("old-b"), 107)
        .unwrap();
    keys.call(&site, &mut book, 1, list(), 108).unwrap();
    (site, book)
}

fn advance(site: &Site, book: &Book) -> (Site, Book) {
    let (v, _, _) = confirmed(site).unwrap();
    let p = transition(site, &local(), &pending(v), 101 + v * 10);
    let next = book.transition(site, &p).unwrap();
    let snap = next.snapshot(&p.next).unwrap();
    let checked = Book::load(&p.next, &snap.history, &snap.accounts, &snap.head).unwrap();
    (p.next, checked)
}

fn restored() -> (Site, Book) {
    let (a, b) = running();
    let (a, b) = advance(&a, &b);
    advance(&a, &b)
}

#[test]
fn stop_closes_both_sessions_and_freezes_all_account_effects() {
    let (a, b) = running();
    let (s, mut stopped) = advance(&a, &b);
    assert_eq!(b.state.usage, stopped.state.usage);
    assert_eq!(b.state.initialized, stopped.state.initialized);
    assert_eq!(stopped.state.sessions.len(), 2);
    assert!(stopped.state.sessions.values().all(|s| s.closed));
    assert!(stopped.state.grants.values().all(|g| !g.active));
    assert!(
        stopped
            .state
            .dynamic
            .as_ref()
            .unwrap()
            .grants
            .iter()
            .all(|g| !g.enabled)
    );
    assert_eq!(
        b.state.dynamic.as_ref().unwrap().audit,
        stopped.state.dynamic.as_ref().unwrap().audit
    );
    for n in [1, 101] {
        assert_eq!(
            Keys::new(1).call(&s, &mut stopped, n, list(), 112),
            Err(DENIED)
        );
    }
    assert!(Keys::new(2).issue(&s, &stopped, 113).is_err());
    assert!(admin(&s, &mut stopped, grant("caller", "fresh"), 114).is_err());
    assert!(stopped.snapshot(&a).is_err());
    assert!(b.snapshot(&s).is_err());
    assert_eq!(b.state.usage, stopped.state.usage);
}

#[test]
fn recovery_needs_both_fresh_bearer_and_explicit_new_grant() {
    let (s, mut b) = restored();
    let before = b.state.usage.clone();
    let old = Keys::new(1);
    assert_eq!(old.call(&s, &mut b, 1, list(), 122), Err(DENIED));
    assert_eq!(
        admin(&s, &mut b, grant("caller", "new-a"), 123).err(),
        Some("grant_unavailable")
    );
    let keys = Keys::new(2);
    let mut b = keys.issue(&s, &b, 124).unwrap();
    assert_eq!(keys.call(&s, &mut b, 2, list(), 125), Err(DENIED));
    assert_eq!(
        admin(&s, &mut b, grant("caller", "old-a"), 126).err(),
        Some("account_grant_retired")
    );
    admin(&s, &mut b, grant("caller", "new-a"), 127).unwrap();
    assert_eq!(keys.call(&s, &mut b, 102, list(), 128), Err(DENIED));
    admin(&s, &mut b, grant("other", "new-b"), 129).unwrap();
    for (n, session_id, reference) in [(1, 106, "new-a"), (101, 107, "new-b")] {
        for req in [
            list(),
            open(reference),
            session("describe", session_id),
            session("close", session_id),
        ] {
            assert_eq!(old.call(&s, &mut b, n, req.clone(), 130), Err(DENIED));
            assert_eq!(keys.call(&s, &mut b, n, req, 130), Err(DENIED));
        }
        for method in ["describe", "close"] {
            assert_eq!(
                keys.call(&s, &mut b, n + 1, session(method, session_id), 130),
                Err("session_unavailable")
            );
        }
    }
    assert_eq!(b.state.usage, before);
    let value = keys.call(&s, &mut b, 2, list(), 131).unwrap();
    assert_eq!(value["usage"], json!({"used":3,"limit":4}));
    assert_eq!(value["result"]["accounts"][0]["credential_version"], 1);
    assert_eq!(value["result"]["accounts"][0]["grant_ref"], "new-a");
    keys.call(&s, &mut b, 2, open("new-a"), 132).unwrap();
    assert_eq!(
        keys.call(&s, &mut b, 2, list(), 133),
        Err("call_limit_exhausted")
    );
    let other = keys.call(&s, &mut b, 102, list(), 134).unwrap();
    assert_eq!(other["usage"], json!({"used":2,"limit":4}));
}

#[test]
fn restored_caller_cannot_change_its_metering_key_or_extend_the_lease() {
    let (s, b) = restored();
    for (field, value) in [
        ("service_id", json!("new-service")),
        ("max_calls", json!(5)),
        ("expires_at_unix", json!(591)),
        ("environment", json!("lab2")),
        ("origin", json!("https://another.example.test")),
    ] {
        let mut p = policy();
        p["generation"] = json!(2);
        p[field] = value;
        let mut k = Keys::new(2);
        k.policy = p.to_string();
        assert!(k.issue(&s, &b, 123).is_err(), "{field}");
    }
    let mut k = Keys::new(2);
    let mut p = policy();
    p["generation"] = json!(2);
    p["credentials"][0]["caller_id"] = json!("renamed");
    k.policy = p.to_string();
    k.versions.remove("caller");
    k.versions.insert("renamed".into(), 2);
    assert!(k.issue(&s, &b, 123).is_err());
}

#[test]
fn old_material_cannot_return_under_new_names_versions_or_callers() {
    let (s, b) = restored();
    let snap = b.snapshot(&s).unwrap();
    for n in [1, 101, 102] {
        let mut k = Keys::new(2);
        let mut p = policy();
        p["generation"] = json!(2);
        p["credentials"][0]["token_secret"] = json!("ACCOUNT_SERVICE_NEW_REFERENCE");
        k.policy = p.to_string();
        let name = "ACCOUNT_SERVICE_NEW_REFERENCE";
        k.values.insert(name.into(), format!("{n:064x}"));
        assert_eq!(k.issue(&s, &b, 122).err(), Some(DENIED));
        k.values.insert(name.into(), format!("{:064x}", 2));
        assert!(k.issue(&s, &b, 122).is_ok());
    }
    for version in [0, 1] {
        let mut k = Keys::new(2);
        k.versions.insert("caller".into(), version);
        assert!(k.issue(&s, &b, 122).is_err());
    }
    let mut wrong = Keys::new(2);
    wrong.versions.remove("other");
    assert!(wrong.issue(&s, &b, 122).is_err());
    let mut missing = Keys::new(2);
    missing.values.remove("ACCOUNT_SERVICE_OTHER_TOKEN");
    assert!(missing.issue(&s, &b, 122).is_err());
    let mut revoked = Keys::new(2);
    let mut p = policy();
    p["generation"] = json!(2);
    p["credentials"][1]["revoked"] = json!(true);
    revoked.policy = p.to_string();
    assert!(revoked.issue(&s, &b, 122).is_err());
    assert!(snap.head == b.snapshot(&s).unwrap().head);
}

#[test]
fn stale_secret_or_version_denied_before_any_credential_open() {
    let (s, mut b) = running();
    let unchanged = b.snapshot(&s).unwrap();
    let mut drift = Keys::new(2);
    drift.versions = Keys::new(1).versions;
    let mut advanced = Keys::new(1);
    advanced.versions = Keys::new(2).versions;
    let req = serde_json::from_value(open("old-a")).unwrap();
    for (k, n) in [(drift, 2), (advanced, 1)] {
        let res = k.deploy(|d| {
            b.dispatch(
                &s,
                d,
                Call {
                    token: &format!("{n:064x}"),
                    request: &req,
                    now: 109,
                    nonce: &"e".repeat(64),
                },
                |_, _, _| panic!("unexpected open"),
            )
        });
        assert_eq!(res, Err(DENIED));
    }
    assert!(Keys::new(2).issue(&s, &b, 109).is_err());
    assert!(b.snapshot(&s).unwrap().head == unchanged.head);
}

#[test]
fn current_checkpoint_rejects_stale_missing_spliced_or_reordered_data() {
    let (s, b) = running();
    let old = b.snapshot(&s).unwrap();
    let (s, b) = advance(&s, &b);
    let (s, b) = advance(&s, &b);
    let keys = Keys::new(2);
    let b = keys.issue(&s, &b, 123).unwrap();
    let snap = b.snapshot(&s).unwrap();
    let raw = std::str::from_utf8(&snap.history).unwrap();
    for k in [keys, Keys::new(1)] {
        for (name, value) in k.values {
            assert!(!raw.contains(&name) && !raw.contains(&value));
            assert!(!snap.accounts.contains(&value));
        }
    }
    for bytes in [&b""[..], b"{}", &old.history, format!(" {raw}").as_bytes()] {
        assert!(Book::load(&s, bytes, &snap.accounts, &snap.head).is_err());
    }
    assert!(Book::load(&s, &snap.history, &old.accounts, &snap.head).is_err());
    assert!(Book::load(&s, &old.history, &old.accounts, &old.head).is_err());
    let mut accounts: Value = serde_json::from_str(&snap.accounts).unwrap();
    accounts["usage"] = json!({});
    accounts["initialized"] = json!([]);
    assert!(Book::load(&s, &snap.history, &accounts.to_string(), &snap.head).is_err());
    let mut altered = b.clone();
    altered.history.batches.reverse();
    assert!(altered.snapshot(&s).is_err());
    let mut altered = b.clone();
    altered.history.batches[1].issued[0].version = 1;
    assert!(altered.snapshot(&s).is_err());
    let mut altered = b.clone();
    altered.history.batches[1].lifecycle = 2;
    assert!(altered.snapshot(&s).is_err());
}

#[test]
fn multiple_cycles_retain_the_original_roster_and_skipped_callers_floor() {
    let (s, b) = restored();
    let mut k = Keys::new(2);
    k.versions.remove("other");
    let mut p = policy();
    p["generation"] = json!(2);
    p["credentials"].as_array_mut().unwrap().pop();
    k.policy = p.to_string();
    let b = k.issue(&s, &b, 123).unwrap();
    let (s, b) = advance(&s, &b);
    let (s, b) = advance(&s, &b);
    let mut p = policy();
    p["generation"] = json!(3);
    let mut k = Keys::new(3);
    k.policy = p.to_string();
    k.versions.insert("other".into(), 11);
    assert!(k.issue(&s, &b, 143).is_err());
    k.versions.insert("other".into(), 12);
    k.values
        .insert("ACCOUNT_SERVICE_OTHER_TOKEN".into(), format!("{:064x}", 1));
    assert!(k.issue(&s, &b, 143).is_err());
    k.values.insert(
        "ACCOUNT_SERVICE_OTHER_TOKEN".into(),
        format!("{:064x}", 103),
    );
    let next = k.issue(&s, &b, 143).unwrap();
    assert_eq!(next.state.usage, b.state.usage);
}

#[test]
fn tighter_limits_survive_restarts_and_restore_cannot_expand_them() {
    let (s, b) = restored();
    let mut p = policy();
    p["generation"] = json!(2);
    p["max_calls"] = json!(2);
    p["expires_at_unix"] = json!(580);
    let mut k = Keys::new(2);
    k.policy = p.to_string();
    let mut b = k.issue(&s, &b, 123).unwrap();
    let req = AdminMutationRequest {
        operation_id: "after-tighten".into(),
        expected_generation: b.state.generation(),
        command: grant("caller", "new-a"),
    };
    b.administer(&s, &k.policy, "sub:operator", &req, 124, |_, _, _| true)
        .unwrap();
    assert_eq!(
        k.call(&s, &mut b, 2, list(), 125),
        Err("call_limit_exhausted")
    );
    let (s, b) = advance(&s, &b);
    let (s, b) = advance(&s, &b);
    assert_eq!((b.state.max_calls, b.state.expires), (2, 580));
    let mut k = Keys::new(3);
    p["generation"] = json!(3);
    p["max_calls"] = json!(3);
    k.policy = p.to_string();
    assert!(k.issue(&s, &b, 142).is_err());
    p["max_calls"] = json!(2);
    p["expires_at_unix"] = json!(581);
    k.policy = p.to_string();
    assert!(k.issue(&s, &b, 142).is_err());
}

#[test]
fn expired_policy_still_allows_stop_but_never_restores_or_charges() {
    let (s, mut b) = running();
    let usage = b.state.usage.clone();
    for at in [100, 520, 570, 590] {
        assert_eq!(Keys::new(1).call(&s, &mut b, 1, list(), at), Err(DENIED));
    }
    let mut r = pending(1);
    r.intent.accepted_at = 590;
    let p = transition(&s, &local(), &r, 590);
    let stopped = b.transition(&s, &p).unwrap();
    assert_eq!(usage, stopped.state.usage);
    let mut r = pending(2);
    r.intent.accepted_at = 591;
    let restore = transition(&p.next, &local(), &r, 591);
    assert_eq!(stopped.transition(&p.next, &restore).err(), Some(DENIED));
}

#[test]
fn effect_must_match_the_exact_prior_lifecycle() {
    let (s, b) = running();
    let mut p = transition(&s, &local(), &pending(1), 111);
    p.effect = Effect::RestoreManagement;
    assert!(b.transition(&s, &p).is_err());
    p.effect = Effect::RetireConsumers;
    p.baseline = None;
    assert!(b.transition(&s, &p).is_err());
    assert!(Book::initialize(&bind(), &b.state.encode().unwrap()).is_err());
    let (s2, b2) = advance(&s, &b);
    let (s3, b3) = advance(&s2, &b2);
    let mut later = transition(&s3, &local(), &pending(3), 131);
    later.baseline = Some(site_head(&s).unwrap());
    assert!(b.transition(&s, &later).is_err());
    assert!(b3.transition(&s3, &p).is_err());
}

#[test]
fn reissue_cannot_sanction_an_old_account_component_before_checkpointing() {
    let (a, original) = running();
    let (s, b) = advance(&a, &original);
    let (s, b) = advance(&s, &b);
    let issued = Keys::new(2).issue(&s, &b, 122).unwrap();
    let mut altered = issued.clone();
    altered.state = original.state.clone();
    assert!(altered.snapshot(&s).is_err());
    let mut altered = issued.clone();
    altered.state.grants = original.state.grants.clone();
    altered.state.dynamic.as_mut().unwrap().grants =
        original.state.dynamic.as_ref().unwrap().grants.clone();
    assert!(altered.snapshot(&s).is_err());
    let mut altered = issued.clone();
    altered.state.sessions = original.state.sessions.clone();
    assert!(altered.snapshot(&s).is_err());
    let mut altered = issued.clone();
    altered.state.sessions.clear();
    assert!(altered.snapshot(&s).is_err());
    let mut altered = issued;
    altered
        .state
        .usage
        .insert(State::usage_key_for("service", "caller"), 1);
    assert!(altered.snapshot(&s).is_err());
}

#[test]
fn stop_reserve_covers_worst_case_escaped_ids_and_full_counter_maps() {
    let mut state = State::default();
    for n in 0..128 {
        let id = format!("{n:03}{}", "\\".repeat(125));
        state.grants.insert(
            id,
            super::super::High {
                version: u64::MAX,
                active: true,
                digest: "1".repeat(64),
            },
        );
        state.usage.insert(format!("{n:064x}"), 10000);
    }
    let mut record = Retirement::capture(512, &state);
    record.sessions = (0..64).map(|n| format!("{n:064x}")).collect();
    record.expires = u64::MAX;
    record.max_calls = 10000;
    assert!(serde_json::to_vec(&record).unwrap().len() + 128 < STOP_RESERVE);
}

#[test]
fn an_empty_environment_can_stop_and_restore_before_enrollment() {
    let (s, b) = empty();
    let (s, b) = advance(&s, &b);
    let (s, b) = advance(&s, &b);
    assert!(b.history.batches.is_empty());
    assert!(b.state.usage.is_empty());
    let mut b = Keys::new(1).issue(&s, &b, 122).unwrap();
    assert_eq!(Keys::new(1).call(&s, &mut b, 1, list(), 123), Err(DENIED));
    assert!(b.state.usage.is_empty());
}

#[test]
fn no_snapshot_without_the_last_stop_or_with_unknown_metering_identity() {
    let (s, mut b) = restored();
    let mut changed = b.clone();
    changed.history.retirement = None;
    assert!(changed.snapshot(&s).is_err());
    let mut changed = b.clone();
    changed.history.retirement.as_mut().unwrap().lifecycle = 4;
    assert!(changed.snapshot(&s).is_err());
    let key = State::usage_key_for("service", "unrecorded");
    b.state.usage.insert(key.clone(), 1);
    b.state.initialized.insert(key);
    assert!(b.snapshot(&s).is_err());
}

#[test]
fn checkpointing_checks_first_receipt_and_audit_continuity_without_a_supplied_head() {
    let (s, b) = running();
    let mut changed = b.clone();
    changed
        .state
        .dynamic
        .as_mut()
        .unwrap()
        .initialization_receipt
        .as_mut()
        .unwrap()
        .record
        .intent
        .subject = "other".into();
    assert!(changed.snapshot(&s).is_err());
    let mut changed = b.clone();
    changed
        .state
        .dynamic
        .as_mut()
        .unwrap()
        .initialization_receipt = None;
    assert!(changed.snapshot(&s).is_err());
    let mut changed = b.clone();
    let dir = changed.state.dynamic.as_mut().unwrap();
    dir.audit.clear();
    dir.next_audit_seq = 2;
    assert!(changed.snapshot(&s).is_err());
    let mut changed = b;
    changed.state.generation += 1;
    assert!(changed.snapshot(&s).is_err());
}
