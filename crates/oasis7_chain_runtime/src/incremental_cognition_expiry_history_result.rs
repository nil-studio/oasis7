//! Freeze one actual provisional v2 History Result for an expiry-only suffix.
use super::{
    PreparedCognitionExpiryJournalFrontierV2, PreparedCognitionJournalCurrentHeadV2,
    persist_cognition_history_view_result_v2, store_error,
};
use oasis7_distfs::incremental_page_store::{
    IncrementalPageStore,
    objects::{IncrementalObjectStore, ObjectIo},
};
use oasis7_formal_protocol::{
    incremental_execution::{
        ExecutionFence, ExecutionTransaction, PreparedGuard, PreparedTransition,
        SealWithFinalFactError,
    },
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::ValueTreeError,
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_incremental::{
    incremental_cognition_history::{
        AcceptedCognitionHistoryViewV1, lifecycle_owner, lifecycle_schema,
        persist_cognition_head_cache_v1,
    },
    incremental_cognition_history_hash_outboard::CognitionHeadHashWorkV1,
};
use std::cell::RefCell;

const SOURCE: &str = "Cognition expiry History seal source";
type Error = SealWithFinalFactError<ValueTreeError>;

pub struct CognitionExpiryHistorySealV2<'a, 'parent> {
    pub view: &'a ReservedValue<AcceptedCognitionHistoryViewV1>,
    pub frontier: &'a PreparedCognitionExpiryJournalFrontierV2<'parent>,
    pub current: &'a ReservedValue<PreparedCognitionJournalCurrentHeadV2>,
    pub guard: &'a PreparedGuard,
    pub live: &'a ExecutionFence,
    pub next_tick: u64,
}

/// Seal the actual operation only while the applied Current head is current.
/// The cache is flushed in the exact store used for the final manifest original.
/// The caller still owns runtime admission, acceptance and signing.
// dark: #8600
pub fn seal_cognition_expiry_history_result_v2<K: MerkleNodeReader, C: FnMut() -> bool>(
    request: CognitionExpiryHistorySealV2<'_, '_>,
    transaction: ExecutionTransaction<'_, K>,
    store: &IncrementalPageStore,
    io: &mut ObjectIo<'_>,
    cache_work: &mut CognitionHeadHashWorkV1,
    mut cancelled: C,
) -> Result<ReservedValue<PreparedTransition>, Error> {
    if cancelled() {
        return Err(SealWithFinalFactError::Cancelled);
    }
    transaction.validate_guard(request.guard, request.live)?;
    request
        .current
        .validate_current_source(&transaction, request.live)?;
    let lifecycle = request.frontier.unchanged_lifecycle(&transaction)?;
    let frontier = request.frontier.frontier();
    let append = request.frontier.append();
    let view = request.view;
    let original = view.occurrence();
    let fence = transaction.parent_fence();
    let memory = store.memory_budget();
    let prior = view.manifest();
    let refs = view.derived().ok_or_else(invalid)?;
    let lifecycle_root = refs
        .lifecycle
        .as_ref()
        .ok_or_else(invalid)?
        .validate_binding(
            &lifecycle_schema(),
            &lifecycle_owner(),
            StateNamespaceV1::Artifacts,
        )
        .map_err(|_| invalid())?;
    if !transaction.uses_budget(memory)
        || !view.uses_budget(memory)
        || !original.uses_budget(memory)
        || original.allocation_class() != MemoryClass::Ordinary
        || !frontier.uses_budget(memory)
        || !append.uses_budget(memory)
        || !append.index().uses_budget(memory)
        || !request.current.uses_budget(memory)
        || !lifecycle.uses_budget(memory)
        || io.class != MemoryClass::Ordinary
        || original.head_body_id() != fence.parent_commit
        || original.roots_id() != fence.parent_roots
        || prior.roots != fence.parent_roots
        || !prior.enabled
        || lifecycle_root != lifecycle.root()
        || &prior.heads[0] != frontier.previous_head()
        || request.current.head().sequence != frontier.sequence()
        || request.current.head().digest != Some(frontier.digest())
        || append.index().record_count() != frontier.records()
    {
        return Err(invalid());
    }
    append.validate_frontier_source(original.head_record_id(), &transaction)?;
    let revision = prior.revision.checked_add(1).ok_or_else(invalid)?;
    let cancelled = RefCell::new(cancelled);
    transaction.seal_with_final_fact(
        request.guard,
        request.live,
        request.next_tick,
        || (cancelled.borrow_mut())(),
        |after| {
            let _scratch = memory.reserve(16 << 10, MemoryClass::Ordinary)?;
            let mut manifest = prior.clone();
            manifest.roots = after
                .digest()
                .map_err(|_| ValueTreeError::Invalid(SOURCE))?;
            manifest.revision = revision;
            manifest.previous_view = Some(original.location());
            manifest.heads[0] = request.current.head().clone();
            manifest.indexes[0].root = append.index().root().clone();
            manifest.indexes[0].records = frontier.records();
            let mut refs = refs.clone();
            let cache = {
                let mut writer_stop = || (cancelled.borrow_mut())();
                let mut pages = store
                    .buffered_page_writer(io.physical, io.cancelled, &mut writer_stop)
                    .map_err(store_error)?;
                let id = persist_cognition_head_cache_v1(
                    frontier.state(),
                    &mut pages,
                    memory,
                    io.logical,
                    cache_work,
                    || (cancelled.borrow_mut())(),
                )?;
                pages.finish().map_err(store_error)?;
                id
            };
            refs.caches[0] = Some(cache);
            let objects = IncrementalObjectStore::open(
                store,
                MemoryClass::Ordinary,
                io.physical,
                io.cancelled,
            )
            .map_err(store_error)?;
            persist_cognition_history_view_result_v2(
                after,
                &manifest,
                &refs,
                memory,
                &objects,
                io,
                || (cancelled.borrow_mut())(),
            )
        },
    )
}

fn invalid() -> Error {
    SealWithFinalFactError::Producer(ValueTreeError::Invalid(SOURCE))
}
