//! Prove only the actual signed successor suffix and extend its retained map.
use super::*;
use oasis7_formal_protocol::incremental_material::VerifiedFactHistoryExtensionV1;
use oasis7_world_incremental::incremental_cognition_history::{
    CognitionHistoryIndexQualificationV1, CognitionHistoryIndexWorkV1,
    CognitionJournalDigestMapSuccessorV1, prepare_cognition_history_index_append_v1,
};

#[derive(Clone, Copy)]
pub struct RetainedCognitionJournalDigestAdvanceV1<'a> {
    pub before: CognitionAcceptedJournalProbeRequestV2<'a>,
    pub after: CognitionAcceptedJournalProbeRequestV2<'a>,
    pub extension: &'a ReservedValue<VerifiedFactHistoryExtensionV1>,
}

pub struct RetainedCognitionJournalDigestAdvanceWorkV1 {
    pub retained: RetainedCognitionJournalDigestWorkV1,
    pub locator_replay: CognitionHistoryIndexWorkV1,
}

impl RetainedCognitionJournalDigestIndexV1 {
    /// The old map continues to represent only its old accepted head. A new
    /// owner is returned after replaying the exact new locator and flat head.
    pub fn advance<M, R, E, C, W, D, F>(
        &self,
        request: RetainedCognitionJournalDigestAdvanceV1<'_>,
        read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
        write: &mut MemberRecordWriteContext<'_, W, D>,
        source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
        work: &mut RetainedCognitionJournalDigestAdvanceWorkV1,
        cancelled: F,
    ) -> Result<Self, CognitionAcceptedJournalProbeErrorV2>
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
        let before = request.before;
        let after = request.after;
        for endpoint in [before, after] {
            accepted_probes::validate_source(
                endpoint,
                read.values.memory,
                read.values.class,
                source,
                &mut work.retained.prefix.journal.cbor,
            )?;
        }
        if !write.memory.same_pool(source.memory) {
            return Err(ValueTreeError::Invalid("retained Cognition Journal writer pool").into());
        }
        let mut map = CognitionJournalDigestMapBuilderV1::append_after_acceptance(
            &self.map,
            CognitionJournalDigestMapSuccessorV1 {
                before: before.selected,
                after: after.selected,
                after_parent: after.parent,
                extension: request.extension,
            },
            source.memory,
            &mut work.retained.map,
            || (cancelled.borrow_mut())(),
        )?;
        let mut locator: Option<ReservedValue<CognitionHistoryIndexQualificationV1>> = None;
        accepted_probes::verify_accepted_range(
            after,
            read,
            source,
            &mut work.retained.prefix,
            &cancelled,
            Some(before.parent),
            |row, _, read, _| {
                if row.row().location.height != after.roots.height {
                    return Err(ValueTreeError::Invalid(
                        "retained Cognition Journal successor Event height",
                    )
                    .into());
                }
                locator = Some(
                    prepare_cognition_history_index_append_v1(
                        locator.as_ref().unwrap_or(before.index),
                        row.row(),
                        read,
                        write,
                        &mut work.locator_replay,
                    )
                    .map_err(CognitionAcceptedJournalProbeErrorV2::DigestMap)?,
                );
                map.push(row, read, write, &mut work.retained.map)
                    .map_err(CognitionAcceptedJournalProbeErrorV2::DigestMap)
            },
        )?;
        locator
            .ok_or(ValueTreeError::Invalid(
                "retained Cognition Journal successor locator",
            ))?
            .validate_binding(
                CognitionHistoryFieldV1::JournalEvents,
                after
                    .selected
                    .manifest()
                    .index_ref(CognitionHistoryFieldV1::JournalEvents),
            )?;
        Ok(Self {
            map: map.finish(|| {
                (cancelled.borrow_mut())() || (read.cancelled)() || (write.cancelled)()
            })?,
        })
    }
}
