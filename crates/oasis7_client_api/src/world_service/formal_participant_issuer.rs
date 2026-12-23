//! Issuer-side qualification of a formal participant read. The primary
//! authenticates the full #10463 envelope. A separately pinned verifier
//! reconstructs it against its *own* current World and signs a receipt for
//! the exact original and primary seal. Neither service issues admissions.
use super::{FormalParticipantObservationV1, FormalParticipantRequestV1};
use crate::world_service::{
    FormalReadAnchorRefV1, SignedReadRequest, SignedServiceResponse, WorldIdentity,
    private_goal::verify_owner_signature_strict, request_digest,
};
use serde::{Deserialize, Serialize};

pub const PIN_PATH: &str = "/v1/world/formal-participant-pin";
pub const SEAL_PATH: &str = "/v1/world/formal-participant-seal";
pub const QUALIFY_PATH: &str = "/v1/world/formal-participant-qualify";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicationV1 {
    pub anchor: FormalReadAnchorRefV1,
    pub checkpoint_digest: String,
    pub authority_context: String,
}

fn hex32(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

impl PublicationV1 {
    pub fn validate(&self) -> Result<(), String> {
        self.anchor.validate().map_err(|e| e.to_string())?;
        if !hex32(&self.checkpoint_digest) || !hex32(&self.authority_context) {
            return Err("invalid participant publication".into());
        }
        Ok(())
    }

    pub fn check_previous(&self, previous: Option<&Self>) -> Result<(), String> {
        self.validate()?;
        if let Some(old) = previous {
            old.validate()?;
            if self != old && self.anchor.position <= old.anchor.position {
                return Err("participant publication regression or same-height replacement".into());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PinRequestV1 {
    pub world: WorldIdentity,
    pub primary: String,
    pub verifier: String,
    pub origin_digest: String,
    pub previous: Option<PublicationV1>,
    pub nonce: String,
}

impl PinRequestV1 {
    pub fn verify(
        signed: &SignedReadRequest<Self>,
        world: &WorldIdentity,
        origin: &str,
    ) -> Result<(), String> {
        let q = &signed.request;
        let issuer = &signed.subject_public_key;
        q.world.validate().map_err(|e| e.to_string())?;
        if let Some(previous) = &q.previous {
            previous.validate()?;
        }
        if &q.world != world
            || q.origin_digest != origin
            || !hex32(origin)
            || !hex32(issuer)
            || !hex32(&q.primary)
            || !hex32(&q.verifier)
            || !hex32(&q.nonce)
            || q.primary == q.verifier
            || issuer == &q.primary
            || issuer == &q.verifier
        {
            return Err("participant issuer pin mismatch".into());
        }
        verify_owner_signature_strict(PIN_PATH, q, issuer, &signed.signature_hex)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OriginalV1 {
    pub challenge: SignedReadRequest<PinRequestV1>,
    pub publication: SignedServiceResponse<PublicationV1>,
    pub request: FormalParticipantRequestV1,
}

impl OriginalV1 {
    pub fn verify(&self, world: &WorldIdentity, origin: &str) -> Result<(), String> {
        PinRequestV1::verify(&self.challenge, world, origin)?;
        let q = &self.challenge.request;
        verify_reply(PIN_PATH, &self.challenge, &self.publication, &q.verifier)?;
        let pin = &self.publication.payload;
        pin.check_previous(q.previous.as_ref())?;
        if self.request.read.subject_public_key != self.challenge.subject_public_key
            || self.request.read.request.formal_anchor.as_ref() != Some(&pin.anchor)
            || self.request.read.request.observation_nonce.as_ref()
                != Some(&read_nonce(&self.publication)?)
        {
            return Err("participant issuer original changed".into());
        }
        self.request.verify(world, &q.primary)
    }
}

/// The signed pin includes the request digest of a fresh issuer challenge.
/// The query signature also distinguishes policy, binding and slot.
pub fn read_nonce(pin: &SignedServiceResponse<PublicationV1>) -> Result<String, String> {
    request_digest("oasis7.formal-participant.issuer-read.v1", pin)?
        .strip_prefix("blake3:")
        .map(str::to_owned)
        .ok_or_else(|| "invalid pin digest".into())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SealV1 {
    pub observation: FormalParticipantObservationV1,
    /// Signature over the full response, including the public inclusion proof.
    pub response_signature: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualificationV1 {
    pub original: OriginalV1,
    pub seal: SignedServiceResponse<SealV1>,
}

pub fn verify_reply<Q: Serialize, T: Serialize>(
    path: &str,
    request: &Q,
    reply: &SignedServiceResponse<T>,
    key: &str,
) -> Result<(), String> {
    if reply.request_digest != request_digest(path, request)? {
        return Err("participant issuer response is for another request".into());
    }
    verify_owner_signature_strict(
        path,
        &(&reply.request_digest, &reply.payload),
        key,
        &reply.signature_hex,
    )
}

/// Compact, double-checked receipt for the browser registration flow.
/// A different signature domain prevents a legacy or unqualified lookup
/// from becoming a formal terminal observation.
pub const REGISTRATION_LOOKUP_PATH: &str = "/v1/world/formal-participant-lookup";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistrationLookupV1 {
    pub schema_version: u32,
    pub publication: PublicationV1,
    pub lookup: crate::world_service_wire::AuthenticatedLookup,
    pub read: SignedReadRequest<crate::world_service::ReadWorldViewRequest>,
}

impl RegistrationLookupV1 {
    pub fn verify(
        &self,
        world: &WorldIdentity,
    ) -> Result<crate::world_service::RequestCorrelation, String> {
        use crate::world_service_wire::WorldServicePayloadV1;
        let WorldServicePayloadV1::GameParticipantRegister { owner, .. } = &self.lookup.original
        else {
            return Err("expected an original registration".into());
        };
        verify_lookup(
            self.schema_version,
            &self.publication,
            &self.lookup,
            &self.read,
            world,
            &owner.subject_public_key,
        )
    }
}

/// The browser retains the complete task/goal payload. Never accept a
/// registration receipt or a legacy unqualified response in this domain.
pub const OWNER_LOOKUP_PATH: &str = "/v1/world/formal-owner-lookup";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerLookupV1 {
    pub schema_version: u32,
    pub publication: PublicationV1,
    pub lookup: crate::world_service_wire::AuthenticatedLookup,
    pub read: SignedReadRequest<crate::world_service::ReadWorldViewRequest>,
}

impl OwnerLookupV1 {
    pub fn verify(
        &self,
        world: &WorldIdentity,
    ) -> Result<crate::world_service::RequestCorrelation, String> {
        use crate::world_service_wire::WorldServicePayloadV1::*;
        let (agent, signer) = match &self.lookup.original {
            GameTaskCreate(q) => (&q.request.agent_id, &q.subject_public_key),
            GameGoalPublish(q) => (&q.request.agent_id, &q.subject_public_key),
            Delegation(q) => (&q.request.agent_id, &q.subject_public_key),
            GameExecutorControl(q) => (&q.request.fence.agent_id, &q.subject_public_key),
            GameNativeDelegation(q) => (&q.request.fence.agent_id, &q.subject_public_key),
            Scheduler(_) | Cognition(_) => {
                let f = super::formal_owner_authority::executor_fence(&self.lookup.original)?;
                (&f.agent_id, &f.owner_public_key)
            }
            _ => return Err("expected a participant owner original".into()),
        };
        if self.read.request.scope_id.strip_prefix("agent:") != Some(agent.as_str()) {
            return Err("owner lookup agent mismatch".into());
        }
        verify_lookup(
            self.schema_version,
            &self.publication,
            &self.lookup,
            &self.read,
            world,
            signer,
        )
    }
}

fn verify_lookup(
    schema_version: u32,
    publication: &PublicationV1,
    lookup: &crate::world_service_wire::AuthenticatedLookup,
    signed: &SignedReadRequest<crate::world_service::ReadWorldViewRequest>,
    world: &WorldIdentity,
    signer: &str,
) -> Result<crate::world_service::RequestCorrelation, String> {
    use crate::world_service::VIEW_PATH;
    publication.validate()?;
    lookup.request.validate().map_err(|e| e.to_string())?;
    let read = &signed.request;
    read.validate_formal_shape().map_err(|e| e.to_string())?;
    if schema_version != 1
        || &read.world != world
        || read.formal_anchor.as_ref() != Some(&publication.anchor)
        || read.fixed_commit.is_some()
        || read.min_commit.is_some()
        || read.deadline_unix_ms.is_some()
        || !read
            .scope_id
            .strip_prefix("agent:")
            .is_some_and(|s| !s.trim().is_empty() && s.len() <= 256)
        || signed.subject_public_key != signer
    {
        return Err("formal lookup audience mismatch".into());
    }
    verify_owner_signature_strict(
        VIEW_PATH,
        read,
        &signed.subject_public_key,
        &signed.signature_hex,
    )?;
    let correlation =
        crate::world_service_correlation::derive_correlation(world.clone(), &lookup.original)?;
    if correlation.key != lookup.request.key {
        return Err("formal lookup key mismatch".into());
    }
    Ok(correlation)
}

/// Only the configured issuer can ask a service to act on a participant's
/// signed device proof. Inspect and Lookup can never enqueue an action.
pub const DEVICE_PATH: &str = "/v1/world/formal-participant-device";
pub const DEVICE_PROBE: &str = "participant_control_device_probe_v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceMode {
    Ready,
    Inspect,
    Submit,
    Lookup,
    Quote,
    Probe,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceRequestV1 {
    pub observation_nonce: String,
    pub service: String,
    pub world: WorldIdentity,
    pub publication: PublicationV1,
    pub account_key: String,
    pub mode: DeviceMode,
    pub signer: SignedReadRequest<serde_json::Value>,
    // This signature is never part of the browser protocol.
    pub fresh_issuer_signature: Option<String>,
    // Lossless serialized quote. Authenticated by the device's quote_digest.
    pub start: Option<String>,
}

impl DeviceRequestV1 {
    pub fn verify(
        signed: &SignedReadRequest<Self>,
        world: &WorldIdentity,
        service: &str,
    ) -> Result<(), String> {
        let q = &signed.request;
        if &q.world != world
            || !hex32(&q.observation_nonce)
            || q.service != service
            || q.account_key.is_empty()
            || (q.fresh_issuer_signature.is_some()
                && !matches!(q.mode, DeviceMode::Submit | DeviceMode::Inspect))
            || q.start.as_ref().is_some_and(|v| v.len() > 32768)
        {
            return Err("invalid device request scope".into());
        }
        q.publication.validate()?;
        verify_owner_signature_strict(
            DEVICE_PATH,
            q,
            &signed.subject_public_key,
            &signed.signature_hex,
        )
    }
}

#[cfg(test)]
mod device_request_tests {
    use super::*;
    use crate::world_service::sign_read_request;
    use serde_json::json;

    #[test]
    fn device_envelope_binds_mode_service_account_and_publication() {
        let world = WorldIdentity {
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
        };
        let key = hex::encode([11; 32]);
        let service = "22".repeat(32);
        let q = DeviceRequestV1 {
            observation_nonce: "ab".repeat(32),
            service: service.clone(),
            world: world.clone(),
            account_key: "account".into(),
            mode: DeviceMode::Lookup,
            publication: PublicationV1 {
                anchor: FormalReadAnchorRefV1 {
                    position: 1,
                    record_id: "77".repeat(32),
                    active_authority_id: "66".repeat(32),
                },
                checkpoint_digest: "44".repeat(32),
                authority_context: "55".repeat(32),
            },
            signer: sign_read_request(DEVICE_PROBE, json!({"generation":1}), &key).unwrap(),
            fresh_issuer_signature: None,
            start: None,
        };
        let verify = |signed: &SignedReadRequest<DeviceRequestV1>| {
            DeviceRequestV1::verify(signed, &world, &service)
        };
        let signed = sign_read_request(DEVICE_PATH, q.clone(), &key).unwrap();
        assert!(verify(&signed).is_ok());
        let mut changed = signed.clone();
        changed.request.mode = DeviceMode::Submit;
        assert!(verify(&changed).is_err());
        changed = signed.clone();
        changed.request.publication.anchor.position += 1;
        assert!(verify(&changed).is_err());
        changed = signed.clone();
        changed.request.account_key = "other".into();
        assert!(verify(&changed).is_err());
        assert!(DeviceRequestV1::verify(&signed, &world, &"88".repeat(32)).is_err());
        let mut lookup = q;
        lookup.fresh_issuer_signature = Some("aa".repeat(64));
        assert!(verify(&sign_read_request(DEVICE_PATH, lookup, &key).unwrap()).is_err());
    }
}
