use super::super::tests::Fixture;
use super::*;
use crate::BlobStore;
use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
fn publish(f: &Fixture, scope: &VerifiedAssetScope, data: &[u8], tick: u64) -> BlobRef {
    let cid = hex::decode(f.store.put_bytes(data).unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    assert!(
        scope
            .begin_publication(tick)
            .unwrap()
            .commit_existing(cid, data.len() as u32)
            .unwrap()
    );
    BlobRef {
        cid,
        byte_len: data.len() as u32,
        kind: BlobKind::Blueprint,
    }
}
fn refs(values: &[BlobRef]) -> BlobRefList {
    let mut list = BlobRefList::default();
    for value in values {
        list.push(*value).unwrap();
    }
    list
}
#[test]
fn world_bound_asset_admission_checks_the_original_scope_budget_and_commit_tick() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let blob = publish(&f, &scope, b"world-bound lease", 2);
    let held = refs(&[blob]);
    let foreign = MemoryBudget::new(8 << 20, 0).unwrap();
    let baseline = f.budget.used();
    for (world, budget, tick, error) in [
        ([0xfe; 16], &f.budget, 602, Error::Invalid),
        (super::super::tests::WORLD, &foreign, 602, Error::Invalid),
        (
            super::super::tests::WORLD,
            &f.budget,
            603,
            Error::MissingBlob,
        ),
    ] {
        assert_eq!(
            scope
                .lease_assets_for_world(&held, tick, world, budget)
                .err(),
            Some(error)
        );
        assert_eq!(f.budget.used(), baseline);
        assert_eq!(foreign.used(), 0);
    }
    let lease = scope
        .lease_assets_for_world(&held, 602, super::super::tests::WORLD, &f.budget)
        .unwrap();
    assert_eq!(
        lease.references().iter().copied().collect::<Vec<_>>(),
        [blob]
    );
    assert_eq!(scope.expire(603), Err(Error::Backpressure));
    drop(lease);
    assert_eq!(f.budget.used(), baseline);
    assert_eq!(scope.expire(603), Ok(1));
    assert_eq!(
        f.store.prune_orphan_blobs().unwrap(),
        u64::from(blob.byte_len)
    );
    assert!(!f.store.has(&hex::encode(blob.cid)).unwrap());
}

#[test]
fn consumed_subset_promotes_only_actual_members_and_preserves_renewed_unused_ttl() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let used = publish(&f, &scope, b"consumed input", 10);
    let unused = publish(&f, &scope, b"unused input", 20);
    let checkpoint = RetentionCheckpoint {
        commit_tick: 7,
        root_digest: [8; 32],
    };
    scope.lock().unwrap().checkpoint = Some(checkpoint);
    let held = refs(&[used, unused]);
    let lease = scope.lease_assets(&held, 30).unwrap();
    assert!(
        scope
            .renew_existing(unused.cid, unused.byte_len, 100)
            .unwrap()
    );
    assert_eq!(scope.expire(1000), Err(Error::Backpressure));
    lease.commit_consumed(&refs(&[used])).unwrap();
    let (stored, rows) = lease_store::load(&scope.core.lease_path).unwrap().unwrap();
    assert_eq!(stored, Some(checkpoint));
    assert_eq!(
        rows.iter().find(|r| r.cid == used.cid).unwrap().expiry,
        None
    );
    assert_eq!(
        rows.iter().find(|r| r.cid == unused.cid).unwrap().expiry,
        Some(700)
    );
    assert_eq!(scope.expire(1000).unwrap(), 1);
    assert!(scope.contains(&used.cid, used.byte_len, u64::MAX).unwrap());
    assert!(!scope.contains(&unused.cid, unused.byte_len, 1000).unwrap());
    f.store.prune_orphan_blobs().unwrap();
    assert_eq!(
        f.store.get(&hex::encode(used.cid)).unwrap(),
        b"consumed input"
    );
    drop(scope);
    assert_eq!(f.budget.used(), 0);
}
#[test]
fn every_consumed_reference_is_validated_before_any_expiry_or_manifest_change() {
    for wrong_length in [false, true] {
        let f = Fixture::new();
        let scope = f.create().unwrap();
        let first = publish(&f, &scope, b"first", 0);
        let other = publish(&f, &scope, b"other", 0);
        let held = refs(&[first]);
        let lease = scope.lease_assets(&held, 1).unwrap();
        let before = std::fs::read(&scope.core.lease_path).unwrap();
        let bad = if wrong_length {
            BlobRef {
                byte_len: first.byte_len + 1,
                ..first
            }
        } else {
            other
        };
        assert_eq!(
            lease.commit_consumed(&refs(&[first, bad])),
            Err(Error::Invalid)
        );
        assert_eq!(scope.lock().unwrap().entries[&first.cid].expiry, Some(600));
        assert_eq!(std::fs::read(&scope.core.lease_path).unwrap(), before);
        assert_eq!(f.budget.used(), INDEX_BYTES);
        drop(scope);
        assert_eq!(f.budget.used(), 0);
    }
}
#[test]
fn known_abort_empty_and_already_permanent_resolution_do_not_publish_metadata() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let item = publish(&f, &scope, b"source", 0);
    let held = refs(&[item]);
    let before = std::fs::read(&scope.core.lease_path).unwrap();
    drop(scope.lease_assets(&held, 1).unwrap());
    assert_eq!(std::fs::read(&scope.core.lease_path).unwrap(), before);
    scope
        .lease_assets(&held, 1)
        .unwrap()
        .commit_consumed_with(&BlobRefList::default(), |_, _| {
            panic!("empty does not persist")
        })
        .unwrap();
    assert_eq!(std::fs::read(&scope.core.lease_path).unwrap(), before);
    scope
        .lease_assets(&held, 1)
        .unwrap()
        .commit_consumed(&refs(&[item, item]))
        .unwrap();
    let permanent = std::fs::read(&scope.core.lease_path).unwrap();
    scope
        .lease_assets(&held, u64::MAX)
        .unwrap()
        .commit_consumed_with(&held, |_, _| panic!("permanent does not persist"))
        .unwrap();
    assert_eq!(std::fs::read(&scope.core.lease_path).unwrap(), permanent);
    assert_eq!(scope.expire(u64::MAX).unwrap(), 0);
    drop(scope);
    assert_eq!(f.budget.used(), 0);
}
#[test]
fn uncertain_promotion_persistence_stops_retirement_and_preserves_physical_pin() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let item = publish(&f, &scope, b"protected", 0);
    let held = refs(&[item]);
    let lease = scope.lease_assets(&held, 1).unwrap();
    let original = std::fs::read(&scope.core.lease_path).unwrap();
    let pending = scope.core.lease_path.with_extension("pending");
    std::fs::create_dir(&pending).unwrap();
    assert!(matches!(
        lease.commit_consumed(&held),
        Err(Error::Storage(_))
    ));
    assert_eq!(scope.expire(u64::MAX), Err(Error::RecoveryRequired));
    assert_eq!(std::fs::read(&scope.core.lease_path).unwrap(), original);
    f.store.prune_orphan_blobs().unwrap();
    assert_eq!(f.store.get(&hex::encode(item.cid)).unwrap(), b"protected");
    // Only authoritative recovery may resolve this unknown WAL/storage state.
    drop(scope);
    assert_eq!(f.budget.used(), 0);
}
#[test]
fn unknown_wal_outcome_uses_existing_lease_recovery_latch_without_ttl_mutation() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let item = publish(&f, &scope, b"unknown", 0);
    let held = refs(&[item]);
    let before = std::fs::read(&scope.core.lease_path).unwrap();
    let lease = scope.lease_assets(&held, 1).unwrap();
    lease.require_recovery();
    drop(lease);
    assert_eq!(scope.expire(u64::MAX), Err(Error::RecoveryRequired));
    assert_eq!(std::fs::read(&scope.core.lease_path).unwrap(), before);
    f.store.prune_orphan_blobs().unwrap();
    assert!(f.store.has(&hex::encode(item.cid)).unwrap());
    drop(scope);
    assert_eq!(f.budget.used(), 0);
}
