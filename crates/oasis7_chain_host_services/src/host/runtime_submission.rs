//! Runtime submissions only. Signed WorldService intent bytes bypass this module.
use oasis7_runtime::{Action, GameplaySubmissionOrigin};
use oasis7_world_service::consensus_action_payload::{
    ConsensusActionAuthEnvelope, ConsensusActionPayloadEnvelope, MainTokenActionAuthProof,
    encode_consensus_action_payload,
};

pub fn encode_action(
    action: Action,
    origin: Option<GameplaySubmissionOrigin>,
) -> Result<Vec<u8>, String> {
    let envelope = match origin {
        Some(origin) => ConsensusActionPayloadEnvelope::from_recipe_submission(action, origin),
        None => ConsensusActionPayloadEnvelope::from_runtime_action(action),
    };
    encode_consensus_action_payload(&envelope)
}

pub fn encode_token(action: Action, proof: MainTokenActionAuthProof) -> Result<Vec<u8>, String> {
    let envelope = ConsensusActionPayloadEnvelope::from_runtime_action_with_auth(
        action,
        ConsensusActionAuthEnvelope::MainTokenAction(proof),
    );
    encode_consensus_action_payload(&envelope)
}

pub fn next_submit_action_id(
    counter: &std::sync::atomic::AtomicU64,
    label: &str,
) -> Result<u64, String> {
    let action_id = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if action_id == 0 {
        return Err(format!("{label} action id allocator exhausted"));
    }
    Ok(action_id)
}
