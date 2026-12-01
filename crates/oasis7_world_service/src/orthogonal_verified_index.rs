//! Private, bounded cache of verified immutable CAS members and owned pins.
use super::orthogonal_gateway::GatewayError;
use oasis7_cas::LocalCasStore;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{collections::HashMap, sync::Mutex};
#[path = "orthogonal_lease_store.rs"]
mod lease_store;
pub const MAX_VERIFIED_BLOBS: usize = 8192;
pub const INDEX_BYTES: usize = 2 * 1024 * 1024;
pub const PREPARATION_BYTES: usize = 16 * 1024 * 1024;
#[derive(Clone, Copy)]
pub struct BlobDescriptor {
    pub cid: [u8; 32],
    pub byte_len: u32,
    pub expires_at_tick: Option<u64>,
}
pub struct VerifiedIndex {
    store: LocalCasStore,
    // Never exposed by the HTTP API; only this owner retires these shards.
    scope: String,
    lease_path: std::path::PathBuf,
    entries: Mutex<HashMap<[u8; 32], BlobDescriptor>>,
    failed: AtomicBool,
    _memory: MemoryReservation,
}
impl VerifiedIndex {
    /// The sole world writer must hold its process lock and restore WAL pins
    /// before this serial preparation. The iterator must stream descriptors;
    /// caller-owned whole-object buffers are not part of this reservation.
    pub fn prepare(
        store: LocalCasStore,
        budget: &MemoryBudget,
        world_wire_id: [u8; 16],
        descriptors: impl IntoIterator<Item = BlobDescriptor>,
        current_tick: u64,
    ) -> Result<Self, GatewayError> {
        let mut preparation = budget
            .reserve(PREPARATION_BYTES, MemoryClass::Recovery)
            .map_err(|_| GatewayError::Backpressure)?;
        let memory = preparation
            .split(INDEX_BYTES)
            .map_err(|_| GatewayError::Invalid)?;
        let scope = format!("orthogonal-verified-{}", hex::encode(world_wire_id));
        let lease_path = lease_store::path(store.root(), world_wire_id);
        let previous = lease_store::load(&lease_path, MAX_VERIFIED_BLOBS)?;
        let mut entries = HashMap::with_capacity(MAX_VERIFIED_BLOBS);
        // WAL/checkpoint roots, rather than an old local manifest, authorize
        // permanent retention after restart.
        for descriptor in descriptors.into_iter().chain(
            previous
                .iter()
                .copied()
                .filter(|d| d.expires_at_tick.is_some()),
        ) {
            if descriptor
                .expires_at_tick
                .is_some_and(|expiry| current_tick > expiry)
            {
                continue;
            }
            if let Some(old) = entries.get_mut(&descriptor.cid) {
                let old: &mut BlobDescriptor = old;
                if old.byte_len != descriptor.byte_len {
                    return Err(GatewayError::Invalid);
                }
                old.expires_at_tick = merge_expiry(old.expires_at_tick, descriptor.expires_at_tick);
                continue;
            }
            if entries.len() == MAX_VERIFIED_BLOBS {
                return Err(GatewayError::Backpressure);
            }
            if !store
                .normalize_legacy_blob(&descriptor.cid, descriptor.byte_len)
                .map_err(storage)?
                || !store
                    .pin_verified_blob_if_present(&descriptor.cid, descriptor.byte_len, &scope)
                    .map_err(storage)?
            {
                return Err(GatewayError::MissingBlob);
            }
            entries.insert(descriptor.cid, descriptor);
        }
        std::fs::create_dir_all(store.root()).map_err(storage)?;
        lease_store::save(&lease_path, entries.values())?;
        for old in previous {
            if !entries.contains_key(&old.cid) {
                store
                    .remove_pin_scope_shard(&scope, &hex::encode(old.cid))
                    .map_err(storage)?;
            }
        }
        Ok(Self {
            store,
            scope,
            lease_path,
            entries: Mutex::new(entries),
            failed: AtomicBool::new(false),
            _memory: memory,
        })
    }
    /// No payload read or hash on a verified, retained generation hit.
    pub fn contains(&self, cid: &[u8; 32], byte_len: u32, tick: u64) -> Result<bool, GatewayError> {
        let entries = self.entries.lock().map_err(|_| GatewayError::Invalid)?;
        self.ensure_healthy()?;
        Ok(entries.get(cid).is_some_and(|entry| {
            entry.byte_len == byte_len && entry.expires_at_tick.is_none_or(|expiry| tick <= expiry)
        }))
    }
    pub fn has_capacity(&self) -> Result<bool, GatewayError> {
        self.ensure_healthy()?;
        Ok(self
            .entries
            .lock()
            .map_err(|_| GatewayError::Invalid)?
            .len()
            < MAX_VERIFIED_BLOBS)
    }
    /// Only this owner supplies the private pin scope. The CAS returns an
    /// unforgeable receipt only after the actual writer's CID and length pass.
    pub fn publish(
        &self,
        writer: &mut oasis7_cas::bao_stream::BaoVerifiedStreamWriter,
        tick: u64,
    ) -> Result<(), GatewayError> {
        let expires_at_tick = tick.checked_add(600).ok_or(GatewayError::Invalid)?;
        // Invalid/incomplete client streams have not touched retention state
        // and must not poison the shared gateway owner.
        writer.finish().map_err(|_| GatewayError::Invalid)?;
        let mut entries = self.entries.lock().map_err(|_| GatewayError::Invalid)?;
        self.ensure_healthy()?;
        // The writer reveals its CID only through the verified publication
        // receipt. Reserve room before publication; a full table fails closed.
        if entries.len() == MAX_VERIFIED_BLOBS {
            return Err(GatewayError::Backpressure);
        }
        let receipt = writer.publish(&self.store, &self.scope).map_err(|error| {
            // CAS may have persisted a pin before publication/cleanup failed.
            // Stop this owner rather than accumulating untracked failed pins.
            self.failed.store(true, Ordering::Release);
            storage(error)
        })?;
        if !receipt.belongs_to(&self.store, &self.scope) {
            return Err(GatewayError::Invalid);
        }
        let mut descriptor = BlobDescriptor {
            cid: receipt.cid(),
            byte_len: receipt.byte_len(),
            expires_at_tick: Some(expires_at_tick),
        };
        if let Some(old) = entries.get(&descriptor.cid) {
            if old.byte_len != descriptor.byte_len {
                return Err(GatewayError::Invalid);
            }
            descriptor.expires_at_tick =
                merge_expiry(old.expires_at_tick, descriptor.expires_at_tick);
        }
        entries.insert(descriptor.cid, descriptor);
        self.persist(&entries)?;
        Ok(())
    }
    /// Run from bounded host maintenance, not by scanning on every admission.
    pub fn expire(&self, tick: u64) -> Result<usize, GatewayError> {
        let mut entries = self.entries.lock().map_err(|_| GatewayError::Invalid)?;
        self.ensure_healthy()?;
        let expired: Vec<_> = entries
            .values()
            .filter(|entry| entry.expires_at_tick.is_some_and(|expiry| tick > expiry))
            .map(|entry| entry.cid)
            .collect();
        for cid in &expired {
            self.store
                .remove_pin_scope_shard(&self.scope, &hex::encode(cid))
                .map_err(storage)?;
            entries.remove(cid);
        }
        self.persist(&entries)?;
        Ok(expired.len())
    }
    /// The caller validates the actual durable Host slot inside this closure.
    /// Retention stays locked throughout the WAL sync; startup restores WAL
    /// references before expiring any staging lease.
    pub fn with_verified_refs<T, E>(
        &self,
        refs: &oasis7_proto::orthogonal_intent::BlobRefList,
        tick: u64,
        commit: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, RetainedCommitError<E>> {
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| RetainedCommitError::Index(GatewayError::Invalid))?;
        self.ensure_healthy().map_err(RetainedCommitError::Index)?;
        for reference in refs.iter() {
            if !entries.get(&reference.cid).is_some_and(|entry| {
                entry.byte_len == reference.byte_len
                    && entry.expires_at_tick.is_none_or(|expiry| tick <= expiry)
            }) {
                return Err(RetainedCommitError::Index(GatewayError::MissingBlob));
            }
        }
        for reference in refs.iter() {
            entries.get_mut(&reference.cid).unwrap().expires_at_tick = None;
        }
        // An error may occur after WAL sync but before its receipt is returned.
        // Keep uncertain commits pinned for this process too; only recovery or
        // an authoritative checkpoint reconciliation can retire them safely.
        let result = commit().map_err(RetainedCommitError::Host)?;
        // The synced WAL owns this upgrade. Recovered WAL references override
        // staging TTLs in prepare(), without scanning this index per intent.
        Ok(result)
    }
    fn ensure_healthy(&self) -> Result<(), GatewayError> {
        if self.failed.load(Ordering::Acquire) {
            return Err(GatewayError::Storage(
                "lease persistence requires recovery".into(),
            ));
        }
        Ok(())
    }
    fn persist(&self, entries: &HashMap<[u8; 32], BlobDescriptor>) -> Result<(), GatewayError> {
        lease_store::save(&self.lease_path, entries.values()).inspect_err(|_| {
            // No subsequent AlreadyPresent ACK may hide a failed lease sync.
            self.failed.store(true, Ordering::Release);
        })
    }
}
#[derive(Debug)]
pub enum RetainedCommitError<E> {
    Index(GatewayError),
    Host(E),
}
fn merge_expiry(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.max(right)),
        _ => None,
    }
}
fn storage(error: impl std::fmt::Debug) -> GatewayError {
    GatewayError::Storage(format!("{error:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_cas::BlobStore;

    #[test]
    fn restart_restores_staging_then_wal_retention_before_expiry_and_real_gc() {
        if !cfg!(unix) {
            return;
        }
        use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef, BlobRefList};
        let root = std::env::temp_dir().join(format!("o7-index-restart-{}", std::process::id()));
        let store = LocalCasStore::new(&root);
        let bytes = b"original pending object";
        let hash = store.put_bytes(bytes).unwrap();
        let cid = hex::decode(&hash).unwrap().try_into().unwrap();
        let descriptor = BlobDescriptor {
            cid,
            byte_len: bytes.len() as u32,
            expires_at_tick: Some(10),
        };
        let budget = MemoryBudget::new(PREPARATION_BYTES, 0).unwrap();
        let index =
            VerifiedIndex::prepare(store.clone(), &budget, [2; 16], [descriptor], 0).unwrap();
        drop(index);
        let index = VerifiedIndex::prepare(store.clone(), &budget, [2; 16], [], 9).unwrap();
        assert!(index.contains(&cid, bytes.len() as u32, 9).unwrap());
        let mut refs = BlobRefList::default();
        refs.push(BlobRef {
            cid,
            byte_len: bytes.len() as u32,
            kind: BlobKind::Blueprint,
        })
        .unwrap();
        assert!(matches!(
            index.with_verified_refs(&refs, 9, || {
                use oasis7_runtime::stage_s1::command_wal::{CommandWal, WalFrame};
                let mut wal = CommandWal::create(&root.join("wal"), 0, 0).unwrap();
                wal.commit(&WalFrame {
                    epoch: 1,
                    tick: 1,
                    payload: cid.to_vec(),
                })
                .unwrap();
                Err::<(), _>("receipt failed after WAL sync")
            }),
            Err(RetainedCommitError::Host("receipt failed after WAL sync"))
        ));
        assert_eq!(index.expire(100).unwrap(), 0);
        store.prune_orphan_blobs().unwrap();
        assert_eq!(store.get_verified(&hash).unwrap(), bytes);
        let mut recovered = Vec::new();
        oasis7_runtime::stage_s1::command_wal::recover_segment(
            &root.join("wal/wal_00000000000000000000.seg"),
            true,
            1,
            0,
            |frame| {
                recovered.push(frame);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].payload, cid);
        // Host state/receipt slot validation remains a separate integration
        // obligation; this test proves actual WAL sync and pin error ordering.
        index
            .with_verified_refs(&refs, 100, || Ok::<_, ()>(()))
            .unwrap();
        assert_eq!(index.expire(100).unwrap(), 0);
        drop(index);
        let index = VerifiedIndex::prepare(
            store.clone(),
            &budget,
            [2; 16],
            [BlobDescriptor {
                expires_at_tick: None,
                ..descriptor
            }],
            100,
        )
        .unwrap();
        store.prune_orphan_blobs().unwrap();
        assert_eq!(store.get_verified(&hash).unwrap(), bytes);
        drop(index);
        // A subsequent authoritative recovery with no WAL/checkpoint reference
        // retires the old private scope, rather than leaking a permanent pin.
        let index = VerifiedIndex::prepare(store.clone(), &budget, [2; 16], [], 1000).unwrap();
        store.prune_orphan_blobs().unwrap();
        assert!(!store.has(&hash).unwrap());
        drop(index);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lease_sync_failure_prevents_later_presence_ack() {
        let root =
            std::env::temp_dir().join(format!("o7-index-sync-failure-{}", std::process::id()));
        let index = VerifiedIndex::prepare(
            LocalCasStore::new(&root),
            &MemoryBudget::new(PREPARATION_BYTES, 0).unwrap(),
            [3; 16],
            [],
            0,
        )
        .unwrap();
        std::fs::remove_file(&index.lease_path).unwrap();
        std::fs::create_dir(&index.lease_path).unwrap();
        assert!(index.expire(0).is_err());
        assert!(matches!(
            index.contains(&[0; 32], 1, 0),
            Err(GatewayError::Storage(_))
        ));
        drop(index);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn duplicate_descriptors_preserve_longest_retention_and_verified_length() {
        if !cfg!(unix) {
            return;
        }
        let root = std::env::temp_dir().join(format!("o7-index-retention-{}", std::process::id()));
        let store = LocalCasStore::new(&root);
        let bytes = b"retained original bytes";
        let hash = store.put_bytes(bytes).unwrap();
        let cid = hex::decode(&hash).unwrap().try_into().unwrap();
        let descriptor = BlobDescriptor {
            cid,
            byte_len: bytes.len() as u32,
            expires_at_tick: Some(10),
        };
        let index = VerifiedIndex::prepare(
            store.clone(),
            &MemoryBudget::new(PREPARATION_BYTES, 0).unwrap(),
            [1; 16],
            [
                descriptor,
                BlobDescriptor {
                    expires_at_tick: None,
                    ..descriptor
                },
                descriptor,
            ],
            0,
        )
        .unwrap();
        assert!(index.contains(&cid, bytes.len() as u32, 1000).unwrap());
        assert!(!index.contains(&cid, bytes.len() as u32 + 1, 0).unwrap());
        assert_eq!(index.expire(1000).unwrap(), 0);
        store.prune_orphan_blobs().unwrap();
        assert_eq!(store.get_verified(&hash).unwrap(), bytes);
        drop(index);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_manifest_publication_disables_future_hit_acknowledgements() {
        if !cfg!(unix) {
            return;
        }
        let root = std::env::temp_dir().join(format!("o7-index-failure-{}", std::process::id()));
        let store = LocalCasStore::new(&root);
        let hash = store.put_bytes(b"retained across sync failure").unwrap();
        let cid = hex::decode(&hash).unwrap().try_into().unwrap();
        let descriptor = BlobDescriptor {
            cid,
            byte_len: 28,
            expires_at_tick: Some(600),
        };
        let mut index = VerifiedIndex::prepare(
            store.clone(),
            &MemoryBudget::new(PREPARATION_BYTES, 0).unwrap(),
            [3; 16],
            [descriptor],
            0,
        )
        .unwrap();
        let blocked = root.join("blocked-manifest");
        std::fs::create_dir(&blocked).unwrap();
        index.lease_path = blocked;
        assert!(index.expire(0).is_err());
        assert!(matches!(
            index.contains(&cid, 28, 0),
            Err(GatewayError::Storage(_))
        ));
        store.prune_orphan_blobs().unwrap();
        assert_eq!(
            store.get_verified(&hash).unwrap(),
            b"retained across sync failure"
        );
        drop(index);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn incomplete_client_upload_does_not_disable_the_shared_index() {
        if !cfg!(unix) {
            return;
        }
        let root =
            std::env::temp_dir().join(format!("o7-index-invalid-upload-{}", std::process::id()));
        let index = VerifiedIndex::prepare(
            LocalCasStore::new(&root),
            &MemoryBudget::new(PREPARATION_BYTES, 0).unwrap(),
            [4; 16],
            [],
            0,
        )
        .unwrap();
        let mut writer = oasis7_cas::bao_stream::BaoVerifiedStreamWriter::new(
            root.join("incomplete"),
            [0; 32],
            [0; 32],
            1,
        )
        .unwrap();
        assert!(matches!(
            index.publish(&mut writer, 0),
            Err(GatewayError::Invalid)
        ));
        assert_eq!(index.contains(&[0; 32], 1, 0), Ok(false));
        assert!(index.has_capacity().unwrap());
        drop(writer);
        drop(index);
        std::fs::remove_dir_all(root).unwrap();
    }
}
