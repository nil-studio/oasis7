//! Private, bounded cache of verified immutable CAS members and owned pins.
#[derive(Debug, PartialEq, Eq)]
pub enum RetentionError {
    Backpressure,
    MissingBlob,
    Invalid,
    Storage(String),
}
use crate::LocalCasStore;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{collections::HashMap, sync::Mutex};
#[path = "verified_lease_store.rs"]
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
/// Data supplied by the sole Host after syncing LATEST_CHECKPOINT and its parent.
/// This is not an authorization token. Root digest is RootSetV1::digest().
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RetentionCheckpoint {
    pub commit_tick: u64,
    pub root_digest: [u8; 32],
}
pub struct VerifiedIndex {
    checkpoint: Mutex<RetentionCheckpoint>,
    budget: MemoryBudget,
    store: LocalCasStore,
    _owner: std::fs::File,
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
        checkpoint: RetentionCheckpoint,
    ) -> Result<Self, RetentionError> {
        let mut preparation = budget
            .reserve(PREPARATION_BYTES, MemoryClass::Recovery)
            .map_err(|_| RetentionError::Backpressure)?;
        let memory = preparation
            .split(INDEX_BYTES)
            .map_err(|_| RetentionError::Invalid)?;
        let scope = format!("orthogonal-verified-{}", hex::encode(world_wire_id));
        let lease_path = lease_store::path(store.root(), world_wire_id);
        std::fs::create_dir_all(store.root()).map_err(storage)?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let owner = options
            .open(lease_path.with_extension("owner"))
            .map_err(storage)?;
        owner.try_lock().map_err(|_| RetentionError::Backpressure)?;
        lease_store::cleanup_pending(&lease_path)?;
        let previous = match lease_store::load(&lease_path, MAX_VERIFIED_BLOBS)? {
            Some((previous, entries)) => {
                validate_checkpoint(previous, checkpoint)?;
                entries
            }
            None => Vec::new(),
        };
        let receipts: HashMap<_, _> = previous
            .iter()
            .map(|entry| (entry.cid, entry.byte_len))
            .collect();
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
                    return Err(RetentionError::Invalid);
                }
                old.expires_at_tick = merge_expiry(old.expires_at_tick, descriptor.expires_at_tick);
                continue;
            }
            if entries.len() == MAX_VERIFIED_BLOBS {
                return Err(RetentionError::Backpressure);
            }
            let cached = receipts.get(&descriptor.cid) == Some(&descriptor.byte_len)
                && cached_receipt_is_retained(&store, &scope, &descriptor)?;
            if !cached
                && (!store
                    .normalize_legacy_blob(&descriptor.cid, descriptor.byte_len)
                    .map_err(storage)?
                    || !store
                        .pin_verified_blob_if_present(&descriptor.cid, descriptor.byte_len, &scope)
                        .map_err(storage)?)
            {
                return Err(RetentionError::MissingBlob);
            }
            entries.insert(descriptor.cid, descriptor);
        }
        std::fs::create_dir_all(store.root()).map_err(storage)?;
        lease_store::save(&lease_path, checkpoint, entries.values())?;
        cleanup_unlisted_pins(&store, &scope, &entries)?;
        Ok(Self {
            checkpoint: Mutex::new(checkpoint),
            budget: budget.clone(),
            store,
            _owner: owner,
            scope,
            lease_path,
            entries: Mutex::new(entries),
            failed: AtomicBool::new(false),
            _memory: memory,
        })
    }
    /// No payload read or hash on a verified, retained generation hit.
    pub fn contains(
        &self,
        cid: &[u8; 32],
        byte_len: u32,
        tick: u64,
    ) -> Result<bool, RetentionError> {
        let entries = self.entries.lock().map_err(|_| RetentionError::Invalid)?;
        self.ensure_healthy()?;
        Ok(entries.get(cid).is_some_and(|entry| {
            entry.byte_len == byte_len && entry.expires_at_tick.is_none_or(|expiry| tick <= expiry)
        }))
    }
    pub fn has_capacity(&self) -> Result<bool, RetentionError> {
        self.ensure_healthy()?;
        Ok(self
            .entries
            .lock()
            .map_err(|_| RetentionError::Invalid)?
            .len()
            < MAX_VERIFIED_BLOBS)
    }
    /// Only this owner supplies the private pin scope. The CAS returns an
    /// unforgeable receipt only after the actual writer's CID and length pass.
    pub fn publish(
        &self,
        writer: &mut crate::bao_stream::BaoVerifiedStreamWriter,
        tick: u64,
    ) -> Result<(), RetentionError> {
        let expires_at_tick = tick.checked_add(600).ok_or(RetentionError::Invalid)?;
        // Invalid/incomplete client streams have not touched retention state
        // and must not poison the shared gateway owner.
        writer.finish().map_err(|_| RetentionError::Invalid)?;
        let mut entries = self.entries.lock().map_err(|_| RetentionError::Invalid)?;
        self.ensure_healthy()?;
        // The writer reveals its CID only through the verified publication
        // receipt. Reserve room before publication; a full table fails closed.
        if entries.len() == MAX_VERIFIED_BLOBS {
            return Err(RetentionError::Backpressure);
        }
        let receipt = writer.publish(&self.store, &self.scope).map_err(|error| {
            // CAS may have persisted a pin before publication/cleanup failed.
            // Stop this owner rather than accumulating untracked failed pins.
            self.failed.store(true, Ordering::Release);
            storage(error)
        })?;
        if !receipt.belongs_to(&self.store, &self.scope) {
            return Err(RetentionError::Invalid);
        }
        let mut descriptor = BlobDescriptor {
            cid: receipt.cid(),
            byte_len: receipt.byte_len(),
            expires_at_tick: Some(expires_at_tick),
        };
        if let Some(old) = entries.get(&descriptor.cid) {
            if old.byte_len != descriptor.byte_len {
                return Err(RetentionError::Invalid);
            }
            descriptor.expires_at_tick =
                merge_expiry(old.expires_at_tick, descriptor.expires_at_tick);
        }
        entries.insert(descriptor.cid, descriptor);
        self.persist(&entries)?;
        Ok(())
    }
    /// Run from bounded host maintenance, not by scanning on every admission.
    pub fn expire(&self, tick: u64) -> Result<usize, RetentionError> {
        let mut entries = self.entries.lock().map_err(|_| RetentionError::Invalid)?;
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
            .map_err(|_| RetainedCommitError::Index(RetentionError::Invalid))?;
        self.ensure_healthy().map_err(RetainedCommitError::Index)?;
        for reference in refs.iter() {
            if !entries.get(&reference.cid).is_some_and(|entry| {
                entry.byte_len == reference.byte_len
                    && entry.expires_at_tick.is_none_or(|expiry| tick <= expiry)
            }) {
                return Err(RetainedCommitError::Index(RetentionError::MissingBlob));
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
    /// Host supplies the full retained roots only after syncing its checkpoint
    /// carrier and parent. Same tick/root is idempotent; rollback/forks reject.
    /// This data API cannot prove that the caller holds checkpoint authority.
    pub fn reconcile(
        &self,
        checkpoint: RetentionCheckpoint,
        references: impl IntoIterator<Item = BlobDescriptor>,
        current_tick: u64,
    ) -> Result<(), RetentionError> {
        let _workspace = self
            .budget
            .reserve(INDEX_BYTES, MemoryClass::Ordinary)
            .map_err(|_| RetentionError::Backpressure)?;
        let mut entries = self.entries.lock().map_err(|_| RetentionError::Invalid)?;
        self.ensure_healthy()?;
        let mut previous = self
            .checkpoint
            .lock()
            .map_err(|_| RetentionError::Invalid)?;
        validate_checkpoint(*previous, checkpoint)?;
        let mut retained = HashMap::with_capacity(MAX_VERIFIED_BLOBS);
        for reference in references {
            if retained.len() == MAX_VERIFIED_BLOBS {
                return Err(RetentionError::Backpressure);
            }
            if !entries
                .get(&reference.cid)
                .is_some_and(|old| old.byte_len == reference.byte_len)
            {
                return Err(RetentionError::MissingBlob);
            }
            retained.insert(
                reference.cid,
                BlobDescriptor {
                    expires_at_tick: None,
                    ..reference
                },
            );
        }
        for entry in entries.values() {
            if entry
                .expires_at_tick
                .is_some_and(|expiry| current_tick <= expiry)
            {
                retained.entry(entry.cid).or_insert(*entry);
            }
        }
        lease_store::save(&self.lease_path, checkpoint, retained.values()).inspect_err(|_| {
            self.failed.store(true, Ordering::Release);
        })?;
        for cid in entries.keys().filter(|cid| !retained.contains_key(*cid)) {
            self.remove_pin(cid)
                .inspect_err(|_| self.failed.store(true, Ordering::Release))?;
        }
        *entries = retained;
        *previous = checkpoint;
        Ok(())
    }
    fn remove_pin(&self, cid: &[u8; 32]) -> Result<(), RetentionError> {
        self.store
            .remove_pin_scope_shard(&self.scope, blake3::Hash::from(*cid).to_hex().as_ref())
            .map_err(storage)?;
        lease_store::sync_parent(
            &self
                .store
                .pin_scope_shard_path(&self.scope, blake3::Hash::from(*cid).to_hex().as_ref())
                .map_err(storage)?,
        )
    }
    fn ensure_healthy(&self) -> Result<(), RetentionError> {
        if self.failed.load(Ordering::Acquire) {
            return Err(RetentionError::Storage(
                "lease persistence requires recovery".into(),
            ));
        }
        Ok(())
    }
    fn persist(&self, entries: &HashMap<[u8; 32], BlobDescriptor>) -> Result<(), RetentionError> {
        lease_store::save(
            &self.lease_path,
            *self
                .checkpoint
                .lock()
                .map_err(|_| RetentionError::Invalid)?,
            entries.values(),
        )
        .inspect_err(|_| {
            // No subsequent AlreadyPresent ACK may hide a failed lease sync.
            self.failed.store(true, Ordering::Release);
        })
    }
}
#[derive(Debug)]
pub enum RetainedCommitError<E> {
    Index(RetentionError),
    Host(E),
}
// A failed manifest sync can leave one freshly published pin unknown to its
// previous receipt table. Stream this private scope with a hard count bound.
fn cleanup_unlisted_pins(
    store: &LocalCasStore,
    scope: &str,
    entries: &HashMap<[u8; 32], BlobDescriptor>,
) -> Result<(), RetentionError> {
    let directory = store.pin_scope_dir(scope).map_err(storage)?;
    let listing = match std::fs::read_dir(&directory) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(storage(error)),
    };
    for (count, entry) in listing.enumerate() {
        if count > MAX_VERIFIED_BLOBS {
            return Err(RetentionError::Backpressure);
        }
        let entry = entry.map_err(storage)?;
        if !entry.file_type().map_err(storage)?.is_file() {
            return Err(RetentionError::Invalid);
        }
        let name = entry.file_name();
        let hash = name
            .to_str()
            .and_then(|name| name.strip_suffix(".json"))
            .ok_or(RetentionError::Invalid)?;
        let cid: [u8; 32] = hex::decode(hash)
            .map_err(storage)?
            .try_into()
            .map_err(|_| RetentionError::Invalid)?;
        if !entries.contains_key(&cid) {
            store.remove_pin_scope_shard(scope, hash).map_err(storage)?;
        }
    }
    lease_store::sync_parent(&directory.join("unused"))
}
// Trust derives from the persisted verified receipt AND its owned durable pin,
// under immutable CAS producer semantics; filesystem metadata alone never grants it.
fn cached_receipt_is_retained(
    store: &LocalCasStore,
    scope: &str,
    descriptor: &BlobDescriptor,
) -> Result<bool, RetentionError> {
    use std::io::Read;
    let _guard = store.acquire_retention_guard().map_err(storage)?;
    let hash = blake3::Hash::from(descriptor.cid).to_hex();
    let pin = store
        .pin_scope_shard_path(scope, hash.as_ref())
        .map_err(storage)?;
    let Some(file) = crate::store::open_existing_blob(&pin).map_err(storage)? else {
        return Ok(false);
    };
    let mut bytes = Vec::new();
    file.take(257).read_to_end(&mut bytes).map_err(storage)?;
    if bytes.len() > 256 {
        return Err(RetentionError::Invalid);
    }
    let pins: crate::PinFile = serde_json::from_slice(&bytes).map_err(storage)?;
    if pins.pins.len() != 1 || !pins.pins.contains(hash.as_str()) {
        return Err(RetentionError::Invalid);
    }
    Ok(
        crate::store::open_existing_blob(&store.blob_path(hash.as_ref()).map_err(storage)?)
            .map_err(storage)?
            .is_some(),
    )
}
fn validate_checkpoint(
    old: RetentionCheckpoint,
    new: RetentionCheckpoint,
) -> Result<(), RetentionError> {
    if new.commit_tick < old.commit_tick
        || (new.commit_tick == old.commit_tick && new.root_digest != old.root_digest)
    {
        return Err(RetentionError::Invalid);
    }
    Ok(())
}
fn merge_expiry(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.max(right)),
        _ => None,
    }
}
fn storage(error: impl std::fmt::Debug) -> RetentionError {
    RetentionError::Storage(format!("{error:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BlobStore;
    fn prepare(
        store: LocalCasStore,
        budget: &MemoryBudget,
        descriptors: impl IntoIterator<Item = BlobDescriptor>,
        tick: u64,
    ) -> VerifiedIndex {
        VerifiedIndex::prepare(
            store,
            budget,
            [2; 16],
            descriptors,
            tick,
            RetentionCheckpoint::default(),
        )
        .unwrap()
    }

    #[test]
    fn restart_restores_staging_and_unknown_synced_retention_before_gc() {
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
        let index = prepare(store.clone(), &budget, [descriptor], 0);
        drop(index);
        let index = prepare(store.clone(), &budget, [], 9);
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
                use std::io::Write;
                let mut durable = std::fs::File::create(root.join("durable-intent")).unwrap();
                durable.write_all(&cid).unwrap();
                durable.sync_all().unwrap();
                Err::<(), _>("receipt failed after WAL sync")
            }),
            Err(RetainedCommitError::Host("receipt failed after WAL sync"))
        ));
        assert_eq!(index.expire(100).unwrap(), 0);
        store.prune_orphan_blobs().unwrap();
        assert_eq!(store.get_verified(&hash).unwrap(), bytes);
        assert_eq!(std::fs::read(root.join("durable-intent")).unwrap(), cid);
        // The real CommandWal/Host receipt integration stays with the runtime
        // consumer; this library proves pins survive an unknown synced result.
        index
            .with_verified_refs(&refs, 100, || Ok::<_, ()>(()))
            .unwrap();
        assert_eq!(index.expire(100).unwrap(), 0);
        drop(index);
        let index = prepare(
            store.clone(),
            &budget,
            [BlobDescriptor {
                expires_at_tick: None,
                ..descriptor
            }],
            100,
        );
        store.prune_orphan_blobs().unwrap();
        assert_eq!(store.get_verified(&hash).unwrap(), bytes);
        drop(index);
        // A subsequent authoritative recovery with no WAL/checkpoint reference
        // retires the old private scope, rather than leaking a permanent pin.
        let index = prepare(store.clone(), &budget, [], 1000);
        store.prune_orphan_blobs().unwrap();
        assert!(!store.has(&hash).unwrap());
        drop(index);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lease_sync_failure_prevents_later_presence_ack() {
        let root =
            std::env::temp_dir().join(format!("o7-index-sync-failure-{}", std::process::id()));
        let index = prepare(
            LocalCasStore::new(&root),
            &MemoryBudget::new(PREPARATION_BYTES, 0).unwrap(),
            [],
            0,
        );
        std::fs::remove_file(&index.lease_path).unwrap();
        std::fs::create_dir(&index.lease_path).unwrap();
        assert!(index.expire(0).is_err());
        assert!(matches!(
            index.contains(&[0; 32], 1, 0),
            Err(RetentionError::Storage(_))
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
        let index = prepare(
            store.clone(),
            &MemoryBudget::new(PREPARATION_BYTES, 0).unwrap(),
            [
                descriptor,
                BlobDescriptor {
                    expires_at_tick: None,
                    ..descriptor
                },
                descriptor,
            ],
            0,
        );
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
        let mut index = prepare(
            store.clone(),
            &MemoryBudget::new(PREPARATION_BYTES, 0).unwrap(),
            [descriptor],
            0,
        );
        let blocked = root.join("blocked-manifest");
        std::fs::create_dir(&blocked).unwrap();
        index.lease_path = blocked;
        assert!(index.expire(0).is_err());
        assert!(matches!(
            index.contains(&cid, 28, 0),
            Err(RetentionError::Storage(_))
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
        let index = prepare(
            LocalCasStore::new(&root),
            &MemoryBudget::new(PREPARATION_BYTES, 0).unwrap(),
            [],
            0,
        );
        let mut writer = crate::bao_stream::BaoVerifiedStreamWriter::new(
            root.join("incomplete"),
            [0; 32],
            [0; 32],
            1,
        )
        .unwrap();
        assert!(matches!(
            index.publish(&mut writer, 0),
            Err(RetentionError::Invalid)
        ));
        assert_eq!(index.contains(&[0; 32], 1, 0), Ok(false));
        assert!(index.has_capacity().unwrap());
        drop(writer);
        drop(index);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn checkpoint_retirement_is_monotonic_and_owner_is_exclusive() {
        if !cfg!(unix) {
            return;
        }
        let root = std::env::temp_dir().join(format!("o7-index-checkpoint-{}", std::process::id()));
        let store = LocalCasStore::new(&root);
        let hash = store.put_bytes(b"checkpoint-owned").unwrap();
        let descriptor = BlobDescriptor {
            cid: hex::decode(&hash).unwrap().try_into().unwrap(),
            byte_len: 16,
            expires_at_tick: None,
        };
        let budget = MemoryBudget::new(PREPARATION_BYTES, 0).unwrap();
        let index = prepare(store.clone(), &budget, [descriptor], 0);
        assert!(cached_receipt_is_retained(&store, &index.scope, &descriptor).unwrap());
        assert!(matches!(
            VerifiedIndex::prepare(
                store.clone(),
                &MemoryBudget::new(PREPARATION_BYTES, 0).unwrap(),
                [2; 16],
                [],
                0,
                RetentionCheckpoint::default()
            ),
            Err(RetentionError::Backpressure)
        ));
        let checkpoint = RetentionCheckpoint {
            commit_tick: 1,
            root_digest: [1; 32],
        };
        index.reconcile(checkpoint, [descriptor], 1).unwrap();
        assert!(
            index
                .reconcile(RetentionCheckpoint::default(), [], 1)
                .is_err()
        );
        assert!(
            index
                .reconcile(
                    RetentionCheckpoint {
                        root_digest: [2; 32],
                        ..checkpoint
                    },
                    [],
                    1
                )
                .is_err()
        );
        store.prune_orphan_blobs().unwrap();
        assert_eq!(store.get_verified(&hash).unwrap(), b"checkpoint-owned");
        drop(index);
        assert!(
            VerifiedIndex::prepare(
                store.clone(),
                &budget,
                [2; 16],
                [],
                1,
                RetentionCheckpoint::default()
            )
            .is_err()
        );
        let index =
            VerifiedIndex::prepare(store.clone(), &budget, [2; 16], [descriptor], 1, checkpoint)
                .unwrap();
        index
            .reconcile(
                RetentionCheckpoint {
                    commit_tick: 2,
                    root_digest: [2; 32],
                },
                [],
                2,
            )
            .unwrap();
        store.prune_orphan_blobs().unwrap();
        assert!(!store.has(&hash).unwrap());
        drop(index);
        assert_eq!(budget.used(), 0);
        std::fs::remove_dir_all(root).unwrap();
    }
}
