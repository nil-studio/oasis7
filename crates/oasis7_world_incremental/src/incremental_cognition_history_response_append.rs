//! Provisional ordinary response-original and locator contribution. Acceptance
//! still requires the actual candidate/receiver and response semantic gates.
use super::*;
use crate::{
    incremental_field_member::MemberRecordWriteContext,
    incremental_field_overlay::WorldFieldOverlayErrorV1,
    incremental_field_read::WorldFieldReadContextV1,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, ExecutionTransaction, PreparedGuard},
    incremental_material::FactLocationV1,
    incremental_state::{MerkleNodeReader, StatePageWriter},
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};

pub struct CognitionResponseAppendRequestV1<'a> {
    pub record: CognitionHistoryRecordRefV1<'a>,
    pub parent_view: &'a ReservedValue<AcceptedCognitionHistoryViewV1>,
    pub parent_current: &'a ReservedValue<CognitionHistoryCurrentBindingV1>,
    pub parent_index: &'a ReservedValue<CognitionHistoryIndexQualificationV1>,
    pub guard: &'a PreparedGuard,
    pub live: &'a ExecutionFence,
}
pub fn contribute_cognition_response_append_v1<K, M, R, E, C, W, D, O, S>(
    request: CognitionResponseAppendRequestV1<'_>,
    transaction: &mut ExecutionTransaction<'_, K>,
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    originals: &mut CognitionHistoryWriteContextV1<'_, O>,
    sink: &mut S,
    work: &mut CognitionHistoryIndexWorkV1,
) -> Result<ReservedValue<CognitionHistoryIndexQualificationV1>, WorldFieldOverlayErrorV1>
where
    K: MerkleNodeReader,
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter + ValueNodeReader,
    D: FnMut() -> bool,
    O: FnMut() -> bool,
    S: CognitionHistoryOriginalSinkV1,
{
    transaction.contribute(|tx| {
        tx.validate_guard(request.guard, request.live)?;
        read.check()?;
        if request.record.field() != CognitionHistoryFieldV1::Responses
            || request.record.ordinal() != request.parent_index.record_count()
        {
            return Err(ValueTreeError::Invalid("Cognition response append parent").into());
        }
        let height = OrdinaryAppendParent {
            view: request.parent_view,
            current: request.parent_current,
            index: request.parent_index,
        }
        .validate(
            CognitionHistoryFieldV1::Responses,
            tx,
            AppendPools {
                memory: read.values.memory,
                class: read.values.class,
                write: write.memory,
                originals: originals.memory,
            },
            "Cognition response append parent",
            "Cognition response append height",
        )?;
        let ordinal = u64::try_from(tx.ordered_fact_count())
            .map_err(|_| ValueTreeError::Invalid("Cognition response append fact ordinal"))?;
        let original = contribute_cognition_history_original_v1(
            request.record,
            tx,
            originals,
            sink,
            request.guard,
            request.live,
        )?;
        let index = prepare_cognition_history_index_append_v1(
            request.parent_index,
            CognitionHistoryIndexRowV1 {
                location: FactLocationV1 {
                    height,
                    ordinal,
                    original: *original.id(),
                },
                encoded_bytes: original.encoded_bytes(),
            },
            read,
            write,
            work,
        )?;
        if (originals.cancelled)() || (write.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
        read.check()?;
        Ok(index)
    })
}

/// The accepted source shared by ordinary History original contributors.
pub(super) struct OrdinaryAppendParent<'a> {
    pub(super) view: &'a ReservedValue<AcceptedCognitionHistoryViewV1>,
    pub(super) current: &'a ReservedValue<CognitionHistoryCurrentBindingV1>,
    pub(super) index: &'a ReservedValue<CognitionHistoryIndexQualificationV1>,
}

pub(super) struct AppendPools<'a> {
    pub(super) memory: &'a MemoryBudget,
    pub(super) class: MemoryClass,
    pub(super) write: &'a MemoryBudget,
    pub(super) originals: &'a MemoryBudget,
}

impl OrdinaryAppendParent<'_> {
    pub(super) fn validate<K: MerkleNodeReader>(
        self,
        field: CognitionHistoryFieldV1,
        tx: &ExecutionTransaction<'_, K>,
        pools: AppendPools<'_>,
        parent_error: &'static str,
        height_error: &'static str,
    ) -> Result<u64, ValueTreeError> {
        let memory = pools.memory;
        let fence = tx.parent_fence();
        if pools.class != MemoryClass::Ordinary
            || self.view.class() != MemoryClass::Ordinary
            || self.current.class() != MemoryClass::Ordinary
            || self.index.class() != MemoryClass::Ordinary
            || !tx.uses_budget(memory)
            || !pools.write.same_pool(memory)
            || !pools.originals.same_pool(memory)
            || !self.view.uses_budget(memory)
            || !self.current.uses_budget(memory)
            || !self.index.uses_budget(memory)
            || !self.current.enabled()
            || self.current.roots_id() != fence.parent_roots
            || self.current.head_record_id() != self.view.occurrence().head_record_id()
            || self.view.occurrence().head_body_id() != fence.parent_commit
            || self.view.manifest().roots != fence.parent_roots
        {
            return Err(ValueTreeError::Invalid(parent_error));
        }
        self.index
            .validate_binding(field, self.view.manifest().index_ref(field))?;
        self.view
            .occurrence()
            .location()
            .height
            .checked_add(1)
            .ok_or(ValueTreeError::Invalid(height_error))
    }
}
