//! Participant control commands use the ordinary World Service node frame.
//! An authenticated Runtime replay must still validate all signatures against
//! the parent World. The relay, key and envelope grant no write authority.
use crate::{
    RequestCorrelation, RequestKey, SubmitIntentRequest, WORLD_SERVICE_CONTRACT_VERSION,
    WorldIdentity, request_digest,
};
use oasis7_formal_protocol::controlled_authority::formal::{
    FormalHeadRefV1, VerifiedFormalCommitV1,
};
use oasis7_world_state::service_admission::participant_control::{
    proof::ControlProofV1, transaction::check_proof_size,
};
use serde::{Deserialize, Serialize};

const DOMAIN: &str = "participant_control_v1";
const MAX_FRAME_BYTES: usize = 16 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "payload",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum Command {
    ParticipantControlV1 {
        parent: FormalHeadRefV1,
        proof: ControlProofV1,
    },
}

/// Use the stable operation key across retries and devices. A re-proposal
/// on another parent changes consensus bytes, never the player's operation.
/// The parent is selected by the writer, not part of the Owner's signature.
pub fn encode(
    parent: &VerifiedFormalCommitV1,
    proof: &ControlProofV1,
) -> Result<(u64, Vec<u8>), String> {
    check_proof_size(proof)?;
    let identity = &parent.record().world;
    let intent = &proof.signer.request;
    let key = RequestKey {
        world: WorldIdentity {
            world_id: identity.world_id.clone(),
            genesis_digest: identity.genesis_digest.clone(),
        },
        // One operation space per account across Owner and successor devices.
        verified_subject: intent.account_key.clone(),
        operation_domain: DOMAIN.into(),
        nonce_scope: DOMAIN.into(),
        request_id_or_nonce: intent.operation_id.clone(),
    };
    // Same key-to-Node mapping as formal_live_service::submit.
    let digest = blake3::hash(super::key_digest(&key)?.as_bytes());
    let id = u64::from_be_bytes(digest.as_bytes()[..8].try_into().expect("hash width")).max(1);
    let request = SubmitIntentRequest {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        correlation: RequestCorrelation {
            key,
            payload_digest: request_digest(DOMAIN, proof)?,
        },
        deadline_unix_ms: None,
        signed_payload: Command::ParticipantControlV1 {
            parent: parent.head(),
            proof: proof.clone(),
        },
    };
    request.validate().map_err(|e| e.to_string())?;
    let bytes = super::encode_runtime_intent(&request)?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err("participant control frame too large".into());
    }
    Ok((id, bytes))
}

/// Strictly match the producer, including correlation, parent, metadata,
/// original proof and exact encoding. Never fall back to a legacy payload.
pub fn decode(
    parent: &VerifiedFormalCommitV1,
    action_id: u64,
    bytes: &[u8],
) -> Result<ControlProofV1, String> {
    use crate::consensus_action_payload::{
        ConsensusActionPayloadBody, decode_consensus_action_payload,
    };
    if bytes.is_empty() || bytes.len() > MAX_FRAME_BYTES {
        return Err("participant control frame size".into());
    }
    let ConsensusActionPayloadBody::RuntimeAction {
        action: oasis7_runtime::Action::WorldServiceIntent { request },
    } = decode_consensus_action_payload(bytes)?
    else {
        return Err("expected control service intent".into());
    };
    let request: SubmitIntentRequest<Command> = serde_json::from_value(request)
        .map_err(|_| "invalid participant control service intent")?;
    let Command::ParticipantControlV1 { proof, .. } = request.signed_payload;
    let (id, expected) = encode(parent, &proof)?;
    if id != action_id || expected != bytes {
        return Err("control service intent differs from original".into());
    }
    Ok(proof)
}
