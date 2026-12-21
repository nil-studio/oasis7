use super::GossipReplicationMessage;
use oasis7_proto::distributed_checkpoint_lineage::CheckpointLineageEnvelopeV1;
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchCommitRequest {
    pub world_id: String,
    pub height: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requester_public_key_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requester_signature_hex: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchCommitResponse {
    pub found: bool,
    pub message: Option<GossipReplicationMessage>,
    /// Immutable source-authority sidecar.  Providers may forward this value
    /// unchanged, but must never synthesize, rewrite, or re-sign it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lineage_envelope: Option<CheckpointLineageEnvelopeV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchBlobRequest {
    pub content_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requester_public_key_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requester_signature_hex: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchBlobResponse {
    pub found: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_offset_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_complete: Option<bool>,
    #[serde(
        default,
        deserialize_with = "deserialize_optional_hex_or_bytes",
        skip_serializing_if = "Option::is_none"
    )]
    pub blob: Option<Vec<u8>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum BlobBytesWire {
    Hex(String),
    Bytes(Vec<u8>),
}

fn deserialize_optional_hex_or_bytes<'de, D>(deserializer: D) -> Result<Option<Vec<u8>>, D::Error>
where
    D: Deserializer<'de>,
{
    let Some(wire) = Option::<BlobBytesWire>::deserialize(deserializer)? else {
        return Ok(None);
    };
    match wire {
        BlobBytesWire::Hex(value) => hex::decode(value)
            .map(Some)
            .map_err(serde::de::Error::custom),
        BlobBytesWire::Bytes(bytes) => Ok(Some(bytes)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_blob_response_serializes_blob_as_legacy_json_byte_array_for_v1_compatibility() {
        let response = FetchBlobResponse {
            found: true,
            range_offset_bytes: None,
            range_complete: None,
            blob: Some(vec![0, 1, 2, 254, 255]),
        };

        let encoded = serde_json::to_string(&response).expect("encode response");

        assert!(encoded.contains("\"blob\":[0,1,2,254,255]"));
        assert!(!encoded.contains("\"blob\":\"000102feff\""));
    }

    #[test]
    fn fetch_blob_response_accepts_legacy_json_byte_array() {
        let decoded: FetchBlobResponse =
            serde_json::from_str(r#"{"found":true,"blob":[0,1,2,254,255]}"#)
                .expect("decode legacy response");

        assert_eq!(decoded.blob, Some(vec![0, 1, 2, 254, 255]));
    }

    #[test]
    fn fetch_blob_response_accepts_compact_hex_string_from_newer_peers() {
        let decoded: FetchBlobResponse =
            serde_json::from_str(r#"{"found":true,"blob":"000102feff"}"#)
                .expect("decode compact response");

        assert_eq!(decoded.blob, Some(vec![0, 1, 2, 254, 255]));
    }
}
