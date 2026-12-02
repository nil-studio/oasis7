//! Authenticated historical Event occurrences. This is raw provenance, not a
//! WorldEvent decoder, complete execution closure, authority grant or GC root.
use super::*;
use formal::bounded_context::FormalBoundedContextV1;

#[path = "incremental_event_history_extension.rs"]
mod extension;
pub use extension::*;

#[path = "incremental_candidate_event_fact.rs"]
mod candidate;
pub use candidate::*;

#[path = "incremental_fact_occurrence.rs"]
mod fact;
pub use fact::*;

/// Shared authenticated metadata, never constructed from public caller values.
#[derive(Debug, Clone, Copy)]
struct FactBinding {
    record: [u8; 32],
    roots: [u8; 32],
    head_body: [u8; 32],
    fact_body: [u8; 32],
    kind: ExecutionFactKindV1,
    location: EventFactLocationV1,
    original_bytes: u64,
    class: MemoryClass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventFactLocationV1 {
    pub height: u64,
    pub ordinal: u64,
    pub original: [u8; 32],
}
pub struct EventFactRequestV1<'a> {
    pub head: &'a VerifiedFormalCommitV1,
    pub roots: &'a RootSetV1,
    pub location: EventFactLocationV1,
}
pub struct EventFactReadContextV1<'a, O, R, C> {
    pub originals: &'a mut O,
    pub catalog_pages: &'a R,
    pub memory: &'a MemoryBudget,
    pub class: MemoryClass,
    pub core_budget: &'a mut CoreBudget,
    pub fact_budget: &'a mut FactBudget,
    pub cancelled: C,
}
/// Private construction; no caller-supplied success flag or original bytes can
/// mint this proof. Its exact accepted head must accompany any later consumer.
#[derive(Debug)]
pub struct VerifiedEventFactOccurrenceV1 {
    head_record: [u8; 32],
    roots: [u8; 32],
    head_body: [u8; 32],
    event_body: [u8; 32],
    location: EventFactLocationV1,
    original_bytes: u64,
    class: MemoryClass,
}
impl VerifiedEventFactOccurrenceV1 {
    pub fn allocation_class(&self) -> MemoryClass {
        self.class
    }
    pub fn head_record_id(&self) -> [u8; 32] {
        self.head_record
    }
    pub fn roots_id(&self) -> [u8; 32] {
        self.roots
    }
    pub fn head_body_id(&self) -> [u8; 32] {
        self.head_body
    }
    pub fn event_body_id(&self) -> [u8; 32] {
        self.event_body
    }
    pub fn location(&self) -> EventFactLocationV1 {
        self.location
    }
    pub fn original_bytes(&self) -> u64 {
        self.original_bytes
    }
}

fn event_head_binding<E>(
    head: &VerifiedFormalCommitV1,
    roots: &RootSetV1,
) -> Result<([u8; 32], [u8; 32]), CoreError<E>> {
    event_record_binding(head.record(), roots, None)
}

fn metered_fact_digest<E>(
    ctx: &mut FormalBoundedContextV1<'_>,
    compute: impl FnOnce(
        &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<[u8; 32], ExecutionError>,
) -> Result<[u8; 32], CoreError<E>> {
    let mut first = None;
    let value = compute(&mut |steps, bytes| {
        ctx.charge(steps, bytes).map_err(|error| {
            first.get_or_insert(error);
            ExecutionError::ResourceLimited("fact digest Work")
        })
    });
    if let Some(error) = first {
        return Err(BindingError::from(error).into());
    }
    Ok(value?)
}

fn event_record_binding<E>(
    record: &formal::CanonicalRecordV1,
    roots: &RootSetV1,
    mut bounded: Option<&mut FormalBoundedContextV1<'_>>,
) -> Result<([u8; 32], [u8; 32]), CoreError<E>> {
    match bounded.as_deref_mut() {
        Some(ctx) => record.validate_with_work(&mut |n| ctx.charge(1, n as u64)),
        None => record.validate(),
    }
    .map_err(BindingError::from)?;
    if !incremental::is_iws_record(record.schema_version) {
        return Err(CoreError::Invalid(
            "event history requires IWS accepted head",
        ));
    }
    let roots_id = if let Some(ctx) = bounded {
        ctx.charge(
            1,
            (record.after_state_root.len()
                + record.world.world_id.len()
                + record.world.genesis_digest.len()) as u64,
        )
        .map_err(BindingError::from)?;
        metered_fact_digest(ctx, |pay| roots.checked_digest_with_work(pay))?
    } else {
        roots.digest()?
    };
    if role(record, ArtifactRole::IncrementalRootSet)? != roots_id
        || record.after_state_root != hex::encode(roots_id)
        || record.world.world_id != roots.world_id
        || record.world.genesis_digest != hex::encode(roots.genesis_config)
        || roots.height.checked_add(1) != Some(record.position)
    {
        return Err(CoreError::Invalid("event history head/root binding"));
    }
    Ok((roots_id, role(record, ArtifactRole::IncrementalCommitBody)?))
}

pub struct CurrentEventFactRequestV1<'a> {
    pub head: &'a VerifiedFormalCommitV1,
    pub core: &'a ReservedValue<CheckedCommitCore>,
    pub originals: &'a ReservedValue<CheckedFactOriginals>,
    pub ordinal: u64,
}

/// Bind an actually observed current occurrence to its exact accepted head.
/// No original IO is repeated: the private observation was minted only after
/// stream/hash/length verification of every occurrence in this same FactSet.
/// Neither prepared content alone nor a caller-reported length is sufficient.
pub fn bind_checked_current_event_fact_v1(
    request: &CurrentEventFactRequestV1<'_>,
    memory: &MemoryBudget,
    mut cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<VerifiedEventFactOccurrenceV1>, CoreError<std::convert::Infallible>> {
    let (mut workspace, binding) = checked_current_event_fact_binding(
        request.head.record(),
        request.core,
        request.originals,
        request.ordinal,
        memory,
        &mut cancelled,
    )?;
    let charge = workspace
        .split(std::mem::size_of::<VerifiedEventFactOccurrenceV1>())
        .map_err(|_| CoreError::Invalid("current event summary accounting"))?;
    Ok(charge.retain(VerifiedEventFactOccurrenceV1 {
        head_record: binding.record,
        roots: binding.roots,
        head_body: binding.body,
        event_body: binding.body,
        location: binding.location,
        original_bytes: binding.original_bytes,
        class: MemoryClass::Ordinary,
    }))
}

struct CurrentEventFactBinding {
    record: [u8; 32],
    roots: [u8; 32],
    body: [u8; 32],
    location: EventFactLocationV1,
    original_bytes: u64,
}
fn checked_current_event_fact_binding(
    record: &formal::CanonicalRecordV1,
    core: &ReservedValue<CheckedCommitCore>,
    originals: &ReservedValue<CheckedFactOriginals>,
    ordinal: u64,
    memory: &MemoryBudget,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<
    (
        oasis7_proto::memory_budget::MemoryReservation,
        CurrentEventFactBinding,
    ),
    CoreError<std::convert::Infallible>,
> {
    checked_current_fact_binding(
        record,
        core,
        originals,
        (ordinal, ExecutionFactKindV1::Event),
        memory,
        None,
        cancelled,
    )
}
fn checked_current_fact_binding(
    record: &formal::CanonicalRecordV1,
    core: &ReservedValue<CheckedCommitCore>,
    originals: &ReservedValue<CheckedFactOriginals>,
    (ordinal, kind): (u64, ExecutionFactKindV1),
    memory: &MemoryBudget,
    mut bounded: Option<&mut FormalBoundedContextV1<'_>>,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<
    (
        oasis7_proto::memory_budget::MemoryReservation,
        CurrentEventFactBinding,
    ),
    CoreError<std::convert::Infallible>,
> {
    if cancelled() {
        return Err(CoreError::Cancelled);
    }
    if !core.uses_budget(memory)
        || !originals.uses_budget(memory)
        || !core.facts.uses_budget(memory)
        || core.reserved_bytes() < std::mem::size_of::<CheckedCommitCore>()
        || originals.reserved_bytes() < std::mem::size_of::<CheckedFactOriginals>()
    {
        return Err(CoreError::Invalid("current event observation pool/charge"));
    }
    let workspace = memory
        .reserve(128 << 10, MemoryClass::Ordinary)
        .map_err(ExecutionError::Memory)?;
    let (roots_id, body_id) = event_record_binding(record, &core.roots, bounded.as_deref_mut())?;
    let body_digest = if let Some(ctx) = bounded.as_deref_mut() {
        ctx.charge(
            1,
            (core.body.scope.world_id.len() + record.request_digest.len() + 4 * 32) as u64,
        )
        .map_err(BindingError::from)?;
        metered_fact_digest(ctx, |pay| core.body.digest_with_work(pay))?
    } else {
        core.body.digest()?
    };
    if body_digest != body_id
        || core.body.roots != roots_id
        || !core.body.scope.matches(&core.roots)
        || core.body.height != core.roots.height
        || hex::encode(core.body.operation) != record.request_digest
        || core.body.history != role(record, ArtifactRole::IncrementalHistoryPrefix)?
        || originals.body_id() != body_id
        || originals.fact_set_id() != core.body.facts
    {
        return Err(CoreError::Invalid(
            "current event observation head/body/facts",
        ));
    }
    let ordinal_index = usize::try_from(ordinal)
        .map_err(|_| CoreError::Invalid("current event ordinal overflow"))?;
    let fact = core
        .facts
        .facts
        .get(ordinal_index)
        .filter(|fact| fact.kind == kind)
        .ok_or(CoreError::Invalid("current event fact occurrence"))?;
    let observed = originals
        .checked_occurrence(ordinal_index, memory)
        .map_err(CoreError::Invalid)?
        .ok_or(CoreError::Invalid("current event observation missing"))?;
    if observed.kind != fact.kind || observed.id != fact.id {
        return Err(CoreError::Invalid("current event observed identity"));
    }
    let head_record = if let Some(ctx) = bounded {
        record
            .validate_with_work(&mut |n| ctx.charge(1, n as u64))
            .map_err(BindingError::from)?;
        let id =
            formal::normal_frozen_hash_bounded(formal::CANONICAL_RECORD_ID_DOMAIN_V1, record, ctx)
                .map_err(BindingError::from)?;
        ctx.charge(1, id.len() as u64).map_err(BindingError::from)?;
        crate::incremental_history::wire::parse_hash(&id)?
    } else {
        crate::incremental_history::wire::parse_hash(
            &record.record_id().map_err(BindingError::from)?,
        )?
    };
    if head_record != core.candidate_record_id() {
        return Err(CoreError::Invalid("current event core record identity"));
    }
    if cancelled() {
        return Err(CoreError::Cancelled);
    }
    Ok((
        workspace,
        CurrentEventFactBinding {
            record: head_record,
            roots: roots_id,
            body: body_id,
            location: EventFactLocationV1 {
                height: core.roots.height,
                ordinal,
                original: fact.id,
            },
            original_bytes: observed.bytes,
        },
    ))
}

/// The height/ordinal is only an untrusted lookup hint. In-prefix missing
/// catalog content is corruption, never authenticated absence. This does not
/// decode WorldEvent or assume that all Event bytes have that particular type.
pub fn verify_event_fact_occurrence_v1<
    O: OriginalObjectStreamReader,
    R: MerkleNodeReader,
    C: FnMut() -> bool,
>(
    request: &EventFactRequestV1<'_>,
    context: &mut EventFactReadContextV1<'_, O, R, C>,
) -> Result<ReservedValue<VerifiedEventFactOccurrenceV1>, CoreError<O::Error>> {
    let (mut workspace, binding) =
        verify_fact_binding(request, ExecutionFactKindV1::Event, context)?;
    let charge = workspace
        .split(std::mem::size_of::<VerifiedEventFactOccurrenceV1>())
        .map_err(|_| CoreError::Invalid("event history summary accounting"))?;
    Ok(charge.retain(VerifiedEventFactOccurrenceV1 {
        head_record: binding.record,
        roots: binding.roots,
        head_body: binding.head_body,
        event_body: binding.fact_body,
        location: binding.location,
        original_bytes: binding.original_bytes,
        class: binding.class,
    }))
}
fn verify_fact_binding<O: OriginalObjectStreamReader, R: MerkleNodeReader, C: FnMut() -> bool>(
    request: &EventFactRequestV1<'_>,
    kind: ExecutionFactKindV1,
    context: &mut EventFactReadContextV1<'_, O, R, C>,
) -> Result<(oasis7_proto::memory_budget::MemoryReservation, FactBinding), CoreError<O::Error>> {
    let EventFactReadContextV1 {
        originals,
        catalog_pages,
        memory,
        class,
        core_budget,
        fact_budget,
        cancelled,
    } = context;
    if cancelled() {
        return Err(CoreError::Cancelled);
    }
    if originals.allocation_class() != *class
        || !originals.allocation_budget().same_pool(memory)
        || catalog_pages.allocation_class() != Some(*class)
        || catalog_pages
            .allocation_budget()
            .is_none_or(|p| !p.same_pool(memory))
    {
        return Err(CoreError::Invalid("event history source pool/class"));
    }
    // Covers the bounded header decoders, catalog path metadata and summary.
    let workspace = memory
        .reserve(128 * 1024, *class)
        .map_err(ExecutionError::Memory)?;
    let record = request.head.record();
    let (roots_id, head_body) = event_head_binding(request.head, request.roots)?;
    if request.location.height > request.roots.height {
        return Err(CoreError::Invalid("event history head/root binding"));
    }
    let body = CommitBodyV1::from_canonical_bytes(&load(
        *originals,
        &head_body,
        HISTORY_MAX_HEADER_BYTES,
        memory,
        core_budget,
        cancelled,
    )?)?;
    if !body.scope.matches(request.roots)
        || body.height != request.roots.height
        || body.roots != roots_id
        || hex::encode(body.operation) != record.request_digest
        || body.history != role(record, ArtifactRole::IncrementalHistoryPrefix)?
    {
        return Err(CoreError::Invalid("event history accepted body binding"));
    }
    let (event_body, body) = if request.location.height == body.height {
        (head_body, body)
    } else {
        let entry = with_pages(*catalog_pages, core_budget, cancelled, |source, _| {
            body.catalog_before
                .lookup(CatalogQueryV1::Height(request.location.height), source)
                .map_err(CoreError::Execution)
        })?
        .ok_or(CoreError::Invalid(
            "event history height absent from accepted prefix",
        ))?;
        let old = CommitBodyV1::from_canonical_bytes(&load(
            *originals,
            &entry.commit,
            HISTORY_MAX_HEADER_BYTES,
            memory,
            core_budget,
            cancelled,
        )?)?;
        if old.scope != body.scope
            || old.height != entry.height
            || old.parent_commit != entry.parent_commit
        {
            return Err(CoreError::Invalid("event history catalog/body binding"));
        }
        (entry.commit, old)
    };
    let prefix = HistoryPrefixV1::from_canonical_bytes(&load(
        *originals,
        &body.history,
        HISTORY_MAX_HEADER_BYTES,
        memory,
        core_budget,
        cancelled,
    )?)?;
    let segment = HistorySegmentV1::from_canonical_bytes(&load(
        *originals,
        &prefix.segment,
        HISTORY_MAX_HEADER_BYTES,
        memory,
        core_budget,
        cancelled,
    )?)?;
    if prefix.scope != body.scope
        || prefix.count
            != body
                .height
                .checked_add(1)
                .ok_or(CoreError::Invalid("event history height overflow"))?
        || segment.scope != body.scope
        || segment.height != body.height
        || segment.parent_commit != body.parent_commit
        || segment.operation != body.operation
        || segment.after_roots != body.roots
        || segment.transition != body.transition
        || segment.facts != body.facts
    {
        return Err(CoreError::Invalid("event history prefix/segment binding"));
    }
    let facts = FactSetV1::from_canonical_bytes_in_class(
        &load(
            *originals,
            &body.facts,
            256 * 1024,
            memory,
            core_budget,
            cancelled,
        )?,
        memory,
        *class,
    )?;
    let ordinal = usize::try_from(request.location.ordinal)
        .map_err(|_| CoreError::Invalid("event fact ordinal overflow"))?;
    if facts.scope != body.scope
        || facts.operation != body.operation
        || facts
            .facts
            .get(ordinal)
            .is_none_or(|fact| fact.kind != kind || fact.id != request.location.original)
    {
        return Err(CoreError::Invalid("event fact occurrence binding"));
    }
    if fact_budget.facts_remaining == 0 {
        return Err(CoreError::ResourceLimited(
            "event fact occurrence allowance",
        ));
    }
    fact_budget.facts_remaining -= 1;
    let admitted = fact_budget
        .max_fact_bytes
        .min(fact_budget.original_bytes_remaining);
    fact_budget.original_bytes_remaining -= admitted;
    let bytes = fact_material::verify_original_stream_observed(
        *originals,
        &request.location.original,
        admitted,
        memory,
        *class,
        cancelled,
        |_| {},
    )?;
    fact_budget.original_bytes_remaining += admitted - bytes;
    if cancelled() {
        return Err(CoreError::Cancelled);
    }
    let head_record = crate::incremental_history::wire::parse_hash(
        &record.record_id().map_err(BindingError::from)?,
    )?;
    Ok((
        workspace,
        FactBinding {
            record: head_record,
            roots: roots_id,
            head_body,
            fact_body: event_body,
            kind,
            location: request.location,
            original_bytes: bytes,
            class: *class,
        },
    ))
}

/// Fixed metadata admission only: no original, catalog or history lookup and
/// no change of accepted head, occurrence kind/location or content identity.
fn readmit_fact_binding_ordinary<E>(
    binding: FactBinding,
    head: &VerifiedFormalCommitV1,
    roots: &RootSetV1,
    memory: &MemoryBudget,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(oasis7_proto::memory_budget::MemoryReservation, FactBinding), CoreError<E>> {
    if binding.class != MemoryClass::Recovery {
        return Err(CoreError::Invalid(
            "fact readmission requires Recovery proof",
        ));
    }
    // Same bounded encoder workspace used by current/head binding operations;
    // this admission also includes the fixed output carrier split below.
    let workspace = memory
        .reserve(128 << 10, MemoryClass::Ordinary)
        .map_err(ExecutionError::Memory)?;
    let (roots_id, head_body) = event_head_binding(head, roots)?;
    let record = crate::incremental_history::wire::parse_hash(
        &head.record().record_id().map_err(BindingError::from)?,
    )?;
    if binding.record != record
        || binding.roots != roots_id
        || binding.head_body != head_body
        || binding.location.height > roots.height
    {
        return Err(CoreError::Invalid(
            "fact readmission exact accepted binding",
        ));
    }
    if cancelled() {
        return Err(CoreError::Cancelled);
    }
    Ok((
        workspace,
        FactBinding {
            class: MemoryClass::Ordinary,
            ..binding
        },
    ))
}

/// Re-admit a real Recovery Event proof without re-reading its original/H.
/// The kind remains strictly Event; this is not a generic Fact conversion.
pub fn readmit_event_fact_occurrence_ordinary_v1(
    occurrence: &ReservedValue<VerifiedEventFactOccurrenceV1>,
    head: &VerifiedFormalCommitV1,
    roots: &RootSetV1,
    memory: &MemoryBudget,
    mut cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<VerifiedEventFactOccurrenceV1>, CoreError<std::convert::Infallible>> {
    if cancelled() {
        return Err(CoreError::Cancelled);
    }
    if !occurrence.uses_budget(memory)
        || occurrence.reserved_bytes() < std::mem::size_of::<VerifiedEventFactOccurrenceV1>()
    {
        return Err(CoreError::Invalid("event readmission pool/charge"));
    }
    let (mut workspace, binding) = readmit_fact_binding_ordinary(
        FactBinding {
            record: occurrence.head_record,
            roots: occurrence.roots,
            head_body: occurrence.head_body,
            fact_body: occurrence.event_body,
            kind: ExecutionFactKindV1::Event,
            location: occurrence.location,
            original_bytes: occurrence.original_bytes,
            class: occurrence.class,
        },
        head,
        roots,
        memory,
        &mut cancelled,
    )?;
    let charge = workspace
        .split(std::mem::size_of::<VerifiedEventFactOccurrenceV1>())
        .map_err(|_| CoreError::Invalid("event readmission accounting"))?;
    Ok(charge.retain(VerifiedEventFactOccurrenceV1 {
        head_record: binding.record,
        roots: binding.roots,
        head_body: binding.head_body,
        event_body: binding.fact_body,
        location: binding.location,
        original_bytes: binding.original_bytes,
        class: binding.class,
    }))
}
