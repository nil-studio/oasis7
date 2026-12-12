//! A retained ordinary digest index qualified by the complete cold local pass.
//! CAS pages are private derived data and do not alter a signed History view.
use super::{accepted_probes, suffix_probes, *};
use oasis7_formal_protocol::incremental_state::StatePageWriter;
use oasis7_formal_protocol::incremental_value::ValueNodeReader;
use oasis7_world_incremental::{
    incremental_cognition_history::{
        CognitionJournalDigestMapBuilderV1, CognitionJournalDigestMapV1,
        CognitionJournalDigestMapWorkV1, CognitionUnchangedJournalDigestMapV1,
        carry_unchanged_cognition_journal_digest_map_v1,
    },
    incremental_field_member::MemberRecordWriteContext,
    incremental_field_read::WorldFieldReadContextV1,
};

pub struct RetainedCognitionJournalDigestWorkV1 {
    pub prefix: CognitionAcceptedJournalProbeWorkV2,
    pub map: CognitionJournalDigestMapWorkV1,
}

#[path = "incremental_cognition_journal_digest_advance.rs"]
mod advance;
pub use advance::*;

/// Immutable native Journal membership for one accepted parent. The original
/// flat head and dense authenticated Event prefix have both been checked.
pub struct RetainedCognitionJournalDigestIndexV1 {
    map: ReservedValue<CognitionJournalDigestMapV1>,
}

impl RetainedCognitionJournalDigestIndexV1 {
    /// Paid point lookup anchored to the actual live transaction parent.
    pub fn read<M, R, E, C, K>(
        &self,
        digest: &[u8; 32],
        source: CognitionAcceptedJournalProbeLookupV2<'_>,
        tx: &ExecutionTransaction<'_, K>,
        read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
        work: &mut RetainedCognitionJournalDigestWorkV1,
    ) -> Result<Option<CognitionHistoryIndexRowV1>, CognitionAcceptedJournalProbeErrorV2>
    where
        M: MerkleNodeReader,
        R: ValueNodeReader,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool,
        K: MerkleNodeReader,
    {
        suffix_probes::spend_guard(&mut work.prefix.journal.cbor)?;
        suffix_probes::spend(&mut work.prefix.journal.cbor, 7 * 32)?;
        tx.validate_guard(&tx.guard(), source.live)?;
        if source.head.verified_record_id() != self.map.head_record_id()
            || source.live.parent_roots != self.map.root_set_id()
            || source.live.parent_commit != self.map.head_body_id()
            || !tx.uses_budget(source.memory)
            || !read.values.memory.same_pool(source.memory)
        {
            return Err(ValueTreeError::Invalid("retained Cognition Journal source").into());
        }
        Ok(CognitionJournalDigestMapV1::read(
            &self.map,
            digest,
            read,
            &mut work.map,
        )?)
    }

    /// Rebind this same private map at the next actual accepted head when its
    /// whole Journal is unchanged. Events added at the successor require a
    /// separately qualified digest-map append.
    pub fn carry_unchanged(
        &self,
        request: CognitionUnchangedJournalDigestMapV1<'_>,
        memory: &MemoryBudget,
        work: &mut CognitionJournalDigestMapWorkV1,
        cancelled: impl FnMut() -> bool,
    ) -> Result<Self, ValueTreeError> {
        Ok(Self {
            map: carry_unchanged_cognition_journal_digest_map_v1(
                &self.map, request, memory, work, cancelled,
            )?,
        })
    }
}

/// Build the fixed-live-owner digest index during the actual accepted
/// original stream, holding only one charged original and path at a time.
// dark: #8600
pub fn prepare_retained_cognition_journal_digest_index_v1<M, R, E, C, W, D, F>(
    request: CognitionAcceptedJournalProbeRequestV2<'_>,
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
    work: &mut RetainedCognitionJournalDigestWorkV1,
    cancelled: F,
) -> Result<RetainedCognitionJournalDigestIndexV1, CognitionAcceptedJournalProbeErrorV2>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter,
    D: FnMut() -> bool,
    F: FnMut() -> bool,
{
    let cancelled = RefCell::new(cancelled);
    if (cancelled.borrow_mut())() {
        return Err(ValueTreeError::Cancelled.into());
    }
    accepted_probes::validate_source(
        request,
        read.values.memory,
        read.values.class,
        source,
        &mut work.prefix.journal.cbor,
    )?;
    if !write.memory.same_pool(source.memory) {
        return Err(ValueTreeError::Invalid("retained Cognition Journal writer pool").into());
    }
    let mut map = CognitionJournalDigestMapBuilderV1::new(
        request.parent,
        request.selected,
        source.memory,
        &mut work.map,
        || (cancelled.borrow_mut())(),
    )?;
    if request.parent.records() != 0 {
        accepted_probes::verify_accepted_range(
            request,
            read,
            source,
            &mut work.prefix,
            &cancelled,
            None,
            |original, _, read, _| {
                map.push(original, read, write, &mut work.map)
                    .map_err(CognitionAcceptedJournalProbeErrorV2::DigestMap)
            },
        )?;
    } else if request.parent.sequence() != 0 || request.parent.last_event_digest().is_some() {
        return Err(ValueTreeError::Invalid("Cognition accepted empty Journal").into());
    }
    Ok(RetainedCognitionJournalDigestIndexV1 {
        map: map
            .finish(|| (cancelled.borrow_mut())() || (read.cancelled)() || (write.cancelled)())?,
    })
}
