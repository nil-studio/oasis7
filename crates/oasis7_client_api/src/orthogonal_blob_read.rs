//! Authenticated provisional download metadata, never a completion receipt.
use crate::{
    orthogonal_control::blob_read_path,
    orthogonal_response::DecimalU64,
    world_service::{
        WorldIdentity, private_goal::verify_owner_signature_strict, request_digest,
        sign_service_response,
    },
};
use oasis7_proto::orthogonal_intent::world_wire_id;
use serde::{Deserialize, Serialize};

pub const MAX_METADATA_BYTES: usize = 4096;
type Result<T> = std::result::Result<T, String>;
fn closed_world<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<WorldIdentity, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Identity {
        world_id: String,
        genesis_digest: String,
    }
    let value = Identity::deserialize(input)?;
    Ok(WorldIdentity {
        world_id: value.world_id,
        genesis_digest: value.genesis_digest,
    })
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadMetadata {
    pub schema_revision: u32,
    #[serde(deserialize_with = "closed_world")]
    pub world: WorldIdentity,
    pub world_wire_id: [u8; 16],
    pub service_public_key: String,
    pub current_tick: DecimalU64,
    pub cid: [u8; 32],
    pub byte_len: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireMetadata {
    request_digest: String,
    payload: ReadMetadata,
    signature_hex: String,
}
/// Configured trust and exact sent bytes are captured before a response arrives.
pub struct ExpectedReadMetadata {
    world: WorldIdentity,
    key: String,
    path: String,
    digest: String,
    cid: [u8; 32],
    length: u32,
}
impl ExpectedReadMetadata {
    pub fn new(
        world: WorldIdentity,
        key: String,
        raw: &[u8],
        cid: [u8; 32],
        length: u32,
    ) -> Result<Self> {
        world.validate().map_err(|e| e.to_string())?;
        let public: [u8; 32] = hex::decode(&key)
            .map_err(|_| "service key")?
            .try_into()
            .map_err(|_| "service key")?;
        let verifying =
            ed25519_dalek::VerifyingKey::from_bytes(&public).map_err(|_| "service key")?;
        if hex::encode(public) != key
            || verifying.is_weak()
            || raw.is_empty()
            || raw.len() > 4096
            || world.world_id.len() > 512
            || world.genesis_digest.len() > 512
            || length == 0
        {
            return Err("download metadata binding bounds".into());
        }
        let path = blob_read_path(&cid);
        let digest = request_digest(
            &path,
            &("oasis7.blob-http.v1", blake3::hash(raw).as_bytes()),
        )?;
        Ok(Self {
            world,
            key,
            path,
            digest,
            cid,
            length,
        })
    }
    fn check(&self, value: &ReadMetadata) -> Result<()> {
        if value.schema_revision != 1
            || value.world != self.world
            || value.service_public_key != self.key
            || value.world_wire_id
                != world_wire_id(&self.world.world_id, &self.world.genesis_digest)
            || value.cid != self.cid
            || value.byte_len != self.length
        {
            return Err("download metadata identity differs".into());
        }
        Ok(())
    }
    pub fn sign(&self, tick: u64, secret: &str) -> Result<Vec<u8>> {
        let payload = ReadMetadata {
            schema_revision: 1,
            world: self.world.clone(),
            world_wire_id: world_wire_id(&self.world.world_id, &self.world.genesis_digest),
            service_public_key: self.key.clone(),
            current_tick: tick.into(),
            cid: self.cid,
            byte_len: self.length,
        };
        let signed = sign_service_response(&self.path, self.digest.clone(), payload, secret)?;
        let bytes = serde_json::to_vec(&signed).map_err(|e| e.to_string())?;
        self.verify(&bytes)?;
        Ok(bytes)
    }
    pub fn verify(&self, bytes: &[u8]) -> Result<ReadMetadata> {
        if bytes.len() > MAX_METADATA_BYTES {
            return Err("download metadata size".into());
        }
        // Deserialize closed typed records directly, without a proportional Value tree.
        let signed: WireMetadata = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if signed.request_digest != self.digest {
            return Err("download request differs".into());
        }
        self.check(&signed.payload)?;
        verify_owner_signature_strict(
            &self.path,
            &(&signed.request_digest, &signed.payload),
            &self.key,
            &signed.signature_hex,
        )?;
        Ok(signed.payload)
    }
}
