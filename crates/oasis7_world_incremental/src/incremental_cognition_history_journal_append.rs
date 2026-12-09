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

/// A bounded batch of new, individually paid Journal objects. The producer
/// receives the zero-based order in this batch and the expected History ordinal.
/// It owns admission of the generated value's complete graph before allocation.
pub struct CognitionGeneratedJournalAppendRequestV1<'a, F> {
    pub count: usize,
    pub render: F,
    pub parent_view: &'a ReservedValue<AcceptedCognitionHistoryViewV1>,
    pub parent_current: &'a ReservedValue<CognitionHistoryCurrentBindingV1>,
    pub parent_index: &'a ReservedValue<CognitionHistoryIndexQualificationV1>,
    pub guard: &'a PreparedGuard,
    pub live: &'a ExecutionFence,
}

type GeneratedJournalRow<'a> =
    dyn FnMut(usize, u64) -> Result<ReservedValue<Value>, WorldFieldOverlayErrorV1> + 'a;

enum JournalRows<'a> {
    Borrowed(&'a [CognitionHistoryRecordRefV1<'a>]),
    Generated {
        count: usize,
        render: &'a mut GeneratedJournalRow<'a>,
    },
}

struct JournalAppendRequest<'a> {
    rows: JournalRows<'a>,
    parent: OrdinaryAppendParent<'a>,
    guard: &'a PreparedGuard,
    live: &'a ExecutionFence,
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
    contribute_journal_rows(
        JournalAppendRequest {
            rows: JournalRows::Borrowed(request.records),
            parent: OrdinaryAppendParent {
                view: request.parent_view,
                current: request.parent_current,
                index: request.parent_index,
            },
            guard: request.guard,
            live: request.live,
        },
        transaction,
        read,
        write,
        originals,
        sink,
        work,
    )
}

/// Store and release each generated raw object before requesting the next.
/// Qualification and publication remain with the existing History owners.
// dark: #8600
pub fn contribute_generated_cognition_journal_append_v1<K, M, R, E, C, W, D, O, S, F>(
    mut request: CognitionGeneratedJournalAppendRequestV1<'_, F>,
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
    F: FnMut(usize, u64) -> Result<ReservedValue<Value>, WorldFieldOverlayErrorV1>,
{
    contribute_journal_rows(
        JournalAppendRequest {
            rows: JournalRows::Generated {
                count: request.count,
                render: &mut request.render,
            },
            parent: OrdinaryAppendParent {
                view: request.parent_view,
                current: request.parent_current,
                index: request.parent_index,
            },
            guard: request.guard,
            live: request.live,
        },
        transaction,
        read,
        write,
        originals,
        sink,
        work,
    )
}

fn contribute_journal_rows<K, M, R, E, C, W, D, O, S>(
    mut request: JournalAppendRequest<'_>,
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
        let parent_index = request.parent.index;
        let parent_head = request.parent.current.head_record_id();
        let height = request.parent.validate(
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
        let row_count = match &request.rows {
            JournalRows::Borrowed(records) => records.len(),
            JournalRows::Generated { count, .. } => *count,
        };
        let count = u64::try_from(row_count)
            .map_err(|_| ValueTreeError::Invalid("Cognition Journal append count"))?;
        if count == 0 {
            return Ok(None);
        }
        if count > originals.records_remaining {
            return Err(ValueTreeError::ResourceLimited("Cognition original records").into());
        }
        let first = parent_index.record_count();
        let end = match &request.rows {
            JournalRows::Borrowed(records) => {
                let mut next = first;
                // Preserve the existing full borrowed order preflight before
                // touching the original store or adding a provisional fact.
                for record in *records {
                    check(read, write, originals)?;
                    if record.field() != field || record.ordinal() != next {
                        return Err(
                            ValueTreeError::Invalid("Cognition Journal append order").into()
                        );
                    }
                    next = next
                        .checked_add(1)
                        .ok_or(ValueTreeError::Invalid("Cognition Journal append count"))?;
                }
                next
            }
            JournalRows::Generated { .. } => first
                .checked_add(count)
                .ok_or(ValueTreeError::Invalid("Cognition Journal append count"))?,
        };
        let bytes = row_count
            .checked_mul(size_of::<CognitionHistoryIndexRowV1>())
            .and_then(|bytes| bytes.checked_add(size_of::<CognitionJournalAppendV1>()))
            .ok_or(ValueTreeError::Invalid("Cognition Journal append capacity"))?;
        let fee = memory
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(ValueTreeError::Memory)?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(row_count)
            .map_err(|_| ValueTreeError::ResourceLimited("Cognition Journal append capacity"))?;
        if rows.capacity() != row_count {
            return Err(ValueTreeError::Invalid("Cognition Journal append capacity").into());
        }
        let mut index = None;
        for (offset, history_ordinal) in (first..end).enumerate() {
            let paid;
            let record = match &mut request.rows {
                JournalRows::Borrowed(records) => records[offset],
                JournalRows::Generated { render, .. } => {
                    check(read, write, originals)?;
                    paid = render(offset, history_ordinal)?;
                    if !paid.uses_budget(memory) || paid.reserved_bytes() < size_of::<Value>() {
                        return Err(ValueTreeError::Invalid(
                            "Cognition generated Journal source pool",
                        )
                        .into());
                    }
                    check(read, write, originals)?;
                    CognitionHistoryRecordRefV1::from_original(field, history_ordinal, &paid)
                        .map_err(ValueTreeError::Invalid)?
                }
            };
            let ordinal = u64::try_from(tx.ordered_fact_count())
                .map_err(|_| ValueTreeError::Invalid("Cognition Journal append fact ordinal"))?;
            let guard = tx.guard();
            let original = contribute_cognition_history_original_v1(
                record,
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
                index.as_ref().unwrap_or(parent_index),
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
            parent_head,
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
