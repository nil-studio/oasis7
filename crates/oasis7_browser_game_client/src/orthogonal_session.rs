//! Typed lifecycle bridge. Live authority and durable Host commits remain server-owned.
use super::{Result, encode_control, error, number, signature};
use oasis7_client_api::{
    orthogonal_control::{AuthorityRequest, decode_control},
    orthogonal_response::{ControlKind, ControlResult, ExpectedResponse, verify_response},
};
use oasis7_client_storage::operation_store::orthogonal_outbox::OutboxPartition;
use oasis7_proto::orthogonal_intent::{
    KNOWN_SCOPE_MASK, SESSION_REVOKE_DOMAIN, SessionDelegationCert, SessionRevocation,
    world_wire_id,
};
use wasm_bindgen::prelude::*;

/// Public bindings and typed verification only; no keys, local epoch authority, or storage.
#[wasm_bindgen]
pub struct BrowserOrthogonalSession {
    partition: OutboxPartition,
}
#[wasm_bindgen]
impl BrowserOrthogonalSession {
    /// # Errors
    /// Rejects malformed complete world/service/master partitions.
    #[wasm_bindgen(constructor)]
    pub fn new(partition_json: &str) -> Result<Self> {
        Ok(Self {
            partition: crate::orthogonal_outbox::partition(partition_json).map_err(error)?,
        })
    }
    /// # Errors
    /// Emits the original typed numeric CBOR Authority preimage.
    pub fn authority_signing_bytes(&self, nonce: &str) -> Result<Vec<u8>> {
        self.authority(nonce, None).map(|v| v.0)
    }
    /// # Errors
    /// Strictly verifies the master signature before producing an HTTP carrier.
    pub fn finish_authority(&self, nonce: &str, signed: &[u8]) -> Result<Vec<u8>> {
        self.authority(nonce, Some(signature(signed)?)).map(|v| v.1)
    }
    /// # Errors
    /// Returns signed authority metadata bound to this exact request and configured trust.
    pub fn verify_authority(&self, request: &[u8], response: &[u8]) -> Result<String> {
        let signed = decode_control::<AuthorityRequest>(request).map_err(error)?;
        if signed.request.world_wire_id != self.wire()
            || signed.request.actor_pubkey != self.partition.actor()
            || signed.subject_public_key != hex::encode(self.partition.actor())
            || signed.request.nonce.get() == 0
        {
            return Err(error("authority request binding"));
        }
        oasis7_client_api::world_service::private_goal::verify_owner_signature_strict(
            ControlKind::Authority.path(),
            &signed.request,
            &signed.subject_public_key,
            &signed.signature_hex,
        )
        .map_err(error)?;
        let response = self.response(ControlKind::Authority, request, response)?;
        response
            .into_authority(self.partition.actor())
            .map_err(error)
            .and_then(|v| serde_json::to_string(v.payload()).map_err(error))
    }
    /// # Errors
    /// Prepares the actual L0 certificate encoder; all u64 inputs remain decimal strings.
    pub fn prepare_certificate(
        &self,
        session_key: &str,
        epoch: u32,
        issued: &str,
        expires: &str,
        scope: &str,
        quota: &str,
    ) -> Result<Vec<u8>> {
        if session_key.len() != 64 {
            return Err(error("session key bound"));
        }
        let key: [u8; 32] = hex::decode(session_key)
            .map_err(error)?
            .try_into()
            .map_err(error)?;
        if hex::encode(key) != session_key {
            return Err(error("session key"));
        }
        let scope = number(scope)?;
        let issued = number(issued)?;
        let expires = number(expires)?;
        if scope == 0 || scope & !KNOWN_SCOPE_MASK != 0 || expires < issued {
            return Err(error("certificate bounds"));
        }
        Ok(SessionDelegationCert {
            world_id: self.wire(),
            actor_id: self.partition.actor(),
            session_pubkey: key,
            session_epoch: epoch,
            issued_at_tick: issued,
            expires_at_tick: expires,
            allowed_scope_mask: scope,
            max_quota_spend: number(quota)?,
            master_signature: [0; 64],
        }
        .encode())
    }
    /// # Errors
    /// Uses the certificate encoder's original signed prefix, including its L0 domain.
    pub fn certificate_signing_bytes(&self, original: &[u8]) -> Result<Vec<u8>> {
        let cert = self.certificate(original)?;
        let raw = cert.encode();
        Ok(raw[..raw.len() - 64].to_vec())
    }
    /// # Errors
    /// Rejects weak, wrong, or mismatched master signatures before persistence.
    pub fn finish_certificate(&self, original: &[u8], signed: &[u8]) -> Result<Vec<u8>> {
        let mut cert = self.certificate(original)?;
        cert.master_signature = signature(signed)?;
        cert.verify(
            cert.issued_at_tick,
            cert.session_epoch,
            cert.allowed_scope_mask,
            0,
        )
        .map_err(error)?;
        Ok(cert.encode())
    }
    /// # Errors
    /// Exposes only checked public certificate fields for exact Authority comparison.
    pub fn certificate_metadata(&self, original: &[u8]) -> Result<String> {
        let cert = self.certificate(original)?;
        cert.verify(
            cert.issued_at_tick,
            cert.session_epoch,
            cert.allowed_scope_mask,
            0,
        )
        .map_err(error)?;
        serde_json::to_string(&serde_json::json!({
            "epoch": cert.session_epoch, "sessionKey": hex::encode(cert.session_pubkey),
            "digest": blake3::hash(original).as_bytes(), "issued": cert.issued_at_tick.to_string(),
            "expires": cert.expires_at_tick.to_string(), "scope": cert.allowed_scope_mask.to_string(),
            "quota": cert.max_quota_spend.to_string(),
        })).map_err(error)
    }
    /// # Errors
    /// Prepares the original L0 revocation, never a second JSON signing domain.
    pub fn prepare_revocation(&self, epoch: u32, nonce: &str) -> Result<Vec<u8>> {
        epoch
            .checked_add(1)
            .ok_or_else(|| error("epoch exhausted"))?;
        let nonce = number(nonce)?;
        if nonce == 0 {
            return Err(error("nonce"));
        }
        Ok(SessionRevocation {
            world_id: self.wire(),
            actor_id: self.partition.actor(),
            revoked_epoch: epoch,
            revocation_nonce: nonce,
            signature: [0; 64],
        }
        .encode()
        .to_vec())
    }
    /// # Errors
    /// Derives its payload from the L0 encoder and prefixes the formal revoke domain.
    pub fn revocation_signing_bytes(&self, original: &[u8]) -> Result<Vec<u8>> {
        let revoke = self.revocation(original)?;
        let mut bytes = SESSION_REVOKE_DOMAIN.to_vec();
        bytes.extend_from_slice(&revoke.encode()[..64]);
        Ok(bytes)
    }
    /// # Errors
    /// Completes only a strict master signature on this exact revocation.
    pub fn finish_revocation(&self, original: &[u8], signed: &[u8]) -> Result<Vec<u8>> {
        let mut revoke = self.revocation(original)?;
        revoke.signature = signature(signed)?;
        revoke.verify_signature().map_err(error)?;
        Ok(revoke.encode().to_vec())
    }
    /// # Errors
    /// Matches the durable original operation result, not the latest current epoch.
    pub fn verify_operation(&self, kind: &str, original: &[u8], response: &[u8]) -> Result<String> {
        let (kind, epoch) = match kind {
            "delegate" => {
                let cert = self.certificate(original)?;
                cert.verify(
                    cert.issued_at_tick,
                    cert.session_epoch,
                    cert.allowed_scope_mask,
                    0,
                )
                .map_err(error)?;
                (ControlKind::Register, cert.session_epoch)
            }
            "revoke" => {
                let revoke = self.revocation(original)?;
                revoke.verify_signature().map_err(error)?;
                (
                    ControlKind::Revoke,
                    revoke
                        .revoked_epoch
                        .checked_add(1)
                        .ok_or_else(|| error("epoch"))?,
                )
            }
            _ => return Err(error("operation")),
        };
        let verified = self.response(kind, original, response)?;
        let (ControlResult::Register(operation) | ControlResult::Revoke(operation)) =
            &verified.payload().result
        else {
            return Err(error("operation result"));
        };
        if operation.actor_pubkey != self.partition.actor() || operation.session_epoch != epoch {
            return Err(error("operation binding"));
        }
        serde_json::to_string(verified.payload()).map_err(error)
    }
}
impl BrowserOrthogonalSession {
    fn wire(&self) -> [u8; 16] {
        world_wire_id(
            &self.partition.world().world_id,
            &self.partition.world().genesis_digest,
        )
    }
    fn authority(&self, nonce: &str, signed: Option<[u8; 64]>) -> Result<(Vec<u8>, Vec<u8>)> {
        let nonce = number(nonce)?;
        if nonce == 0 {
            return Err(error("nonce"));
        }
        encode_control(
            ControlKind::Authority,
            AuthorityRequest {
                world_wire_id: self.wire(),
                actor_pubkey: self.partition.actor(),
                nonce: nonce.into(),
            },
            self.partition.actor(),
            signed,
        )
        .map_err(error)
    }
    fn response(
        &self,
        kind: ControlKind,
        request: &[u8],
        response: &[u8],
    ) -> Result<oasis7_client_api::orthogonal_response::VerifiedResponse> {
        if request.len() > oasis7_proto::orthogonal_intent::MAX_INTENT_BYTES {
            return Err(error("request bound"));
        }
        let expected = ExpectedResponse::new(
            kind,
            self.partition.world().clone(),
            self.partition.service().into(),
            request,
        )
        .map_err(error)?;
        verify_response(&expected, response).map_err(error)
    }
    fn certificate(&self, original: &[u8]) -> Result<SessionDelegationCert> {
        let cert = SessionDelegationCert::decode(original).map_err(error)?;
        if cert.world_id != self.wire()
            || cert.actor_id != self.partition.actor()
            || cert.allowed_scope_mask == 0
            || cert.allowed_scope_mask & !KNOWN_SCOPE_MASK != 0
            || cert.expires_at_tick < cert.issued_at_tick
        {
            return Err(error("certificate binding"));
        }
        Ok(cert)
    }
    fn revocation(&self, original: &[u8]) -> Result<SessionRevocation> {
        let revoke = SessionRevocation::decode(original).map_err(error)?;
        if revoke.world_id != self.wire()
            || revoke.actor_id != self.partition.actor()
            || revoke.revocation_nonce == 0
            || revoke.revoked_epoch == u32::MAX
        {
            return Err(error("revocation binding"));
        }
        Ok(revoke)
    }
}
