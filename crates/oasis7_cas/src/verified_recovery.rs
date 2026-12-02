//! Explicit recovery from a complete, already durable Host asset closure.
use super::*;
use std::collections::BTreeSet;
pub const PREPARATION_BYTES: usize = 14 * 1024 * 1024;
const MAX_RECOVERY_PINS: usize = 2 * MAX_VERIFIED_BLOBS + MAX_PUBLICATIONS;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetentionCheckpoint {
    pub commit_tick: u64,
    pub root_digest: [u8; 32],
}
/// Data supplied only after the actual Host checkpoint/WAL closure is verified.
/// Every live reference has expiry=None; absence of this proof is not an empty set.
pub struct Recovery<I> {
    pub checkpoint: RetentionCheckpoint,
    pub references: I,
}
fn checkpoint_order(old: Option<RetentionCheckpoint>, new: RetentionCheckpoint) -> Result<()> {
    if old.is_some_and(|old| {
        new.commit_tick < old.commit_tick
            || (new.commit_tick == old.commit_tick && new.root_digest != old.root_digest)
    }) {
        return Err(Error::Invalid);
    }
    Ok(())
}
fn insert(entries: &mut Entries, descriptor: BlobDescriptor) -> Result<()> {
    if let Some(old) = entries.get_mut(&descriptor.cid) {
        if old.byte_len != descriptor.byte_len {
            return Err(Error::Invalid);
        }
        old.expiry = merge_expiry(old.expiry, descriptor.expiry);
    } else {
        if entries.len() == MAX_VERIFIED_BLOBS {
            return Err(Error::Backpressure);
        }
        entries.insert(descriptor.cid, descriptor);
    }
    Ok(())
}
impl VerifiedAssetScope {
    pub fn recover<I: IntoIterator<Item = BlobDescriptor>>(
        store: LocalCasStore,
        budget: &MemoryBudget,
        world: [u8; 16],
        proof: Option<Recovery<I>>,
        tick: u64,
    ) -> Result<Self> {
        let proof = proof.ok_or(Error::RecoveryRequired)?;
        if store.hash_algorithm() != crate::HashAlgorithm::Blake3 || !cfg!(unix) {
            return Err(Error::Invalid);
        }
        let lease_path = lease_store::path(store.root(), world);
        if let Err(error) = std::fs::symlink_metadata(&lease_path) {
            return Err(if error.kind() == std::io::ErrorKind::NotFound {
                Error::RecoveryRequired
            } else {
                storage(error)
            });
        }
        let memory = reserve(budget, INDEX_BYTES, MemoryClass::Ordinary)?;
        let _scratch = reserve(budget, PREPARATION_BYTES, MemoryClass::Recovery)?;
        create_directory_durable(store.root())?;
        let owner_path = lease_path.with_extension("owner");
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let owner = options.open(&owner_path).map_err(storage)?;
        owner.try_lock().map_err(|_| Error::Backpressure)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let named = std::fs::symlink_metadata(&owner_path).map_err(storage)?;
            let held = owner.metadata().map_err(storage)?;
            if !named.is_file()
                || named.dev() != held.dev()
                || named.ino() != held.ino()
                || held.nlink() != 1
            {
                return Err(Error::Invalid);
            }
        }
        owner.sync_all().map_err(storage)?;
        lease_store::sync_parent(&owner_path)?;
        let store_for_lock = store.clone();
        let _retention = store_for_lock.acquire_retention_guard().map_err(storage)?;
        let (old_checkpoint, previous) =
            lease_store::load(&lease_path)?.ok_or(Error::RecoveryRequired)?;
        checkpoint_order(old_checkpoint, proof.checkpoint)?;
        let mut receipts = HashMap::with_capacity(previous.len());
        for old in &previous {
            if receipts.insert(old.cid, old.byte_len).is_some() {
                return Err(Error::Invalid);
            }
        }
        let mut entries = HashMap::with_capacity(MAX_VERIFIED_BLOBS);
        for descriptor in proof.references {
            if descriptor.expiry.is_some() {
                return Err(Error::Invalid);
            }
            insert(&mut entries, descriptor)?;
        }
        for descriptor in previous
            .iter()
            .filter(|item| item.expiry.is_some() && item.alive(tick))
        {
            insert(&mut entries, *descriptor)?;
        }
        match std::fs::remove_file(lease_path.with_extension("pending")) {
            Ok(()) => lease_store::sync_parent(&lease_path)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(storage(error)),
        }
        let scope = format!("orthogonal-verified-{}", hex::encode(world));
        let mut pins = scan_pins(&store, &scope, None)?;
        for descriptor in entries.values() {
            let hash = hex::encode(descriptor.cid);
            if receipts.get(&descriptor.cid) == Some(&descriptor.byte_len) {
                store
                    .verify_pin_scope_shard_unlocked(&scope, &hash, &BTreeSet::from([hash.clone()]))
                    .map_err(storage)?;
                if crate::store::open_existing_blob(&store.blob_path(&hash).map_err(storage)?)
                    .map_err(storage)?
                    .is_none()
                {
                    return Err(Error::MissingBlob);
                }
            } else {
                let exists = store
                    .pin_scope_shard_path(&scope, &hash)
                    .map_err(storage)?
                    .try_exists()
                    .map_err(storage)?;
                if !exists && pins == MAX_RECOVERY_PINS {
                    return Err(Error::Backpressure);
                }
                if !store
                    .normalize_legacy_blob_unlocked(&descriptor.cid, descriptor.byte_len)
                    .map_err(storage)?
                {
                    return Err(Error::MissingBlob);
                }
                crate::bao_stream::durable_pin(&store, &hash, &scope).map_err(storage)?;
                if !exists {
                    pins += 1;
                }
            }
        }
        lease_store::save_with_checkpoint(&lease_path, Some(proof.checkpoint), &entries)?;
        scan_pins(&store, &scope, Some(&entries))?;
        Ok(Self {
            store,
            budget: budget.clone(),
            scope,
            lease_path,
            state: Mutex::new(State {
                checkpoint: Some(proof.checkpoint),
                entries,
                leases: 0,
                publications: 0,
            }),
            failed: AtomicBool::new(false),
            _memory: memory,
            _owner: owner,
        })
    }
    /// The Host supplies the complete closure AFTER LATEST and parent sync.
    pub fn reconcile(
        &self,
        checkpoint: RetentionCheckpoint,
        references: impl IntoIterator<Item = BlobDescriptor>,
        tick: u64,
    ) -> Result<()> {
        let _workspace = reserve(&self.budget, INDEX_BYTES, MemoryClass::Ordinary)?;
        let mut state = self.lock()?;
        checkpoint_order(state.checkpoint, checkpoint)?;
        if state.leases != 0 || state.publications != 0 {
            return Err(Error::Backpressure);
        }
        let mut retained = HashMap::with_capacity(MAX_VERIFIED_BLOBS);
        for reference in references {
            if reference.expiry.is_some()
                || state
                    .entries
                    .get(&reference.cid)
                    .is_none_or(|old| old.byte_len != reference.byte_len)
            {
                return Err(Error::Invalid);
            }
            insert(&mut retained, reference)?;
        }
        for entry in state
            .entries
            .values()
            .filter(|entry| entry.expiry.is_some() && entry.alive(tick))
        {
            insert(&mut retained, *entry)?;
        }
        let _retention = self.store.acquire_retention_guard().map_err(storage)?;
        let result = (|| {
            lease_store::save_with_checkpoint(&self.lease_path, Some(checkpoint), &retained)?;
            scan_pins(&self.store, &self.scope, Some(&retained))?;
            Ok(())
        })();
        if result.is_err() {
            self.require_recovery();
        }
        result?;
        state.entries = retained;
        state.checkpoint = Some(checkpoint);
        Ok(())
    }
}
// Caller owns both the world owner and the actual CAS retention transaction.
// Exact CAS temp names carry no publication authority; all other material fails closed.
fn scan_pins(store: &LocalCasStore, scope: &str, keep: Option<&Entries>) -> Result<usize> {
    let directory = store.pin_scope_dir(scope).map_err(storage)?;
    for path in [&store.root().join(crate::PIN_SCOPES_DIR), &directory] {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(storage(error)),
        };
        if !metadata.is_dir() {
            return Err(Error::Invalid);
        }
    }
    let listing = match std::fs::read_dir(&directory) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(storage(error)),
    };
    let mut pins = 0;
    let mut temporary = 0;
    for (count, item) in listing.enumerate() {
        if count == MAX_RECOVERY_PINS + MAX_PUBLICATIONS {
            return Err(Error::Backpressure);
        }
        let item = item.map_err(storage)?;
        let metadata = std::fs::symlink_metadata(item.path()).map_err(storage)?;
        if !metadata.is_file() {
            return Err(Error::Invalid);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() != 1 {
                return Err(Error::Invalid);
            }
        }
        let name = item.file_name();
        let name = name.to_str().ok_or(Error::Invalid)?;
        let remove = if let Some(hash) = name.strip_suffix(".json") {
            let cid: [u8; 32] = hex::decode(hash)
                .map_err(storage)?
                .try_into()
                .map_err(|_| Error::Invalid)?;
            if hex::encode(cid) != hash {
                return Err(Error::Invalid);
            }
            pins += 1;
            if pins > MAX_RECOVERY_PINS {
                return Err(Error::Backpressure);
            }
            keep.is_some_and(|keep| !keep.contains_key(&cid))
        } else {
            let (hash, suffix) = name.split_once(".tmp-").ok_or(Error::Invalid)?;
            if hash.len() != 64 || hex::decode(hash).is_err() {
                return Err(Error::Invalid);
            }
            temporary += 1;
            if temporary > MAX_PUBLICATIONS {
                return Err(Error::Backpressure);
            }
            let mut parts = suffix.split('-');
            for _ in 0..3 {
                let part = parts.next().ok_or(Error::Invalid)?;
                if part
                    .parse::<u128>()
                    .ok()
                    .is_none_or(|value| value.to_string() != part)
                {
                    return Err(Error::Invalid);
                }
            }
            if parts.next().is_some() {
                return Err(Error::Invalid);
            }
            true
        };
        if remove {
            std::fs::remove_file(item.path()).map_err(storage)?;
            lease_store::sync_parent(&item.path())?;
        }
    }
    Ok(pins)
}
#[cfg(all(test, unix))]
#[path = "verified_recovery_tests.rs"]
mod tests;
