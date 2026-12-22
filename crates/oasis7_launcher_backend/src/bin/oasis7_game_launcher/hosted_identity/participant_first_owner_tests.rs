use super::super::super::{IdentityService, store::IdentityStore};
use super::*;
use std::sync::{Arc, Barrier};
use std::thread;

fn entry() -> ParticipantEntry {
    let trust = EntryTrust {
        endpoint: "http://127.0.0.1:9".into(),
        service_public_key: sign_read_request("check", (), &hex::encode([90; 32]))
            .unwrap()
            .subject_public_key,
        world: WorldIdentity {
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
        },
    };
    let mut entry = ParticipantEntry::new(trust, Zeroizing::new(hex::encode([91; 32]))).unwrap();
    entry.first_owner_generation = Some(9);
    entry
}

fn namespace() -> GameIdentityNamespaceV1 {
    GameIdentityNamespaceV1 {
        service_id: "model-contract".into(),
        environment_id: "test".into(),
        instance_epoch: DecimalU64(4),
    }
}

fn proof(id: u8) -> Proof {
    Proof {
        operation_id: hex::encode([id; 32]),
        applicant_public_key: hex::encode([id + 1; 32]),
        generation: 1,
    }
}

fn registration(p: &Proof) -> GameParticipantRegisterV1 {
    GameParticipantRegisterV1 {
        api_rev: 1,
        client_operation_id: p.operation_id.clone(),
        identity_namespace: namespace(),
        account_id: "a".into(),
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
        owner_public_key: hex::encode([8; 32]),
        owner_key_version: DecimalU64(1),
    }
}

fn change(
    store: &mut IdentityStore,
    entry: &ParticipantEntry,
    p: &Proof,
    step: Step,
) -> Result<u64, StoreError> {
    store.transaction(|tx| transition(tx, entry, &namespace(), "a", p, step))
}

fn issue(
    tx: &mut IdentityTransaction<'_>,
    entry: &ParticipantEntry,
    r: &GameParticipantRegisterV1,
    p: Option<&Proof>,
    confirmed: bool,
) -> Result<(), StoreError> {
    authorize(
        tx,
        entry,
        r,
        &participant_business_digest(r).unwrap(),
        p,
        confirmed,
    )
}

fn reopen(config: &IdentityConfig) -> IdentityStore {
    IdentityStore::open(
        &config.sqlite_path,
        config.namespace.clone(),
        config.rp.clone(),
    )
    .unwrap()
}

#[test]
fn only_new_enrollment_records_the_origin_and_rollback_or_policy_changes_cannot_create_one() {
    let mut fixture = IdentityService::model_executor_test_fixture();
    let config = &fixture.service.config;
    let store = &mut fixture.service.store;
    let mut entry = entry();
    let p = proof(1);
    let r = registration(&p);
    let result: Result<(), _> = store.transaction(|tx| {
        start(tx, &entry, config, "a")?;
        Err(reject("rollback"))
    });
    assert_participant_first_owner_err(result, "result");
    assert_participant_first_owner_err(
        change(store, &entry, &p, Step::Reserve),
        "change(store, &entry, &p, Step::Reserve)",
    );
    assert_participant_first_owner_err(
        store.transaction(|tx| issue(tx, &entry, &r, None, false)),
        "store .transaction(|tx| issue(tx, &entry, &r, None, false))",
    );
    store
        .transaction(|tx| start(tx, &entry, config, "a"))
        .unwrap();
    assert_participant_first_owner_err(
        store.transaction(|tx| start(tx, &entry, config, "a")),
        "store .transaction(|tx| start(tx, &entry, config, \"a\"))",
    );
    assert_eq!(
        store
            .transaction(|tx| generation(tx, &entry, &namespace(), "a"))
            .unwrap(),
        Some(1)
    );
    for field in [
        "service",
        "environment",
        "epoch",
        "account",
        "policy",
        "issuer",
        "node",
        "world",
        "genesis",
        "off",
    ] {
        let mut changed = self::entry();
        let mut ns = namespace();
        let mut account = "a";
        match field {
            "service" => ns.service_id.push('2'),
            "environment" => ns.environment_id.push('2'),
            "epoch" => ns.instance_epoch.0 += 1,
            "account" => account = "b",
            "policy" => changed.first_owner_generation = Some(10),
            "issuer" => changed.issuer_public_key = hex::encode([7; 32]),
            "node" => changed.trust.service_public_key = hex::encode([7; 32]),
            "world" => changed.trust.world.world_id.push('2'),
            "genesis" => changed.trust.world.genesis_digest.push('2'),
            _ => changed.first_owner_generation = None,
        }
        assert_eq!(
            store
                .transaction(|tx| generation(tx, &changed, &ns, account))
                .unwrap(),
            None,
            "{field}"
        );
        assert_participant_first_owner_err(
            store.transaction(|tx| transition(tx, &changed, &ns, account, &p, Step::Reserve)),
            &format!("case {field}"),
        );
    }
    entry.first_owner_generation = None;
    assert_participant_first_owner_err(
        store.transaction(|tx| issue(tx, &entry, &r, None, false)),
        "store .transaction(|tx| issue(tx, &entry, &r, None, false))",
    );
    // An old, unprotected account still follows the existing disabled path.
    let mut other = r;
    other.account_id = "b".into();
    store
        .transaction(|tx| start(tx, &entry, config, "b"))
        .unwrap();
    store
        .transaction(|tx| issue(tx, &entry, &other, None, false))
        .unwrap();
}

#[test]
fn two_connections_can_only_reserve_once_and_the_original_applicant_controls_cancellation() {
    let mut fixture = IdentityService::model_executor_test_fixture();
    let config = &fixture.service.config;
    let store = &mut fixture.service.store;
    let entry = entry();
    store
        .transaction(|tx| start(tx, &entry, config, "a"))
        .unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let handles = [1, 2].map(|id| {
        let barrier = barrier.clone();
        let mut store = reopen(config);
        thread::spawn(move || {
            let entry = self::entry();
            barrier.wait();
            change(&mut store, &entry, &proof(id), Step::Reserve)
        })
    });
    let results = handles.map(|handle| handle.join().unwrap());
    let (winner, loser) = match &results {
        [Ok(1), Err(StoreError::Rejected(code))] if code == "participant_reservation_pending" => {
            (proof(1), proof(2))
        }
        [Err(StoreError::Rejected(code)), Ok(1)] if code == "participant_reservation_pending" => {
            (proof(2), proof(1))
        }
        _ => panic!("{results:?}"),
    };
    let mut store = reopen(config);
    let store = &mut store;
    assert_eq!(
        store
            .transaction(|tx| generation(tx, &entry, &namespace(), "a"))
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .transaction(|tx| pending_operation(tx, &namespace(), "a", &entry.trust.world))
            .unwrap(),
        Some(winner.operation_id.clone())
    );
    for step in [Step::Reserve, Step::Resume] {
        assert_eq!(change(store, &entry, &winner, step).unwrap(), 1);
    }
    let impostor = Proof {
        applicant_public_key: loser.applicant_public_key.clone(),
        ..winner.clone()
    };
    for step in [Step::Reserve, Step::Resume, Step::Cancel] {
        assert_participant_first_owner_err(
            change(store, &entry, &impostor, step),
            "change(store, &entry, &impostor, step)",
        );
    }
    assert_participant_first_owner_err(
        store.transaction(|tx| issue(tx, &entry, &registration(&winner), Some(&impostor), false)),
        "store .transaction(|tx| issue(tx, &entry, &registration(&winner), Some(&",
    );
    assert_eq!(change(store, &entry, &winner, Step::Cancel).unwrap(), 2);
    for step in [Step::Reserve, Step::Resume, Step::Cancel] {
        assert_participant_first_owner_err(
            change(store, &entry, &winner, step),
            "change(store, &entry, &winner, step)",
        );
    }
    assert_participant_first_owner_err(
        store.transaction(|tx| issue(tx, &entry, &registration(&winner), Some(&winner), false)),
        "store .transaction(|tx| issue(tx, &entry, &registration(&winner), Some(&",
    );
    assert_participant_first_owner_err(
        change(
            store,
            &entry,
            &Proof {
                generation: 2,
                ..winner
            },
            Step::Reserve,
        ),
        "change( store, &entry, &Proof { generation: 2, ..winner }, Step::Reserve",
    );
    assert_eq!(
        change(
            store,
            &entry,
            &Proof {
                generation: 2,
                ..loser
            },
            Step::Reserve
        )
        .unwrap(),
        2
    );
}

#[test]
fn issuance_and_original_commit_together_and_only_the_same_original_can_be_reissued() {
    let mut fixture = IdentityService::model_executor_test_fixture();
    let config = &fixture.service.config;
    let store = &mut fixture.service.store;
    let mut entry = entry();
    let p = proof(1);
    let r = registration(&p);
    store
        .transaction(|tx| start(tx, &entry, config, "a"))
        .unwrap();
    assert_participant_first_owner_err(
        store.transaction(|tx| issue(tx, &entry, &r, Some(&p), false)),
        "store .transaction(|tx| issue(tx, &entry, &r, Some(&p), false))",
    );
    change(store, &entry, &p, Step::Reserve).unwrap();
    let result: Result<(), _> = store.transaction(|tx| {
        issue(tx, &entry, &r, Some(&p), false)?;
        Err(reject("rollback"))
    });
    assert!(matches!(result,Err(StoreError::Rejected(code)) if code=="rollback"));
    change(store, &entry, &p, Step::Resume).unwrap();
    store
        .transaction(|tx| {
            assert!(tx.get::<OriginalBinding>(&operation_key(&r)?)?.is_none());
            issue(tx, &entry, &r, Some(&p), false)
        })
        .unwrap();
    let mut reopened = reopen(config);
    let store = &mut reopened;
    store
        .transaction(|tx| issue(tx, &entry, &r, Some(&p), false))
        .unwrap();
    for step in [Step::Resume, Step::Cancel, Step::Reserve] {
        assert_participant_first_owner_err(
            change(store, &entry, &p, step),
            "change(store, &entry, &p, step)",
        );
    }
    let mut altered = r.clone();
    altered.owner_public_key = hex::encode([21; 32]);
    assert_participant_first_owner_err(
        store.transaction(|tx| issue(tx, &entry, &altered, Some(&p), false)),
        "store .transaction(|tx| issue(tx, &entry, &altered, Some(&p), false))",
    );
    let another = registration(&proof(2));
    assert_participant_first_owner_err(
        store.transaction(|tx| issue(tx, &entry, &another, Some(&p), false)),
        "store .transaction(|tx| issue(tx, &entry, &another, Some(&p), false))",
    );
    assert_participant_first_owner_err(
        store.transaction(|tx| issue(tx, &entry, &another, None, false)),
        "store .transaction(|tx| issue(tx, &entry, &another, None, false))",
    );
    store
        .transaction(|tx| issue(tx, &entry, &another, None, true))
        .unwrap();
    entry.first_owner_generation = None;
    assert_participant_first_owner_err(
        store.transaction(|tx| issue(tx, &entry, &r, None, false)),
        "store .transaction(|tx| issue(tx, &entry, &r, None, false))",
    );
}

#[test]
fn pre_index_and_ambiguous_originals_block_reservation_even_without_a_hint() {
    for indexed in [false, true] {
        let mut fixture = IdentityService::model_executor_test_fixture();
        let config = &fixture.service.config;
        let store = &mut fixture.service.store;
        let entry = entry();
        let r = registration(&proof(1));
        store
            .transaction(|tx| {
                start(tx, &entry, config, "a")?;
                if indexed {
                    for id in [1, 2] {
                        let registration = registration(&proof(id));
                        record(
                            tx,
                            &registration,
                            &participant_business_digest(&registration).unwrap(),
                        )?;
                    }
                } else {
                    tx.create(
                        &operation_key(&r)?,
                        "participant_original",
                        Some("a"),
                        None,
                        &OriginalBinding {
                            business_digest: participant_business_digest(&r).unwrap(),
                            owner_public_key: r.owner_public_key.clone(),
                        },
                    )?;
                }
                Ok(())
            })
            .unwrap();
        store
            .transaction(|tx| {
                assert_eq!(
                    pending_operation(tx, &namespace(), "a", &entry.trust.world)?,
                    None
                );
                assert_eq!(generation(tx, &entry, &namespace(), "a")?, None);
                Ok(())
            })
            .unwrap();
        assert_participant_first_owner_err(
            change(store, &entry, &proof(3), Step::Reserve),
            "change(store, &entry, &proof(3), Step::Reserve)",
        );
        store
            .transaction(|tx| issue(tx, &entry, &r, None, true))
            .unwrap();
    }
}

// Exercise the actual local enrollment commit, not just the journal helper.
// Enabling the feature between enrollment and login must not backfill origin.
#[test]
fn browser_enrollment_creates_the_marker_once_and_resume_never_backfills_it() {
    use super::super::super::local_identity::RequestContext;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;

    let ctx = RequestContext {
        owner_digest: "browser-owner",
        origin: "https://localhost",
        source: "test",
        sid: None,
        enrollment_enabled: true,
        now: 1000,
    };
    let key = SigningKey::from_bytes(&[31; 32]);
    let login = |service: &mut IdentityService, intent: &str| {
        let options = service
            .local_options(
                &ctx,
                json!({
                    "intent":intent, "public_key":hex::encode(key.verifying_key().to_bytes())
                }),
            )
            .unwrap();
        let c = &options["challenge"];
        let message = serde_json::to_vec(&json!([
            "oasis7.local-identity.v1",
            c["intent"],
            c["origin"],
            c["namespace"],
            c["public_key"],
            c["operation_id"],
            c["nonce"]
        ]))
        .unwrap();
        let (result, _) = service
            .local_complete(
                &ctx,
                json!({
                    "operation_id":c["operation_id"],
                    "signature":hex::encode(key.sign(&message).to_bytes())
                }),
            )
            .unwrap();
        result["account"]["account_id"].as_str().unwrap().to_owned()
    };
    for exclusive in [false, true] {
        let mut fixture = IdentityService::model_executor_test_fixture();
        let service = &mut fixture.service;
        service.config.registration_enabled = true;
        service.participant_entry = exclusive.then(entry);
        let account = login(service, "enroll");
        service.participant_entry = Some(entry());
        assert_eq!(login(service, "resume"), account);
        let entry = service.participant_entry.as_ref().unwrap();
        let result = service.store.transaction(|tx| {
            transition(tx, entry, &namespace(), &account, &proof(1), Step::Reserve)
        });
        assert_eq!(result.is_ok(), exclusive);
    }
}

#[test]
fn simultaneous_cancellation_and_completion_have_one_durable_outcome() {
    let mut fixture = IdentityService::model_executor_test_fixture();
    let config = &fixture.service.config;
    let store = &mut fixture.service.store;
    let entry = entry();
    let p = proof(1);
    store
        .transaction(|tx| start(tx, &entry, config, "a"))
        .unwrap();
    change(store, &entry, &p, Step::Reserve).unwrap();

    let mut cancelling = reopen(config);
    let mut completing = reopen(config);
    let ready = Arc::new(Barrier::new(2));
    let other = ready.clone();
    let cancelling = thread::spawn(move || {
        let entry = self::entry();
        ready.wait();
        change(&mut cancelling, &entry, &proof(1), Step::Cancel)
    });
    let completing = thread::spawn(move || {
        let entry = self::entry();
        other.wait();
        completing
            .transaction(|tx| issue(tx, &entry, &registration(&proof(1)), Some(&proof(1)), false))
    });
    let cancelled = cancelling.join().unwrap();
    let signed = completing.join().unwrap();
    assert!(matches!(
        (&cancelled, &signed),
        (Ok(2), Err(StoreError::Rejected(_))) | (Err(StoreError::Rejected(_)), Ok(()))
    ));
    let mut store = reopen(config);
    store
        .transaction(|tx| {
            assert_eq!(generation(tx, &entry, &namespace(), "a")?, cancelled.ok());
            assert_eq!(
                tx.get::<OriginalBinding>(&operation_key(&registration(&p))?)?
                    .is_some(),
                signed.is_ok()
            );
            Ok(())
        })
        .unwrap();
    assert_participant_first_owner_err(
        change(&mut store, &entry, &p, Step::Reserve),
        "change(&mut store, &entry, &p, Step::Reserve)",
    );
}

fn assert_participant_first_owner_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected participant first owner rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
