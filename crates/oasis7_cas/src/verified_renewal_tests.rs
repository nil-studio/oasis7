use super::tests::{DATA, Fixture, WORLD};
use super::*;
use crate::WorldError;
use std::collections::BTreeSet;

fn key() -> ([u8; 32], u32) {
    (
        *blake3::hash(DATA).as_bytes(),
        u32::try_from(DATA.len()).unwrap(),
    )
}
fn checkpoint() -> RetentionCheckpoint {
    RetentionCheckpoint {
        commit_tick: 1,
        root_digest: [7; 32],
    }
}

#[test]
fn renewed_ttl_survives_manifest_reopen_and_real_gc() {
    let mut f = Fixture::new();
    f.budget = MemoryBudget::new(16 << 20, 0).unwrap();
    let scope = f.create().unwrap();
    let (cid, length) = key();
    f.publish(&scope, 100);
    assert!(scope.renew_existing(cid, length, 500).unwrap());
    assert!(scope.renew_existing(cid, length, 300).unwrap());
    assert_eq!(scope.expire(701).unwrap(), 0);
    f.alive();
    drop(scope);
    let reopened = VerifiedAssetScope::recover(
        f.store.clone(),
        &f.budget,
        WORLD,
        Some(Recovery {
            checkpoint: checkpoint(),
            references: [],
        }),
        701,
    )
    .unwrap();
    assert!(reopened.contains(&cid, length, 1100).unwrap());
    assert!(!reopened.contains(&cid, length, 1101).unwrap());
    assert_eq!(reopened.expire(1100).unwrap(), 0);
    f.alive();
    assert_eq!(reopened.expire(1101).unwrap(), 1);
    f.store.prune_orphan_blobs().unwrap();
    assert!(f.store.get_verified(&hex::encode(cid)).is_err());
}

#[test]
fn absent_expired_and_invalid_renewals_preserve_the_manifest() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let (cid, length) = key();
    f.publish(&scope, 100);
    let before = std::fs::read(&scope.core.lease_path).unwrap();
    assert!(!scope.renew_existing([8; 32], length, 200).unwrap());
    assert!(!scope.renew_existing(cid, length, 701).unwrap());
    for (len, tick) in [(length + 1, 200), (0, 200), (length, u64::MAX)] {
        assert_eq!(scope.renew_existing(cid, len, tick), Err(Error::Invalid));
        assert_eq!(std::fs::read(&scope.core.lease_path).unwrap(), before);
    }
    assert_eq!(scope.lock().unwrap().entries.len(), 1);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    f.alive();
}

#[test]
fn renewal_needs_no_decoder_reservation_and_keeps_active_io() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let (cid, length) = key();
    f.publish(&scope, 0);
    let refs = f.refs();
    let io = scope.lease_assets(&refs, 100).unwrap();
    let publication = scope.begin_publication(100).unwrap();
    let occupied = f
        .budget
        .reserve((8 << 20) - f.budget.used(), MemoryClass::Ordinary)
        .unwrap();
    assert!(scope.renew_existing(cid, length, 500).unwrap());
    assert_eq!(f.budget.used(), 8 << 20);
    assert_eq!(io.references(), &refs);
    drop(occupied);
    drop(publication);
    drop(io);
    assert!(scope.contains(&cid, length, 1100).unwrap());
    f.alive();
}

#[test]
fn renewed_business_reference_remains_permanent() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let (cid, length) = key();
    f.publish(&scope, 0);
    scope
        .reconcile(
            checkpoint(),
            [BlobDescriptor {
                cid,
                byte_len: length,
                expiry: None,
            }],
            1,
        )
        .unwrap();
    assert!(scope.renew_existing(cid, length, 500).unwrap());
    assert_eq!(scope.lock().unwrap().entries[&cid].expiry, None);
    assert_eq!(scope.expire(u64::MAX).unwrap(), 0);
    f.alive();
}

#[test]
fn failed_renewal_does_not_ack_and_preserves_pins() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let (cid, length) = key();
    f.publish(&scope, 0);
    let backup = scope.core.lease_path.with_extension("backup");
    std::fs::rename(&scope.core.lease_path, &backup).unwrap();
    std::fs::create_dir(&scope.core.lease_path).unwrap();
    assert!(scope.renew_existing(cid, length, 100).is_err());
    assert_eq!(
        scope.contains(&cid, length, 100),
        Err(Error::RecoveryRequired)
    );
    f.alive();
    std::fs::remove_dir(&scope.core.lease_path).unwrap();
    std::fs::rename(backup, &scope.core.lease_path).unwrap();
    assert_eq!(
        scope.renew_existing(cid, length, 100),
        Err(Error::RecoveryRequired)
    );
}

#[test]
fn concurrent_renewals_keep_the_longest_durable_ttl() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let (cid, length) = key();
    f.publish(&scope, 0);
    std::thread::scope(|threads| {
        let shared = &scope;
        let handles: Vec<_> = [100, 300, 500, 200]
            .into_iter()
            .map(|tick| threads.spawn(move || shared.renew_existing(cid, length, tick)))
            .collect();
        for handle in handles {
            assert!(handle.join().unwrap().unwrap());
        }
    });
    assert!(scope.contains(&cid, length, 1100).unwrap());
    assert!(!scope.contains(&cid, length, 1101).unwrap());
    assert_eq!(scope.lock().unwrap().entries.len(), 1);
    f.alive();
}

#[test]
fn public_pin_mutators_cannot_release_a_verified_index_entry() {
    let mut observed = Vec::new();
    for uppercase in [false, true] {
        for action in 0..4 {
            let f = Fixture::new();
            let scope = f.create().unwrap();
            let (cid, length) = key();
            f.publish(&scope, 0);
            let name = if uppercase {
                scope.core.scope.to_ascii_uppercase()
            } else {
                scope.core.scope.clone()
            };
            let hash = hex::encode(cid);
            let result = match action {
                0 => f.store.clear_pin_scope(&name),
                1 => f.store.remove_pin_scope_shard(&name, &hash).map(|_| ()),
                2 => f
                    .store
                    .replace_pin_scope_shard(&name, &hash, &BTreeSet::new()),
                _ => {
                    let guard = f.store.acquire_retention_guard().unwrap();
                    guard.retire_pin_scope_references(&name, &BTreeSet::from([hash.clone()]))
                }
            };
            f.store.prune_orphan_blobs().unwrap();
            let retained = f.store.blob_path(&hash).unwrap().is_file()
                && f.store.get_verified(&hash).unwrap() == DATA;
            let renewed = scope.renew_existing(cid, length, 100).unwrap();
            let denied = matches!(result, Err(WorldError::DistributedValidationFailed { reason })
                if reason == "private verified scope requires its owner");
            observed.push((uppercase, action, denied, retained, renewed));
        }
    }
    assert!(
        observed.iter().all(|row| row.2 && row.3 && row.4),
        "{observed:?}"
    );
}
