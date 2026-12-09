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
    incremental_execution::{ExecutionError, ExecutionFence, ExecutionTransaction, PreparedGuard},
    incremental_state::MerkleNodeReader,
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_incremental::incremental_cognition_proof_binding::AcceptedCognitionProofBindingV1;
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use serde_json::Value;
use std::mem::size_of;

const POOL: &str = "tick persisted wake source pool";

type Result<T> = std::result::Result<T, PagedActionError>;

pub(in crate::world) struct ValidatedPersistedWakes<'a> {
    pub(in crate::world) original: &'a ReservedValue<PaidCognitionOriginals<'a>>,
    pub(in crate::world) runtime_binding: &'a ReservedValue<AcceptedCognitionProofBindingV1>,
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
            tx.validate_guard(guard, live)?;
            original.raw().validate_read_source(tx, live)?;
            if !tx.uses_budget(ctx.memory_budget()) || !original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(POOL));
            }
            let raw = original.raw().scheduler().value();
            charge_object_keys(raw, 2, ctx)?;
            if !has_pending_wakes(raw) {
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
            ctx.charge_work(1, 0)?;
            Ok(Some(fee.retain(ValidatedPersistedWakes {
                original,
                runtime_binding,
                source: tx.guard(),
            })))
        })
    })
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

#[cfg(test)]
#[path = "paid_cognition_persisted_wakes_tests.rs"]
mod tests;
