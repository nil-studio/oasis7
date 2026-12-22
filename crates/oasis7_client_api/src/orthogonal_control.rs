//! Bounded typed controls; JSON-safe nonces preserve the existing numeric CBOR image.
use crate::{
    orthogonal_response::{DecimalU64, SessionAuthority, required_option},
    world_service::SignedReadRequest,
};
use oasis7_proto::orthogonal_intent::{
    KNOWN_SCOPE_MASK, SCOPE_PROJECTION_READ, SessionDelegationCert,
};
use serde::{Deserialize, Serialize, de::IntoDeserializer};

pub const PRESIGN_PATH: &str = "/v1/blobs/presign";
pub const MAX_CONTROL_BYTES: usize = 4096;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorityRequest {
    pub world_wire_id: [u8; 16],
    pub actor_pubkey: [u8; 32],
    #[serde(with = "nonce")]
    pub nonce: DecimalU64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresignRequest {
    pub world_wire_id: [u8; 16],
    pub actor_pubkey: [u8; 32],
    pub session_epoch: u32,
    #[serde(with = "nonce")]
    pub nonce: DecimalU64,
    pub cid: [u8; 32],
    pub byte_len: u32,
    pub kind: u8,
    pub proof_root: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeRequest {
    pub world_wire_id: [u8; 16],
    pub actor_pubkey: [u8; 32],
    pub session_epoch: u32,
    #[serde(with = "nonce")]
    pub nonce: DecimalU64,
    pub requested_session_epoch: u32,
}
/// Exact binary CID is also bound into the GET route signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlobReadRequest {
    pub world_wire_id: [u8; 16],
    pub actor_pubkey: [u8; 32],
    pub session_epoch: u32,
    #[serde(with = "nonce")]
    pub nonce: DecimalU64,
    pub cid: [u8; 32],
    pub byte_len: u32,
}
pub fn blob_read_path(cid: &[u8; 32]) -> String {
    format!("/v1/blobs/{}", hex::encode(cid))
}
mod nonce {
    use super::*;
    pub fn serialize<S: serde::Serializer>(value: &DecimalU64, out: S) -> Result<S::Ok, S::Error> {
        if out.is_human_readable() {
            value.serialize(out)
        } else {
            value.get().serialize(out)
        }
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(input: D) -> Result<DecimalU64, D::Error> {
        if input.is_human_readable() {
            DecimalU64::deserialize(input)
        } else {
            u64::deserialize(input).map(Into::into)
        }
    }
}
/// Parses a closed envelope only; the caller still owes strict signature and live authority checks.
pub fn decode_control<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
) -> Result<SignedReadRequest<T>, String> {
    let value: serde_json::Value =
        oasis7_agent_api::game::parse_bounded_json(bytes, MAX_CONTROL_BYTES)
            .map_err(|_| "control JSON malformed")?;
    let mut ignored = false;
    let signed = serde_ignored::deserialize(value.into_deserializer(), |_| ignored = true)
        .map_err(|_| "control JSON malformed")?;
    if ignored {
        return Err("unknown control field".into());
    }
    Ok(signed)
}
/// Native GET profile for a single owner-scoped Agent. A formal POST view
/// has a different request shape and must carry its own proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionViewRequest {
    pub world_wire_id: [u8; 16],
    pub actor_pubkey: [u8; 32],
    pub session_epoch: u32,
    #[serde(with = "nonce")]
    pub nonce: DecimalU64,
    pub agent_id: String,
}

/// A master-scoped observation at one local committed root. This does not attest finality.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionView {
    pub request: SessionViewRequest,
    pub world: crate::world_service::WorldIdentity,
    pub commit_tick: DecimalU64,
    pub simulation_tick: DecimalU64,
    pub root_digest: [u8; 32],
    pub authority: SessionAuthority,
    /// Master/session progress, not an Agent event cursor or a receipt for any original.
    #[serde(deserialize_with = "required_option")]
    pub last_committed_seq: Option<DecimalU64>,
    pub electricity: crate::world_service::resource_basis::ResourceDecimalI64V1,
    pub data: crate::world_service::resource_basis::ResourceDecimalI64V1,
}

/// Verify the service and bind both the exact signed query and the audience.
pub fn verify_session_view(
    original: &[u8],
    certificate: &SessionDelegationCert,
    response: &[u8],
    world: &crate::world_service::WorldIdentity,
    service_public_key: &str,
) -> Result<SessionView, String> {
    use crate::world_service::{
        VIEW_PATH, decode_closed_service_response, private_goal::verify_owner_signature_strict,
        request_digest,
    };
    let query = decode_control::<SessionViewRequest>(original)?;
    let request = &query.request;
    let value: serde_json::Value = oasis7_agent_api::game::parse_bounded_json(
        response,
        crate::orthogonal_response::MAX_RESPONSE_BYTES,
    )
    .map_err(|_| "view JSON malformed")?;
    let signed =
        decode_closed_service_response::<SessionView>(value).map_err(|_| "view JSON malformed")?;
    world.validate().map_err(|e| e.to_string())?;
    let authority = &signed.payload.authority;
    if signed.request_digest != request_digest(VIEW_PATH, &original)?
        || &signed.payload.world != world
        || &signed.payload.request != request
        || request.agent_id.is_empty()
        || request.agent_id.len() > 256
        || request.world_wire_id != certificate.world_id
        || request.actor_pubkey != certificate.actor_id
        || request.session_epoch != certificate.session_epoch
        || query.subject_public_key != hex::encode(certificate.session_pubkey)
        || !authority.active
        || authority.active_session_epoch != request.session_epoch
        || authority.session_pubkey != certificate.session_pubkey
        || authority.certificate_digest != *blake3::hash(&certificate.encode()).as_bytes()
        || certificate.allowed_scope_mask & !KNOWN_SCOPE_MASK != 0
        || authority.allowed_scope_mask.get() != certificate.allowed_scope_mask
        || authority.max_quota_spend.get() != certificate.max_quota_spend
        || signed
            .payload
            .last_committed_seq
            .is_some_and(|seq| seq.get() == 0)
        || request.world_wire_id
            != oasis7_proto::orthogonal_intent::world_wire_id(
                &world.world_id,
                &world.genesis_digest,
            )
        || request.nonce.get() == 0
    {
        return Err("view binding differs".into());
    }
    verify_owner_signature_strict(
        VIEW_PATH,
        &(&signed.request_digest, &signed.payload),
        service_public_key,
        &signed.signature_hex,
    )?;
    verify_owner_signature_strict(
        VIEW_PATH,
        request,
        &query.subject_public_key,
        &query.signature_hex,
    )?;
    certificate
        .verify(
            signed.payload.commit_tick.get(),
            authority.active_session_epoch,
            SCOPE_PROJECTION_READ,
            authority.cumulative_quota_spend.get(),
        )
        .map_err(|_| "view delegation invalid")?;
    Ok(signed.payload)
}

#[cfg(test)]
#[path = "orthogonal_control_tests.rs"]
mod tests;
