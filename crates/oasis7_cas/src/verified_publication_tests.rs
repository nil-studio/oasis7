use super::*;
use crate::{
    BlobStore,
    bao_stream::{BaoVerifiedStreamWriter, leaf_hash},
};
use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
pub(super) const WORLD: [u8; 16] = [2; 16];
pub(super) const DATA: &[u8] = b"original";
pub(super) struct Fixture {
    pub(super) store: LocalCasStore,
    pub(super) budget: MemoryBudget,
}
impl Fixture {
    pub(super) fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self {
            store: LocalCasStore::new(std::env::temp_dir().join(format!(
                "o7-publish-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ))),
            budget: MemoryBudget::new(8 << 20, 0).unwrap(),
        }
    }
    pub(super) fn create(&self) -> Result<VerifiedAssetScope> {
        VerifiedAssetScope::create_new(self.store.clone(), &self.budget, WORLD)
    }
    pub(super) fn writer(&self) -> BaoVerifiedStreamWriter {
        BaoVerifiedStreamWriter::new(
            self.store.root().join("upload"),
            *blake3::hash(DATA).as_bytes(),
            leaf_hash(0, DATA),
            DATA.len() as u64,
        )
        .unwrap()
    }
    pub(super) fn publish(&self, scope: &VerifiedAssetScope, tick: u64) {
        let mut writer = self.writer();
        writer.push_chunk(DATA, &[]).unwrap();
        let mut permit = scope.begin_publication(tick).unwrap();
        let phase = permit.ordinary_phase().unwrap();
        let receipt = permit.publish_verified(&phase, &mut writer).unwrap();
        permit.commit(receipt).unwrap();
    }
    pub(super) fn refs(&self) -> BlobRefList {
        let mut refs = BlobRefList::default();
        refs.push(BlobRef {
            cid: *blake3::hash(DATA).as_bytes(),
            byte_len: DATA.len() as u32,
            kind: BlobKind::Blueprint,
        })
        .unwrap();
        refs
    }
    pub(super) fn alive(&self) {
        self.store.prune_orphan_blobs().unwrap();
        assert_eq!(
            self.store
                .get_verified(&blake3::hash(DATA).to_hex())
                .unwrap(),
            DATA
        );
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.store.root().exists() {
            std::fs::remove_dir_all(self.store.root()).unwrap();
        }
    }
}
#[test]
fn publication_is_durable_before_ack_and_io_leases_block_gc_retirement() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    f.publish(&scope, 10);
    f.publish(&scope, 0); // A duplicate upload cannot shorten an existing TTL.
    let bytes = std::fs::read(&scope.core.lease_path).unwrap();
    assert_eq!(&bytes[..8], b"O7LEASE2");
    assert_eq!(bytes.len(), 88 + 48);
    assert_eq!(u64::from_le_bytes(bytes[124..132].try_into().unwrap()), 610);
    let mut hash = blake3::Hasher::new();
    hash.update(&bytes[..56]);
    hash.update(&bytes[88..]);
    assert_eq!(hash.finalize().as_bytes(), &bytes[56..88]);
    let refs = f.refs();
    assert!(
        !scope
            .contains(&refs.iter().next().unwrap().cid, 9, 0)
            .unwrap()
    );
    let mut wrong = refs.clone();
    wrong
        .push(BlobRef {
            cid: *blake3::hash(DATA).as_bytes(),
            byte_len: 9,
            kind: BlobKind::Blueprint,
        })
        .unwrap();
    assert!(matches!(
        scope.lease_assets(&wrong, 0),
        Err(Error::MissingBlob)
    ));
    let first = scope.lease_assets(&refs, 610).unwrap();
    let second = scope.lease_assets(&refs, 610).unwrap();
    assert_eq!(first.references(), &refs);
    assert!(f.budget.used() > INDEX_BYTES);
    assert!(matches!(scope.expire(611), Err(Error::Backpressure)));
    f.alive(); // Real data IO and GC run while both leases are alive.
    drop(first);
    assert!(matches!(scope.expire(611), Err(Error::Backpressure)));
    drop(second);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    assert_eq!(scope.expire(610).unwrap(), 0);
    assert_eq!(scope.expire(611).unwrap(), 1);
    f.store.prune_orphan_blobs().unwrap();
    assert!(!f.store.has(&blake3::hash(DATA).to_hex()).unwrap());
    drop(scope);
    assert_eq!(f.budget.used(), 0);
    assert!(matches!(f.create(), Err(Error::RecoveryRequired)));
}
#[test]
fn every_existing_carrier_requires_recovery_without_repair_or_removal() {
    for mode in 0..5 {
        let f = Fixture::new();
        std::fs::create_dir_all(f.store.root()).unwrap();
        let manifest = lease_store::path(f.store.root(), WORLD);
        let path = match mode {
            0 => manifest.with_extension("owner"),
            1 => manifest.clone(),
            2 => manifest.with_extension("pending"),
            _ => f
                .store
                .pin_scope_dir(&format!("orthogonal-verified-{}", hex::encode(WORLD)))
                .unwrap(),
        };
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        if mode == 3 {
            std::fs::create_dir(&path).unwrap();
        } else if mode == 4 {
            if cfg!(unix) {
                assert!(
                    std::process::Command::new("ln")
                        .arg("-s")
                        .arg("missing")
                        .arg(&path)
                        .status()
                        .unwrap()
                        .success()
                );
            } else {
                std::fs::write(&path, b"not a scope directory").unwrap();
            }
        } else {
            std::fs::write(&path, b"existing evidence").unwrap();
        }
        assert!(matches!(f.create(), Err(Error::RecoveryRequired)));
        assert!(std::fs::symlink_metadata(&path).is_ok());
        if mode < 3 {
            assert_eq!(std::fs::read(&path).unwrap(), b"existing evidence");
        }
        assert_eq!(f.budget.used(), 0);
    }
}
#[test]
fn initial_write_failures_leave_an_owner_marker_and_never_recreate_a_world() {
    for mode in 0..4 {
        let f = Fixture::new();
        let result =
            VerifiedAssetScope::create_with(f.store.clone(), &f.budget, WORLD, |path, entries| {
                match mode {
                    0 => return Err(storage("before manifest write")),
                    1 => std::fs::write(path.with_extension("pending"), b"partial").unwrap(),
                    2 => std::fs::create_dir(path).unwrap(),
                    _ => {
                        lease_store::save(path, entries)?;
                        return Err(storage("after durable manifest"));
                    }
                }
                lease_store::save(path, entries)
            });
        assert_verified_publication_err(result, "result");
        let owner = lease_store::path(f.store.root(), WORLD).with_extension("owner");
        assert!(owner.is_file());
        assert!(matches!(f.create(), Err(Error::RecoveryRequired)));
        assert_eq!(f.budget.used(), 0);
    }
}
#[test]
fn invalid_upload_is_retryable_but_unknown_publication_and_manifest_io_poison() {
    for mode in 0..4 {
        let f = Fixture::new();
        let scope = f.create().unwrap();
        f.publish(&scope, 0);
        let mut writer = f.writer();
        let permit = scope.begin_publication(0).unwrap();
        assert_verified_publication_err(writer.finish(), "writer.finish()");
        drop(permit);
        drop(writer);
        assert!(
            scope
                .contains(&f.refs().iter().next().unwrap().cid, 8, 0)
                .unwrap()
        );
        let mut permit = scope.begin_publication(0).unwrap();
        if mode == 0 {
            permit.scope();
            drop(permit);
        } else {
            let mut writer = f.writer();
            writer.push_chunk(DATA, &[]).unwrap();
            let phase = permit.ordinary_phase().unwrap();
            let receipt = permit.publish_verified(&phase, &mut writer).unwrap();
            if mode == 1 {
                std::fs::create_dir(scope.core.lease_path.with_extension("pending")).unwrap();
            } else if mode == 2 {
                std::fs::remove_file(&scope.core.lease_path).unwrap();
                std::fs::create_dir(&scope.core.lease_path).unwrap();
            } else {
                drop(permit);
                assert_verified_publication_err(scope.expire(1000), "scope.expire(1000)");
                f.alive();
                continue;
            }
            assert_verified_publication_err(permit.commit(receipt), "permit.commit(receipt)");
        }
        assert_verified_publication_err(scope.expire(1000), "scope.expire(1000)");
        f.alive();
    }
}
#[test]
fn parent_ordinary_budget_and_both_admission_capacities_are_enforced() {
    let f = Fixture::new();
    let budget = MemoryBudget::new(32 << 20, 30 << 20).unwrap();
    let held = budget.reserve(512 << 10, MemoryClass::Ordinary).unwrap();
    assert!(matches!(
        VerifiedAssetScope::create_new(f.store.clone(), &budget, WORLD),
        Err(Error::Backpressure)
    ));
    assert!(!f.store.root().exists());
    drop(held);
    let scope = f.create().unwrap();
    f.publish(&scope, 0);
    assert!(matches!(
        scope.begin_publication(u64::MAX),
        Err(Error::Invalid)
    ));
    let publications: Vec<_> = (0..MAX_PUBLICATIONS)
        .map(|_| scope.begin_publication(0).unwrap())
        .collect();
    assert!(matches!(
        scope.begin_publication(0),
        Err(Error::Backpressure)
    ));
    drop(publications);
    let refs = f.refs();
    let leases: Vec<_> = (0..MAX_ASSET_LEASES)
        .map(|_| scope.lease_assets(&refs, 0).unwrap())
        .collect();
    assert!(matches!(
        scope.lease_assets(&refs, 0),
        Err(Error::Backpressure)
    ));
    drop(leases);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    let mut state = scope.lock().unwrap();
    for n in 0..MAX_VERIFIED_BLOBS - 1 {
        let mut cid = [0; 32];
        cid[..8].copy_from_slice(&(n as u64).to_le_bytes());
        state.entries.insert(
            cid,
            BlobDescriptor {
                cid,
                byte_len: 1,
                expiry: Some(1),
            },
        );
    }
    drop(state);
    assert!(matches!(
        scope.begin_publication(0),
        Err(Error::Backpressure)
    ));
}
#[test]
fn wrong_receipt_and_explicit_unknown_commit_cannot_release_pins() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    f.publish(&scope, 0);
    let foreign = VerifiedAssetScope::create_new(f.store.clone(), &f.budget, [3; 16]).unwrap();
    let mut writer = f.writer();
    writer.push_chunk(DATA, &[]).unwrap();
    let mut permit = scope.begin_publication(0).unwrap();
    permit.scope();
    let mut foreign_publication = foreign.begin_publication(0).unwrap();
    let foreign_phase = foreign_publication.ordinary_phase().unwrap();
    let receipt = foreign_publication
        .publish_verified(&foreign_phase, &mut writer)
        .unwrap();
    drop(foreign_publication);
    drop(foreign_phase);
    assert_verified_publication_err(permit.commit(receipt), "permit.commit(receipt)");
    assert_verified_publication_err(scope.expire(1000), "scope.expire(1000)");
    f.alive();
    drop(scope);
    drop(foreign);
    let f = Fixture::new();
    let scope = f.create().unwrap();
    f.publish(&scope, 0);
    let lease = scope.lease_assets(&f.refs(), 0).unwrap();
    lease.require_recovery();
    drop(lease);
    assert_verified_publication_err(scope.expire(1000), "scope.expire(1000)");
    f.alive();
}
#[test]
fn waiting_reader_rechecks_health_after_storage_failure() {
    let f = Fixture::new();
    let scope = std::sync::Arc::new(f.create().unwrap());
    let (ready, waiting) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let other = scope.clone();
    let task = std::thread::spawn(move || {
        assert_verified_publication_err(
            other.lock_observed(|| {
                ready.send(()).unwrap();
                resume.recv().unwrap();
            }),
            "waiting reader lock_observed",
        );
    });
    waiting.recv().unwrap();
    scope.require_recovery();
    release.send(()).unwrap();
    task.join().unwrap();
}

#[allow(dead_code)]
fn assert_verified_publication_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected CAS verified publication rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
