use super::super::super::{IdentityService, store::IdentityStore};
use super::*;
use std::sync::{Arc, Barrier};
use std::thread;

fn registration(operation: &str) -> GameParticipantRegisterV1 {
    GameParticipantRegisterV1 {
        api_rev: 1,
        client_operation_id: operation.into(),
        identity_namespace: GameIdentityNamespaceV1 {
            service_id: "model-contract".into(),
            environment_id: "test".into(),
            instance_epoch: DecimalU64(4),
        },
        account_id: "a".into(),
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
        owner_public_key: hex::encode([8; 32]),
        owner_key_version: DecimalU64(1),
    }
}

fn original_key(r: &GameParticipantRegisterV1) -> String {
    // Original production key before this index was introduced.
    format!(
        "participant-operation:{}",
        request_digest(
            "participant-identity-operation",
            &(
                &r.identity_namespace.service_id,
                &r.identity_namespace.environment_id,
                &r.account_id,
                &r.world_id,
                &r.genesis_digest,
                &r.client_operation_id,
            ),
        )
        .unwrap()
    )
}

fn note(tx: &mut IdentityTransaction<'_>, r: &GameParticipantRegisterV1) -> Result<(), StoreError> {
    let digest = participant_business_digest(r).unwrap();
    record(tx, r, &digest)
}

fn lookup(
    store: &mut IdentityStore,
    r: &GameParticipantRegisterV1,
) -> Result<Option<String>, StoreError> {
    let world = WorldIdentity {
        world_id: r.world_id.clone(),
        genesis_digest: r.genesis_digest.clone(),
    };
    store.transaction(|tx| pending_operation(tx, &r.identity_namespace, &r.account_id, &world))
}

#[test]
fn legacy_original_is_not_an_absence_proof_and_only_its_exact_refresh_backfills() {
    let mut fixture = IdentityService::model_executor_test_fixture();
    let store = &mut fixture.service.store;
    let r = registration("first");
    assert_eq!(lookup(store, &r).unwrap(), None);
    store
        .transaction(|tx| {
            tx.create(
                &original_key(&r),
                "participant_original",
                Some(&r.account_id),
                None,
                &OriginalBinding {
                    owner_public_key: r.owner_public_key.clone(),
                    business_digest: participant_business_digest(&r).unwrap(),
                },
            )
        })
        .unwrap();
    assert_eq!(lookup(store, &r).unwrap(), None);
    let mut changed = r.clone();
    changed.owner_public_key = hex::encode([9; 32]);
    assert!(matches!(store.transaction(|tx| note(tx,&changed)),
        Err(StoreError::Rejected(code)) if code=="idempotency_conflict"));
    assert_eq!(lookup(store, &r).unwrap(), None);
    for _ in 0..2 {
        store.transaction(|tx| note(tx, &r)).unwrap();
        assert_eq!(lookup(store, &r).unwrap().as_deref(), Some("first"));
    }
}

#[test]
fn journal_uses_the_stable_authority_account_and_world_even_after_epoch_advance() {
    let mut fixture = IdentityService::model_executor_test_fixture();
    let store = &mut fixture.service.store;
    let r = registration("first");
    store.transaction(|tx| note(tx, &r)).unwrap();
    let mut other = r.clone();
    other.identity_namespace.instance_epoch = DecimalU64(5);
    assert_eq!(lookup(store, &other).unwrap().as_deref(), Some("first"));
    for field in ["service", "environment", "account", "world", "genesis"] {
        let mut other = r.clone();
        match field {
            "service" => other.identity_namespace.service_id.push('2'),
            "environment" => other.identity_namespace.environment_id.push('2'),
            "account" => other.account_id.push('2'),
            "world" => other.world_id.push('2'),
            _ => other.genesis_digest.push('2'),
        }
        assert_eq!(lookup(store, &other).unwrap(), None, "{field}");
    }
}

#[test]
fn record_and_index_rollback_together_and_an_orphan_cannot_supply_a_hint() {
    let mut fixture = IdentityService::model_executor_test_fixture();
    let store = &mut fixture.service.store;
    let r = registration("first");
    let key = original_key(&r);
    let result: Result<(), _> = store.transaction(|tx| {
        note(tx, &r)?;
        Err(reject("rate_limited"))
    });
    assert!(matches!(result,Err(StoreError::Rejected(code)) if code=="rate_limited"));
    assert_eq!(lookup(store, &r).unwrap(), None);
    store
        .transaction(|tx| {
            assert!(tx.get::<OriginalBinding>(&key)?.is_none());
            note(tx, &r)
        })
        .unwrap();
    store
        .transaction(|tx| {
            let old = tx.get::<OriginalBinding>(&key)?.unwrap();
            tx.delete(&key, old.row_version)
        })
        .unwrap();
    assert!(matches!(lookup(store, &r), Err(StoreError::Corrupt)));
}

#[test]
fn competing_originals_cannot_overwrite_each_other_or_select_a_winner_for_the_world() {
    let mut fixture = IdentityService::model_executor_test_fixture();
    let barrier = Arc::new(Barrier::new(2));
    let handles = ["first", "second"].map(|id| {
        let config = &fixture.service.config;
        let mut store = IdentityStore::open(
            &config.sqlite_path,
            config.namespace.clone(),
            config.rp.clone(),
        )
        .unwrap();
        let barrier = barrier.clone();
        thread::spawn(move || {
            barrier.wait();
            store.transaction(|tx| note(tx, &registration(id)))
        })
    });
    for handle in handles {
        handle.join().unwrap().unwrap();
    }
    let store = &mut fixture.service.store;
    for id in ["first", "second"] {
        let r = registration(id);
        store
            .transaction(|tx| {
                assert!(tx.get::<OriginalBinding>(&original_key(&r))?.is_some());
                note(tx, &r)
            })
            .unwrap();
        assert_eq!(lookup(store, &r).unwrap(), None);
    }
}

#[test]
fn a_stale_reader_or_changed_original_cannot_claim_the_hint() {
    let mut fixture = IdentityService::model_executor_test_fixture();
    let store = &mut fixture.service.store;
    let r = registration("first");
    store.transaction(|tx| note(tx, &r)).unwrap();
    let mut older = r.clone();
    older.identity_namespace.instance_epoch = DecimalU64(3);
    assert!(matches!(lookup(store, &older), Err(StoreError::Corrupt)));
    let key = original_key(&r);
    store
        .transaction(|tx| {
            let mut old = tx.get::<OriginalBinding>(&key)?.unwrap();
            old.value.business_digest =
                participant_business_digest(&registration("different")).unwrap();
            tx.replace(
                &key,
                old.row_version,
                "participant_original",
                Some(&r.account_id),
                None,
                &old.value,
            )
        })
        .unwrap();
    assert!(matches!(lookup(store, &r), Err(StoreError::Corrupt)));
}
