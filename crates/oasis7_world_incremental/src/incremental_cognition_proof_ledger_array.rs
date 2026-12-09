//! Bounded ordinal reads of the two native committed-evidence arrays.
use crate::{
    incremental_cognition_proof_ledger_genesis::{CognitionProofLedgerFieldV1, profile},
    incremental_cognition_proof_ledger_selection::AcceptedCognitionProofLedgerV1,
    incremental_field_member::MemberRecordError,
    incremental_field_read::WorldFieldReadContextV1,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_json_records::{
        JsonPathSegmentV1, JsonReadWorkV1, JsonScalarPathReadWorkV1, JsonSubtreeQualificationV1,
        json_container_length_records_v1, materialize_records, qualify_json_path_records_v1,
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
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use serde_json::Value;

#[derive(Debug)]
pub enum CognitionProofLedgerArrayErrorV1 {
    Transaction(ExecutionError),
    Value(ValueTreeError),
    Member(MemberRecordError),
    Work(FormalError),
}
impl From<ExecutionError> for CognitionProofLedgerArrayErrorV1 {
    fn from(error: ExecutionError) -> Self {
        Self::Transaction(error)
    }
}
impl From<ValueTreeError> for CognitionProofLedgerArrayErrorV1 {
    fn from(error: ValueTreeError) -> Self {
        Self::Value(error)
    }
}
impl From<MemberRecordError> for CognitionProofLedgerArrayErrorV1 {
    fn from(error: MemberRecordError) -> Self {
        Self::Member(error)
    }
}
impl From<FormalError> for CognitionProofLedgerArrayErrorV1 {
    fn from(error: FormalError) -> Self {
        Self::Work(error)
    }
}

type Error = CognitionProofLedgerArrayErrorV1;

#[derive(Clone, Copy)]
pub enum CognitionProofLedgerArrayV1 {
    CommitRecords,
    ReceiptRegistry,
}
impl CognitionProofLedgerArrayV1 {
    const ALL: [Self; 2] = [Self::CommitRecords, Self::ReceiptRegistry];

    fn field(self) -> CognitionProofLedgerFieldV1 {
        match self {
            Self::CommitRecords => CognitionProofLedgerFieldV1::CommitRecords,
            Self::ReceiptRegistry => CognitionProofLedgerFieldV1::ReceiptRegistry,
        }
    }
}

pub struct CognitionProofLedgerArraysRequestV1<'a> {
    pub accepted: &'a ReservedValue<AcceptedCognitionProofLedgerV1>,
    pub guard: &'a PreparedGuard,
    pub live: &'a ExecutionFence,
    pub maximum_rows: u64,
}

pub struct CognitionProofLedgerArrayRowV1<'a> {
    pub array: CognitionProofLedgerArrayV1,
    pub ordinal: u64,
    pub live: &'a ExecutionFence,
    pub max_heap_bytes: usize,
}

struct Array<'a> {
    proof: Option<&'a ReservedValue<JsonSubtreeQualificationV1>>,
    len: u64,
}

/// Closed row sources for the actual accepted history. Missing native fields
/// have empty arrays; a stored non-array is an invalid original.
pub struct CurrentCognitionProofLedgerArraysV1<'a> {
    operation: PreparedGuard,
    work: WorkIdentityV1,
    arrays: [Array<'a>; 2],
}

/// Capture native row counts at the exact admitted transaction cut. No row or
/// unrelated member is materialized by this operation.
pub fn open_current_cognition_proof_ledger_arrays_v1<'a, M, P, R, E, C>(
    request: CognitionProofLedgerArraysRequestV1<'a>,
    transaction: &mut ExecutionTransaction<'_, M>,
    common: &mut FormalBoundedContextV1<'_>,
    pages: &mut WorldFieldReadContextV1<'_, P, R, E, C>,
    work: &mut JsonReadWorkV1,
) -> Result<ReservedValue<CurrentCognitionProofLedgerArraysV1<'a>>, Error>
where
    M: MerkleNodeReader,
    P: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    transaction.contribute(|tx| {
        common.consume_steps(3)?;
        tx.validate_guard(request.guard, request.live)?;
        pages.check()?;
        let memory = common.memory().clone();
        if !tx.uses_budget(&memory)
            || !request.accepted.uses_budget(&memory)
            || !pages.values.memory.same_pool(&memory)
            || pages.values.class != MemoryClass::Ordinary
        {
            return Err(ValueTreeError::Invalid("Cognition ProofLedger arrays pool").into());
        }
        let fee = memory
            .reserve(
                std::mem::size_of::<CurrentCognitionProofLedgerArraysV1<'_>>(),
                MemoryClass::Ordinary,
            )
            .map_err(ValueTreeError::Memory)?;
        let mut arrays = std::array::from_fn(|_| Array {
            proof: None,
            len: 0,
        });
        let mut remaining = request.maximum_rows;
        for entry in CognitionProofLedgerArrayV1::ALL {
            common.consume_steps(1)?;
            let field = entry.field();
            let proof = request
                .accepted
                .field_for_parent(field, &tx.parent_fence(), &memory)?;
            let len = match proof {
                None => 0,
                Some(proof) => with_paid_read(common, pages, work, |records, work| {
                    Ok(json_container_length_records_v1(
                        profile(field),
                        proof,
                        true,
                        records,
                        work,
                    )?)
                })?,
            };
            remaining = remaining
                .checked_sub(len)
                .ok_or(ValueTreeError::ResourceLimited(
                    "Cognition ProofLedger evidence rows",
                ))?;
            arrays[entry as usize] = Array { proof, len };
        }
        pages.check()?;
        common.consume_steps(1)?;
        Ok(fee.retain(CurrentCognitionProofLedgerArraysV1 {
            operation: tx.guard(),
            work: common.work().identity(),
            arrays,
        }))
    })
}

impl CurrentCognitionProofLedgerArraysV1<'_> {
    /// A bounded iteration limit, never source or transaction admission.
    pub fn row_count(&self, array: CognitionProofLedgerArrayV1) -> u64 {
        self.arrays[array as usize].len
    }

    /// Lend only the requested raw row. Source and budget qualifications hold
    /// through the callback and its last paid check. A past-end index is absent.
    pub fn with_row<M, P, R, E, C, T, Failure>(
        source: &ReservedValue<Self>,
        row: CognitionProofLedgerArrayRowV1<'_>,
        transaction: &mut ExecutionTransaction<'_, M>,
        common: &mut FormalBoundedContextV1<'_>,
        pages: &mut WorldFieldReadContextV1<'_, P, R, E, C>,
        work: &mut JsonReadWorkV1,
        visit: impl FnOnce(&Value, &mut FormalBoundedContextV1<'_>) -> Result<T, Failure>,
    ) -> Result<Option<T>, Failure>
    where
        M: MerkleNodeReader,
        P: MerkleNodeReader,
        R: ValueNodeReader,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool,
        Failure: From<Error> + From<ExecutionError>,
    {
        transaction.contribute(|tx| {
            common.consume_steps(3).map_err(Error::from)?;
            tx.validate_read_source_guard(&source.operation, row.live)?;
            if source.work != common.work().identity()
                || !source.uses_budget(common.memory())
                || !tx.uses_budget(common.memory())
                || !pages.values.memory.same_pool(common.memory())
                || pages.values.class != MemoryClass::Ordinary
            {
                return Err(Error::from(ValueTreeError::Invalid(
                    "Cognition ProofLedger arrays pool/work",
                ))
                .into());
            }
            let array = &source.arrays[row.array as usize];
            if row.ordinal >= array.len {
                pages.check().map_err(Error::from)?;
                common.consume_steps(1).map_err(Error::from)?;
                return Ok(None);
            }
            let proof = array.proof.ok_or_else(|| {
                Error::from(ValueTreeError::Invalid(
                    "Cognition ProofLedger array source",
                ))
            })?;
            let profile = profile(row.array.field());
            let value = with_paid_read(common, pages, work, |records, work| {
                let mut point = JsonScalarPathReadWorkV1 {
                    cells_remaining: work.cells_remaining,
                    json_nodes_remaining: work.json_nodes_remaining,
                    max_depth: work.max_depth,
                };
                let qualified = qualify_json_path_records_v1(
                    profile,
                    proof,
                    &[JsonPathSegmentV1::Index(row.ordinal)],
                    records,
                    &mut point,
                );
                work.cells_remaining = point.cells_remaining;
                work.json_nodes_remaining = point.json_nodes_remaining;
                let (value, fee) =
                    materialize_records(profile, &qualified?, records, work, row.max_heap_bytes)?;
                Ok(fee.retain(value))
            })?;
            let output = visit(&value, common)?;
            pages.check().map_err(Error::from)?;
            common.consume_steps(1).map_err(Error::from)?;
            Ok(Some(output))
        })
    }
}

fn with_paid_read<P, R, E, C, T>(
    common: &mut FormalBoundedContextV1<'_>,
    pages: &mut WorldFieldReadContextV1<'_, P, R, E, C>,
    work: &mut JsonReadWorkV1,
    read: impl FnOnce(
        &mut InventoryValueReader<'_, '_, R, &mut dyn FnMut() -> bool>,
        &mut JsonReadWorkV1,
    ) -> Result<T, Error>,
) -> Result<T, Error>
where
    P: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    pages.check()?;
    let (_, meter, stop) = common.parts();
    let child = meter.begin_child()?;
    // Ordinal lookup and row rendering share the same JSON counters.
    let steps = child.remaining_steps() / 3;
    let bytes = child.remaining_read_bytes() / 2;
    work.cells_remaining = work.cells_remaining.min(steps);
    work.json_nodes_remaining = work.json_nodes_remaining.min(steps);
    pages.values.io.nodes_remaining = pages.values.io.nodes_remaining.min(steps);
    pages.values.io.read_bytes_remaining = pages.values.io.read_bytes_remaining.min(bytes);
    pages.key_work.bytes_remaining = pages.key_work.bytes_remaining.min(bytes);
    let before_steps = [
        work.cells_remaining,
        work.json_nodes_remaining,
        pages.values.io.nodes_remaining,
    ];
    let before_bytes = [
        pages.values.io.read_bytes_remaining,
        pages.key_work.bytes_remaining,
    ];
    let result = {
        let mut poll = || (pages.cancelled)() || stop();
        let mut cancelled: &mut dyn FnMut() -> bool = &mut poll;
        read(
            &mut InventoryValueReader {
                values: &mut pages.values,
                key_work: &mut *pages.key_work,
                semantic_bytes: pages.semantic_bytes,
                record_bytes: pages.record_bytes,
                cancelled: &mut cancelled,
            },
            work,
        )
    };
    let after_steps = [
        work.cells_remaining,
        work.json_nodes_remaining,
        pages.values.io.nodes_remaining,
    ];
    let after_bytes = [
        pages.values.io.read_bytes_remaining,
        pages.key_work.bytes_remaining,
    ];
    let (Some(steps), Some(bytes)) = (
        spent(before_steps, after_steps),
        spent(before_bytes, after_bytes),
    ) else {
        return Err(result.err().unwrap_or_else(|| {
            ValueTreeError::Invalid("Cognition ProofLedger array work accounting").into()
        }));
    };
    let paid = child.consume(steps, bytes);
    child.finish();
    let output = result?;
    paid?;
    pages.check()?;
    Ok(output)
}

fn spent<const N: usize>(before: [u64; N], after: [u64; N]) -> Option<u64> {
    before
        .into_iter()
        .zip(after)
        .try_fold(0u64, |sum, (old, new)| {
            sum.checked_add(old.checked_sub(new)?)
        })
}

#[cfg(all(test, unix))]
#[path = "incremental_cognition_proof_ledger_array_tests.rs"]
mod tests;
