//! New-world verified asset publication. Existing scopes require explicit recovery.
use crate::{LocalCasStore, bao_stream::PublishedBlob};
use oasis7_proto::{
    memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, OrdinaryReservation},
    orthogonal_intent::BlobRefList,
};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicBool, Ordering},
    },
};
#[path = "verified_lease_store.rs"]
mod lease_store;
#[path = "verified_owner.rs"]
mod owner;
#[path = "verified_read.rs"]
mod read;
pub use read::{
    CompletedAssetRead, OwnedVerifiedChunk, VerifiedAssetReadReceipt, VerifiedAssetReadSink,
};
pub const MAX_VERIFIED_BLOBS: usize = 8192;
pub const INDEX_BYTES: usize = 2 * 1024 * 1024;
const MAX_ASSET_LEASES: usize = 128;
const MAX_PUBLICATIONS: usize = 16;
// Arc headers for TicketCore and PhaseGuard, the phase handle and its Weak.
// Paid before any of those objects can be allocated; not returned with body scratch.
const TICKET_CONTROL_BYTES: usize = 128;
const _: () = assert!(
    TICKET_CONTROL_BYTES
        >= 4 * std::mem::size_of::<usize>()
            + std::mem::size_of::<PhaseGuard>()
            + std::mem::size_of::<OrdinaryPhase>()
);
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
/// Keep the caller's cancelled or exhausted Work distinct from CAS failures.
#[derive(Debug, PartialEq, Eq)]
pub enum MeteredAssetLeaseError<E> {
    Work(E),
    Retention(RetentionError),
}

impl<E> From<RetentionError> for MeteredAssetLeaseError<E> {
    fn from(error: RetentionError) -> Self {
        Self::Retention(error)
    }
}

use RetentionError as Error;
type Result<T> = std::result::Result<T, RetentionError>;
#[derive(Clone, Copy, Debug)]
pub struct BlobDescriptor {
    pub cid: [u8; 32],
    pub byte_len: u32,
    pub expiry: Option<u64>,
}
type Entries = BTreeMap<[u8; 32], BlobDescriptor>;

// Rust 1.96 alloc: B=6, eleven entries per node, at least five keys
// per non-root node, and at least two children at an internal root.
const MAX_INDEX_LOOKUP_NODES: usize = 5;
const _: () = {
    use std::{mem::align_of, ptr::NonNull};

    assert!(MAX_VERIFIED_BLOBS < 2 * 6_usize.pow(MAX_INDEX_LOOKUP_NODES as u32) - 1);
    let occupied_nodes = 1 + MAX_VERIFIED_BLOBS / 5;
    let internal_nodes = (occupied_nodes + 3) / 6;
    let ptr = size_of::<Option<NonNull<()>>>();
    let alignment = if align_of::<BlobDescriptor>() > align_of::<usize>() {
        align_of::<BlobDescriptor>()
    } else {
        align_of::<usize>()
    };
    // LeafNode uses Rust field layout. Allow every field and the tail
    // its own maximum padding regardless of compiler field order.
    let leaf = ptr
        + 2 * size_of::<u16>()
        + 11 * (size_of::<[u8; 32]>() + size_of::<BlobDescriptor>())
        + 5 * (alignment - 1);
    let leaf = leaf.div_ceil(alignment) * alignment;
    let edges = 12 * ptr;
    let steady = occupied_nodes * leaf + internal_nodes * edges;
    let retirement = MAX_VERIFIED_BLOBS * size_of::<[u8; 32]>();
    let splits = (MAX_INDEX_LOOKUP_NODES + 1) * (leaf + edges);
    // Both operations hold the same mutex. The expiry vector and insertion
    // split scratch cannot be outstanding together.
    assert!(steady + retirement <= INDEX_BYTES && steady + splits <= INDEX_BYTES);
};
struct State {
    checkpoint: Option<RetentionCheckpoint>,
    entries: Entries,
    leases: usize,
    publications: usize,
}
pub struct VerifiedAssetScope {
    core: Arc<ScopeCore>,
}
struct ScopeCore {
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
        let entries = Entries::new();
        initialize(&lease_path, &entries)?;
        owner.check()?;
        Ok(Self {
            core: Arc::new(ScopeCore {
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
            }),
        })
    }
    fn retained(&self) -> Self {
        Self {
            core: self.core.clone(),
        }
    }
    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.lock_observed(|| {})
    }
    fn lock_observed(&self, before_lock: impl FnOnce()) -> Result<MutexGuard<'_, State>> {
        before_lock();
        let state = self.core.state.lock().map_err(|_| Error::Invalid)?;
        if self.core._owner.check().is_err() {
            self.require_recovery();
        }
        if self.core.failed.load(Ordering::Acquire) {
            return Err(Error::RecoveryRequired);
        }
        Ok(state)
    }
    fn persist(&self, state: &State) -> Result<()> {
        self.core
            ._owner
            .check()
            .and_then(|()| {
                lease_store::save_with_checkpoint(
                    &self.core.lease_path,
                    state.checkpoint,
                    &state.entries,
                )
            })
            .and_then(|()| self.core._owner.check())
            .inspect_err(|_| self.core.failed.store(true, Ordering::Release))
    }
    /// Fail closed after an unknown external commit or storage outcome.
    /// Existing physical pins remain until authoritative recovery.
    pub fn require_recovery(&self) {
        self.core.failed.store(true, Ordering::Release);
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
        // Resolved tickets remain counted while a phase retains them. Their
        // sum with installed entries is a conservative bound and may exceed MAX.
        if state.publications == MAX_PUBLICATIONS
            || state.entries.len() + state.publications >= MAX_VERIFIED_BLOBS
        {
            return Err(Error::Backpressure);
        }
        let charge = reserve(
            &self.core.budget,
            std::mem::size_of::<Publication<'_>>() + std::mem::size_of::<TicketCore>() + 128,
            MemoryClass::Ordinary,
        )?;
        state.publications += 1;
        Ok(Publication {
            ticket: Ticket {
                core: Arc::new(TicketCore {
                    index: self.retained(),
                    input: false,
                    phase_active: AtomicBool::new(false),
                    _charge: charge,
                }),
                attempted: false,
                resolved: false,
                _borrow: std::marker::PhantomData,
            },
            expiry,
        })
    }
    /// Hold verified assets across data IO; maintenance waits for every lease.
    pub fn lease_assets(&self, refs: &BlobRefList, tick: u64) -> Result<AssetLease<'_>> {
        self.lease_assets_with(refs, tick, |bytes| {
            reserve(&self.core.budget, bytes, MemoryClass::Ordinary)
        })
    }

    /// Lease the signed references from an authority sharing this exact World
    /// and Ordinary budget. The underlying lease rechecks the physical owner.
    // dark: #8601
    pub fn lease_assets_for_world(
        &self,
        refs: &BlobRefList,
        tick: u64,
        world: [u8; 16],
        budget: &MemoryBudget,
    ) -> Result<AssetLease<'_>> {
        if self.core._owner.world() != world || !self.core.budget.same_pool(budget) {
            return Err(Error::Invalid);
        }
        self.lease_assets(refs, tick)
    }

    /// Pay for the physical owner check and every native lookup before opening
    /// the retained lease. An ordinary budget also backs owner-check scratch.
    // dark: #8601
    pub fn lease_assets_for_world_metered<E>(
        &self,
        refs: &BlobRefList,
        tick: u64,
        world: [u8; 16],
        budget: &MemoryBudget,
        mut work: impl FnMut(u64, u64) -> std::result::Result<(), E>,
    ) -> std::result::Result<AssetLease<'_>, MeteredAssetLeaseError<E>> {
        work(3, 16).map_err(MeteredAssetLeaseError::Work)?;
        if self.core._owner.world() != world || !self.core.budget.same_pool(budget) {
            return Err(Error::Invalid.into());
        }
        let owner = &self.core._owner;
        let path_bytes = owner.lease_path_bytes()?;
        work(2, path_bytes as u64).map_err(MeteredAssetLeaseError::Work)?;
        let check = owner.lease_check_work(path_bytes)?;
        work(check.visits, check.bytes).map_err(MeteredAssetLeaseError::Work)?;
        for _ in refs.iter() {
            // Bound the full native table search independently of mutations
            // between Work admission and acquiring the physical owner lock.
            let comparisons = MAX_INDEX_LOOKUP_NODES * 11;
            let visits = comparisons + MAX_INDEX_LOOKUP_NODES + 2;
            let bytes = 2 * comparisons * size_of::<[u8; 32]>()
                + size_of::<oasis7_proto::orthogonal_intent::BlobRef>()
                + size_of::<BlobDescriptor>();
            work(visits as u64, bytes as u64).map_err(MeteredAssetLeaseError::Work)?;
        }
        work(2, size_of::<BlobRefList>() as u64).map_err(MeteredAssetLeaseError::Work)?;
        let _scratch = reserve(budget, check.temporary, MemoryClass::Ordinary)?;
        Ok(self.lease_assets_with(refs, tick, |bytes| {
            reserve(budget, bytes, MemoryClass::Ordinary)
        })?)
    }

    /// Take a terminal asset lease from a publication's existing Ordinary phase.
    /// The phase funds the actual lease backing but grants no asset authority.
    // dark: #8602, use for the native same-phase acknowledgement.
    pub fn lease_assets_from_publication_phase(
        &self,
        refs: &BlobRefList,
        tick: u64,
        phase: &mut OrdinaryPhase,
    ) -> Result<AssetLease<'_>> {
        let guard = phase.guard.upgrade().ok_or(Error::Invalid)?;
        if guard.ticket.input || !Arc::ptr_eq(&guard.ticket.index.core, &self.core) {
            return Err(Error::Invalid);
        }
        self.lease_assets_with(refs, tick, |bytes| {
            phase
                .transport_credit(bytes)
                .map(OrdinaryReservation::downgrade)
                .map_err(|error| match error {
                    PhaseCreditError::InvalidScope => Error::Invalid,
                    PhaseCreditError::Capacity { .. } => Error::Backpressure,
                })
        })
    }

    fn lease_assets_with(
        &self,
        refs: &BlobRefList,
        tick: u64,
        charge: impl FnOnce(usize) -> Result<MemoryReservation>,
    ) -> Result<AssetLease<'_>> {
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
        let charge = charge(
            std::mem::size_of::<AssetLease<'_>>() + std::mem::size_of::<TicketCore>() + 128,
        )?;
        state.leases += 1;
        Ok(AssetLease {
            refs: refs.clone(),
            ticket: Ticket {
                core: Arc::new(TicketCore {
                    index: self.retained(),
                    input: true,
                    phase_active: AtomicBool::new(false),
                    _charge: charge,
                }),
                attempted: false,
                resolved: false,
                _borrow: std::marker::PhantomData,
            },
        })
    }
    pub fn expire(&self, tick: u64) -> Result<usize> {
        let mut state = self.lock()?;
        if state.leases != 0 || state.publications != 0 {
            return Err(Error::Backpressure);
        }
        let expired_keys = state
            .entries
            .iter()
            .filter(|(_, blob)| !blob.alive(tick))
            .map(|(cid, _)| *cid);
        let mut expired = Vec::with_capacity(expired_keys.clone().count());
        expired.extend(expired_keys);
        for cid in &expired {
            self.remove_pin(cid)
                .inspect_err(|_| self.core.failed.store(true, Ordering::Release))?;
            state.entries.remove(cid);
        }
        self.persist(&state)?;
        Ok(expired.len())
    }
    fn remove_pin(&self, cid: &[u8; 32]) -> Result<()> {
        let hash = hex::encode(cid);
        let _retention = self.core.store.acquire_retention_guard().map_err(storage)?;
        let path = self
            .core
            .store
            .pin_scope_shard_path(&self.core.scope, &hash)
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
struct TicketCore {
    index: VerifiedAssetScope,
    input: bool,
    phase_active: AtomicBool,
    _charge: MemoryReservation,
}
struct Ticket<'a> {
    core: Arc<TicketCore>,
    attempted: bool,
    resolved: bool,
    _borrow: std::marker::PhantomData<&'a VerifiedAssetScope>,
}
struct PhaseGuard {
    ticket: Arc<TicketCore>,
}
impl Drop for PhaseGuard {
    fn drop(&mut self) {
        self.ticket.phase_active.store(false, Ordering::Release);
    }
}
impl Drop for TicketCore {
    fn drop(&mut self) {
        if let Ok(mut state) = self.index.core.state.lock() {
            if self.input {
                state.leases -= 1;
            } else {
                state.publications -= 1;
            }
        }
    }
}
impl Ticket<'_> {
    fn phase(&self) -> Result<OrdinaryPhase> {
        let _state = self.core.index.lock()?;
        if self.core.phase_active.swap(true, Ordering::AcqRel) {
            return Err(Error::Backpressure);
        }
        let guard = Arc::new(PhaseGuard {
            ticket: self.core.clone(),
        });
        let bytes = (512_usize * 1024)
            .checked_sub(self.core._charge.bytes())
            .ok_or(Error::Invalid)?;
        let workspace = self
            .core
            .index
            .core
            .budget
            .reserve_ordinary(bytes)
            .map_err(|_| Error::Backpressure)?;
        let weak = Arc::downgrade(&guard);
        let owner: Arc<dyn Send + Sync> = guard;
        let workspace = workspace
            .with_retained_owner(owner)
            .map_err(|_| Error::Invalid)?;
        Ok(OrdinaryPhase {
            workspace,
            guard: weak,
        })
    }
    fn reserve_stream_workspace(&self) -> Result<MemoryReservation> {
        Ok(self.phase()?.workspace.downgrade())
    }
    fn done(&mut self) {
        self.resolved = true;
    }
}
impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        if !self.resolved && !self.core.input && self.attempted {
            self.core.index.require_recovery();
        }
    }
}
/// Scope-minted Ordinary workspace. Never constructible from a bare reservation.
/// No data authority: publication and read metadata still require their checks.
// WorldService holds this phase; public string APIs reject managed scopes.
pub struct OrdinaryPhase {
    workspace: OrdinaryReservation,
    guard: Weak<PhaseGuard>,
}
/// Financial transport loan errors; neither variant grants storage authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhaseCreditError {
    InvalidScope,
    Capacity { requested: usize, available: usize },
}
impl OrdinaryPhase {
    /// Fund the carrier only for the exact storage authority issuing the phase.
    // dark: #8602
    pub fn transport_credit_from(
        &mut self,
        scope: &VerifiedAssetScope,
        bytes: usize,
    ) -> std::result::Result<OrdinaryReservation, PhaseCreditError> {
        let guard = self.guard.upgrade().ok_or(PhaseCreditError::InvalidScope)?;
        if !Arc::ptr_eq(&guard.ticket.index.core, &scope.core) {
            return Err(PhaseCreditError::InvalidScope);
        }
        self.transport_credit(bytes)
    }

    /// Lend from this exact scope-minted phase, preserving its real retained
    /// owner/exclusivity. No new budget, slot or publication grant is created.
    pub fn transport_credit(
        &mut self,
        bytes: usize,
    ) -> std::result::Result<OrdinaryReservation, PhaseCreditError> {
        let guard = self.guard.upgrade().ok_or(PhaseCreditError::InvalidScope)?;
        if !self.matches(&guard.ticket) {
            return Err(PhaseCreditError::InvalidScope);
        }
        let available = self.workspace.bytes();
        self.workspace
            .split(bytes)
            .map_err(|_| PhaseCreditError::Capacity {
                requested: bytes,
                available,
            })
    }
    fn matches(&self, ticket: &Arc<TicketCore>) -> bool {
        let Some(guard) = self.guard.upgrade() else {
            return false;
        };
        let same_ticket = Arc::ptr_eq(&guard.ticket, ticket);
        let owner: Arc<dyn Send + Sync> = guard;
        same_ticket
            && self.workspace.uses_budget(&ticket.index.core.budget)
            && self.workspace.retains_owner(&owner)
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
    /// Mint the typed phase used by controlled publication. The existing bare
    /// workspace API shares the same exclusivity and retained charge.
    pub fn ordinary_phase(&self) -> Result<OrdinaryPhase> {
        self.ticket.phase()
    }
    /// Publish using this ticket's original store/owner and existing-target codec.
    /// Keep the phase through push/finish; release incoming buffers before decode.
    pub fn publish_verified(
        &mut self,
        phase: &OrdinaryPhase,
        writer: &mut crate::bao_stream::BaoVerifiedStreamWriter,
    ) -> Result<PublishedBlob> {
        if !phase.matches(&self.ticket.core) {
            return Err(Error::Invalid);
        }
        let index = self.ticket.core.index.retained();
        {
            let _state = index.lock()?;
        }
        self.ticket.attempted = true;
        let receipt = writer
            .publish_controlled(&index.core.store, &index.core.scope)
            .map_err(storage)?;
        {
            let _state = index.lock()?;
        }
        Ok(receipt)
    }
    /// Server-only scope. Finish client validation before requesting it.
    pub fn scope(&mut self) -> &str {
        self.ticket.attempted = true;
        &self.ticket.core.index.core.scope
    }
    pub fn commit(mut self, receipt: PublishedBlob) -> Result<()> {
        let index = self.ticket.core.index.retained();
        if !self.ticket.attempted || !receipt.belongs_to(&index.core.store, &index.core.scope) {
            return Err(Error::Invalid);
        }
        let mut state = index.lock()?;
        index.install_existing_receipt(&mut state, receipt, self.expiry)?;
        self.ticket.done();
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
        self.ticket.core.index.require_recovery();
    }
    pub fn references(&self) -> &BlobRefList {
        &self.refs
    }
}

fn create_directory_durable(path: &std::path::Path) -> Result<()> {
    crate::create_directory_durable(path).map_err(storage)
}

#[cfg(all(test, any(unix, windows)))]
#[path = "verified_publication_tests.rs"]
mod tests;

#[path = "verified_recovery.rs"]
mod recovery;
pub(crate) use recovery::PREPARATION_BYTES;
pub use recovery::{Recovery, RetentionCheckpoint};
// dark: #8601
#[path = "verified_consumed.rs"]
mod consumed;
pub use consumed::{ChargedConsumedAssetLease, PreparedConsumedAssetLease};
#[path = "verified_existing.rs"]
mod existing;
#[cfg(all(test, unix))]
#[path = "verified_renewal_tests.rs"]
mod renewal_tests;

#[cfg(all(test, any(unix, windows)))]
#[path = "windows_process_tests.rs"]
mod windows_process_tests;

#[cfg(all(test, any(unix, windows)))]
#[path = "verified_phase_tests.rs"]
mod phase_tests;

#[cfg(all(test, any(unix, windows)))]
#[path = "verified_transport_phase_tests.rs"]
mod transport_phase_tests;
