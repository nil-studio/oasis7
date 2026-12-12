//! The native pending gate and persisted wake binding checks.
use crate::{
    cognition_scheduler::SchedulerWakeV1, cognition_wake::AgentContinuation,
    world::cognition_persistence_validation::borrowed_optional_finality_hash,
};
use serde_json::Value;

const FOREIGN: &str = "foreign_scheduler_wake";

pub(super) fn has_pending_wakes(raw: &Value) -> bool {
    raw.get("active")
        .and_then(Value::as_array)
        .is_some_and(|wakes| !wakes.is_empty())
        || raw
            .get("backpressure")
            .and_then(Value::as_object)
            .is_some_and(|wakes| !wakes.is_empty())
}

pub(super) fn validate_runtime_binding(
    wake: &SchedulerWakeV1,
    binding: Option<&Value>,
) -> Result<(), &'static str> {
    let Some(binding) = binding else {
        return Ok(());
    };
    let block_hash = borrowed_optional_finality_hash(binding.get("finality_block_hash"))?;
    if binding["world_id"].as_str() != Some(wake.world_id.as_str())
        || binding["branch_id"].as_str() != Some(wake.branch_id.as_str())
        || binding["finality_epoch"].as_u64() != Some(wake.finality_epoch)
        || block_hash != wake.finality_block_hash.as_deref()
        || binding["finality_status"].as_str() != Some(wake.finality_status.as_str())
        || binding["reorg_epoch"].as_u64() != Some(wake.reorg_epoch)
        || binding["runtime_manifest_hash"].as_str() != Some(wake.runtime_manifest_hash.as_str())
    {
        return Err(FOREIGN);
    }
    Ok(())
}

pub(super) fn validate_continuation(
    wake: &SchedulerWakeV1,
    row: Option<&AgentContinuation>,
) -> Result<(), &'static str> {
    let row = row.ok_or(FOREIGN)?;
    if row.wake_id != wake.wake_id
        || row.world_id != wake.world_id
        || row.branch_id != wake.branch_id
        || row.finality_epoch != wake.finality_epoch
        || row.finality_block_hash != wake.finality_block_hash
        || row.finality_status != wake.finality_status
        || row.reorg_epoch != wake.reorg_epoch
        || row.runtime_manifest_hash != wake.runtime_manifest_hash
        || row.agent_id != wake.agent_id
        || row.agent_session_id != wake.agent_session_id
        || row.agent_turn_id != wake.agent_turn_id
        || row.decision_request_id != wake.decision_request_id
        || row.origin_request_digest != wake.request_digest
    {
        return Err(FOREIGN);
    }
    Ok(())
}

#[path = "paid_cognition_persisted_wakes.rs"]
#[allow(dead_code)] // dark: #8600, the paid readiness pass follows.
pub(in crate::world) mod paid;
