//! Closed storage replies; none of these values proves a Host business commit.
use crate::{
    orthogonal_control::PresignRequest,
    orthogonal_response::DecimalU64,
    world_service::{
        SignedServiceResponse, WorldIdentity, private_goal, request_digest, sign_service_response,
    },
};
use oasis7_proto::orthogonal_intent::world_wire_id;
use serde::{Deserialize, Serialize, de::IntoDeserializer};
pub const UPLOAD_PATH: &str = "/v1/blobs/upload";
pub const MAX_DATA_REPLY: usize = 8192;
pub const CHUNK_BYTES: usize = 262144;
type Result<T> = std::result::Result<T, String>;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadTicket {
    pub generation: [u8; 32],
    pub token: [u8; 32],
    pub lifetime_ms: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum StorageResult {
    Upload(UploadTicket),
    AlreadyPresent,
    Stored(UploadTicket),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageReply {
    pub schema_revision: u32,
    pub world: WorldIdentity,
    pub world_wire_id: [u8; 16],
    pub service_public_key: String,
    pub current_tick: DecimalU64,
    pub request: PresignRequest,
    pub result: StorageResult,
}
/// Independent trust inputs, never populated from a response.
pub struct ExpectedStorageReply {
    world: WorldIdentity,
    key: String,
    digest: String,
    request: PresignRequest,
    ticket: Option<UploadTicket>,
}
impl ExpectedStorageReply {
    pub fn new(
        world: WorldIdentity,
        key: String,
        raw: &[u8],
        request: PresignRequest,
        ticket: Option<UploadTicket>,
    ) -> Result<Self> {
        validate_storage_trust(&world, &key)?;
        if raw.is_empty()
            || raw.len() > 4096
            || request.byte_len == 0
            || request.nonce.get() == 0
            || !(1..=3).contains(&request.kind)
            || request.world_wire_id != world_wire_id(&world.world_id, &world.genesis_digest)
        {
            return Err("storage expectation binding".into());
        }
        if let Some(t) = &ticket {
            validate_ticket(t)?;
        }
        let path = if ticket.is_some() {
            UPLOAD_PATH
        } else {
            crate::orthogonal_control::PRESIGN_PATH
        };
        Ok(Self {
            world,
            key,
            digest: request_digest(path, &raw)?,
            request,
            ticket,
        })
    }
    fn path(&self) -> &'static str {
        if self.ticket.is_some() {
            UPLOAD_PATH
        } else {
            crate::orthogonal_control::PRESIGN_PATH
        }
    }
    fn check(&self, p: &StorageReply) -> Result<()> {
        if p.schema_revision != 1
            || p.world != self.world
            || p.service_public_key != self.key
            || p.world_wire_id != self.request.world_wire_id
            || p.request != self.request
        {
            return Err("storage reply binding".into());
        }
        match (&self.ticket, &p.result) {
            (None, StorageResult::AlreadyPresent) => Ok(()),
            (None, StorageResult::Upload(t)) => validate_ticket(t),
            (Some(a), StorageResult::Stored(b)) if a == b => validate_ticket(b),
            _ => Err("storage reply phase/token".into()),
        }
    }
    pub fn sign(
        &self,
        tick: u64,
        result: StorageResult,
        secret: &str,
    ) -> Result<SignedServiceResponse<StorageReply>> {
        let p = StorageReply {
            schema_revision: 1,
            world: self.world.clone(),
            world_wire_id: self.request.world_wire_id,
            service_public_key: self.key.clone(),
            current_tick: tick.into(),
            request: self.request.clone(),
            result,
        };
        self.check(&p)?;
        let signed = sign_service_response(self.path(), self.digest.clone(), p, secret)?;
        self.verify_signature(&signed)?;
        Ok(signed)
    }
    fn verify_signature(&self, s: &SignedServiceResponse<StorageReply>) -> Result<()> {
        if s.request_digest != self.digest {
            return Err("storage request digest".into());
        }
        private_goal::verify_owner_signature_strict(
            self.path(),
            &(&s.request_digest, &s.payload),
            &self.key,
            &s.signature_hex,
        )
    }
    pub fn verify(&self, raw: &[u8]) -> Result<VerifiedStorageReply> {
        let value: serde_json::Value =
            oasis7_agent_api::game::parse_bounded_json(raw, MAX_DATA_REPLY)
                .map_err(|_| "storage reply JSON")?;
        let mut ignored = false;
        let signed: SignedServiceResponse<StorageReply> =
            serde_ignored::deserialize(value.into_deserializer(), |_| ignored = true)
                .map_err(|_| "storage reply JSON")?;
        if ignored {
            return Err("unknown storage field".into());
        }
        self.verify_signature(&signed)?;
        self.check(&signed.payload)?;
        Ok(VerifiedStorageReply(signed.payload))
    }
}
/// Bounds are checked by borrowing, before cloning configuration or decoding keys.
pub fn validate_storage_trust(world: &WorldIdentity, key: &str) -> Result<()> {
    if world.world_id.len() > 512 || world.genesis_digest.len() > 512 || key.len() != 64 {
        return Err("storage trust bounds".into());
    }
    world.validate().map_err(|e| e.to_string())?;
    let bytes: [u8; 32] = hex::decode(key)
        .map_err(|_| "service key")?
        .try_into()
        .map_err(|_| "service key")?;
    let value = ed25519_dalek::VerifyingKey::from_bytes(&bytes).map_err(|_| "service key")?;
    if value.is_weak() || hex::encode(bytes) != key {
        return Err("service key".into());
    }
    Ok(())
}
fn validate_ticket(t: &UploadTicket) -> Result<()> {
    if t.token == [0; 32] || t.generation == [0; 32] || t.lifetime_ms == 0 || t.lifetime_ms > 120000
    {
        return Err("invalid transport ticket".into());
    }
    Ok(())
}
/// Strictly authenticated storage data, not installation/finality/Outbox proof.
pub struct VerifiedStorageReply(StorageReply);
impl VerifiedStorageReply {
    pub fn payload(&self) -> &StorageReply {
        &self.0
    }
}
