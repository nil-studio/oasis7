use super::super::tests::{DATA, Fixture, WORLD};
use super::*;
use crate::BlobStore;
use std::io::Write;

#[test]
fn existing_publication_counts_its_ticket_inside_the_stream_budget() {
    let mut f = Fixture::new();
    f.budget = MemoryBudget::new(INDEX_BYTES + 512 * 1024, 0).unwrap();
    let scope = f.create().unwrap();
    let cid = hex::decode(f.store.put_bytes(DATA).unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    assert!(
        scope
            .begin_publication(0)
            .unwrap()
            .commit_existing(cid, DATA.len() as u32)
            .unwrap()
    );
    assert_eq!(f.budget.used(), INDEX_BYTES);
    f.alive();
}

fn legacy(f: &Fixture, data: &[u8], logs: &[u32]) -> [u8; 32] {
    let hash = f.store.put_bytes(data).unwrap();
    let mut wire = b"O7CBLOB1".to_vec();
    wire.extend_from_slice(&(data.len() as u64).to_le_bytes());
    wire.extend_from_slice(hash.as_bytes());
    let width = data.len().div_ceil(logs.len());
    for (part, log) in data.chunks(width).zip(logs) {
        let mut encoder = zstd::stream::Encoder::new(Vec::new(), 3).unwrap();
        encoder.window_log(*log).unwrap();
        encoder.include_checksum(true).unwrap();
        encoder.write_all(part).unwrap();
        wire.extend(encoder.finish().unwrap());
    }
    std::fs::write(f.store.blob_path(&hash).unwrap(), wire).unwrap();
    hex::decode(hash).unwrap().try_into().unwrap()
}

#[test]
fn existing_raw_publication_is_durable_and_extends_only_successful_ttl() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let cid = hex::decode(f.store.put_bytes(DATA).unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    assert!(
        scope
            .begin_publication(100)
            .unwrap()
            .commit_existing(cid, DATA.len() as u32)
            .unwrap()
    );
    assert!(
        scope
            .begin_publication(50)
            .unwrap()
            .commit_existing(cid, DATA.len() as u32)
            .unwrap()
    );
    assert_eq!(
        scope
            .begin_publication(200)
            .unwrap()
            .commit_existing(cid, DATA.len() as u32 + 1),
        Err(Error::Invalid)
    );
    f.alive();
    assert!(scope.contains(&cid, DATA.len() as u32, 700).unwrap());
    assert_eq!(scope.expire(700).unwrap(), 0);
    assert_eq!(scope.expire(701).unwrap(), 1);
    f.store.prune_orphan_blobs().unwrap();
    assert!(f.store.get_verified(&hex::encode(cid)).is_err());
}

#[test]
fn later_frame_maintenance_is_typed_and_explicit_preparation_restores_presence() {
    let mut f = Fixture::new();
    f.budget = MemoryBudget::new(16 << 20, 0).unwrap();
    let scope = f.create().unwrap();
    let data = vec![b'x'; 300_000];
    let cid = legacy(&f, &data, &[16, 18]);
    assert_eq!(f.store.get_verified(&hex::encode(cid)).unwrap(), data);
    assert_eq!(
        scope
            .begin_publication(0)
            .unwrap()
            .commit_existing(cid, data.len() as u32),
        Err(Error::MaintenanceRequired)
    );
    assert!(!scope.contains(&cid, data.len() as u32, 0).unwrap());
    let publication = scope.begin_publication(0).unwrap();
    assert_eq!(
        scope.prepare_existing_legacy(cid, data.len() as u32, 0),
        Err(Error::Backpressure)
    );
    drop(publication);
    assert!(
        scope
            .prepare_existing_legacy(cid, data.len() as u32, 10)
            .unwrap()
    );
    assert_eq!(f.budget.used(), INDEX_BYTES);
    let mut refs = BlobRefList::default();
    refs.push(oasis7_proto::orthogonal_intent::BlobRef {
        cid,
        byte_len: data.len() as u32,
        kind: oasis7_proto::orthogonal_intent::BlobKind::Blueprint,
    })
    .unwrap();
    let io = scope.lease_assets(&refs, 10).unwrap();
    assert_eq!(
        scope.prepare_existing_legacy(cid, data.len() as u32, 20),
        Err(Error::Backpressure)
    );
    drop(io);
    drop(scope);
    let reopened = VerifiedAssetScope::recover(
        f.store.clone(),
        &f.budget,
        WORLD,
        Some(Recovery {
            checkpoint: RetentionCheckpoint {
                commit_tick: 1,
                root_digest: [7; 32],
            },
            references: [],
        }),
        10,
    )
    .unwrap();
    assert!(reopened.contains(&cid, data.len() as u32, 610).unwrap());
    f.store.prune_orphan_blobs().unwrap();
    assert_eq!(f.store.get_verified(&hex::encode(cid)).unwrap(), data);
}

#[test]
fn preparation_requires_the_full_recovery_reservation_before_io() {
    let mut f = Fixture::new();
    f.budget = MemoryBudget::new(16 << 20, 14 << 20).unwrap();
    let scope = f.create().unwrap();
    let data = vec![b'y'; 300_000];
    let cid = legacy(&f, &data, &[18]);
    let path = f.store.blob_path(&hex::encode(cid)).unwrap();
    let before = std::fs::read(&path).unwrap();
    let occupied = f.budget.reserve(1, MemoryClass::Recovery).unwrap();
    assert_eq!(
        scope.prepare_existing_legacy(cid, data.len() as u32, 0),
        Err(Error::Backpressure)
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(occupied);
    assert!(
        scope
            .prepare_existing_legacy(cid, data.len() as u32, 0)
            .unwrap()
    );
    assert_eq!(f.budget.used(), INDEX_BYTES);
    assert!(scope.contains(&cid, data.len() as u32, 0).unwrap());
}

#[test]
fn missing_corrupt_and_budget_refusals_do_not_poison_or_create_pins() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let absent = [8; 32];
    assert!(
        !scope
            .begin_publication(0)
            .unwrap()
            .commit_existing(absent, 1)
            .unwrap()
    );
    let cid = legacy(&f, &vec![b'z'; 300_000], &[16]);
    let path = f.store.blob_path(&hex::encode(cid)).unwrap();
    let mut wire = std::fs::read(&path).unwrap();
    *wire.last_mut().unwrap() ^= 1;
    std::fs::write(&path, wire).unwrap();
    let error = scope
        .begin_publication(0)
        .unwrap()
        .commit_existing(cid, 300_000)
        .unwrap_err();
    assert!(!matches!(
        error,
        Error::MaintenanceRequired | Error::RecoveryRequired
    ));
    assert!(!scope.contains(&cid, 300_000, 0).unwrap());
    assert!(
        !f.store
            .pin_scope_shard_path(&scope.core.scope, &hex::encode(cid))
            .unwrap()
            .exists()
    );
    let publication = scope.begin_publication(0).unwrap();
    let occupied = f
        .budget
        .reserve(
            (8 << 20) - INDEX_BYTES - 512 * 1024 + 1,
            MemoryClass::Ordinary,
        )
        .unwrap();
    assert_eq!(
        publication.commit_existing(absent, 1),
        Err(Error::Backpressure)
    );
    drop(occupied);
    assert!(!scope.contains(&absent, 1, 0).unwrap());
}

#[test]
fn manifest_failure_after_verified_pin_preserves_bytes_and_stops_owner() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let cid = hex::decode(f.store.put_bytes(DATA).unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let old = scope.core.lease_path.with_extension("backup");
    std::fs::rename(&scope.core.lease_path, &old).unwrap();
    std::fs::create_dir(&scope.core.lease_path).unwrap();
    assert!(
        scope
            .begin_publication(0)
            .unwrap()
            .commit_existing(cid, DATA.len() as u32)
            .is_err()
    );
    assert_eq!(
        scope.contains(&cid, DATA.len() as u32, 0),
        Err(Error::RecoveryRequired)
    );
    assert!(
        f.store
            .pin_scope_shard_path(&scope.core.scope, &hex::encode(cid))
            .unwrap()
            .exists()
    );
    f.alive();
    std::fs::remove_dir(&scope.core.lease_path).unwrap();
    std::fs::rename(old, &scope.core.lease_path).unwrap();
    assert_eq!(
        scope.prepare_existing_legacy(cid, DATA.len() as u32, 0),
        Err(Error::RecoveryRequired)
    );
}
