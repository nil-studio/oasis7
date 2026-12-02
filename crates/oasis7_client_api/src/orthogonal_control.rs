//! Bounded typed controls; JSON-safe nonces preserve the existing numeric CBOR image.
use crate::{orthogonal_response::DecimalU64, world_service::SignedReadRequest};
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
#[cfg(test)]
#[path = "orthogonal_control_tests.rs"]
mod tests;
