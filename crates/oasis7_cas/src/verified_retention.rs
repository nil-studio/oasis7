//! New-world verified asset publication. Existing scopes require explicit recovery.
use crate::{LocalCasStore, bao_stream::PublishedBlob};
use oasis7_proto::{
    memory_budget::{MemoryBudget, MemoryClass, MemoryReservation},
    orthogonal_intent::BlobRefList,
};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};
#[path = "verified_lease_store.rs"]
mod lease_store;
#[path = "verified_owner.rs"]
mod owner;
#[path = "verified_read.rs"]
mod read;
pub use read::VerifiedAssetReadReceipt;
pub const MAX_VERIFIED_BLOBS: usize = 8192;
pub const INDEX_BYTES: usize = 2 * 1024 * 1024;
const MAX_ASSET_LEASES: usize = 128;
const MAX_PUBLICATIONS: usize = 16;
#[derive(Debug, PartialEq, Eq)]
pub enum RetentionError {
    Invalid,
    Backpressure,
    MissingBlob,
    /// This object requires explicit bounded preparation, not scope recovery.
    MaintenanceRequired,
    RecoveryRequired,
    Storage(String),
}
use RetentionError as Error;
type Result<T> = std::result::Result<T, RetentionError>;
#[derive(Clone, Copy, Debug)]
pub struct BlobDescriptor {
    pub cid: [u8; 32],
    pub byte_len: u32,
    pub expiry: Option<u64>,
}
type Entries = HashMap<[u8; 32], BlobDescriptor>;
struct State {
    checkpoint: Option<RetentionCheckpoint>,
    entries: Entries,
    leases: usize,
    publications: usize,
}
pub struct VerifiedAssetScope {
    store: LocalCasStore,
    budget: MemoryBudget,
    scope: String,
    lease_path: std::path::PathBuf,
    state: Mutex<State>,
    failed: AtomicBool,
    _memory: MemoryReservation,
    _owner: owner::Owner,
}
fn storage(error: impl std::fmt::Debug) -> RetentionError {
    Error::Storage(format!("{error:?}"))
}
fn merge_expiry(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        _ => None,
    }
}
impl BlobDescriptor {
    fn alive(&self, tick: u64) -> bool {
        self.expiry.is_none_or(|expiry| tick <= expiry)
    }
}
fn reserve(budget: &MemoryBudget, bytes: usize, class: MemoryClass) -> Result<MemoryReservation> {
    budget
        .reserve(bytes, class)
        .map_err(|_| Error::Backpressure)
}
impl VerifiedAssetScope {
    /// Only a brand-new scope may use this constructor. A failed first creation
    /// leaves its owner marker; reopening belongs to the recovery reader.
    pub fn create_new(
        store: LocalCasStore,
        budget: &MemoryBudget,
        world: [u8; 16],
    ) -> Result<Self> {
        Self::create_with(store, budget, world, lease_store::save)
    }
    fn create_with(
        store: LocalCasStore,
        budget: &MemoryBudget,
        world: [u8; 16],
        initialize: impl FnOnce(&std::path::Path, &Entries) -> Result<()>,
    ) -> Result<Self> {
        if store.hash_algorithm() != crate::HashAlgorithm::Blake3 || !cfg!(any(unix, windows)) {
            return Err(Error::Invalid);
        }
        let memory = reserve(budget, INDEX_BYTES, MemoryClass::Ordinary)?;
        create_directory_durable(store.root())?;
        let lease_path = lease_store::path(store.root(), world);
        let scope = format!("orthogonal-verified-{}", hex::encode(world));
        let owner_path = lease_path.with_extension("owner");
        let owner = owner::Owner::acquire(owner_path, world, true)?;
        for path in [
            &lease_path,
            &lease_path.with_extension("pending"),
            &store.pin_scope_dir(&scope).map_err(storage)?,
        ] {
            match std::fs::symlink_metadata(path) {
                Ok(_) => return Err(Error::RecoveryRequired),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(storage(error)),
            }
        }
        let entries = HashMap::with_capacity(MAX_VERIFIED_BLOBS);
        initialize(&lease_path, &entries)?;
        owner.check()?;
        Ok(Self {
            store,
            budget: budget.clone(),
            scope,
            lease_path,
            state: Mutex::new(State {
                checkpoint: None,
                entries,
                leases: 0,
                publications: 0,
            }),
            failed: AtomicBool::new(false),
            _memory: memory,
            _owner: owner,
        })
    }
    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.lock_observed(|| {})
    }
    fn lock_observed(&self, before_lock: impl FnOnce()) -> Result<MutexGuard<'_, State>> {
        before_lock();
        let state = self.state.lock().map_err(|_| Error::Invalid)?;
        if self._owner.check().is_err() {
            self.require_recovery();
        }
        if self.failed.load(Ordering::Acquire) {
            return Err(Error::RecoveryRequired);
        }
        Ok(state)
    }
    fn persist(&self, state: &State) -> Result<()> {
        self._owner
            .check()
            .and_then(|()| {
                lease_store::save_with_checkpoint(
                    &self.lease_path,
                    state.checkpoint,
                    &state.entries,
                )
            })
            .and_then(|()| self._owner.check())
            .inspect_err(|_| self.failed.store(true, Ordering::Release))
    }
    /// Fail closed after an unknown external commit or storage outcome.
    /// Existing physical pins remain until authoritative recovery.
    pub fn require_recovery(&self) {
        self.failed.store(true, Ordering::Release);
    }
    pub fn contains(&self, cid: &[u8; 32], byte_len: u32, tick: u64) -> Result<bool> {
        Ok(self
            .lock()?
            .entries
            .get(cid)
            .is_some_and(|entry| entry.byte_len == byte_len && entry.alive(tick)))
    }
    /// Renew a live verified entry without reading its payload. Success follows
    /// manifest durability; permanent business references stay permanent.
    pub fn renew_existing(&self, cid: [u8; 32], byte_len: u32, tick: u64) -> Result<bool> {
        let expiry = tick.checked_add(600).ok_or(Error::Invalid)?;
        if byte_len == 0 {
            return Err(Error::Invalid);
        }
        let mut state = self.lock()?;
        let Some(blob) = state.entries.get_mut(&cid) else {
            return Ok(false);
        };
        if blob.byte_len != byte_len {
            return Err(Error::Invalid);
        }
        if !blob.alive(tick) {
            return Ok(false);
        }
        blob.expiry = merge_expiry(blob.expiry, Some(expiry));
        self.persist(&state)?;
        Ok(true)
    }
    /// Reserve a table slot BEFORE a bounded DataPlane upload begins.
    pub fn begin_publication(&self, tick: u64) -> Result<Publication<'_>> {
        let expiry = tick.checked_add(600).ok_or(Error::Invalid)?;
        let mut state = self.lock()?;
        if state.publications == MAX_PUBLICATIONS
            || state.entries.len() + state.publications == MAX_VERIFIED_BLOBS
        {
            return Err(Error::Backpressure);
        }
        let charge = reserve(
            &self.budget,
            std::mem::size_of::<Publication<'_>>() + 64,
            MemoryClass::Ordinary,
        )?;
        state.publications += 1;
        Ok(Publication {
            ticket: Ticket {
                index: self,
                input: false,
                attempted: false,
                resolved: false,
                _charge: charge,
            },
            expiry,
        })
    }
    /// Hold verified assets across data IO; maintenance waits for every lease.
    pub fn lease_assets(&self, refs: &BlobRefList, tick: u64) -> Result<AssetLease<'_>> {
        let mut state = self.lock()?;
        if state.leases == MAX_ASSET_LEASES {
            return Err(Error::Backpressure);
        }
        for item in refs.iter() {
            if !state
                .entries
                .get(&item.cid)
                .is_some_and(|blob| blob.byte_len == item.byte_len && blob.alive(tick))
            {
                return Err(Error::MissingBlob);
            }
        }
        let charge = reserve(
            &self.budget,
            std::mem::size_of::<AssetLease<'_>>() + 64,
            MemoryClass::Ordinary,
        )?;
        state.leases += 1;
        Ok(AssetLease {
            refs: refs.clone(),
            ticket: Ticket {
                index: self,
                input: true,
                attempted: false,
                resolved: false,
                _charge: charge,
            },
        })
    }
    pub fn expire(&self, tick: u64) -> Result<usize> {
        let mut state = self.lock()?;
        if state.leases != 0 || state.publications != 0 {
            return Err(Error::Backpressure);
        }
        let expired: Vec<_> = state
            .entries
            .iter()
            .filter(|(_, blob)| !blob.alive(tick))
            .map(|(cid, _)| *cid)
            .collect();
        for cid in &expired {
            self.remove_pin(cid)
                .inspect_err(|_| self.failed.store(true, Ordering::Release))?;
            state.entries.remove(cid);
        }
        self.persist(&state)?;
        Ok(expired.len())
    }
    fn remove_pin(&self, cid: &[u8; 32]) -> Result<()> {
        let hash = hex::encode(cid);
        let _retention = self.store.acquire_retention_guard().map_err(storage)?;
        let path = self
            .store
            .pin_scope_shard_path(&self.scope, &hash)
            .map_err(storage)?;
        match crate::remove_local_file(&path) {
            Ok(()) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(storage(error)),
        }
        #[cfg(unix)]
        lease_store::sync_parent(&path)?;
        #[cfg(windows)]
        crate::windows_local::confirm_deleted(&path).map_err(storage)?;
        Ok(())
    }
}
struct Ticket<'a> {
    index: &'a VerifiedAssetScope,
    input: bool,
    attempted: bool,
    resolved: bool,
    _charge: MemoryReservation,
}
impl Ticket<'_> {
    fn reserve_stream_workspace(&self) -> Result<MemoryReservation> {
        let _state = self.index.lock()?;
        let bytes = (512_usize * 1024)
            .checked_sub(self._charge.bytes())
            .ok_or(Error::Invalid)?;
        reserve(&self.index.budget, bytes, MemoryClass::Ordinary)
    }
    fn done(&mut self, state: &mut State) {
        if self.input {
            state.leases -= 1;
        } else {
            state.publications -= 1;
        }
        self.resolved = true;
    }
}
impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        if !self.resolved {
            if !self.input && self.attempted {
                self.index.failed.store(true, Ordering::Release);
            }
            if let Ok(mut state) = self.index.state.lock() {
                self.done(&mut state);
            }
        }
    }
}
pub struct Publication<'a> {
    ticket: Ticket<'a>,
    expiry: u64,
}
impl Publication<'_> {
    /// Reserve this upload's complete 512KiB phase, including its existing ticket.
    /// Keep the workspace through push, finish, publish and commit; release the
    /// incoming chunk before finish/publish can decode an existing object.
    /// `commit_existing` reserves internally: do not retain this charge there.
    pub fn reserve_stream_workspace(&self) -> Result<MemoryReservation> {
        self.ticket.reserve_stream_workspace()
    }
    /// Server-only scope. Finish client validation before requesting it.
    pub fn scope(&mut self) -> &str {
        self.ticket.attempted = true;
        &self.ticket.index.scope
    }
    pub fn commit(mut self, receipt: PublishedBlob) -> Result<()> {
        let index = self.ticket.index;
        if !self.ticket.attempted || !receipt.belongs_to(&index.store, &index.scope) {
            return Err(Error::Invalid);
        }
        let mut state = index.lock()?;
        index.install_existing_receipt(&mut state, receipt, self.expiry)?;
        self.ticket.done(&mut state);
        Ok(())
    }
}
pub struct AssetLease<'a> {
    refs: BlobRefList,
    ticket: Ticket<'a>,
}
impl AssetLease<'_> {
    /// A higher-layer transaction with unknown durability must stop retirement.
    /// Only complete authoritative recovery may reopen this scope afterwards.
    pub fn require_recovery(&self) {
        self.ticket.index.require_recovery();
    }
    pub fn references(&self) -> &BlobRefList {
        &self.refs
    }
}

// Persist every newly created directory, including its entry in the first
// existing ancestor. No scope or upload receipt is returned on sync failure.
fn create_directory_durable(path: &std::path::Path) -> Result<()> {
    let absolute = std::env::current_dir().map_err(storage)?.join(path);
    let path = absolute.as_path();
    #[cfg(windows)]
    crate::windows_local::validate_path(path).map_err(storage)?;
    let mut ancestor = path;
    while !ancestor.try_exists().map_err(storage)? {
        ancestor = ancestor.parent().ok_or(Error::Invalid)?;
    }
    std::fs::create_dir_all(path).map_err(storage)?;
    let mut directory = path;
    loop {
        #[cfg(unix)]
        lease_store::sync_parent(&directory.join("entry"))?;
        #[cfg(windows)]
        crate::windows_local::confirm_directory(directory).map_err(storage)?;
        if directory == ancestor {
            break;
        }
        directory = directory.parent().ok_or(Error::Invalid)?;
    }
    Ok(())
}
#[cfg(all(test, any(unix, windows)))]
#[path = "verified_publication_tests.rs"]
mod tests;

#[path = "verified_recovery.rs"]
mod recovery;
pub use recovery::{PREPARATION_BYTES, Recovery, RetentionCheckpoint};
#[path = "verified_existing.rs"]
mod existing;
#[cfg(all(test, unix))]
#[path = "verified_renewal_tests.rs"]
mod renewal_tests;

#[cfg(all(test, any(unix, windows)))]
#[path = "windows_process_tests.rs"]
mod windows_process_tests;
