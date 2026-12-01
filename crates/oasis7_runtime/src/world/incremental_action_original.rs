//! A real one-shot canonical ActionEnvelope source for the pending-action FIFO.
//! This is original-byte production, never action admission, acceptance or a
//! durable receipt. The caller must finish its physical ObjectStore barriers
//! and a later consumer must independently verify the original before Rule.
use super::incremental_body::BodyMutationError;
use super::incremental_body_event::{original, AgentEventOriginalV1};
pub use super::incremental_body_event::{
    AgentEventOriginalSinkV1 as ActionOriginalSinkV1,
    AgentEventOriginalStreamV1 as ActionOriginalStreamV1,
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_state::ActionEnvelope;

/// A report from a consumed one-shot producer, not durable proof or a token
/// that can select, accept, execute or publish a pending Action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionOriginalReceiptV1 {
    id: [u8; 32],
    bytes: u64,
}
impl ActionOriginalReceiptV1 {
    pub fn original_id(&self) -> [u8; 32] {
        self.id
    }
    pub fn original_bytes(&self) -> u64 {
        self.bytes
    }
}

/// The original ActionEnvelope serializer is the only source of bytes and ID.
/// Both canonical passes spend the same caller-owned Work; the Action is
/// borrowed, never cloned or materialized into a detached encoded Vec.
/// A sink reporting Ok without consuming and finishing the stream fails closed.
pub fn persist_action_original_v1(
    action: &ActionEnvelope,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut impl FnMut() -> bool,
    max_action_bytes: usize,
    sink: &mut dyn ActionOriginalSinkV1,
) -> Result<ActionOriginalReceiptV1, BodyMutationError> {
    let measured = original::measure_serializable(
        action, memory, work, cancelled, max_action_bytes,
    )?;
    let mut producer = original::Producer::new(measured, memory, work, cancelled);
    let id = producer.original_id();
    let bytes = producer.original_bytes();
    producer.persist_to(sink)?;
    producer.check_complete()?;
    Ok(ActionOriginalReceiptV1 { id, bytes })
}

#[cfg(test)]
#[path = "incremental_action_original_tests.rs"]
mod tests;
