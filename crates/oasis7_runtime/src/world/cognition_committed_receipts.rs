//! Cold, current signed receipt membership from the original ledger arrays.
use super::marker::paid::{Failure as MarkerFailure, validate_paid_marker};
use crate::{
    cognition_recovery::{CognitionReceiptViewV1, WorldCommitRecordV1},
    world::{
        cognition_expiry::originals::{decode_cognition_marker, decode_cognition_receipt},
        paged_actions::PagedActionError,
    },
};
use oasis7_formal_protocol::{
    controlled_authority::formal::{
        FormalError,
        bounded_context::{FormalBoundedContextV1, WorkIdentityV1},
    },
    incremental_execution::{ExecutionError, ExecutionFence, ExecutionTransaction, PreparedGuard},
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryLimitExceeded, ReservedValue};
use oasis7_world_incremental::{
    incremental_cognition_proof_ledger_array::{
        CognitionProofLedgerArrayErrorV1, CognitionProofLedgerArrayRowV1,
        CognitionProofLedgerArrayV1::{CommitRecords, ReceiptRegistry},
        CognitionProofLedgerArraysRequestV1, CurrentCognitionProofLedgerArraysV1,
        open_current_cognition_proof_ledger_arrays_v1,
    },
    incremental_field_read::WorldFieldReadContextV1,
    incremental_json_records::JsonReadWorkV1,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::mem::size_of;

const LIMIT: &str = "cold Cognition committed receipt evidence";

#[derive(Debug)]
pub(in crate::world) enum CommittedReceiptError {
    Source(CognitionProofLedgerArrayErrorV1),
    Formal(FormalError),
    Marker(&'static str),
    Native(PagedActionError),
}

impl From<CognitionProofLedgerArrayErrorV1> for CommittedReceiptError {
    fn from(error: CognitionProofLedgerArrayErrorV1) -> Self {
        Self::Source(error)
    }
}
impl From<FormalError> for CommittedReceiptError {
    fn from(error: FormalError) -> Self {
        Self::Formal(error)
    }
}
impl From<PagedActionError> for CommittedReceiptError {
    fn from(error: PagedActionError) -> Self {
        Self::Native(error)
    }
}
impl From<ExecutionError> for CommittedReceiptError {
    fn from(error: ExecutionError) -> Self {
        Self::Native(error.into())
    }
}
impl From<ControlPageError> for CommittedReceiptError {
    fn from(error: ControlPageError) -> Self {
        Self::Native(error.into())
    }
}
impl From<MemoryLimitExceeded> for CommittedReceiptError {
    fn from(error: MemoryLimitExceeded) -> Self {
        Self::Native(error.into())
    }
}

type Result<T> = std::result::Result<T, CommittedReceiptError>;

pub(in crate::world) struct CommittedReceiptLimits {
    pub(in crate::world) raw_row_heap_bytes: usize,
    pub(in crate::world) owned_bytes: usize,
}

pub(in crate::world) struct PaidCommittedReceipts<'a> {
    _original: ReservedValue<CurrentCognitionProofLedgerArraysV1<'a>>,
    operation: PreparedGuard,
    work: WorkIdentityV1,
    receipt_ids: Vec<String>,
}

fn invalid() -> CommittedReceiptError {
    PagedActionError::Invalid(LIMIT).into()
}

fn bytes<T>(count: usize) -> Result<usize> {
    count.checked_mul(size_of::<T>()).ok_or_else(invalid)
}

fn exact_vec<T>(count: usize) -> Result<Vec<T>> {
    let rows = Vec::with_capacity(count);
    if rows.capacity() != count {
        return Err(invalid());
    }
    Ok(rows)
}

fn maximum_remaining(maximum: usize, used: usize) -> Result<usize> {
    maximum.checked_sub(used).ok_or_else(invalid)
}

fn search_visits(count: usize) -> u64 {
    u64::from(usize::BITS - count.leading_zeros()) + 1
}

fn charge_sort<C: FnMut() -> bool>(
    count: usize,
    maximum_key_bytes: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let visits = (count as u64)
        .checked_mul(search_visits(count))
        .and_then(|steps| steps.checked_mul(64))
        .ok_or_else(invalid)?;
    ctx.charge_work(
        visits,
        visits
            .checked_mul(maximum_key_bytes as u64)
            .ok_or_else(invalid)?,
    )?;
    Ok(())
}

impl PaidCommittedReceipts<'_> {
    /// Query one exact ID while the original accepted read cut is still live.
    pub(in crate::world) fn contains<M: MerkleNodeReader, C: FnMut() -> bool>(
        source: &ReservedValue<Self>,
        receipt_id: &str,
        transaction: &mut ExecutionTransaction<'_, M>,
        live: &ExecutionFence,
        common: &mut FormalBoundedContextV1<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        transaction.contribute(|tx| {
            ctx.contribute(|ctx| {
                common.consume_steps(2)?;
                tx.validate_read_source_guard(&source.operation, live)?;
                if source.work != common.work().identity()
                    || !source.uses_budget(common.memory())
                    || !source.uses_budget(ctx.memory_budget())
                    || !tx.uses_budget(ctx.memory_budget())
                {
                    return Err(invalid());
                }
                let visits = search_visits(source.receipt_ids.len());
                ctx.charge_work(
                    visits,
                    visits
                        .checked_mul(receipt_id.len() as u64)
                        .ok_or_else(invalid)?,
                )?;
                let matches = source
                    .receipt_ids
                    .binary_search_by(|id| id.as_str().cmp(receipt_id))
                    .is_ok();
                common.consume_steps(1)?;
                Ok(matches)
            })
        })
    }
}

/// Build cold receipt evidence from the two actual signed original arrays.
/// This closes receipt membership only. Journal and Wake authorization are
/// separate native checks.
pub(in crate::world) fn read_paid_committed_receipts<'a, M, P, R, E, C, S>(
    request: CognitionProofLedgerArraysRequestV1<'a>,
    limits: CommittedReceiptLimits,
    transaction: &mut ExecutionTransaction<'_, M>,
    common: &mut FormalBoundedContextV1<'_>,
    pages: &mut WorldFieldReadContextV1<'_, P, R, E, C>,
    work: &mut JsonReadWorkV1,
    ctx: &mut ControlPageContext<'_, S>,
) -> Result<ReservedValue<PaidCommittedReceipts<'a>>>
where
    M: MerkleNodeReader,
    P: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    S: FnMut() -> bool,
{
    transaction.contribute(|tx| {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if !common.memory().same_pool(ctx.memory_budget()) {
                return Err(invalid());
            }
            let live = request.live;
            let original =
                open_current_cognition_proof_ledger_arrays_v1(request, tx, common, pages, work)?;
            let marker_count =
                usize::try_from(original.row_count(CommitRecords)).map_err(|_| invalid())?;
            let receipt_count =
                usize::try_from(original.row_count(ReceiptRegistry)).map_err(|_| invalid())?;
            let temporary = [
                bytes::<ReservedValue<WorldCommitRecordV1>>(marker_count)?,
                bytes::<ReservedValue<CognitionReceiptViewV1>>(receipt_count)?,
                bytes::<(&str, &str)>(receipt_count)?,
                bytes::<&str>(marker_count)?,
            ]
            .into_iter()
            .try_fold(0_usize, |used, more| {
                used.checked_add(more).ok_or_else(invalid)
            })?;
            let mut remaining = maximum_remaining(limits.owned_bytes, original.reserved_bytes())?;
            remaining = maximum_remaining(remaining, temporary)?;
            ctx.charge_work(4, temporary as u64)?;
            let _temporary = ctx
                .memory_budget()
                .reserve(temporary, MemoryClass::Ordinary)?;
            let mut markers = exact_vec(marker_count)?;
            let mut receipts = exact_vec(receipt_count)?;
            // Parse both typed arrays before validating committed-marker
            // business semantics, preserving native retained projection order.
            for ordinal in 0..original.row_count(CommitRecords) {
                let item = CognitionProofLedgerArrayRowV1 {
                    array: CommitRecords,
                    ordinal,
                    live,
                    max_heap_bytes: limits.raw_row_heap_bytes,
                };
                let marker = CurrentCognitionProofLedgerArraysV1::with_row(
                    &original,
                    item,
                    tx,
                    common,
                    pages,
                    work,
                    |raw, _| {
                        decode_cognition_marker(raw, remaining, ctx)
                            .map_err(CommittedReceiptError::from)
                    },
                )?
                .ok_or_else(invalid)?;
                ctx.charge_work(2, "committed".len() as u64)?;
                if marker.status == "committed" {
                    remaining = maximum_remaining(remaining, marker.reserved_bytes())?;
                    markers.push(marker);
                }
            }
            for ordinal in 0..original.row_count(ReceiptRegistry) {
                let item = CognitionProofLedgerArrayRowV1 {
                    array: ReceiptRegistry,
                    ordinal,
                    live,
                    max_heap_bytes: limits.raw_row_heap_bytes,
                };
                let receipt = CurrentCognitionProofLedgerArraysV1::with_row(
                    &original,
                    item,
                    tx,
                    common,
                    pages,
                    work,
                    |raw, _| {
                        decode_cognition_receipt(raw, remaining, ctx)
                            .map_err(CommittedReceiptError::from)
                    },
                )?
                .ok_or_else(invalid)?;
                remaining = maximum_remaining(remaining, receipt.reserved_bytes())?;
                receipts.push(receipt);
            }
            let matched = matched_receipt_ids(&markers, &receipts, ctx)?;
            ctx.charge_work(matched.len() as u64, 0)?;
            let retained = matched.iter().try_fold(
                size_of::<PaidCommittedReceipts<'_>>()
                    .checked_add(bytes::<String>(matched.len())?)
                    .ok_or_else(invalid)?,
                |size, id| size.checked_add(id.len()).ok_or_else(invalid),
            )?;
            maximum_remaining(remaining, retained)?;
            ctx.charge_work(matched.len() as u64, retained as u64)?;
            let fee = ctx
                .memory_budget()
                .reserve(retained, MemoryClass::Ordinary)?;
            let mut receipt_ids = exact_vec(matched.len())?;
            receipt_ids.extend(matched.iter().map(|id| (*id).to_owned()));
            common.consume_steps(1)?;
            Ok(fee.retain(PaidCommittedReceipts {
                _original: original,
                operation: tx.guard(),
                work: common.work().identity(),
                receipt_ids,
            }))
        })
    })
}

fn matched_receipt_ids<'a, C: FnMut() -> bool>(
    markers: &'a [ReservedValue<WorldCommitRecordV1>],
    receipts: &[ReservedValue<CognitionReceiptViewV1>],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Vec<&'a str>> {
    // Both vector backings were already admitted at their maximum lengths
    // before the first original row was read.
    let mut pairs = exact_vec(receipts.len())?;
    let mut pair_width = 0;
    for row in receipts {
        ctx.charge_work(1, 0)?;
        pair_width = pair_width.max(
            row.receipt_id
                .len()
                .checked_add(row.receipt_digest.len())
                .ok_or_else(invalid)?,
        );
        pairs.push((row.receipt_id.as_str(), row.receipt_digest.as_str()));
    }
    charge_sort(pairs.len(), pair_width, ctx)?;
    pairs.sort_unstable();
    let mut ids = exact_vec(markers.len())?;
    let mut id_width = 0;
    for marker in markers {
        validate_paid_marker(marker, ctx).map_err(|error| match error {
            MarkerFailure::Control(error) => error.into(),
            MarkerFailure::Native(reason) => CommittedReceiptError::Marker(reason),
        })?;
        let key = (marker.receipt_id.as_str(), marker.receipt_digest.as_str());
        let visits = search_visits(pairs.len())
            .checked_mul(2)
            .ok_or_else(invalid)?;
        let width = key.0.len().checked_add(key.1.len()).ok_or_else(invalid)?;
        ctx.charge_work(
            visits,
            visits.checked_mul(width as u64).ok_or_else(invalid)?,
        )?;
        if pairs.binary_search(&key).is_ok() {
            id_width = id_width.max(key.0.len());
            ids.push(key.0);
        }
    }
    charge_sort(ids.len(), id_width, ctx)?;
    ids.sort_unstable();
    ctx.charge_work(
        ids.len() as u64,
        (ids.len() as u64)
            .checked_mul(id_width as u64)
            .ok_or_else(invalid)?,
    )?;
    ids.dedup();
    Ok(ids)
}

#[cfg(test)]
#[path = "cognition_committed_receipts_tests.rs"]
mod tests;
