//! Authenticate the persisted binding phase against paid, current Tick DATA.
use super::{has_pending_wakes, validate_continuation, validate_runtime_binding};
use crate::{
    cognition_scheduler::SchedulerWakeV1,
    world::{
        cognition_expiry::originals::{PaidCognitionOriginals, validation_error},
        paged_actions::PagedActionError,
    },
};
use oasis7_formal_protocol::{
    controlled_authority::formal::bounded_context::FormalBoundedContextV1,
    incremental_execution::{ExecutionError, ExecutionFence, ExecutionTransaction, PreparedGuard},
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_incremental::{
    incremental_cognition_proof_binding::AcceptedCognitionProofBindingV1,
    incremental_cognition_proof_ledger_binding::{
        CurrentProofLedgerBindingErrorV1, CurrentProofLedgerBindingRequestV1,
        CurrentProofLedgerBindingV1, read_current_cognition_proof_ledger_binding_v1,
    },
    incremental_field_read::WorldFieldReadContextV1,
    incremental_json_records::JsonReadWorkV1,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use serde_json::Value;
use std::mem::size_of;

const POOL: &str = "tick persisted wake source pool";

type Result<T> = std::result::Result<T, PagedActionError>;

pub(in crate::world) struct ValidatedPersistedWakes<'a> {
    original: &'a ReservedValue<PaidCognitionOriginals<'a>>,
    runtime_binding: &'a ReservedValue<AcceptedCognitionProofBindingV1>,
    source: PreparedGuard,
}

impl ValidatedPersistedWakes<'_> {
    pub(in crate::world) fn validate_current<M: MerkleNodeReader>(
        &self,
        tx: &ExecutionTransaction<'_, M>,
        live: &ExecutionFence,
    ) -> std::result::Result<(), ExecutionError> {
        tx.validate_read_source_guard(&self.source, live)
    }
}

/// The latest raw scheduler and continuations come from the staged overlay.
/// The binding comes from the signed original for the current transaction parent.
pub(in crate::world) fn validate_persisted_wakes<'a, M, C>(
    original: &'a ReservedValue<PaidCognitionOriginals<'a>>,
    runtime_binding: &'a ReservedValue<AcceptedCognitionProofBindingV1>,
    tx: &mut ExecutionTransaction<'_, M>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<ReservedValue<ValidatedPersistedWakes<'a>>>>
where
    M: MerkleNodeReader,
    C: FnMut() -> bool,
{
    tx.contribute(|tx| {
        ctx.contribute(|ctx| {
            if !has_current_pending(original, tx, guard, live, ctx)? {
                return Ok(None);
            }
            if !runtime_binding.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(POOL));
            }
            ctx.charge_work(3, 64)?;
            let binding = runtime_binding
                .binding_for_parent(&tx.parent_fence(), ctx.memory_budget())
                .map_err(ControlPageError::from)?;
            let fee = ctx.memory_budget().reserve(
                size_of::<ValidatedPersistedWakes<'_>>(),
                MemoryClass::Ordinary,
            )?;
            validate_current_rows(original, binding, ctx)?;
            ctx.charge_work(1, 0)?;
            Ok(Some(fee.retain(ValidatedPersistedWakes {
                original,
                runtime_binding,
                source: tx.guard(),
            })))
        })
    })
}

pub(in crate::world) struct ValidatedWholeLedgerPersistedWakes<'a> {
    original: &'a ReservedValue<PaidCognitionOriginals<'a>>,
    runtime_binding: ReservedValue<CurrentProofLedgerBindingV1>,
    source: PreparedGuard,
}

impl ValidatedWholeLedgerPersistedWakes<'_> {
    pub(in crate::world) fn validate_current<M: MerkleNodeReader>(
        &self,
        tx: &ExecutionTransaction<'_, M>,
        live: &ExecutionFence,
    ) -> std::result::Result<(), ExecutionError> {
        tx.validate_read_source_guard(&self.source, live)
    }
}

/// Read the whole-ledger binding only when the authenticated current scheduler
/// has pending wakes. Use that original with the native first-error ordering.
pub(in crate::world) fn validate_whole_ledger_persisted_wakes<'a, M, P, R, E, C, S>(
    original: &'a ReservedValue<PaidCognitionOriginals<'a>>,
    request: CurrentProofLedgerBindingRequestV1<'_>,
    tx: &mut ExecutionTransaction<'_, M>,
    common: &mut FormalBoundedContextV1<'_>,
    pages: &mut WorldFieldReadContextV1<'_, P, R, E, C>,
    page_work: &mut JsonReadWorkV1,
    ctx: &mut ControlPageContext<'_, S>,
) -> std::result::Result<
    Option<ReservedValue<ValidatedWholeLedgerPersistedWakes<'a>>>,
    WholeLedgerWakeError,
>
where
    M: MerkleNodeReader,
    P: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    S: FnMut() -> bool,
{
    tx.contribute(|tx| {
        ctx.contribute(|ctx| {
            if !has_current_pending(original, tx, request.guard, request.live, ctx)? {
                return Ok(None);
            }
            let live = request.live;
            let binding = read_current_cognition_proof_ledger_binding_v1(
                request, tx, common, pages, page_work,
            )?;
            let fee = ctx
                .memory_budget()
                .reserve(
                    size_of::<ValidatedWholeLedgerPersistedWakes<'_>>(),
                    MemoryClass::Ordinary,
                )
                .map_err(PagedActionError::from)?;
            CurrentProofLedgerBindingV1::with_value(&binding, tx, live, common, |raw, _| {
                validate_current_rows(original, raw, ctx).map_err(WholeLedgerWakeError::from)
            })?;
            ctx.charge_work(1, 0)?;
            Ok(Some(fee.retain(ValidatedWholeLedgerPersistedWakes {
                original,
                runtime_binding: binding,
                source: tx.guard(),
            })))
        })
    })
}

#[derive(Debug)]
pub(in crate::world) enum WholeLedgerWakeError {
    Native(PagedActionError),
    Source(CurrentProofLedgerBindingErrorV1),
}

impl From<PagedActionError> for WholeLedgerWakeError {
    fn from(error: PagedActionError) -> Self {
        Self::Native(error)
    }
}
impl From<ControlPageError> for WholeLedgerWakeError {
    fn from(error: ControlPageError) -> Self {
        Self::Native(error.into())
    }
}
impl From<ExecutionError> for WholeLedgerWakeError {
    fn from(error: ExecutionError) -> Self {
        Self::Native(error.into())
    }
}
impl From<CurrentProofLedgerBindingErrorV1> for WholeLedgerWakeError {
    fn from(error: CurrentProofLedgerBindingErrorV1) -> Self {
        Self::Source(error)
    }
}

fn has_current_pending<M, C>(
    original: &ReservedValue<PaidCognitionOriginals<'_>>,
    tx: &ExecutionTransaction<'_, M>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool>
where
    M: MerkleNodeReader,
    C: FnMut() -> bool,
{
    tx.validate_guard(guard, live)?;
    original.raw().validate_read_source(tx, live)?;
    if !tx.uses_budget(ctx.memory_budget()) || !original.uses_budget(ctx.memory_budget()) {
        return Err(PagedActionError::Invalid(POOL));
    }
    let raw = original.raw().scheduler().value();
    charge_object_keys(raw, 2, ctx)?;
    Ok(has_pending_wakes(raw))
}

fn validate_current_rows<C: FnMut() -> bool>(
    original: &PaidCognitionOriginals<'_>,
    binding: Option<&Value>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    // The typed source has already validated wake shape and scheduler
    // constraints. Native persisted binding walks these three buckets.
    for wake in original.scheduler().persisted_wakes() {
        if let Some(raw) = binding {
            charge_object_keys(raw, 7, ctx)?;
        }
        charge_comparisons(wake, ctx)?;
        validate_runtime_binding(wake, binding).map_err(|code| validation(ctx, code))?;
        let mut matched = None;
        for row in original.continuations().iter() {
            ctx.charge_work(
                1,
                wake.continuation_id.len().min(row.continuation_id.len()) as u64,
            )?;
            if row.continuation_id == wake.continuation_id {
                matched = Some(row);
                break;
            }
        }
        validate_continuation(wake, matched).map_err(|code| validation(ctx, code))?;
    }
    Ok(())
}

fn validation<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    code: &'static str,
) -> PagedActionError {
    validation_error("cognition validation failed", code, ctx)
}

fn charge_object_keys<C: FnMut() -> bool>(
    raw: &Value,
    keys: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let entries = raw.as_object().map_or(0, serde_json::Map::len).max(1);
    let height = u64::from(usize::BITS - entries.leading_zeros() + 1);
    // At most 11 resident keys per pinned BTree node. The longest static key
    // in these lookups is runtime_manifest_hash (21 bytes).
    let comparisons = height * keys * 16;
    ctx.charge_work(comparisons, comparisons * 21)?;
    Ok(())
}

fn charge_comparisons<C: FnMut() -> bool>(
    wake: &SchedulerWakeV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let compared = [
        &wake.wake_id,
        &wake.world_id,
        &wake.branch_id,
        &wake.finality_status,
        &wake.runtime_manifest_hash,
        &wake.agent_id,
        &wake.agent_session_id,
        &wake.agent_turn_id,
        &wake.decision_request_id,
        &wake.request_digest,
    ];
    let bytes = compared.iter().map(|text| text.len() as u64).sum::<u64>()
        + wake
            .finality_block_hash
            .as_ref()
            .map_or(0, |hash| hash.len() as u64);
    ctx.charge_work(32, bytes * 2)?;
    Ok(())
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paid_cognition_persisted_wakes_tests.rs"]
mod tests;
