//! A real accepted Domain original joined to an authenticated Journal point.
//! This proves only one indexed original, not an accepted History index root,
//! complete tick, durable GEN, authority to execute, or cache promotion.
use super::*;
use crate::incremental_domain_event_proof::VerifiedDomainEventOccurrenceV1;

/// Keeps the physically read Journal locator and the accepted semantic original
/// alive together. No caller-supplied row, digest, or success flag can mint it.
pub struct RuntimeJournalDomainOriginalV1<'event> {
    point: ReservedValue<RuntimeHistoryIndexPointV1>,
    semantic: ReservedValue<VerifiedDomainEventOccurrenceV1<'event>>,
    head_record: [u8; 32],
    roots: [u8; 32],
}

impl RuntimeJournalDomainOriginalV1<'_> {
    pub fn row(&self) -> RuntimeHistoryIndexRowV1 {
        self.point.row()
    }

    pub fn ordinal(&self) -> u64 {
        self.point.ordinal()
    }

    pub fn root(&self) -> &StateRootV1 {
        self.point.root()
    }

    pub fn event(&self) -> &oasis7_world_state::WorldEvent {
        self.semantic.event()
    }

    pub fn domain(&self) -> &oasis7_world_state::DomainEvent {
        self.semantic.domain()
    }

    pub fn head_record_id(&self) -> [u8; 32] {
        self.head_record
    }

    pub fn roots_id(&self) -> [u8; 32] {
        self.roots
    }
}

/// Join only retained, private owners: actual authenticated physical Journal
/// point plus a genuinely signed Event occurrence whose concrete WorldEvent
/// was already canonically checked against original bytes. An accepted RootSet
/// must separately bind this index root before treating it as committed History.
pub fn bind_runtime_journal_domain_original_v1<'event>(
    point: ReservedValue<RuntimeHistoryIndexPointV1>,
    semantic: ReservedValue<VerifiedDomainEventOccurrenceV1<'event>>,
    memory: &MemoryBudget,
    work: &mut RuntimeHistoryIndexWorkV1,
    mut cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<RuntimeJournalDomainOriginalV1<'event>>, ValueTreeError> {
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    let source = semantic.occurrence();
    let row = point.row();
    if point.lane() != RuntimeHistoryLaneV1::Journal
        || point.allocation_class() != MemoryClass::Ordinary
        || semantic.allocation_class() != MemoryClass::Ordinary
        || source.allocation_class() != MemoryClass::Ordinary
        || !point.uses_budget(memory)
        || !semantic.uses_budget(memory)
        || point.reserved_bytes() < POINT_CARRIER
        || semantic.reserved_bytes()
            < std::mem::size_of::<VerifiedDomainEventOccurrenceV1<'event>>()
        || row.location != source.location()
        || row.encoded_bytes != source.original_bytes()
    {
        return Err(ValueTreeError::Invalid(
            "Runtime Journal Domain original binding",
        ));
    }
    work.step()?;
    let fee = memory.reserve(
        std::mem::size_of::<RuntimeJournalDomainOriginalV1<'event>>() + 128,
        MemoryClass::Ordinary,
    )?;
    let head_record = source.head_record_id();
    let roots = source.roots_id();
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(fee.retain(RuntimeJournalDomainOriginalV1 {
        point,
        semantic,
        head_record,
        roots,
    }))
}
