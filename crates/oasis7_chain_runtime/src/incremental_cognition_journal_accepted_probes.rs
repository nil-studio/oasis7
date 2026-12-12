//! Cold read of a complete accepted Journal prefix. Ordinary execution needs
//! retained digest authority instead of repeating this read.
use super::{suffix_probes, *};
use oasis7_distfs::incremental_page_store::PageStoreError;
use oasis7_formal_protocol::{
    controlled_authority::formal::VerifiedFormalCommitV1,
    incremental_execution::RootSetV1,
    incremental_material::{
        CoreBudget, CoreError, FactBudget, FactReadContextV1, FactRequestV1,
        verify_fact_occurrence_v1,
    },
    incremental_value::ValueNodeReader,
};
use oasis7_world_incremental::{
    incremental_cognition_history::{
        AcceptedCognitionHistoryViewV1, CognitionHistoryIndexQualificationV1,
        CognitionHistoryIndexWorkV1, IndexedCognitionOriginalV1,
        bind_indexed_cognition_original_v1, read_cognition_history_index_point_v1,
    },
    incremental_field_member::MemberRecordError,
    incremental_field_read::WorldFieldReadContextV1,
};

#[derive(Clone, Copy)]
pub struct CognitionAcceptedJournalProbeRequestV2<'a> {
    pub head: &'a VerifiedFormalCommitV1,
    pub roots: &'a RootSetV1,
    pub selected: &'a ReservedValue<AcceptedCognitionHistoryViewV1>,
    pub index: &'a ReservedValue<CognitionHistoryIndexQualificationV1>,
    pub parent: &'a ReservedValue<CognitionJournalAppendParentV2<'a>>,
}

pub struct CognitionAcceptedJournalProbeWorkV2 {
    pub index: CognitionHistoryIndexWorkV1,
    pub core: CoreBudget,
    pub facts: FactBudget,
    pub journal: CognitionJournalFrontierWorkV2,
    /// Extra per-occurrence CPU for existing bounded signed head validation,
    /// canonical preimages and structural metadata comparisons.
    pub provenance_bytes_remaining: u64,
}

#[derive(Debug)]
pub enum CognitionAcceptedJournalProbeErrorV2 {
    Journal(WorldFieldOverlayErrorV1),
    Occurrence(CoreError<PageStoreError>),
    DigestMap(MemberRecordError),
}
impl From<WorldFieldOverlayErrorV1> for CognitionAcceptedJournalProbeErrorV2 {
    fn from(error: WorldFieldOverlayErrorV1) -> Self {
        Self::Journal(error)
    }
}
impl From<ValueTreeError> for CognitionAcceptedJournalProbeErrorV2 {
    fn from(error: ValueTreeError) -> Self {
        Self::Journal(error.into())
    }
}
impl From<ExecutionError> for CognitionAcceptedJournalProbeErrorV2 {
    fn from(error: ExecutionError) -> Self {
        Self::Journal(error.into())
    }
}

pub struct CognitionAcceptedJournalProbeLookupV2<'a> {
    pub head: &'a VerifiedFormalCommitV1,
    pub live: &'a ExecutionFence,
    pub memory: &'a MemoryBudget,
}

/// Evidence for this exact accepted prefix and supplied queries only.
pub struct PreparedCognitionAcceptedJournalProbesV2<'a> {
    rows: ReservedValue<ProbeRows<'a>>,
    head: [u8; 32],
    roots: [u8; 32],
    body: [u8; 32],
}

impl PreparedCognitionAcceptedJournalProbesV2<'_> {
    /// An unmatched existing query proves absence within the completely read
    /// accepted prefix. A query beyond the list denotes no observation.
    pub fn prefix_match<K: MerkleNodeReader>(
        &self,
        ordinal: usize,
        source: CognitionAcceptedJournalProbeLookupV2<'_>,
        tx: &ExecutionTransaction<'_, K>,
        work: &mut CognitionHistoryCborWorkV1,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<([u8; 32], bool)>, CognitionAcceptedJournalProbeErrorV2> {
        suffix_probes::spend_guard(work)?;
        suffix_probes::spend(work, 7 * 32 + 1)?;
        tx.validate_guard(&tx.guard(), source.live)?;
        if self.head != source.head.verified_record_id()
            || self.roots != source.live.parent_roots
            || self.body != source.live.parent_commit
            || !tx.uses_budget(source.memory)
            || !self.rows.uses_budget(source.memory)
        {
            return Err(ValueTreeError::Invalid("Cognition accepted Journal query source").into());
        }
        if cancelled() {
            return Err(ValueTreeError::Cancelled.into());
        }
        Ok(self.rows.match_at(ordinal))
    }
}

/// Qualify queried native Event digests by reading the complete, bounded
/// accepted Journal. Physical original membership and native digest identity
/// are checked separately. For empty Journals the native reader skips the
/// Event and head digest checks.
// dark: #8600
pub fn prepare_cognition_accepted_journal_probes_v2<
    'a,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    D: FnMut() -> bool,
>(
    request: CognitionAcceptedJournalProbeRequestV2<'_>,
    digests: &'a [[u8; 32]],
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
    work: &mut CognitionAcceptedJournalProbeWorkV2,
    cancelled: D,
) -> Result<PreparedCognitionAcceptedJournalProbesV2<'a>, CognitionAcceptedJournalProbeErrorV2> {
    let cancelled = RefCell::new(cancelled);
    let memory = source.memory;
    let parent = request.parent;
    let records = parent.records();
    let cbor = &mut work.journal.cbor;
    if (cancelled.borrow_mut())() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let roots = validate_source(request, read.values.memory, read.values.class, source, cbor)?;
    let (charge, mut rows) = ProbeRows::new(
        digests,
        size_of::<PreparedCognitionAcceptedJournalProbesV2<'_>>(),
        memory,
        cbor,
        || (cancelled.borrow_mut())(),
    )?;
    if records != 0 {
        verify_accepted_range(
            request,
            read,
            source,
            work,
            &cancelled,
            None,
            |_, digest, _, work| {
                rows.observe(digest, work)?;
                Ok(())
            },
        )?;
    } else if parent.sequence() != 0 || parent.last_event_digest().is_some() {
        return Err(ValueTreeError::Invalid("Cognition accepted empty Journal").into());
    }
    if (cancelled.borrow_mut())() || (read.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(PreparedCognitionAcceptedJournalProbesV2 {
        rows: charge.retain(rows),
        head: parent.head_record_id(),
        roots,
        body: parent.head_body_id(),
    })
}

pub(super) fn validate_source(
    request: CognitionAcceptedJournalProbeRequestV2<'_>,
    read_memory: &MemoryBudget,
    read_class: MemoryClass,
    source: &CognitionJournalFrontierReadV2<'_, '_, '_>,
    cbor: &mut CognitionHistoryCborWorkV1,
) -> Result<[u8; 32], CognitionAcceptedJournalProbeErrorV2> {
    let parent = request.parent;
    let records = parent.records();
    let field = CognitionHistoryFieldV1::JournalEvents;
    let memory = source.memory;
    suffix_probes::spend(cbor, 32 * 16 + 8 * 5)?;
    let roots =
        request.roots.digest_bounded_with_work(
            memory,
            MemoryClass::Ordinary,
            &mut |_, bytes| {
                cbor.bytes_remaining = cbor.bytes_remaining.checked_sub(bytes).ok_or(
                    ExecutionError::ResourceLimited("Cognition accepted Journal RootSet work"),
                )?;
                Ok(())
            },
        )?;
    if source.io.class != MemoryClass::Ordinary
        || read_class != MemoryClass::Ordinary
        || !read_memory.same_pool(memory)
        || !source.objects.uses_budget(memory)
        || !parent.uses_budget(memory)
        || !request.selected.uses_budget(memory)
        || !request.index.uses_budget(memory)
        || request.head.verified_record_id() != parent.head_record_id()
        || request.selected.occurrence().head_record_id() != parent.head_record_id()
        || request.selected.occurrence().head_body_id() != parent.head_body_id()
        || request.selected.manifest().roots != parent.roots_id()
        || roots != parent.roots_id()
        || request.index.record_count() != records
    {
        return Err(ValueTreeError::Invalid("Cognition accepted Journal probe parent").into());
    }
    request
        .index
        .validate_binding(field, request.selected.manifest().index_ref(field))?;
    Ok(roots)
}

pub(super) fn verify_accepted_range<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    D: FnMut() -> bool,
>(
    request: CognitionAcceptedJournalProbeRequestV2<'_>,
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
    work: &mut CognitionAcceptedJournalProbeWorkV2,
    cancelled: &RefCell<D>,
    before: Option<&CognitionJournalAppendParentV2<'_>>,
    mut observe: impl FnMut(
        &ReservedValue<IndexedCognitionOriginalV1>,
        [u8; 32],
        &mut WorldFieldReadContextV1<'_, M, R, E, C>,
        &mut CognitionHistoryCborWorkV1,
    ) -> Result<(), CognitionAcceptedJournalProbeErrorV2>,
) -> Result<(), CognitionAcceptedJournalProbeErrorV2> {
    let parent = request.parent;
    let memory = source.memory;
    let mut builder = if let Some(before) = before {
        CognitionHeadHashBuilderV1::append_to(
            before.frontier(),
            memory,
            MemoryClass::Ordinary,
            || (cancelled.borrow_mut())(),
        )?
    } else {
        CognitionHeadHashBuilderV1::new(memory, MemoryClass::Ordinary, || {
            (cancelled.borrow_mut())()
        })?
    };
    let mut previous = before.and_then(CognitionJournalAppendParentV2::last_event_digest);
    let first = before.map_or(0, CognitionJournalAppendParentV2::records);
    for ordinal in first..parent.records() {
        if (cancelled.borrow_mut())() {
            return Err(ValueTreeError::Cancelled.into());
        }
        let point =
            read_cognition_history_index_point_v1(request.index, ordinal, read, &mut work.index)?;
        let row = point.row();
        if row.encoded_bytes > work.journal.cbor.bytes_remaining
            || row.encoded_bytes > work.journal.head.input_bytes_remaining
        {
            return Err(
                ValueTreeError::ResourceLimited("Cognition accepted Journal original").into(),
            );
        }
        // The verified canonical head has at most ten artifact roots and
        // bounded fixed fields. Charge its revalidation/rehashing, the
        // RootSet and fixed provenance checks separately from original IO.
        work.provenance_bytes_remaining = work
            .provenance_bytes_remaining
            .checked_sub(64 << 10)
            .ok_or(ValueTreeError::ResourceLimited(
                "Cognition accepted Journal occurrence work",
            ))?;
        let occurrence = verify_fact_occurrence_v1(
            &FactRequestV1 {
                kind: ExecutionFactKindV1::Event,
                head: request.head,
                roots: request.roots,
                location: row.location,
            },
            &mut FactReadContextV1 {
                originals: &mut source.objects.original_reader(source.io),
                catalog_pages: read.state,
                memory,
                class: MemoryClass::Ordinary,
                core_budget: &mut work.core,
                fact_budget: &mut work.facts,
                cancelled: || (cancelled.borrow_mut())(),
            },
        )
        .map_err(CognitionAcceptedJournalProbeErrorV2::Occurrence)?;
        let schema =
            verify_journal_original(row, source, &mut builder, &mut work.journal, cancelled)?;
        let original = bind_indexed_cognition_original_v1(
            point,
            schema,
            &occurrence,
            request.selected,
            memory,
            || (cancelled.borrow_mut())(),
        )?;
        let semantic = original.schema().semantic();
        if semantic.sequence() != ordinal.checked_add(1) || semantic.parent() != Some(previous) {
            return Err(
                ValueTreeError::Invalid("Cognition accepted Journal sequence or parent").into(),
            );
        }
        let CognitionOriginalIdentityStatusV1::DigestMatched(digest) = semantic.identity_status()
        else {
            return Err(
                ValueTreeError::Invalid("Cognition accepted Journal original digest").into(),
            );
        };
        observe(&original, digest, read, &mut work.journal.cbor)?;
        previous = Some(digest);
    }
    let state = builder.finish(|| (cancelled.borrow_mut())())?;
    let digest = state.digest(
        CognitionHeadHashV1::Journal,
        parent.records(),
        parent.sequence(),
        &mut work.journal.head,
        || (cancelled.borrow_mut())(),
    )?;
    if parent.records() != parent.sequence()
        || Some(digest) != parent.head_digest()
        || previous != parent.last_event_digest()
    {
        return Err(ValueTreeError::Invalid("Cognition accepted Journal native head").into());
    }
    Ok(())
}
