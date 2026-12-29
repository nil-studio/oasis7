use super::super::super::Catalog;
use super::super::{Command, Policy, Submission};
use super::*;
use serde_json::{Value, json};

const ISSUER: &str = "https://access.example.test";

pub(in crate::account_service) fn operator() -> Principal {
    Principal {
        subject: "platform".into(),
        issuer: ISSUER.into(),
        revision: 1,
        expires_at_unix: 2000,
    }
}

pub(in crate::account_service) fn local() -> Authority {
    Authority {
        slot: Slot {
            source: Some("pool".into()),
            binding: "ACCOUNT_ENV_SLOT1".into(),
            namespace: "namespace-1".into(),
            worker: "site1".into(),
            origin: "https://one.example.test".into(),
            service_key_sha256: "12".repeat(32),
        },
        service_id: "service".into(),
        issuer: ISSUER.into(),
        revision: 1,
        operators: vec!["platform".into(), "reviewer".into()],
        environments: vec!["lab".into(), "lab2".into()],
        max_calls: 64,
        expires_at_unix: 800,
        keys_ready: true,
        replacement: None,
    }
}

fn registry(local: &Authority) -> Registry {
    let catalog = json!({"issuer":ISSUER,"origin":"https://gateway.example.test","audience":"admin",
        "revision":1,"environments":[]});
    let catalog = Catalog::load(catalog.to_string().as_bytes(), 1).unwrap();
    let raw = json!({"revision":1,"slots":[local.slot],
        "sources":[{"id":"pool","service_id":"service","environments":["lab","lab2"],
            "operators":["platform"],"max_calls":64,"expires_at_unix":800}]});
    Registry::provision(Policy::load(&catalog, raw.to_string().as_bytes()).unwrap())
}

fn command(version: u64) -> Command {
    let action = match version {
        0 => Action::Create {
            name: "Laboratory".into(),
            max_calls: 40,
            expires_at_unix: 600,
        },
        v if v % 2 == 1 => Action::Stop {},
        _ => Action::Restore {},
    };
    Command {
        action,
        expected_version: version,
        operation_id: format!("gw-{:032x}", version + 1),
        environment: "lab".into(),
        source: "pool".into(),
    }
}

pub(in crate::account_service) fn pending(version: u64) -> Record {
    Record {
        intent: Intent {
            command: command(version),
            issuer: ISSUER.into(),
            subject: "platform".into(),
            revision: 1,
            slot: local().slot,
            service_id: "service".into(),
            accepted_at: 100 + version * 10,
            retirement: None,
        },
        outcome: Outcome::Pending {},
    }
}

pub(in crate::account_service) fn proof(record: &Record) -> Reservation<'_> {
    let checked_at = record.intent.accepted_at;
    Reservation {
        record,
        checked_at,
        expires_at_unix: checked_at + 30,
    }
}

pub(in crate::account_service) fn fresh(a: &Authority) -> Fresh<'_> {
    Fresh {
        approval: None,
        unused_slot: &a.slot,
        attested_revision: 1,
        expires_at_unix: 130,
        existing_rows: 0,
        previous_checkpoint: None,
    }
}

fn new_site() -> Site {
    let a = local();
    let request = pending(0);
    a.first_bind(
        &operator(),
        &request.intent,
        &proof(&request),
        fresh(&a),
        101,
    )
    .unwrap()
    .next
}

pub(in crate::account_service) fn transition(
    site: &Site,
    a: &Authority,
    r: &Record,
    now: u64,
) -> Proposal {
    let Decision::Commit(next) = site
        .prepare(a, &operator(), &r.intent, &proof(r), now)
        .unwrap()
    else {
        panic!("unexpected replay")
    };
    *next
}

fn reload(a: &Authority, site: &Site, now: u64) -> Site {
    let (bytes, head) = site.snapshot().unwrap();
    Site::load(a, &bytes, &head, now).unwrap()
}

#[test]
fn actual_reservations_drive_first_binding_stop_and_restore_in_order() {
    let a = local();
    let actor = operator();
    let mut book = registry(&a);
    let mut stored: Option<Site> = None;
    for version in 0..=2 {
        let now = 100 + version * 10;
        let Submission::Reserved(record) = book.submit(&actor, command(version), now).unwrap()
        else {
            panic!()
        };
        let transaction = match &stored {
            None => a
                .first_bind(&actor, &record.intent, &proof(record), fresh(&a), now + 1)
                .unwrap(),
            Some(site) => transition(site, &a, record, now + 1),
        };
        match (&transaction.effect, version) {
            (Effect::Initialize(init), 0) => {
                assert!(transaction.baseline.is_none());
                assert_eq!(init.platform_generation, 1);
                assert_eq!(init.directory.policy_generation(), 2);
                assert_eq!(init.directory.len(), 0);
                assert!(init.grants.is_empty());
                assert_eq!(init.next_audit_seq, 2);
                assert_eq!(init.initialization_receipt.seq, 1);
                assert!(init.initialization_receipt.record == *transaction.next.latest());
                let raw = serde_json::to_string(init).unwrap();
                for forbidden in [
                    "migration_receipt",
                    "migrate_from_static",
                    "token_secret",
                    "credential_secret",
                ] {
                    assert!(!raw.contains(forbidden));
                }
            }
            (Effect::RetireConsumers, 1) | (Effect::RestoreManagement, 2) => {
                assert!(
                    transaction.baseline == Some(stored.as_ref().unwrap().snapshot().unwrap().1)
                );
            }
            _ => panic!("wrong account effects"),
        }
        // Model a dropped reply and reconstruct the control journal before lookup.
        let persisted = reload(&a, &transaction.next, now + 2);
        let receipt = persisted
            .lookup(&a, &actor, &record.intent, now + 2)
            .unwrap()
            .unwrap();
        let reply = super::super::Reply {
            intent: receipt.intent.clone(),
            outcome: receipt.outcome,
        };
        book.reconcile(&actor, reply, now + 2).unwrap();
        assert_eq!(
            book.phase(&actor, "lab", now + 2).unwrap(),
            if version == 1 {
                super::super::Phase::Disabled
            } else {
                super::super::Phase::Active
            }
        );
        stored = Some(persisted);
    }
    let site = stored.unwrap();
    assert_eq!(site.latest().version(), Some(3));
    for n in 0..=2 {
        let r = pending(n);
        assert!(
            matches!(site.prepare(&a,&actor,&r.intent,&proof(&r),150),Ok(Decision::Replay(old)) if old.version()==Some(n+1))
        );
    }
}

#[test]
fn only_current_matching_vacant_resource_and_live_reservation_may_initialize() {
    let a = local();
    let r = pending(0);
    let actor = operator();
    let bind = |empty| {
        a.first_bind(&actor, &r.intent, &proof(&r), empty, 101)
            .err()
    };
    let head = Checkpoint([7; 32]);
    let mut wrong = a.slot.clone();
    wrong.namespace = "previous-owner".into();
    for evidence in [
        Fresh {
            existing_rows: 1,
            ..fresh(&a)
        },
        Fresh {
            previous_checkpoint: Some(&head),
            ..fresh(&a)
        },
        Fresh {
            unused_slot: &wrong,
            ..fresh(&a)
        },
        Fresh {
            expires_at_unix: 101,
            ..fresh(&a)
        },
        Fresh {
            attested_revision: 2,
            ..fresh(&a)
        },
    ] {
        assert_eq!(bind(evidence), Some(Error::History));
    }
    let mut changed = r.clone();
    changed.intent.command.environment = "lab2".into();
    let committed = confirmed(&r.intent, 101).unwrap();
    for reservation in [
        proof(&changed),
        proof(&committed),
        Reservation {
            checked_at: 99,
            ..proof(&r)
        },
        Reservation {
            checked_at: 102,
            ..proof(&r)
        },
        Reservation {
            expires_at_unix: 101,
            ..proof(&r)
        },
        Reservation {
            expires_at_unix: 131,
            ..proof(&r)
        },
    ] {
        assert_eq!(
            a.first_bind(&actor, &r.intent, &reservation, fresh(&a), 101)
                .err(),
            Some(Error::Denied)
        );
    }
    let site = new_site();
    let mut second = pending(0);
    second.intent.command.operation_id = format!("gw-{:032x}", 100);
    assert_eq!(
        site.prepare(&a, &actor, &second.intent, &proof(&second), 103)
            .err(),
        Some(Error::Version)
    );
    assert_eq!(
        site.prepare(&a, &actor, &changed.intent, &proof(&changed), 103)
            .err(),
        Some(Error::Mismatch)
    );
}

#[test]
fn enforce_site_ceiling_and_actor_on_every_request() {
    let a = local();
    let actor = operator();
    let original = pending(0);
    for wrong in [
        Principal {
            subject: "directory-only".into(),
            ..operator()
        },
        Principal {
            subject: "reviewer".into(),
            ..operator()
        },
        Principal {
            issuer: "https://wrong.example.test".into(),
            ..operator()
        },
        Principal {
            revision: 2,
            ..operator()
        },
        Principal {
            expires_at_unix: 101,
            ..operator()
        },
    ] {
        assert_eq!(
            a.first_bind(&wrong, &original.intent, &proof(&original), fresh(&a), 101)
                .err(),
            Some(Error::Denied)
        );
    }
    for target in [
        Authority {
            max_calls: 39,
            ..local()
        },
        Authority {
            expires_at_unix: 599,
            ..local()
        },
        Authority {
            keys_ready: false,
            ..local()
        },
        Authority {
            environments: vec!["lab2".into()],
            ..local()
        },
        Authority {
            service_id: "wrong-service".into(),
            ..local()
        },
        Authority {
            slot: Slot {
                worker: "wrong-worker".into(),
                ..local().slot
            },
            ..local()
        },
        Authority {
            slot: Slot {
                service_key_sha256: "34".repeat(32),
                ..local().slot
            },
            ..local()
        },
    ] {
        assert!(
            target
                .first_bind(
                    &actor,
                    &original.intent,
                    &proof(&original),
                    fresh(&target),
                    101
                )
                .is_err()
        );
    }
    for id in [
        "production",
        "test",
        "technical-preview-b1",
        "b1",
        "../other",
    ] {
        let mut cmd = original.clone();
        cmd.intent.command.environment = id.into();
        assert!(
            a.first_bind(&actor, &cmd.intent, &proof(&cmd), fresh(&a), 101)
                .is_err()
        );
    }
}

#[test]
fn deny_rebinding_wrong_state_and_modified_replays_without_changing_history() {
    let a = local();
    let actor = operator();
    let site = new_site();
    let before = site.snapshot().unwrap().0;
    let mut changed = pending(0);
    changed.intent.command.action = Action::Create {
        name: "Lab".into(),
        max_calls: 50,
        expires_at_unix: 600,
    };
    assert_eq!(
        site.prepare(&a, &actor, &changed.intent, &proof(&changed), 102)
            .err(),
        Some(Error::Conflict)
    );
    let mut stop = pending(1);
    stop.intent.command.action = Action::Restore {};
    assert_eq!(
        site.prepare(&a, &actor, &stop.intent, &proof(&stop), 111)
            .err(),
        Some(Error::Version)
    );
    let stale = pending(3);
    assert_eq!(
        site.prepare(&a, &actor, &stale.intent, &proof(&stale), 131)
            .err(),
        Some(Error::Version)
    );
    let mut wrong = pending(1);
    wrong.intent.slot.origin = "https://wrong.example.test".into();
    assert_eq!(
        site.prepare(&a, &actor, &wrong.intent, &proof(&wrong), 111)
            .err(),
        Some(Error::Mismatch)
    );
    assert_eq!(site.snapshot().unwrap().0, before);
}

#[test]
fn stop_and_audit_survive_expiry_but_restore_cannot_renew_a_lease() {
    let a = Authority {
        keys_ready: false,
        ..local()
    };
    let active = new_site();
    let mut stop = pending(1);
    stop.intent.accepted_at = 700;
    let stopped = transition(&active, &a, &stop, 701).next;
    let stopped = reload(&a, &stopped, 702);
    let mut restore = pending(2);
    restore.intent.accepted_at = 710;
    assert_eq!(
        stopped
            .prepare(
                &local(),
                &operator(),
                &restore.intent,
                &proof(&restore),
                711
            )
            .err(),
        Some(Error::Expired)
    );
    let reader = Principal {
        subject: "reviewer".into(),
        ..operator()
    };
    assert_eq!(
        stopped
            .lookup(&a, &reader, &stop.intent, 715)
            .unwrap()
            .unwrap()
            .version(),
        Some(2)
    );
    let revoked = Principal {
        subject: "directory-only".into(),
        ..operator()
    };
    assert_eq!(
        stopped.lookup(&a, &revoked, &stop.intent, 715).err(),
        Some(Error::Denied)
    );
    assert_eq!(
        stopped
            .prepare(&a, &reader, &stop.intent, &proof(&stop), 715)
            .err(),
        Some(Error::Denied)
    );
}

#[test]
fn rotated_key_cannot_rebind_a_worker_or_erase_old_receipts() {
    let active = new_site();
    let mut a = local();
    a.revision = 2;
    a.slot.service_key_sha256 = "ab".repeat(32);
    a.operators = vec!["reviewer".into()];
    let actor = Principal {
        subject: "reviewer".into(),
        revision: 2,
        ..operator()
    };
    let mut stop = pending(1);
    stop.intent.subject = actor.subject.clone();
    stop.intent.revision = 2;
    stop.intent.slot = a.slot.clone();
    let Decision::Commit(tx) = active
        .prepare(&a, &actor, &stop.intent, &proof(&stop), 111)
        .unwrap()
    else {
        panic!()
    };
    let reloaded = reload(&a, &tx.next, 112);
    assert!(
        reloaded
            .lookup(&a, &actor, &pending(0).intent, 113)
            .unwrap()
            .is_some()
    );
    let (bytes, head) = reloaded.snapshot().unwrap();
    assert!(Site::load(&local(), &bytes, &head, 115).is_err());
    a.slot.worker = "replacement".into();
    assert!(Site::load(&a, &bytes, &head, 115).is_err());
}

#[test]
fn missing_truncated_reordered_and_stale_control_history_never_bootstrap() {
    let a = local();
    let active = new_site();
    let stopped = transition(&active, &a, &pending(1), 111).next;
    let current = transition(&stopped, &a, &pending(2), 121).next;
    let (bytes, head) = current.snapshot().unwrap();
    for invalid in [vec![], bytes[1..].to_vec(), active.snapshot().unwrap().0] {
        assert_eq!(
            Site::load(&a, &invalid, &head, 130).err(),
            Some(Error::History)
        );
    }
    for (path, value) in [
        ("/format", json!(2)),
        ("/first/outcome/version", json!(2)),
        ("/first/intent/command/action/max_calls", json!(65)),
        ("/changes/0/outcome/enabled", json!(true)),
        ("/changes/1/intent/command/expected_version", json!(0)),
        ("/changes/1/intent/slot/namespace", json!("another")),
        ("/changes/1/intent/subject", json!("unknown")),
    ] {
        let mut image: Value = serde_json::from_slice(&bytes).unwrap();
        *image.pointer_mut(path).unwrap() = value;
        let raw = serde_json::to_vec(&serde_json::from_value::<Image>(image).unwrap()).unwrap();
        let matching = Checkpoint(*blake3::hash(&raw).as_bytes());
        assert_eq!(
            Site::load(&a, &raw, &matching, 130).err(),
            Some(Error::History),
            "{path}"
        );
    }
}

#[test]
fn prior_occupancy_or_missing_history_is_not_an_unused_slot() {
    use super::super::Failure;
    let a = local();
    for reason in [Failure::SiteNotBlank, Failure::HistoryUnavailable] {
        let request = Record {
            outcome: Outcome::Blocked { reason },
            ..pending(0)
        };
        assert!(
            a.first_bind(
                &operator(),
                &request.intent,
                &proof(&request),
                fresh(&a),
                101
            )
            .is_err()
        );
    }
}

#[test]
fn rollback_before_the_latest_commit_cannot_confirm_a_receipt() {
    let a = local();
    let active = new_site();
    let stopped = transition(&active, &a, &pending(1), 119).next;
    assert!(
        stopped
            .lookup(&a, &operator(), &pending(1).intent, 110)
            .is_err()
    );
}

#[test]
fn later_transient_failures_cannot_erase_prior_occupancy_evidence() {
    use super::super::{Failure, Reply};
    let a = local();
    let actor = operator();
    for reason in [Failure::SiteNotBlank, Failure::HistoryUnavailable] {
        let mut book = registry(&a);
        let Submission::Reserved(record) = book.submit(&actor, command(0), 100).unwrap() else {
            panic!()
        };
        let intent = record.intent.clone();
        let report = |reason| Reply {
            intent: intent.clone(),
            outcome: Outcome::Blocked { reason },
        };
        book.reconcile(&actor, report(reason), 101).unwrap();
        for transient in [Failure::KeysUnavailable, Failure::PolicyMismatch] {
            let result = book.reconcile(&actor, report(transient), 102);
            let op = &intent.command.operation_id;
            let current = book.lookup(&actor, "lab", op, 103).unwrap();
            assert_eq!(
                a.first_bind(&actor, &intent, &proof(current), fresh(&a), 103)
                    .err(),
                Some(Error::History)
            );
            assert_eq!(result, Err(Error::Mismatch));
            assert!(current.outcome == Outcome::Blocked { reason });
        }
        // A genuine, matching readback can still resolve a lost commit.
        let committed = confirmed(&intent, 101).unwrap();
        let reply = Reply {
            intent: intent.clone(),
            outcome: committed.outcome,
        };
        book.reconcile(&actor, reply, 104).unwrap();
        assert_eq!(
            book.lookup(&actor, "lab", &intent.command.operation_id, 104)
                .unwrap()
                .version(),
            Some(1)
        );
    }
}
