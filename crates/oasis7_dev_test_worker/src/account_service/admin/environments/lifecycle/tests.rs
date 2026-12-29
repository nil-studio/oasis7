use super::super::Catalog;
use super::*;
use serde_json::{Value, json};

const ISS: &str = "https://team.example.test";

fn inventory() -> Value {
    json!({
        "revision":1,
        "sources":[{"id":"approved","service_id":"service","environments":["east","west","third"],
            "operators":["amy","bob"],"max_calls":64,"expires_at_unix":800}],
        "slots":[
            {"binding":"ACCOUNT_ENV_PROD","worker":"legacy","namespace":"prod-ns",
             "origin":"https://prod.example.test","service_key_sha256":"aa".repeat(32)},
            {"source":"approved","binding":"ACCOUNT_ENV_ONE","worker":"one","namespace":"one-ns",
             "origin":"https://one.example.test","service_key_sha256":"bb".repeat(32)},
            {"source":"approved","binding":"ACCOUNT_ENV_TWO","worker":"two","namespace":"two-ns",
             "origin":"https://two.example.test","service_key_sha256":"cc".repeat(32)}
        ]
    })
}

fn policy(doc: &Value) -> Result<Policy> {
    let revision = doc["revision"].as_u64().unwrap();
    let catalog = json!({"issuer":ISS,"audience":"admin","origin":"https://gateway.example.test",
        "revision":revision,"environments":[{"id":"production","name":"Online",
            "binding":"ACCOUNT_ENV_PROD","service_key_sha256":"aa".repeat(32),
            "service_id":"legacy-service","lifecycle_version":1,"expires_at_unix":700,
            "status":"active","members":{"directory-only":"maintainer"}}]});
    Policy::load(
        &Catalog::load(catalog.to_string().as_bytes(), revision).unwrap(),
        doc.to_string().as_bytes(),
    )
}

fn registry() -> Registry {
    Registry::provision(policy(&inventory()).unwrap())
}
fn admin() -> Principal {
    Principal {
        issuer: ISS.into(),
        subject: "amy".into(),
        revision: 1,
        expires_at_unix: 1000,
    }
}
fn cmd(n: u64, id: &str, version: u64, action: Action) -> Command {
    Command {
        operation_id: format!("gw-{n:032x}"),
        environment: id.into(),
        source: "approved".into(),
        expected_version: version,
        action,
    }
}
fn create(n: u64, id: &str, name: &str) -> Command {
    cmd(
        n,
        id,
        0,
        Action::Create {
            name: name.into(),
            max_calls: 48,
            expires_at_unix: 600,
        },
    )
}
fn reserve(r: &mut Registry, c: Command) -> Intent {
    let Submission::Reserved(record) = r.submit(&admin(), c, 100).unwrap() else {
        panic!("unexpected replay")
    };
    record.intent.clone()
}
fn confirmed(i: &Intent) -> Reply {
    Reply {
        intent: i.clone(),
        outcome: Outcome::Confirmed {
            version: i.command.expected_version + 1,
            at_unix: 100,
            enabled: !matches!(i.command.action, Action::Stop {}),
        },
    }
}
fn commit(r: &mut Registry, c: Command) -> Intent {
    let i = reserve(r, c);
    r.reconcile(&admin(), confirmed(&i), 100).unwrap();
    i
}
fn reload(r: &Registry, doc: &Value) -> Result<Registry> {
    let (bytes, head) = r.snapshot().unwrap();
    Registry::load(policy(doc)?, &bytes, &head, 200)
}

#[test]
fn inventory_accounts_for_legacy_resources_and_rejects_aliases() {
    for key in [
        "binding",
        "worker",
        "namespace",
        "origin",
        "service_key_sha256",
    ] {
        for index in [0, 1] {
            let mut doc = inventory();
            doc["slots"][2][key] = doc["slots"][index][key].clone();
            assert_eq!(policy(&doc).err(), Some(Error::Configuration), "{key}");
        }
    }
    let mut doc = inventory();
    doc["slots"].as_array_mut().unwrap().remove(0);
    assert!(policy(&doc).is_err());
    for id in [
        "b1",
        "production",
        "test",
        "technical-preview-b1",
        "../bad",
        "A",
        "bad-",
        "-bad",
        "",
    ] {
        let mut doc = inventory();
        doc["sources"][0]["environments"][0] = json!(id);
        assert!(policy(&doc).is_err());
        assert_eq!(
            registry().submit(&admin(), create(1, id, "Lab"), 100).err(),
            Some(Error::Invalid)
        );
    }
    for origin in [
        "http://one.example.test",
        "https://gateway.example.test",
        "https://one.example.test/path",
    ] {
        let mut doc = inventory();
        doc["slots"][1]["origin"] = json!(origin);
        assert!(policy(&doc).is_err());
    }
    let mut doc = inventory();
    doc["sources"][0]["max_calls"] = json!(10001);
    assert!(policy(&doc).is_err());
    let mut invalid = serde_json::to_value(create(1, "east", "Name")).unwrap();
    invalid["binding"] = json!("ACCOUNT_ENV_ONE");
    assert!(serde_json::from_value::<Command>(invalid).is_err());
}

#[test]
fn current_platform_scope_is_required_even_to_retry_or_read() {
    let mut r = registry();
    let c = create(1, "east", "Lab");
    let i = reserve(&mut r, c.clone());
    let original = r.snapshot().unwrap().0;
    for actor in [
        Principal {
            issuer: "https://elsewhere.example.test".into(),
            ..admin()
        },
        Principal {
            revision: 2,
            ..admin()
        },
        Principal {
            expires_at_unix: 100,
            ..admin()
        },
        Principal {
            subject: "directory-only".into(),
            ..admin()
        },
    ] {
        assert_eq!(r.submit(&actor, c.clone(), 100).err(), Some(Error::Denied));
        assert_eq!(r.phase(&actor, "east", 100).err(), Some(Error::Denied));
        assert_eq!(
            r.lookup(&actor, "east", &c.operation_id, 100).err(),
            Some(Error::Denied)
        );
        assert_eq!(r.reconcile(&actor, confirmed(&i), 100), Err(Error::Denied));
    }
    assert_eq!(
        r.submit(&admin(), create(2, "not-approved", "New"), 100)
            .err(),
        Some(Error::Denied)
    );
    assert_eq!(r.snapshot().unwrap().0, original);
    let mut doc = inventory();
    doc["revision"] = json!(2);
    doc["sources"][0]["operators"] = json!(["bob"]);
    let mut updated = reload(&r, &doc).unwrap();
    assert_eq!(
        updated.submit(&admin(), c.clone(), 150).err(),
        Some(Error::Denied)
    );
    let revoked = Principal {
        revision: 2,
        ..admin()
    };
    assert_eq!(updated.phase(&revoked, "east", 150), Err(Error::Denied));
    let operator = Principal {
        subject: "bob".into(),
        revision: 2,
        ..admin()
    };
    assert_eq!(
        updated.submit(&operator, c, 150).err(),
        Some(Error::Conflict)
    );
    updated.reconcile(&operator, confirmed(&i), 150).unwrap();
    assert_eq!(updated.phase(&operator, "east", 150), Ok(Phase::Active));
}

#[test]
fn one_reservation_owns_the_name_id_resource_and_operation_across_restart() {
    let mut r = registry();
    let actor = admin();
    assert_eq!(
        r.submit(&actor, create(1, "east", "  ONLINE "), 100).err(),
        Some(Error::Taken)
    );
    let i = reserve(&mut r, create(1, "east", "  Lab  "));
    assert_eq!(r.phase(&actor, "east", 100), Ok(Phase::Preparing));
    let mut r = reload(&r, &inventory()).unwrap();
    assert!(
        matches!(r.submit(&actor,create(1,"east","Lab"),101),Ok(Submission::Existing(record)) if record.intent==i)
    );
    assert_eq!(
        r.submit(&actor, create(1, "east", "Other"), 101).err(),
        Some(Error::Conflict)
    );
    assert_eq!(
        r.submit(&actor, create(1, "west", "Other"), 101).err(),
        Some(Error::Conflict)
    );
    assert_eq!(
        r.submit(&actor, create(2, "west", "lAb"), 101).err(),
        Some(Error::Taken)
    );
    assert_eq!(
        r.submit(&actor, create(2, "east", "Other"), 101).err(),
        Some(Error::Pending)
    );
    assert_eq!(
        r.lookup(&actor, "west", &i.command.operation_id, 101).err(),
        Some(Error::Denied)
    );
    r.reconcile(
        &actor,
        Reply {
            intent: i.clone(),
            outcome: Outcome::Blocked {
                reason: Failure::KeysUnavailable,
            },
        },
        102,
    )
    .unwrap();
    let mut r = reload(&r, &inventory()).unwrap();
    assert_eq!(r.phase(&actor, "east", 103), Ok(Phase::Blocked));
    let j = reserve(&mut r, create(2, "west", "Other"));
    assert!(i.slot != j.slot);
    assert_eq!(
        r.submit(&actor, create(3, "third", "Last"), 104).err(),
        Some(Error::Capacity)
    );
    r.reconcile(&actor, confirmed(&i), 105).unwrap();
    assert!(
        matches!(r.submit(&actor,i.command.clone(),106),Ok(Submission::Existing(record)) if record.version()==Some(1))
    );
    assert_eq!(
        r.submit(&actor, create(4, "east", "Other"), 107).err(),
        Some(Error::Taken)
    );
}

#[test]
fn mismatched_or_impossible_replies_never_publish_an_environment() {
    let mut r = registry();
    let i = reserve(&mut r, create(1, "east", "Lab"));
    let j = reserve(&mut r, create(2, "west", "Other"));
    let original = r.snapshot().unwrap().0;
    let mut wrong_slot = i.clone();
    wrong_slot.slot = j.slot;
    let mut wrong_actor = i.clone();
    wrong_actor.subject = "bob".into();
    let mut wrong_id = i.clone();
    wrong_id.command.environment = "west".into();
    for wrong in [wrong_slot, wrong_actor, wrong_id] {
        assert_eq!(
            r.reconcile(&admin(), confirmed(&wrong), 110),
            Err(Error::Mismatch)
        );
    }
    for (version, at_unix, enabled) in [
        (2, 100, true),
        (1, 99, true),
        (1, 111, true),
        (1, 100, false),
    ] {
        let outcome = Outcome::Confirmed {
            version,
            at_unix,
            enabled,
        };
        assert_eq!(
            r.reconcile(
                &admin(),
                Reply {
                    intent: i.clone(),
                    outcome
                },
                110
            ),
            Err(Error::Mismatch)
        );
    }
    assert_eq!(r.snapshot().unwrap().0, original);
    r.reconcile(&admin(), confirmed(&i), 120).unwrap();
    r.reconcile(&admin(), confirmed(&i), 121).unwrap();
    let delayed = Reply {
        intent: i,
        outcome: Outcome::Blocked {
            reason: Failure::PolicyMismatch,
        },
    };
    assert_eq!(r.reconcile(&admin(), delayed, 125), Err(Error::Mismatch));
    assert_eq!(r.phase(&admin(), "east", 125), Ok(Phase::Active));
}

#[test]
fn stop_blocks_management_before_ack_and_restore_keeps_the_original_lease() {
    let mut r = registry();
    let a = admin();
    let first = commit(&mut r, create(1, "east", "Lab"));
    commit(&mut r, create(2, "west", "Other"));
    let stale = cmd(3, "east", 0, Action::Stop {});
    assert_eq!(r.submit(&a, stale, 100).err(), Some(Error::Version));
    let stop = reserve(&mut r, cmd(3, "east", 1, Action::Stop {}));
    assert_eq!(r.phase(&a, "east", 100), Ok(Phase::Stopping));
    let restore = cmd(4, "east", 2, Action::Restore {});
    assert_eq!(
        r.submit(&a, restore.clone(), 100).err(),
        Some(Error::Pending)
    );
    assert_eq!(r.phase(&a, "west", 100), Ok(Phase::Active));
    r.reconcile(&a, confirmed(&stop), 100).unwrap();
    let mut r = reload(&r, &inventory()).unwrap();
    assert_eq!(r.phase(&a, "east", 100), Ok(Phase::Disabled));
    let resume = reserve(&mut r, restore);
    assert_eq!(r.check_apply_lease(&resume.command, 599), Ok(()));
    assert_eq!(
        r.check_apply_lease(&resume.command, 600),
        Err(Error::Expired)
    );
    assert_eq!(
        r.check_apply_lease(&cmd(5, "east", 3, Action::Stop {}), 601),
        Ok(())
    );
    assert!(resume.slot == first.slot && resume.service_id == first.service_id);
    assert_eq!(r.phase(&a, "east", 100), Ok(Phase::Restoring));
    r.reconcile(&a, confirmed(&resume), 100).unwrap();
    r.reconcile(&a, confirmed(&first), 100).unwrap();
    assert_eq!(
        r.lookup(&a, "east", &stop.command.operation_id, 100)
            .unwrap()
            .version(),
        Some(2)
    );
    assert_eq!(r.limits("east").unwrap(), (48, 600));
    assert_eq!(r.phase(&a, "east", 600), Ok(Phase::Expired));
    assert!(matches!(
        r.submit(&a, cmd(5, "east", 3, Action::Stop {}), 610),
        Ok(Submission::Reserved(_))
    ));
    let late = r
        .lookup(&a, "east", &format!("gw-{:032x}", 5), 610)
        .unwrap()
        .intent
        .clone();
    let outcome = Outcome::Confirmed {
        version: 4,
        at_unix: 611,
        enabled: false,
    };
    r.reconcile(
        &a,
        Reply {
            intent: late,
            outcome,
        },
        611,
    )
    .unwrap();
    assert_eq!(
        r.submit(&a, cmd(6, "east", 4, Action::Restore {}), 611)
            .err(),
        Some(Error::Expired)
    );
}

#[test]
fn corrupt_missing_stale_or_rebound_history_is_never_treated_as_empty() {
    let mut r = registry();
    let old = r.snapshot().unwrap().0;
    commit(&mut r, create(1, "east", "Lab"));
    let (bytes, head) = r.snapshot().unwrap();
    for candidate in [&[][..], &old, &bytes[1..]] {
        assert_eq!(
            Registry::load(policy(&inventory()).unwrap(), candidate, &head, 101).err(),
            Some(Error::History)
        );
    }
    let mut corrupt: Value = serde_json::from_slice(&bytes).unwrap();
    corrupt["entries"][0]["outcome"]["version"] = json!(4);
    let bad = corrupt.to_string();
    let matching = Checkpoint(*blake3::hash(bad.as_bytes()).as_bytes());
    assert_eq!(
        Registry::load(
            policy(&inventory()).unwrap(),
            bad.as_bytes(),
            &matching,
            101
        )
        .err(),
        Some(Error::History)
    );
    let mut doc = inventory();
    doc["sources"][0]["operators"] = json!(["bob"]);
    assert_eq!(reload(&r, &doc).err(), Some(Error::History));
    doc["revision"] = json!(2);
    let updated = reload(&r, &doc).unwrap();
    assert_eq!(reload(&updated, &inventory()).err(), Some(Error::History));
    doc["slots"][1]["worker"] = json!("replacement");
    assert_eq!(reload(&r, &doc).err(), Some(Error::History));
}

#[test]
fn budgets_and_expiry_are_checked_before_occupation_and_after_policy_changes() {
    let mut r = registry();
    for (max_calls, expires_at_unix) in [(0, 600), (65, 600), (1, 100), (1, 801)] {
        let bad = cmd(
            1,
            "east",
            0,
            Action::Create {
                name: "Lab".into(),
                max_calls,
                expires_at_unix,
            },
        );
        assert!(r.submit(&admin(), bad, 100).is_err());
    }
    commit(&mut r, create(1, "east", "Lab"));
    commit(&mut r, cmd(2, "east", 1, Action::Stop {}));
    let mut doc = inventory();
    doc["revision"] = json!(2);
    doc["sources"][0]["max_calls"] = json!(47);
    let mut updated = reload(&r, &doc).unwrap();
    assert_eq!(
        updated
            .submit(
                &Principal {
                    revision: 2,
                    ..admin()
                },
                cmd(3, "east", 2, Action::Restore {}),
                200
            )
            .err(),
        Some(Error::Denied)
    );
}

#[test]
fn full_journal_keeps_room_to_stop_every_active_slot_and_reload() {
    let mut r = registry();
    commit(&mut r, create(1, "east", "Lab"));
    commit(&mut r, create(2, "west", "Other"));
    let mut version = 1;
    for op in 3..=MAX_OPERATIONS as u64 - 2 {
        let action = if version % 2 == 1 {
            Action::Stop {}
        } else {
            Action::Restore {}
        };
        commit(&mut r, cmd(op, "east", version, action));
        version += 1;
    }
    assert_eq!(r.phase(&admin(), "east", 110), Ok(Phase::Active));
    commit(&mut r, cmd(600, "east", version, Action::Stop {}));
    assert_eq!(
        r.submit(
            &admin(),
            cmd(601, "east", version + 1, Action::Restore {}),
            100
        )
        .err(),
        Some(Error::Capacity)
    );
    let next = |registry: &Registry, id: &str| {
        registry
            .scopes(&admin(), 110)
            .unwrap()
            .into_iter()
            .find(|s| s.id == id)
            .unwrap()
            .next(110)
    };
    assert!(next(&r, "east").is_none());
    assert!(matches!(
        next(&r, "west"),
        Some((platform::IntentKind::Stop, 1))
    ));
    let stop = reserve(&mut r, cmd(602, "west", 1, Action::Stop {}));
    assert!(matches!(
        next(&r, "west"),
        Some((platform::IntentKind::Reconcile, 1))
    ));
    r.reconcile(&admin(), confirmed(&stop), 100).unwrap();
    let r = reload(&r, &inventory()).unwrap();
    for id in ["east", "west"] {
        assert_eq!(r.phase(&admin(), id, 201), Ok(Phase::Disabled));
    }
}

#[test]
fn an_oversized_origin_cannot_exhaust_the_persisted_image() {
    let mut doc = inventory();
    doc["slots"][1]["origin"] = json!(format!("https://{}example.test", "a.".repeat(2200)));
    assert_eq!(policy(&doc).err(), Some(Error::Configuration));
}

#[test]
fn current_revision_must_prove_actor_and_lease_even_with_matching_checkpoint() {
    let mut r = registry();
    commit(&mut r, create(1, "east", "Lab"));
    let bytes = r.snapshot().unwrap().0;
    for (path, value) in [
        ("/subject", json!("directory-only")),
        ("/command/action/max_calls", json!(65)),
        ("/command/action/expires_at_unix", json!(801)),
        ("/slot/service_key_sha256", json!("dd".repeat(32))),
    ] {
        let mut corrupt: Value = serde_json::from_slice(&bytes).unwrap();
        *corrupt["entries"][0]["intent"].pointer_mut(path).unwrap() = value;
        let image = serde_json::to_vec(&corrupt).unwrap();
        let head = Checkpoint(*blake3::hash(&image).as_bytes());
        assert_eq!(
            Registry::load(policy(&inventory()).unwrap(), &image, &head, 101).err(),
            Some(Error::History),
            "{path}"
        );
    }
}

#[test]
fn rotation_pins_new_operations_and_preserves_original_receipts() {
    let mut r = registry();
    let original = commit(&mut r, create(1, "east", "Lab"));
    commit(&mut r, create(2, "west", "Other"));
    let mut doc = inventory();
    let next = "dd".repeat(32);
    doc["slots"][1]["service_key_sha256"] = json!(next);
    assert_eq!(reload(&r, &doc).err(), Some(Error::History));
    doc["revision"] = json!(2);
    let mut r = reload(&r, &doc).unwrap();
    let operator = Principal {
        revision: 2,
        ..admin()
    };
    for (op, id) in [(3, "east"), (4, "west")] {
        let Submission::Reserved(record) = r
            .submit(&operator, cmd(op, id, 1, Action::Stop {}), 100)
            .unwrap()
        else {
            panic!("expected new operation")
        };
        let intent = record.intent.clone();
        assert_eq!(
            intent.slot.service_key_sha256,
            if id == "east" {
                next.clone()
            } else {
                "cc".repeat(32)
            }
        );
        r.reconcile(&operator, confirmed(&intent), 101).unwrap();
    }
    let r = reload(&r, &doc).unwrap();
    assert!(
        r.lookup(&operator, "east", &original.command.operation_id, 102)
            .unwrap()
            .intent
            == original
    );
    assert_eq!(r.phase(&operator, "west", 102), Ok(Phase::Disabled));
    doc["revision"] = json!(3);
    doc["slots"][2]["service_key_sha256"] = json!("bb".repeat(32));
    assert_eq!(reload(&r, &doc).err(), Some(Error::History));
}

fn replacement_inventory() -> Value {
    let mut doc = inventory();
    doc["slots"][2]["source"] = json!("replacement");
    doc["sources"].as_array_mut().unwrap().push(json!({
        "id":"replacement", "service_id":"new-test", "environments":["test"],
        "operators":["amy","bob"], "max_calls":50, "expires_at_unix":700,
        "replacement":{
            "operator":"amy", "environment":"test", "retired_worker":"old-test",
            "retired_namespace":"old-db", "retired_origin":"https://old.example.test",
            "retired_service_id":"retired-test"
        }
    }));
    doc
}

#[test]
fn retirement_excludes_all_previous_resources_and_shared_sources() {
    let doc = replacement_inventory();
    assert!(policy(&doc).is_ok());
    for (field, value) in [
        ("environment", "production"),
        ("operator", ""),
        ("retired_worker", "two"),
        ("retired_worker", "one"),
        ("retired_namespace", "PROD-NS"),
        ("retired_origin", "https://gateway.example.test"),
        ("retired_origin", "https://one.example.test"),
        ("retired_service_id", "service"),
        ("retired_service_id", "legacy-service"),
        ("retired_service_id", "new-test"),
    ] {
        let mut bad = doc.clone();
        bad["sources"][1]["replacement"][field] = json!(value);
        assert!(policy(&bad).is_err(), "{field}: {value}");
    }
    for (field, value) in [
        ("service_id", json!("service")),
        ("environments", json!(["test", "another"])),
        ("environments", json!(["lab"])),
        ("replacement", Value::Null),
    ] {
        let mut bad = doc.clone();
        bad["sources"][1][field] = value;
        assert!(policy(&bad).is_err());
    }
    let mut bad = doc.clone();
    bad["slots"][1]["source"] = json!("replacement");
    assert!(policy(&bad).is_err());
    let mut book = Registry::provision(policy(&doc).unwrap());
    assert!(
        book.submit(&admin(), create(1, "east", "Test"), 100)
            .is_err()
    );
}

#[test]
fn ordinary_creation_cannot_use_a_reserved_approval_or_revive_it_after_expiry() {
    let doc = replacement_inventory();
    let mut config = policy(&doc).unwrap();
    config.set_approval(Some(
        json!({"environment":"test","service_id":"new-test",
        "receipt":"97".repeat(32),"retired_at":80,"approved_at":95,"until":160,
        "max_calls":42,"expires_at_unix":590})
        .to_string(),
    ));
    let mut r = Registry::provision(config);
    let c = r
        .scopes(&admin(), 100)
        .unwrap()
        .into_iter()
        .find_map(|s| s.opening)
        .unwrap();
    assert!(r.submit(&admin(), c.clone(), 100).is_err());
    let bob = Principal {
        subject: "bob".into(),
        ..admin()
    };
    assert!(r.initialize(&bob, c.clone(), 100).is_err());
    let expiring = Principal {
        expires_at_unix: 130,
        ..admin()
    };
    assert!(r.initialize(&expiring, c.clone(), 100).is_err());
    assert!(r.initialize(&admin(), c.clone(), 130).is_err());
    let mut wrong = c.clone();
    wrong.action = create(1, "test", "test").action;
    assert!(r.initialize(&admin(), wrong, 100).is_err());
    let Submission::Reserved(record) = r.initialize(&admin(), c.clone(), 100).unwrap() else {
        panic!()
    };
    let reply = confirmed(&record.intent);
    assert!(r.check_apply_lease(&c, 130).is_err());
    r.reconcile(&admin(), reply, 100).unwrap();
    let mut rotated = doc.clone();
    rotated["revision"] = json!(2);
    rotated["sources"][1]["operators"] = json!(["bob"]);
    rotated["sources"][1]["replacement"]["operator"] = json!("bob");
    assert!(reload(&r, &rotated).is_ok());
    for (field, value) in [
        ("retired_worker", "other-worker"),
        ("retired_namespace", "other-db"),
        ("retired_origin", "https://other.example.test"),
        ("retired_service_id", "other-service"),
    ] {
        let mut changed = rotated.clone();
        changed["sources"][1]["replacement"][field] = json!(value);
        changed["slots"][1]["worker"] = json!("old-test");
        assert!(reload(&r, &changed).is_err());
        changed["slots"][1]["worker"] = json!("one");
        assert!(reload(&r, &changed).is_err());
    }
    let mut current = reload(&r, &doc).unwrap();
    assert!(
        current
            .lookup(&admin(), "test", &c.operation_id, 200)
            .is_ok()
    );
    assert!(current.initialize(&admin(), c, 200).is_err());
    let stop = Command {
        source: "replacement".into(),
        ..cmd(2, "test", 1, Action::Stop {})
    };
    assert!(current.submit(&bob, stop, 201).is_ok());
}
