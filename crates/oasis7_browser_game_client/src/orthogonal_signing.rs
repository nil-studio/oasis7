//! Typed preimages for non-extractable `WebCrypto` keys; no storage or live authority.
use oasis7_client_api::{
    orthogonal_control::{
        AuthorityRequest, ResumeRequest, SessionViewRequest, verify_session_view,
    },
    orthogonal_response::{
        ControlKind, ControlResult, DecimalU64, ExpectedResponse, verify_response,
    },
    world_service::{self as ws, SignedReadRequest},
};
use oasis7_client_storage::operation_store::orthogonal_outbox::OutboxPartition;
use oasis7_proto::{
    orthogonal_intent::{
        BlobRefList, INTENT_SIGN_DOMAIN, IntentEnvelope, MAX_INTENT_BYTES, SessionDelegationCert,
        world_wire_id,
    },
    viewer::GameplayActionRequest,
};
use serde::de::IntoDeserializer;
use wasm_bindgen::prelude::*;

type Result<T> = std::result::Result<T, JsValue>;
fn error(_: impl std::fmt::Debug) -> JsValue {
    JsValue::from_str("orthogonal_signing_invalid")
}
fn number(raw: &str) -> Result<u64> {
    let n = raw.parse::<u64>().map_err(error)?;
    if n.to_string() != raw {
        return Err(error("decimal"));
    }
    Ok(n)
}
fn signature(raw: &[u8]) -> Result<[u8; 64]> {
    raw.try_into().map_err(error)
}

fn encode_control<T: serde::Serialize>(
    kind: ControlKind,
    request: T,
    key: [u8; 32],
    signature: Option<[u8; 64]>,
) -> std::result::Result<(Vec<u8>, Vec<u8>), String> {
    encode_read(kind.path(), request, key, signature)
}

fn encode_read<T: serde::Serialize>(
    path: &str,
    request: T,
    key: [u8; 32],
    signature: Option<[u8; 64]>,
) -> std::result::Result<(Vec<u8>, Vec<u8>), String> {
    let preimage = ws::signing_bytes(path, &request)?;
    let Some(signature) = signature else {
        return Ok((preimage, Vec::new()));
    };
    let signed = SignedReadRequest {
        request,
        subject_public_key: hex::encode(key),
        signature_hex: hex::encode(signature),
    };
    ws::private_goal::verify_owner_signature_strict(
        path,
        &signed.request,
        &signed.subject_public_key,
        &signed.signature_hex,
    )?;
    let raw = serde_json::to_vec(&signed).map_err(|_| "control serialization".to_owned())?;
    if raw.len() > MAX_INTENT_BYTES {
        return Err("control bound".into());
    }
    Ok((preimage, raw))
}

/// Holds public bindings only. Completing a signature grants no live session authority.
#[wasm_bindgen]
pub struct BrowserOrthogonalSigner {
    partition: OutboxPartition,
    certificate: SessionDelegationCert,
}
#[wasm_bindgen]
impl BrowserOrthogonalSigner {
    /// # Errors
    /// Rejects malformed certificates and any mismatch of the full partition's wire identity.
    #[wasm_bindgen(constructor)]
    pub fn new(partition_json: &str, certificate: &[u8]) -> Result<Self> {
        let partition = crate::orthogonal_outbox::partition(partition_json).map_err(error)?;
        let certificate = SessionDelegationCert::decode(certificate).map_err(error)?;
        if certificate.actor_id != partition.actor()
            || certificate.world_id
                != world_wire_id(
                    &partition.world().world_id,
                    &partition.world().genesis_digest,
                )
        {
            return Err(error("partition"));
        }
        Ok(Self {
            partition,
            certificate,
        })
    }
    #[must_use]
    pub fn actor_key(&self) -> String {
        hex::encode(self.certificate.actor_id)
    }
    #[must_use]
    pub fn session_key(&self) -> String {
        hex::encode(self.certificate.session_pubkey)
    }
    #[must_use]
    pub fn epoch(&self) -> String {
        self.certificate.session_epoch.to_string()
    }
    /// # Errors
    /// Emits typed numeric-CBOR control bytes; never signs a generic JSON Value.
    pub fn control_signing_bytes(&self, kind: &str, nonce: &str, epoch: &str) -> Result<Vec<u8>> {
        self.control(kind, nonce, epoch, None).map(|v| v.0)
    }
    /// # Errors
    /// Requires a valid signature by the master (authority) or delegated key (resume).
    pub fn finish_control(
        &self,
        kind: &str,
        nonce: &str,
        epoch: &str,
        signed: &[u8],
    ) -> Result<Vec<u8>> {
        self.control(kind, nonce, epoch, Some(signature(signed)?))
            .map(|v| v.1)
    }
    /// # Errors
    /// Returns a typed read preimage only for a valid delegated projection scope.
    pub fn view_signing_bytes(&self, agent: &str, nonce: &str) -> Result<Vec<u8>> {
        self.view(agent, nonce, None).map(|v| v.0)
    }
    /// # Errors
    /// Requires the exact session signature over the Agent, nonce and partition.
    pub fn finish_view(&self, agent: &str, nonce: &str, signed: &[u8]) -> Result<Vec<u8>> {
        self.view(agent, nonce, Some(signature(signed)?))
            .map(|v| v.1)
    }
    /// # Errors
    /// Uses the Native verifier, binding the original, pinned signer and certificate.
    /// A resource observation never acknowledges or retires a pending intent.
    pub fn verify_view(&self, original: &[u8], response: &[u8]) -> Result<String> {
        let view = verify_session_view(
            original,
            &self.certificate,
            response,
            self.partition.world(),
            self.partition.service(),
        )
        .map_err(error)?;
        serde_json::to_string(&view).map_err(error)
    }
    /// # Errors
    /// Builds a bounded unsigned canonical L0 frame with checked decimal sequence and expiry.
    pub fn prepare_intent(
        &self,
        sequence: &str,
        expiry: &str,
        action_json: &str,
    ) -> Result<Vec<u8>> {
        let value: serde_json::Value =
            oasis7_agent_api::game::parse_bounded_json(action_json.as_bytes(), MAX_INTENT_BYTES)
                .map_err(error)?;
        let mut ignored = false;
        let action: GameplayActionRequest =
            serde_ignored::deserialize(value.into_deserializer(), |_| ignored = true)
                .map_err(error)?;
        if ignored {
            return Err(error("unknown action"));
        }
        IntentEnvelope {
            world_id: self.certificate.world_id,
            actor_id: self.certificate.actor_id,
            session_epoch: self.certificate.session_epoch,
            client_seq: number(sequence)?,
            max_tick_expiry: number(expiry)?,
            action,
            blob_refs: BlobRefList::default(),
            signature: [0; 64],
        }
        .encode()
        .map_err(error)
    }
    /// # Errors
    /// Derives the preimage from the actual L0 encoder without duplicating its wire layout.
    pub fn intent_signing_bytes(&self, original: &[u8]) -> Result<Vec<u8>> {
        let intent = self.intent(original)?;
        let encoded = intent.encode().map_err(error)?;
        let mut preimage = INTENT_SIGN_DOMAIN.to_vec();
        preimage.extend_from_slice(&encoded[..encoded.len() - 64]);
        Ok(preimage)
    }
    /// # Errors
    /// Verifies the external `WebCrypto` signature against the pinned certificate key.
    pub fn finish_intent(&self, original: &[u8], signed: &[u8]) -> Result<Vec<u8>> {
        let mut intent = self.intent(original)?;
        intent.signature = signature(signed)?;
        intent.verify_signature(&self.certificate).map_err(error)?;
        intent.encode().map_err(error)
    }
    /// # Errors
    /// A strict signed ACK confirms this exact original but never clears durable storage.
    pub fn verify_ack(&self, original: &[u8], response: &[u8]) -> Result<()> {
        let intent = self.intent(original)?;
        let expected = ExpectedResponse::new(
            ControlKind::Intent,
            self.partition.world().clone(),
            self.partition.service().into(),
            original,
        )
        .map_err(error)?;
        let response = verify_response(&expected, response).map_err(error)?;
        let ControlResult::Intent(receipt) = &response.payload().result else {
            return Err(error("ack kind"));
        };
        if receipt.actor_pubkey != self.partition.actor()
            || receipt.session_epoch != intent.session_epoch
            || receipt.client_seq.get() != intent.client_seq
            || receipt.original_intent_digest != *blake3::hash(original).as_bytes()
        {
            return Err(error("ack binding"));
        }
        Ok(())
    }
}
impl BrowserOrthogonalSigner {
    pub(crate) fn blob_inputs(&self) -> (&OutboxPartition, &SessionDelegationCert) {
        (&self.partition, &self.certificate)
    }

    fn intent(&self, original: &[u8]) -> Result<IntentEnvelope> {
        let intent = IntentEnvelope::decode(original).map_err(error)?;
        if intent.world_id != self.certificate.world_id
            || intent.actor_id != self.certificate.actor_id
            || intent.session_epoch != self.certificate.session_epoch
        {
            return Err(error("intent binding"));
        }
        Ok(intent)
    }
    fn view(
        &self,
        agent: &str,
        nonce: &str,
        signature: Option<[u8; 64]>,
    ) -> Result<(Vec<u8>, Vec<u8>)> {
        let cert = &self.certificate;
        let nonce = number(nonce)?;
        if nonce == 0 || agent.is_empty() || agent.len() > 256 {
            return Err(error("view bounds"));
        }
        cert.verify(
            cert.issued_at_tick,
            cert.session_epoch,
            oasis7_proto::orthogonal_intent::SCOPE_PROJECTION_READ,
            0,
        )
        .map_err(error)?;
        encode_read(
            ws::VIEW_PATH,
            SessionViewRequest {
                world_wire_id: cert.world_id,
                actor_pubkey: cert.actor_id,
                session_epoch: cert.session_epoch,
                nonce: nonce.into(),
                agent_id: agent.into(),
            },
            cert.session_pubkey,
            signature,
        )
        .map_err(error)
    }
    fn control(
        &self,
        kind: &str,
        nonce: &str,
        epoch: &str,
        signature: Option<[u8; 64]>,
    ) -> Result<(Vec<u8>, Vec<u8>)> {
        let nonce: DecimalU64 = number(nonce)?.into();
        let cert = &self.certificate;
        match kind {
            "authority" => encode_control(
                ControlKind::Authority,
                AuthorityRequest {
                    world_wire_id: cert.world_id,
                    actor_pubkey: cert.actor_id,
                    nonce,
                },
                cert.actor_id,
                signature,
            )
            .map_err(error),
            "resume" => encode_control(
                ControlKind::Resume,
                ResumeRequest {
                    world_wire_id: cert.world_id,
                    actor_pubkey: cert.actor_id,
                    session_epoch: cert.session_epoch,
                    nonce,
                    requested_session_epoch: u32::try_from(number(epoch)?).map_err(error)?,
                },
                cert.session_pubkey,
                signature,
            )
            .map_err(error),
            _ => Err(error("control kind")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;
    #[test]
    fn typed_max_nonce_matches_independent_cbor_and_ed25519_vector() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../fixtures/orthogonal-control/authority-nonce-v1.json"
        ))
        .unwrap();
        let request: AuthorityRequest = serde_json::from_value(fixture["request"].clone()).unwrap();
        let key = SigningKey::from_bytes(&[7; 32]);
        let preimage = ws::signing_bytes(ControlKind::Authority.path(), &request).unwrap();
        assert_eq!(hex::encode(&preimage), fixture["canonical_hex"]);
        let signature = key.sign(&preimage).to_bytes();
        assert_eq!(hex::encode(signature), fixture["signature_hex"]);
        let (actual, raw) = encode_control(
            ControlKind::Authority,
            request.clone(),
            key.verifying_key().to_bytes(),
            Some(signature),
        )
        .unwrap();
        assert_eq!(actual, preimage);
        let decoded =
            oasis7_client_api::orthogonal_control::decode_control::<AuthorityRequest>(&raw)
                .unwrap();
        assert_eq!(decoded.request, request);
        let generic: serde_json::Value =
            serde_json::from_value(fixture["request"].clone()).unwrap();
        assert_ne!(
            actual,
            ws::signing_bytes(ControlKind::Authority.path(), &generic).unwrap()
        );
    }
    #[test]
    fn completion_rejects_identity_key_and_forged_identity_signature() {
        let mut key = [0; 32];
        key[0] = 1;
        let mut forged = [0; 64];
        forged[0] = 1;
        let request = AuthorityRequest {
            world_wire_id: [1; 16],
            actor_pubkey: key,
            nonce: 1.into(),
        };
        assert!(encode_control(ControlKind::Authority, request, key, Some(forged)).is_err());
    }
    #[test]
    fn public_bridge_finishes_real_session_intent_without_changing_l0_image() {
        let actor = SigningKey::from_bytes(&[9; 32]);
        let session = SigningKey::from_bytes(&[8; 32]);
        let part = OutboxPartition::new(
            ws::WorldIdentity {
                world_id: "browser-world".into(),
                genesis_digest: "genesis".into(),
            },
            hex::encode(actor.verifying_key().to_bytes()),
            actor.verifying_key().to_bytes(),
        )
        .unwrap();
        let mut cert = SessionDelegationCert {
            world_id: world_wire_id("browser-world", "genesis"),
            actor_id: part.actor(),
            session_pubkey: session.verifying_key().to_bytes(),
            session_epoch: 0,
            issued_at_tick: 0,
            expires_at_tick: 1000,
            allowed_scope_mask: 5,
            max_quota_spend: 10000,
            master_signature: [0; 64],
        };
        cert.sign(&actor).unwrap();
        let bridge =
            BrowserOrthogonalSigner::new(&serde_json::to_string(&part).unwrap(), &cert.encode())
                .unwrap();
        let view = bridge
            .view_signing_bytes("agent", "18446744073709551615")
            .unwrap();
        let query = bridge
            .finish_view(
                "agent",
                "18446744073709551615",
                &session.sign(&view).to_bytes(),
            )
            .unwrap();
        let signed =
            oasis7_client_api::orthogonal_control::decode_control::<SessionViewRequest>(&query)
                .unwrap();
        ws::verify_read_request(ws::VIEW_PATH, &signed).unwrap();
        assert_eq!(signed.request.nonce.get(), u64::MAX);
        let action = json!({"action_id":"move","target_agent_id":"agent","actor_agent_id":null,"player_id":"p","public_key":null,"auth":null});
        let unsigned = bridge
            .prepare_intent("18446744073709551615", "1000", &action.to_string())
            .unwrap();
        let preimage = bridge.intent_signing_bytes(&unsigned).unwrap();
        let actual = bridge
            .finish_intent(&unsigned, &session.sign(&preimage).to_bytes())
            .unwrap();
        let mut expected = IntentEnvelope::decode(&unsigned).unwrap();
        expected.sign(&session).unwrap();
        assert_eq!(actual, expected.encode().unwrap());
        expected.verify_signature(&cert).unwrap();
        let control = bridge
            .control_signing_bytes("resume", "18446744073709551615", "0")
            .unwrap();
        let raw = bridge
            .finish_control(
                "resume",
                "18446744073709551615",
                "0",
                &session.sign(&control).to_bytes(),
            )
            .unwrap();
        let signed =
            oasis7_client_api::orthogonal_control::decode_control::<ResumeRequest>(&raw).unwrap();
        assert_eq!(signed.request.nonce.get(), u64::MAX);
        ws::verify_read_request(ControlKind::Resume.path(), &signed).unwrap();
    }
}

#[path = "orthogonal_session.rs"]
mod session;
pub use session::BrowserOrthogonalSession;
