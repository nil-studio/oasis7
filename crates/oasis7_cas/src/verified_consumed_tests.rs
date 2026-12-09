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
fn metered_empty_lease_pays_the_physical_owner_before_touching_it() {
    use crate::verified_retention::tests::WORLD;

    let f = Fixture::new();
    let scope = f.create().unwrap();
    let refs = BlobRefList::default();
    let baseline = f.budget.used();
    let mut total = (0, 0);
    let lease = scope
        .lease_assets_for_world_metered(&refs, 1, WORLD, &f.budget, |visits, bytes| {
            total.0 += visits;
            total.1 += bytes;
            Ok::<_, &'static str>(())
        })
        .unwrap();
    assert!(total.0 > 20 && total.1 > 44);
    assert_eq!(scope.expire(1), Err(Error::Backpressure));
    drop(lease);
    assert_eq!(f.budget.used(), baseline);

    let binding = scope.core.lease_path.with_extension("binding");
    let original = std::fs::read(&binding).unwrap();
    std::fs::write(&binding, vec![0; original.len()]).unwrap();
    let mut remaining = (total.0, total.1 - 1);
    let short =
        scope.lease_assets_for_world_metered(&refs, 1, WORLD, &f.budget, |visits, bytes| {
            remaining = (
                remaining.0.checked_sub(visits).ok_or("short visits")?,
                remaining
                    .1
                    .checked_sub(bytes)
                    .ok_or("short physical owner")?,
            );
            Ok::<_, &'static str>(())
        });
    assert!(matches!(
        short,
        Err(MeteredAssetLeaseError::Work("short physical owner"))
    ));
    assert_eq!(f.budget.used(), baseline);

    // Restoring these exact bytes under the same physical name succeeds only
    // if the previous admission never attempted the owner check or poisoned it.
    std::fs::write(&binding, &original).unwrap();
    let mut remaining = total;
    let exact = scope
        .lease_assets_for_world_metered(&refs, 1, WORLD, &f.budget, |visits, bytes| {
            remaining = (
                remaining.0.checked_sub(visits).ok_or("short visits")?,
                remaining
                    .1
                    .checked_sub(bytes)
                    .ok_or("short physical owner")?,
            );
            Ok::<_, &'static str>(())
        })
        .unwrap();
    assert_eq!(remaining, (0, 0));
    drop(exact);
    assert_eq!(f.budget.used(), baseline);

    std::fs::write(&binding, vec![0; original.len()]).unwrap();
    assert!(matches!(
        scope.lease_assets_for_world_metered(&refs, 1, WORLD, &f.budget, |_, _| Ok::<_, ()>(())),
        Err(MeteredAssetLeaseError::Retention(Error::RecoveryRequired))
    ));
    assert_eq!(f.budget.used(), baseline);
}

#[test]
fn metered_native_blob_lookup_stays_bounded_after_concurrent_admission() {
    use crate::verified_retention::tests::WORLD;

    let f = Fixture::new();
    let scope = f.create().unwrap();
    let item = publish(&f, &scope, b"paid original", 0);
    let refs = refs(&[item]);
    let mut calls = 0;
    let mut totals = (0, 0);
    let lease = scope
        .lease_assets_for_world_metered(&refs, 1, WORLD, &f.budget, |visits, bytes| {
            calls += 1;
            totals.0 += visits;
            totals.1 += bytes;
            Ok::<_, &'static str>(())
        })
        .unwrap();
    assert_eq!(calls, 5);
    drop(lease);

    let baseline = f.budget.used();
    let mut remaining = (totals.0 - 1, totals.1);
    let refused =
        scope.lease_assets_for_world_metered(&refs, 1, WORLD, &f.budget, |visits, bytes| {
            remaining = (
                remaining
                    .0
                    .checked_sub(visits)
                    .ok_or("short probe visits")?,
                remaining.1.checked_sub(bytes).ok_or("short probe bytes")?,
            );
            Ok::<_, &'static str>(())
        });
    assert!(matches!(
        refused,
        Err(MeteredAssetLeaseError::Work("short probe visits"))
    ));
    assert_eq!(f.budget.used(), baseline);

    let mut step = 0;
    let grew = scope.lease_assets_for_world_metered(&refs, 1, WORLD, &f.budget, |_, _| {
        step += 1;
        if step == calls {
            publish(&f, &scope, b"concurrently admitted", 0);
        }
        Ok::<_, ()>(())
    });
    let exact = grew.unwrap();
    assert_eq!(
        exact.references().iter().copied().collect::<Vec<_>>(),
        [item]
    );
    drop(exact);
    assert_eq!(f.budget.used(), baseline);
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
fn prepared_consumption_preserves_the_lease_through_the_wal_boundary() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let used = publish(&f, &scope, b"used by the candidate", 0);
    let unused = publish(&f, &scope, b"not used by the candidate", 0);
    let before = std::fs::read(&scope.core.lease_path).unwrap();
    let held = refs(&[used, unused]);
    let selected = refs(&[used]);
    let foreign = refs(&[BlobRef {
        byte_len: used.byte_len + 1,
        ..used
    }]);
    let lease = || scope.lease_assets(&held, 1).unwrap();
    assert!(matches!(
        lease().prepare_consumed(&foreign, |_, _| Ok::<_, ()>(())),
        Err(MeteredAssetLeaseError::Retention(Error::Invalid))
    ));
    let mut calls = 0;
    assert!(matches!(
        lease().prepare_consumed(&selected, |_, _| {
            calls += 1;
            if calls == 2 {
                Err("stopped before matching")
            } else {
                Ok(())
            }
        }),
        Err(MeteredAssetLeaseError::Work("stopped before matching"))
    ));
    let aborted = lease()
        .prepare_consumed(&selected, |_, _| Ok::<_, ()>(()))
        .unwrap();
    assert_eq!(scope.expire(700), Err(Error::Backpressure));
    drop(aborted);
    assert_eq!(scope.lock().unwrap().leases, 0);
    assert_eq!(std::fs::read(&scope.core.lease_path).unwrap(), before);

    lease()
        .prepare_consumed(&selected, |_, _| Ok::<_, ()>(()))
        .unwrap()
        .commit_after_durable()
        .unwrap();
    assert_eq!(scope.expire(700).unwrap(), 1);
    assert!(scope.contains(&used.cid, used.byte_len, 700).unwrap());
    assert!(!scope.contains(&unused.cid, unused.byte_len, 700).unwrap());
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
    let lease = scope
        .lease_assets(&held, 1)
        .unwrap()
        .prepare_consumed(&held, |_, _| Ok::<_, ()>(()))
        .unwrap();
    let original = std::fs::read(&scope.core.lease_path).unwrap();
    let pending = scope.core.lease_path.with_extension("pending");
    std::fs::create_dir(&pending).unwrap();
    assert!(matches!(
        lease.commit_after_durable(),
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

#[test]
fn deferred_consumed_manifest_work_is_paid_before_promotion() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let item = publish(&f, &scope, b"prepaid consumed original", 0);
    let held = refs(&[item]);
    let draft = || {
        scope
            .lease_assets(&held, 1)
            .unwrap()
            .prepare_consumed(&held, |_, _| Ok::<_, ()>(()))
            .unwrap()
    };
    let before = std::fs::read(&scope.core.lease_path).unwrap();
    let memory_before = f.budget.used();
    let bound = lease_store::save_work_bound(&scope.core.lease_path).unwrap();
    assert!(matches!(
        draft().precharge_commit(|_, bytes| if bytes < bound.1 {
            Ok(())
        } else {
            Err("short")
        }),
        Err(MeteredAssetLeaseError::Work("short"))
    ));
    assert_eq!(std::fs::read(&scope.core.lease_path).unwrap(), before);
    assert_eq!(f.budget.used(), memory_before);

    let mut total = (0, 0);
    let charged = draft()
        .precharge_commit(|visits, bytes| {
            total.0 += visits;
            total.1 += bytes;
            Ok::<_, ()>(())
        })
        .unwrap();
    assert!(total.0 > bound.0 && total.1 > bound.1);
    assert_eq!(std::fs::read(&scope.core.lease_path).unwrap(), before);
    charged.commit_after_durable().unwrap();
    assert_ne!(std::fs::read(&scope.core.lease_path).unwrap(), before);
    assert_eq!(scope.expire(u64::MAX).unwrap(), 0);
    assert_eq!(f.budget.used(), memory_before);
}

#[test]
fn ordered_retention_manifest_still_authenticates_legacy_record_order() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let first = publish(&f, &scope, b"first immutable asset", 0);
    let second = publish(&f, &scope, b"second immutable asset", 0);
    let mut expected = [first.cid, second.cid];
    expected.sort_unstable();

    let mut original = std::fs::read(&scope.core.lease_path).unwrap();
    assert_eq!(original.len(), 88 + 2 * 48);
    assert_eq!(original[88..120], expected[0]);
    assert_eq!(original[136..168], expected[1]);

    let (first, second) = original[88..].split_at_mut(48);
    first.swap_with_slice(second);
    let mut hash = blake3::Hasher::new();
    hash.update(&original[..56]);
    hash.update(&original[88..]);
    original[56..88].copy_from_slice(hash.finalize().as_bytes());
    std::fs::write(&scope.core.lease_path, original).unwrap();

    let (_, retained) = lease_store::load(&scope.core.lease_path).unwrap().unwrap();
    assert_eq!(
        retained.iter().map(|row| row.cid).collect::<Vec<_>>(),
        [expected[1], expected[0]]
    );
    assert_eq!(scope.expire(1).unwrap(), 0);
    let (_, retained) = lease_store::load(&scope.core.lease_path).unwrap().unwrap();
    assert_eq!(
        retained.iter().map(|row| row.cid).collect::<Vec<_>>(),
        expected
    );
}
