//! Ordered ordinary Journal original/locator contribution. The receiver
//! still verifies lifecycle, current head, frontier and the signed manifest.
use super::{
    response_append::{AppendPools, OrdinaryAppendParent},
    *,
};
use crate::{
    incremental_field_member::MemberRecordWriteContext,
    incremental_field_overlay::WorldFieldOverlayErrorV1,
    incremental_field_read::WorldFieldReadContextV1,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionFence, ExecutionTransaction, PreparedGuard},
    incremental_material::FactLocationV1,
    incremental_state::{MerkleNodeReader, StatePageWriter},
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use std::mem::size_of;

pub struct CognitionJournalAppendRequestV1<'a> {
    pub records: &'a [CognitionHistoryRecordRefV1<'a>],
    pub parent_view: &'a ReservedValue<AcceptedCognitionHistoryViewV1>,
    pub parent_current: &'a ReservedValue<CognitionHistoryCurrentBindingV1>,
    pub parent_index: &'a ReservedValue<CognitionHistoryIndexQualificationV1>,
    pub guard: &'a PreparedGuard,
    pub live: &'a ExecutionFence,
}

/// Provisional locator evidence for the lifecycle and original-head owners.
/// The enclosing transaction still owns the actual ordered Event facts.
pub struct CognitionJournalAppendV1 {
    index: ReservedValue<CognitionHistoryIndexQualificationV1>,
    rows: Vec<CognitionHistoryIndexRowV1>,
    operation: PreparedGuard,
    parent_head: [u8; 32],
}

impl CognitionJournalAppendV1 {
    pub fn index(&self) -> &ReservedValue<CognitionHistoryIndexQualificationV1> {
        &self.index
    }

    pub fn rows(&self) -> &[CognitionHistoryIndexRowV1] {
        &self.rows
    }

    /// A later frontier contribution must use the exact provisional branch
    /// which appended these Event facts, even when its revision has advanced.
    pub fn validate_frontier_source<K: MerkleNodeReader>(
        &self,
        parent_head: [u8; 32],
        transaction: &ExecutionTransaction<'_, K>,
    ) -> Result<(), ExecutionError> {
        transaction.validate_exact_transaction_identity(&self.operation)?;
        if self.parent_head != parent_head {
            return Err(ExecutionError::Invalid(
                "Cognition Journal append parent head",
            ));
        }
        Ok(())
    }
}

pub fn contribute_cognition_journal_append_v1<K, M, R, E, C, W, D, O, S>(
    request: CognitionJournalAppendRequestV1<'_>,
    transaction: &mut ExecutionTransaction<'_, K>,
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    originals: &mut CognitionHistoryWriteContextV1<'_, O>,
    sink: &mut S,
    work: &mut CognitionHistoryIndexWorkV1,
) -> Result<Option<ReservedValue<CognitionJournalAppendV1>>, WorldFieldOverlayErrorV1>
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
        let field = CognitionHistoryFieldV1::JournalEvents;
        let memory = read.values.memory;
        let height = OrdinaryAppendParent {
            view: request.parent_view,
            current: request.parent_current,
            index: request.parent_index,
        }
        .validate(
            field,
            tx,
            AppendPools {
                memory,
                class: read.values.class,
                write: write.memory,
                originals: originals.memory,
            },
            "Cognition Journal append parent",
            "Cognition Journal append height",
        )?;
        let count = u64::try_from(request.records.len())
            .map_err(|_| ValueTreeError::Invalid("Cognition Journal append count"))?;
        if count == 0 {
            return Ok(None);
        }
        if count > originals.records_remaining {
            return Err(ValueTreeError::ResourceLimited("Cognition original records").into());
        }
        let mut next = request.parent_index.record_count();
        for record in request.records {
            check(read, write, originals)?;
            if record.field() != field || record.ordinal() != next {
                return Err(ValueTreeError::Invalid("Cognition Journal append order").into());
            }
            next = next
                .checked_add(1)
                .ok_or(ValueTreeError::Invalid("Cognition Journal append count"))?;
        }
        let bytes = request
            .records
            .len()
            .checked_mul(size_of::<CognitionHistoryIndexRowV1>())
            .and_then(|bytes| bytes.checked_add(size_of::<CognitionJournalAppendV1>()))
            .ok_or(ValueTreeError::Invalid("Cognition Journal append capacity"))?;
        let fee = memory
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(ValueTreeError::Memory)?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(request.records.len())
            .map_err(|_| ValueTreeError::ResourceLimited("Cognition Journal append capacity"))?;
        if rows.capacity() != request.records.len() {
            return Err(ValueTreeError::Invalid("Cognition Journal append capacity").into());
        }
        let mut index = None;
        for record in request.records {
            let ordinal = u64::try_from(tx.ordered_fact_count())
                .map_err(|_| ValueTreeError::Invalid("Cognition Journal append fact ordinal"))?;
            let guard = tx.guard();
            let original = contribute_cognition_history_original_v1(
                *record,
                tx,
                originals,
                sink,
                &guard,
                request.live,
            )?;
            if !matches!(
                original.identity_status(),
                CognitionOriginalIdentityStatusV1::DigestMatched(_)
            ) {
                return Err(ValueTreeError::Invalid("Cognition Journal append identity").into());
            }
            let row = CognitionHistoryIndexRowV1 {
                location: FactLocationV1 {
                    height,
                    ordinal,
                    original: *original.id(),
                },
                encoded_bytes: original.encoded_bytes(),
            };
            index = Some(prepare_cognition_history_index_append_v1(
                index.as_ref().unwrap_or(request.parent_index),
                row,
                read,
                write,
                work,
            )?);
            rows.push(row);
        }
        check(read, write, originals)?;
        let index = index.ok_or(ValueTreeError::Invalid("Cognition Journal append count"))?;
        Ok(Some(fee.retain(CognitionJournalAppendV1 {
            index,
            rows,
            operation: tx.guard(),
            parent_head: request.parent_current.head_record_id(),
        })))
    })
}

fn check<M, R, E, C, W, D, O>(
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    originals: &mut CognitionHistoryWriteContextV1<'_, O>,
) -> Result<(), ValueTreeError>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter,
    D: FnMut() -> bool,
    O: FnMut() -> bool,
{
    read.check()?;
    if (originals.cancelled)() || (write.cancelled)() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(())
}
