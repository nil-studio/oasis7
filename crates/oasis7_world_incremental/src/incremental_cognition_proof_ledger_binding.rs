//! Paid original RuntimeBinding from the accepted whole ProofLedger.
use crate::{
    incremental_cognition_proof_ledger_genesis::{CognitionProofLedgerFieldV1, profile},
    incremental_cognition_proof_ledger_selection::AcceptedCognitionProofLedgerV1,
    incremental_field_read::WorldFieldReadContextV1,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_json_records::{JsonReadWorkV1, JsonSubtreeQualificationV1, materialize_records},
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
pub enum CurrentProofLedgerBindingErrorV1 {
    Transaction(ExecutionError),
    Value(ValueTreeError),
    Work(FormalError),
}
impl From<ExecutionError> for CurrentProofLedgerBindingErrorV1 {
    fn from(error: ExecutionError) -> Self {
        Self::Transaction(error)
    }
}
impl From<ValueTreeError> for CurrentProofLedgerBindingErrorV1 {
    fn from(error: ValueTreeError) -> Self {
        Self::Value(error)
    }
}
impl From<FormalError> for CurrentProofLedgerBindingErrorV1 {
    fn from(error: FormalError) -> Self {
        Self::Work(error)
    }
}

type Error = CurrentProofLedgerBindingErrorV1;

pub struct CurrentProofLedgerBindingRequestV1<'a> {
    pub accepted: &'a ReservedValue<AcceptedCognitionProofLedgerV1>,
    pub guard: &'a PreparedGuard,
    pub live: &'a ExecutionFence,
    pub max_heap_bytes: usize,
}

pub struct CurrentProofLedgerBindingV1 {
    operation: PreparedGuard,
    work: WorkIdentityV1,
    value: Option<ReservedValue<Value>>,
}

impl CurrentProofLedgerBindingV1 {
    /// Lend the raw field only at the retained read source. `None` is native
    /// absence. `Some(Value::Null)` is a stored original value.
    pub fn with_value<M: MerkleNodeReader, T>(
        source: &ReservedValue<Self>,
        transaction: &mut ExecutionTransaction<'_, M>,
        live: &ExecutionFence,
        common: &mut FormalBoundedContextV1<'_>,
        visit: impl FnOnce(Option<&Value>, &mut FormalBoundedContextV1<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        transaction.contribute(|tx| {
            common.consume_steps(2)?;
            tx.validate_read_source_guard(&source.operation, live)?;
            if source.work != common.work().identity()
                || !source.uses_budget(common.memory())
                || !tx.uses_budget(common.memory())
            {
                return Err(ValueTreeError::Invalid(
                    "Cognition ProofLedger binding source pool/work",
                )
                .into());
            }
            let output = visit(source.value.as_deref(), common)?;
            common.consume_steps(1)?;
            Ok(output)
        })
    }
}

/// Qualify the authenticated field and materialize only its original value.
/// Interpretation and native Wake/Journal admission belong to the caller.
pub fn read_current_cognition_proof_ledger_binding_v1<M, P, R, E, C>(
    request: CurrentProofLedgerBindingRequestV1<'_>,
    transaction: &mut ExecutionTransaction<'_, M>,
    common: &mut FormalBoundedContextV1<'_>,
    pages: &mut WorldFieldReadContextV1<'_, P, R, E, C>,
    page_work: &mut JsonReadWorkV1,
) -> Result<ReservedValue<CurrentProofLedgerBindingV1>, Error>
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
        if !request.accepted.uses_budget(&memory)
            || !tx.uses_budget(&memory)
            || !pages.values.memory.same_pool(&memory)
            || pages.values.class != MemoryClass::Ordinary
        {
            return Err(ValueTreeError::Invalid("Cognition ProofLedger binding pool/class").into());
        }
        let field = request.accepted.field_for_parent(
            CognitionProofLedgerFieldV1::RuntimeBinding,
            &tx.parent_fence(),
            &memory,
        )?;
        let fee = memory
            .reserve(
                std::mem::size_of::<CurrentProofLedgerBindingV1>(),
                MemoryClass::Ordinary,
            )
            .map_err(ValueTreeError::Memory)?;
        let value = field
            .map(|proof| {
                materialize_binding(proof, request.max_heap_bytes, common, pages, page_work)
            })
            .transpose()?;
        common.consume_steps(1)?;
        pages.check()?;
        Ok(fee.retain(CurrentProofLedgerBindingV1 {
            operation: tx.guard(),
            work: common.work().identity(),
            value,
        }))
    })
}

fn materialize_binding<P, R, E, C>(
    proof: &ReservedValue<JsonSubtreeQualificationV1>,
    max_heap_bytes: usize,
    common: &mut FormalBoundedContextV1<'_>,
    pages: &mut WorldFieldReadContextV1<'_, P, R, E, C>,
    page_work: &mut JsonReadWorkV1,
) -> Result<ReservedValue<Value>, Error>
where
    P: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    let (_, meter, stop) = common.parts();
    let child = meter.begin_child()?;
    // Three independently spent step lanes and two byte lanes in this reader.
    let steps = child.remaining_steps() / 3;
    let bytes = child.remaining_read_bytes() / 2;
    page_work.cells_remaining = page_work.cells_remaining.min(steps);
    page_work.json_nodes_remaining = page_work.json_nodes_remaining.min(steps);
    pages.values.io.nodes_remaining = pages.values.io.nodes_remaining.min(steps);
    pages.values.io.read_bytes_remaining = pages.values.io.read_bytes_remaining.min(bytes);
    pages.key_work.bytes_remaining = pages.key_work.bytes_remaining.min(bytes);
    let before_steps = [
        page_work.cells_remaining,
        page_work.json_nodes_remaining,
        pages.values.io.nodes_remaining,
    ];
    let before_bytes = [
        pages.values.io.read_bytes_remaining,
        pages.key_work.bytes_remaining,
    ];
    let mut cancelled = || (pages.cancelled)() || stop();
    let result = materialize_records(
        profile(CognitionProofLedgerFieldV1::RuntimeBinding),
        proof,
        &mut InventoryValueReader {
            values: &mut pages.values,
            key_work: &mut *pages.key_work,
            semantic_bytes: pages.semantic_bytes,
            record_bytes: pages.record_bytes,
            cancelled: &mut cancelled,
        },
        page_work,
        max_heap_bytes,
    );
    let after_steps = [
        page_work.cells_remaining,
        page_work.json_nodes_remaining,
        pages.values.io.nodes_remaining,
    ];
    let after_bytes = [
        pages.values.io.read_bytes_remaining,
        pages.key_work.bytes_remaining,
    ];
    let Some(steps) = spent(before_steps, after_steps) else {
        return Err(result
            .err()
            .unwrap_or(ValueTreeError::Invalid(
                "Cognition ProofLedger binding step accounting",
            ))
            .into());
    };
    let Some(bytes) = spent(before_bytes, after_bytes) else {
        return Err(result
            .err()
            .unwrap_or(ValueTreeError::Invalid(
                "Cognition ProofLedger binding byte accounting",
            ))
            .into());
    };
    let paid = child.consume(steps, bytes);
    child.finish();
    let retained = result.map(|(value, fee)| fee.retain(value))?;
    paid?;
    Ok(retained)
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
#[path = "incremental_cognition_proof_ledger_binding_tests.rs"]
mod tests;
