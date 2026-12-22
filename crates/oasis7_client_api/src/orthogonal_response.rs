//! Signed Stage S1 control results. Persistence/finality remain Host obligations.
use crate::world_service::{
    SignedServiceResponse, WorldIdentity, private_goal, request_digest, sign_service_response,
};
use oasis7_proto::orthogonal_intent::{IntentEnvelope, MAX_INTENT_BYTES, world_wire_id};
use serde::{Deserialize, Serialize, de::IntoDeserializer};

pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;
pub const MAX_RESUME_RECORDS: usize = 64;
const MAX_REQUEST_BYTES: usize = 8192;
type Result<T> = std::result::Result<T, String>;

// A nullable field remains required on the wire. Serde's default Option
// behavior would otherwise accept omitted fields as the signed explicit null.
pub(crate) fn required_option<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> std::result::Result<Option<T>, D::Error> {
    Option::<T>::deserialize(deserializer)
}

/// JSON numbers cannot preserve all Host sequence/tick values in a browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DecimalU64(u64);
impl DecimalU64 {
    pub fn get(self) -> u64 {
        self.0
    }
}
impl From<u64> for DecimalU64 {
    fn from(value: u64) -> Self {
        Self(value)
    }
}
impl From<DecimalU64> for String {
    fn from(value: DecimalU64) -> Self {
        value.0.to_string()
    }
}
impl TryFrom<String> for DecimalU64 {
    type Error = String;
    fn try_from(value: String) -> Result<Self> {
        let parsed = value.parse::<u64>().map_err(|_| "invalid decimal u64")?;
        if parsed.to_string() != value {
            return Err("noncanonical decimal u64".into());
        }
        Ok(Self(parsed))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKind {
    Authority,
    Register,
    Revoke,
    Intent,
    Resume,
}
impl ControlKind {
    pub fn path(self) -> &'static str {
        match self {
            Self::Authority => "/v1/sessions/authority",
            Self::Register => "/v1/sessions/delegate",
            Self::Revoke => "/v1/sessions/revoke",
            Self::Intent => "/v1/intents",
            Self::Resume => "/v1/sessions/resume",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionAuthority {
    pub active: bool,
    pub active_session_epoch: u32,
    pub session_pubkey: [u8; 32],
    pub certificate_digest: [u8; 32],
    pub allowed_scope_mask: DecimalU64,
    pub cumulative_quota_spend: DecimalU64,
    pub max_quota_spend: DecimalU64,
}
impl From<oasis7_proto::orthogonal_intent::SessionAuthorityView> for SessionAuthority {
    fn from(row: oasis7_proto::orthogonal_intent::SessionAuthorityView) -> Self {
        Self {
            active: row.active,
            active_session_epoch: row.active_session_epoch,
            session_pubkey: row.session_pubkey,
            certificate_digest: row.certificate_digest,
            allowed_scope_mask: row.allowed_scope_mask.into(),
            cumulative_quota_spend: row.cumulative_quota_spend.into(),
            max_quota_spend: row.max_quota_spend.into(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorityOperation {
    pub actor_pubkey: [u8; 32],
    pub session_epoch: u32,
    pub commit_tick: DecimalU64,
    pub receipt_hash: [u8; 32],
    pub repeated: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntentReceipt {
    pub actor_pubkey: [u8; 32],
    pub session_epoch: u32,
    pub client_seq: DecimalU64,
    pub commit_tick: DecimalU64,
    pub original_intent_digest: [u8; 32],
    pub receipt_hash: [u8; 32],
    pub outcome_code: u16,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClosedEpoch {
    /// Digest of the master-signed certificate that opened the requested epoch.
    pub registration_digest: [u8; 32],
    /// Digest of the durable revocation or direct successor registration.
    pub original_digest: [u8; 32],
    pub cause: EpochClosure,
    pub receipt: AuthorityOperation,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum EpochClosure {
    Revoked { nonce: DecimalU64 },
    Rotated,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeResult {
    /// A signed lifecycle fact. This never substitutes for an intent receipt.
    #[serde(deserialize_with = "required_option")]
    pub closed_epoch: Option<ClosedEpoch>,
    pub actor_pubkey: [u8; 32],
    pub session_epoch: u32,
    #[serde(deserialize_with = "required_option")]
    pub last_committed_seq: Option<DecimalU64>,
    /// Missing historical proofs remain unknown even below the watermark.
    pub records: Vec<IntentReceipt>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ControlResult {
    Authority {
        actor_pubkey: [u8; 32],
        #[serde(deserialize_with = "required_option")]
        next_registration_epoch: Option<u32>,
        #[serde(deserialize_with = "required_option")]
        next_revocation_nonce: Option<DecimalU64>,
        #[serde(deserialize_with = "required_option")]
        authority: Option<SessionAuthority>,
    },
    Register(AuthorityOperation),
    Revoke(AuthorityOperation),
    Intent(IntentReceipt),
    Resume(ResumeResult),
}
impl ControlResult {
    fn kind(&self) -> ControlKind {
        match self {
            Self::Authority { .. } => ControlKind::Authority,
            Self::Register(_) => ControlKind::Register,
            Self::Revoke(_) => ControlKind::Revoke,
            Self::Intent(_) => ControlKind::Intent,
            Self::Resume(_) => ControlKind::Resume,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlResponse {
    pub schema_revision: u32,
    pub world: WorldIdentity,
    pub world_wire_id: [u8; 16],
    pub service_public_key: String,
    pub current_tick: DecimalU64,
    pub result: ControlResult,
}

/// Capture the actual sent bytes and independently configured service trust.
/// Never construct trust from a response's self-declared key or world tuple.
pub struct ExpectedResponse {
    kind: ControlKind,
    world: WorldIdentity,
    service_public_key: String,
    request_digest: String,
}
impl ExpectedResponse {
    pub fn new(
        kind: ControlKind,
        world: WorldIdentity,
        service_public_key: String,
        original_request_bytes: &[u8],
    ) -> Result<Self> {
        world.validate().map_err(|e| e.to_string())?;
        if world.world_id.len() > 512
            || world.genesis_digest.len() > 512
            || original_request_bytes.is_empty()
            || original_request_bytes.len() > MAX_REQUEST_BYTES
        {
            return Err("control request binding bounds".into());
        }
        let key: [u8; 32] = hex::decode(&service_public_key)
            .map_err(|_| "invalid service key")?
            .try_into()
            .map_err(|_| "invalid service key")?;
        let verifying =
            ed25519_dalek::VerifyingKey::from_bytes(&key).map_err(|_| "invalid service key")?;
        if hex::encode(key) != service_public_key || verifying.is_weak() {
            return Err("invalid service key".into());
        }
        Ok(Self {
            kind,
            world,
            service_public_key,
            request_digest: request_digest(kind.path(), &original_request_bytes)?,
        })
    }
}
fn invalid<T>() -> Result<T> {
    Err("invalid orthogonal control response".into())
}
fn check_receipt(receipt: &IntentReceipt, tick: u64) -> Result<()> {
    if receipt.client_seq.get() == 0
        || receipt.commit_tick.get() == 0
        || receipt.commit_tick.get() > tick
    {
        return invalid();
    }
    Ok(())
}
impl ControlResponse {
    fn validate(&self, expected: &ExpectedResponse) -> Result<()> {
        if self.schema_revision != 1
            || self.world != expected.world
            || self.service_public_key != expected.service_public_key
            || self.world_wire_id
                != world_wire_id(&expected.world.world_id, &expected.world.genesis_digest)
            || self.result.kind() != expected.kind
        {
            return invalid();
        }
        let tick = self.current_tick.get();
        match &self.result {
            ControlResult::Authority {
                authority,
                next_registration_epoch,
                next_revocation_nonce,
                ..
            } => {
                // Effective active can be false solely because of expiry.
                // Existing-row next values come from the Host's stored state.
                if (authority.is_none()
                    && (*next_registration_epoch != Some(0)
                        || *next_revocation_nonce != Some(1.into())))
                    || authority
                        .as_ref()
                        .is_some_and(|a| a.cumulative_quota_spend.get() > a.max_quota_spend.get())
                {
                    return invalid();
                }
            }
            ControlResult::Register(a) | ControlResult::Revoke(a) => {
                if a.commit_tick.get() == 0 || a.commit_tick.get() > tick {
                    return invalid();
                }
            }
            ControlResult::Intent(receipt) => check_receipt(receipt, tick)?,
            ControlResult::Resume(r) => {
                if r.records.len() > MAX_RESUME_RECORDS {
                    return invalid();
                }
                let receipt_limit = if let Some(proof) = &r.closed_epoch {
                    let closed = &proof.receipt;
                    if closed.actor_pubkey != r.actor_pubkey
                        || Some(closed.session_epoch) != r.session_epoch.checked_add(1)
                        || closed.repeated
                        || closed.commit_tick.get() == 0
                        || closed.commit_tick.get() > tick
                        || matches!(&proof.cause, EpochClosure::Revoked { nonce } if nonce.get() == 0)
                    {
                        return invalid();
                    }
                    closed.commit_tick.get()
                } else {
                    tick
                };
                let mut previous = 0;
                for receipt in &r.records {
                    check_receipt(receipt, receipt_limit)?;
                    if receipt.actor_pubkey != r.actor_pubkey
                        || receipt.session_epoch != r.session_epoch
                        || receipt.client_seq.get() <= previous
                        || r.last_committed_seq
                            .is_none_or(|last| receipt.client_seq.get() > last.get())
                    {
                        return invalid();
                    }
                    previous = receipt.client_seq.get();
                }
            }
        }
        Ok(())
    }
}

/// Service-side producer; the caller supplies actual durable Host results.
pub fn sign_response(
    expected: &ExpectedResponse,
    current_tick: u64,
    result: ControlResult,
    private_key_hex: &str,
) -> Result<SignedServiceResponse<ControlResponse>> {
    let payload = ControlResponse {
        schema_revision: 1,
        world: expected.world.clone(),
        world_wire_id: world_wire_id(&expected.world.world_id, &expected.world.genesis_digest),
        service_public_key: expected.service_public_key.clone(),
        current_tick: current_tick.into(),
        result,
    };
    payload.validate(expected)?;
    let signed = sign_service_response(
        expected.kind.path(),
        expected.request_digest.clone(),
        payload,
        private_key_hex,
    )?;
    verify_signature(expected, &signed)?;
    Ok(signed)
}
fn verify_signature(
    expected: &ExpectedResponse,
    signed: &SignedServiceResponse<ControlResponse>,
) -> Result<()> {
    if signed.request_digest != expected.request_digest {
        return Err("response request mismatch".into());
    }
    private_goal::verify_owner_signature_strict(
        expected.kind.path(),
        &(&signed.request_digest, &signed.payload),
        &expected.service_public_key,
        &signed.signature_hex,
    )
}
pub struct VerifiedResponse {
    payload: ControlResponse,
}
/// Bounded, duplicate-free JSON, strict signature and complete request binding.
pub fn verify_response(expected: &ExpectedResponse, bytes: &[u8]) -> Result<VerifiedResponse> {
    let value: serde_json::Value =
        oasis7_agent_api::game::parse_bounded_json(bytes, MAX_RESPONSE_BYTES)
            .map_err(|_| "control response JSON malformed")?;
    let mut ignored = false;
    let signed: SignedServiceResponse<ControlResponse> =
        serde_ignored::deserialize(value.into_deserializer(), |_| ignored = true)
            .map_err(|_| "control response JSON malformed")?;
    if ignored {
        return Err("unknown control response field".into());
    }
    verify_signature(expected, &signed)?;
    signed.payload.validate(expected)?;
    Ok(VerifiedResponse {
        payload: signed.payload,
    })
}
impl VerifiedResponse {
    pub fn payload(&self) -> &ControlResponse {
        &self.payload
    }
    pub fn into_resume(self, actor: [u8; 32], epoch: u32) -> Result<VerifiedResume> {
        let ControlResult::Resume(result) = &self.payload.result else {
            return invalid();
        };
        if result.actor_pubkey != actor || result.session_epoch != epoch {
            return invalid();
        }
        Ok(VerifiedResume {
            payload: self.payload,
        })
    }
    pub fn into_authority(self, actor: [u8; 32]) -> Result<VerifiedAuthority> {
        let ControlResult::Authority { actor_pubkey, .. } = &self.payload.result else {
            return invalid();
        };
        if *actor_pubkey != actor {
            return invalid();
        }
        Ok(VerifiedAuthority {
            payload: self.payload,
        })
    }
}
pub struct VerifiedAuthority {
    payload: ControlResponse,
}
impl VerifiedAuthority {
    pub fn payload(&self) -> &ControlResponse {
        &self.payload
    }
}
/// No public constructor or Deserialize: only the strict verifier mints this.
pub struct VerifiedResume {
    payload: ControlResponse,
}
impl VerifiedResume {
    pub fn payload(&self) -> &ControlResponse {
        &self.payload
    }
    /// The service attests the close for this world, actor and requested epoch.
    /// Absence means unknown. Reconciliation still requires `proves` per packet.
    pub fn closed_epoch(&self) -> Option<&ClosedEpoch> {
        match &self.payload.result {
            ControlResult::Resume(result) => result.closed_epoch.as_ref(),
            _ => None,
        }
    }
    /// A watermark alone never proves any pending original was committed.
    /// Before applying proofs, the Outbox must match this payload's complete
    /// world and pinned service key to its own durable partition.
    pub fn proves(&self, client_seq: u64, original: &[u8]) -> Option<&IntentReceipt> {
        if original.len() > MAX_INTENT_BYTES {
            return None;
        }
        let ControlResult::Resume(result) = &self.payload.result else {
            return None;
        };
        let intent = IntentEnvelope::decode(original).ok()?;
        if intent.world_id != self.payload.world_wire_id
            || intent.actor_id != result.actor_pubkey
            || intent.session_epoch != result.session_epoch
            || intent.client_seq != client_seq
        {
            return None;
        }
        let digest = blake3::hash(original);
        result.records.iter().find(|receipt| {
            receipt.client_seq.get() == client_seq
                && receipt.original_intent_digest == *digest.as_bytes()
        })
    }
}

#[cfg(test)]
#[path = "orthogonal_response_tests.rs"]
mod tests;
