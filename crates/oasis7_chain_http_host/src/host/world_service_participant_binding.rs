//! Minimal issuer-authorized account lookup. Registration and owner reads
//! keep their own proof domains. Nothing in this endpoint submits an intent.
use super::Service;
pub(super) use oasis7_client_api::world_service::participant_discovery::{
    PARTICIPANT_BINDING_PATH, PARTICIPANT_SLOT_PATH,
};
use oasis7_client_api::world_service::{
    SignedReadRequest, participant_discovery::ParticipantBindingRequestV1,
    private_goal::verify_owner_signature_strict,
};
use oasis7_world_service::formal_participant_projection::{binding_projection, slot_projection};
use serde_json::Value;

pub(super) fn observe(
    path: &str,
    service: &Service<'_>,
    request: SignedReadRequest<ParticipantBindingRequestV1>,
) -> Result<Value, String> {
    if !matches!(path, PARTICIPANT_BINDING_PATH | PARTICIPANT_SLOT_PATH) {
        return Err("unsupported participant observation".into());
    }
    let q = &request.request;
    q.validate()?;
    if q.expected_world != service.identity || q.trust_config_ref != service.signer.public_key_hex {
        return Err("participant binding trust mismatch".into());
    }
    verify_owner_signature_strict(path, q, &request.subject_public_key, &request.signature_hex)?;
    // One pin for issuer, policy, branch, durable binding and current owner.
    // The key is authoritative only if it matches this pin's current issuer.
    let pinned = service.pin(None)?;
    let view = if path == PARTICIPANT_SLOT_PATH {
        serde_json::to_value(slot_projection(&pinned.world, &pinned.commit, &request)?)
    } else {
        serde_json::to_value(binding_projection(&pinned.world, &pinned.commit, &request)?)
    }
    .map_err(|e| e.to_string())?;
    service.signed(path, &request, view)
}
