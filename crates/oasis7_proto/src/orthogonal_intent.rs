//! Bounded, domain-separated session delegation and intent wire primitives.
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

pub const MAX_INTENT_BYTES: usize = 4096;
pub const MAX_BLOB_REFS_PER_INTENT: usize = 8;
pub const SESSION_CERT_DOMAIN: &[u8] = b"oasis7.session_delegation.v1";
pub const INTENT_SIGN_DOMAIN: &[u8] = b"oasis7.intent_envelope.v1";
pub const SESSION_REVOKE_DOMAIN: &[u8] = b"oasis7.session_revoke.v1";
pub const SCOPE_GAMEPLAY: u64 = 1;
pub const SCOPE_BLOB_UPLOAD: u64 = 2;
pub const SCOPE_PROJECTION_READ: u64 = 4;
pub const KNOWN_SCOPE_MASK: u64 = SCOPE_GAMEPLAY | SCOPE_BLOB_UPLOAD | SCOPE_PROJECTION_READ;
const SESSION_CERT_PAYLOAD_BYTES: usize = 116;

/// Master-authorized revocation. The host persists a strictly increasing nonce;
/// identical nonce+request retries return the durable original result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRevocation {
    pub world_id: [u8; 16],
    pub actor_id: [u8; 32],
    pub revoked_epoch: u32,
    pub revocation_nonce: u64,
    pub signature: [u8; 64],
}
impl SessionRevocation {
    fn payload(&self) -> [u8; 64] {
        let mut bytes = [0; 64];
        bytes[..4].copy_from_slice(b"O7R1");
        bytes[4..20].copy_from_slice(&self.world_id);
        bytes[20..52].copy_from_slice(&self.actor_id);
        bytes[52..56].copy_from_slice(&self.revoked_epoch.to_le_bytes());
        bytes[56..64].copy_from_slice(&self.revocation_nonce.to_le_bytes());
        bytes
    }
    pub fn encode(&self) -> [u8; 128] {
        let mut bytes = [0; 128];
        bytes[..64].copy_from_slice(&self.payload());
        bytes[64..].copy_from_slice(&self.signature);
        bytes
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        if bytes.len() != 128 || &bytes[..4] != b"O7R1" {
            return Err(WireError::Invalid);
        }
        Ok(Self {
            world_id: bytes[4..20].try_into().map_err(|_| WireError::Invalid)?,
            actor_id: bytes[20..52].try_into().map_err(|_| WireError::Invalid)?,
            revoked_epoch: u32::from_le_bytes(
                bytes[52..56].try_into().map_err(|_| WireError::Invalid)?,
            ),
            revocation_nonce: u64::from_le_bytes(
                bytes[56..64].try_into().map_err(|_| WireError::Invalid)?,
            ),
            signature: bytes[64..].try_into().map_err(|_| WireError::Invalid)?,
        })
    }
    fn signing_bytes(&self) -> [u8; SESSION_REVOKE_DOMAIN.len() + 64] {
        let mut bytes = [0; SESSION_REVOKE_DOMAIN.len() + 64];
        let (domain, payload) = bytes.split_at_mut(SESSION_REVOKE_DOMAIN.len());
        domain.copy_from_slice(SESSION_REVOKE_DOMAIN);
        payload.copy_from_slice(&self.payload());
        bytes
    }
    pub fn sign(&mut self, master: &SigningKey) -> Result<(), WireError> {
        if master.verifying_key().to_bytes() != self.actor_id {
            return Err(WireError::Unauthorized);
        }
        self.signature = master.sign(&self.signing_bytes()).to_bytes();
        Ok(())
    }
    pub fn verify_signature(&self) -> Result<(), WireError> {
        if self.revocation_nonce == 0 {
            return Err(WireError::Invalid);
        }
        verify(self.actor_id, &self.signing_bytes(), self.signature)
    }
}

/// Stable wire identity. Signed descriptors must also bind the original tuple.
pub fn world_wire_id(world_id: &str, genesis_digest: &str) -> [u8; 16] {
    let mut hash = blake3::Hasher::new_derive_key("oasis7.orthogonal.world-id.v1");
    for value in [world_id.as_bytes(), genesis_digest.as_bytes()] {
        hash.update(&(value.len() as u64).to_le_bytes());
        hash.update(value);
    }
    hash.finalize().as_bytes()[..16]
        .try_into()
        .expect("fixed digest prefix")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireError {
    Invalid,
    Oversized,
    Signature,
    Unauthorized,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BlobKind {
    WasmModule = 1,
    Blueprint = 2,
    AgentArchive = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlobRef {
    pub cid: [u8; 32],
    pub byte_len: u32,
    pub kind: BlobKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlobRefList {
    slots: [Option<BlobRef>; 8],
    len: usize,
}
impl BlobRefList {
    pub fn push(&mut self, value: BlobRef) -> Result<(), WireError> {
        if self.len == 8 {
            return Err(WireError::Oversized);
        }
        self.slots[self.len] = Some(value);
        self.len += 1;
        Ok(())
    }
    pub fn iter(&self) -> impl Iterator<Item = &BlobRef> {
        self.slots[..self.len].iter().flatten()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDelegationCert {
    pub world_id: [u8; 16],
    pub actor_id: [u8; 32],
    pub session_pubkey: [u8; 32],
    pub session_epoch: u32,
    pub issued_at_tick: u64,
    pub expires_at_tick: u64,
    pub allowed_scope_mask: u64,
    pub max_quota_spend: u64,
    pub master_signature: [u8; 64],
}
impl SessionDelegationCert {
    pub fn encode(&self) -> Vec<u8> {
        let payload = self.payload();
        let mut bytes = Vec::with_capacity(payload.len() + self.master_signature.len());
        bytes.extend_from_slice(&payload);
        bytes.extend(self.master_signature);
        bytes
    }
    /// Decode an immutable certificate and retain its original signed span.
    pub fn decode_borrowed(bytes: &[u8]) -> Result<BorrowedSessionDelegationCert<'_>, WireError> {
        let certificate = Self::decode(bytes)?;
        let signed = &bytes[..bytes.len() - certificate.master_signature.len()];
        Ok(BorrowedSessionDelegationCert {
            certificate,
            signed,
        })
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        if bytes.len() != SESSION_CERT_DOMAIN.len() + SESSION_CERT_PAYLOAD_BYTES + 64 {
            return Err(WireError::Invalid);
        }
        if !bytes.starts_with(SESSION_CERT_DOMAIN) {
            return Err(WireError::Invalid);
        }
        let mut input = &bytes[SESSION_CERT_DOMAIN.len()..];
        fn take<const N: usize>(input: &mut &[u8]) -> [u8; N] {
            let (head, tail) = input.split_at(N);
            *input = tail;
            let mut out = [0; N];
            out.copy_from_slice(head);
            out
        }
        Ok(Self {
            world_id: take(&mut input),
            actor_id: take(&mut input),
            session_pubkey: take(&mut input),
            session_epoch: u32::from_le_bytes(take(&mut input)),
            issued_at_tick: u64::from_le_bytes(take(&mut input)),
            expires_at_tick: u64::from_le_bytes(take(&mut input)),
            allowed_scope_mask: u64::from_le_bytes(take(&mut input)),
            max_quota_spend: u64::from_le_bytes(take(&mut input)),
            master_signature: take(&mut input),
        })
    }

    fn payload(&self) -> [u8; SESSION_CERT_DOMAIN.len() + SESSION_CERT_PAYLOAD_BYTES] {
        let mut bytes = [0; SESSION_CERT_DOMAIN.len() + SESSION_CERT_PAYLOAD_BYTES];
        let (domain, payload) = bytes.split_at_mut(SESSION_CERT_DOMAIN.len());
        domain.copy_from_slice(SESSION_CERT_DOMAIN);
        payload[..16].copy_from_slice(&self.world_id);
        payload[16..48].copy_from_slice(&self.actor_id);
        payload[48..80].copy_from_slice(&self.session_pubkey);
        payload[80..84].copy_from_slice(&self.session_epoch.to_le_bytes());
        let fields = [
            self.issued_at_tick,
            self.expires_at_tick,
            self.allowed_scope_mask,
            self.max_quota_spend,
        ];
        for (field, number) in payload[84..].chunks_exact_mut(8).zip(fields) {
            field.copy_from_slice(&number.to_le_bytes());
        }
        bytes
    }
    pub fn sign(&mut self, key: &SigningKey) -> Result<(), WireError> {
        if key.verifying_key().to_bytes() != self.actor_id {
            return Err(WireError::Unauthorized);
        }
        self.master_signature = key.sign(&self.payload()).to_bytes();
        Ok(())
    }
    /// Revocation and cumulative quota remain authority-owned, never client assertions.
    pub fn verify(
        &self,
        tick: u64,
        current_epoch: u32,
        scope: u64,
        spend: u64,
    ) -> Result<(), WireError> {
        self.check_authority(tick, current_epoch, scope, spend)?;
        verify(self.actor_id, &self.payload(), self.master_signature)
    }
    fn check_authority(
        &self,
        tick: u64,
        current_epoch: u32,
        scope: u64,
        spend: u64,
    ) -> Result<(), WireError> {
        if tick < self.issued_at_tick
            || tick > self.expires_at_tick
            || self.session_epoch != current_epoch
            || scope == 0
            || scope & !self.allowed_scope_mask != 0
            || spend > self.max_quota_spend
        {
            return Err(WireError::Unauthorized);
        }
        Ok(())
    }
}

/// Ties decoded fields to their exact immutable signing bytes.
#[derive(Debug)]
pub struct BorrowedSessionDelegationCert<'a> {
    certificate: SessionDelegationCert,
    signed: &'a [u8],
}

impl BorrowedSessionDelegationCert<'_> {
    pub fn certificate(&self) -> &SessionDelegationCert {
        &self.certificate
    }

    /// Verifies the original wire span after the shared delegation checks.
    pub fn verify(
        &self,
        tick: u64,
        current_epoch: u32,
        scope: u64,
        spend: u64,
    ) -> Result<(), WireError> {
        let cert = self.certificate();
        cert.check_authority(tick, current_epoch, scope, spend)?;
        verify(cert.actor_id, self.signed, cert.master_signature)
    }
}

fn verify(key: [u8; 32], bytes: &[u8], signature: [u8; 64]) -> Result<(), WireError> {
    let verifying_key = VerifyingKey::from_bytes(&key).map_err(|_| WireError::Signature)?;
    if verifying_key.is_weak() {
        return Err(WireError::Signature);
    }
    verifying_key
        .verify_strict(bytes, &Signature::from_bytes(&signature))
        .map_err(|_| WireError::Signature)
}

/// Carries the existing parameter-only gameplay request, never runtime state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntentEnvelope {
    pub world_id: [u8; 16],
    pub actor_id: [u8; 32],
    pub session_epoch: u32,
    pub client_seq: u64,
    pub max_tick_expiry: u64,
    pub action: crate::viewer::GameplayActionRequest,
    pub blob_refs: BlobRefList,
    pub signature: [u8; 64],
}
impl IntentEnvelope {
    pub fn encode(&self) -> Result<Vec<u8>, WireError> {
        let mut out = self.payload()?;
        if out.len() + 64 > MAX_INTENT_BYTES {
            return Err(WireError::Oversized);
        }
        out.extend_from_slice(&self.signature);
        Ok(out)
    }
    fn payload(&self) -> Result<Vec<u8>, WireError> {
        self.payload_prefixed(&[])
    }
    fn payload_prefixed(&self, prefix: &[u8]) -> Result<Vec<u8>, WireError> {
        if self.client_seq == 0 {
            return Err(WireError::Invalid);
        }
        let mut out = Vec::with_capacity(MAX_INTENT_BYTES + prefix.len());
        out.extend_from_slice(prefix);
        out.extend_from_slice(b"O7I1");
        out.extend_from_slice(&self.world_id);
        out.extend_from_slice(&self.actor_id);
        out.extend_from_slice(&self.session_epoch.to_le_bytes());
        out.extend_from_slice(&self.client_seq.to_le_bytes());
        out.extend_from_slice(&self.max_tick_expiry.to_le_bytes());
        let length_offset = out.len();
        out.extend_from_slice(&[0; 4]);
        let action_start = out.len();
        let limit = prefix.len() + MAX_INTENT_BYTES - 64 - 1 - self.blob_refs.len * 37;
        serde_cbor::to_writer(
            &mut BoundedWriter {
                bytes: &mut out,
                limit,
            },
            &self.action,
        )
        .map_err(|_| WireError::Oversized)?;
        let length = (out.len() - action_start) as u32;
        out[length_offset..length_offset + 4].copy_from_slice(&length.to_le_bytes());
        out.push(self.blob_refs.len as u8);
        for blob in self.blob_refs.iter() {
            out.extend_from_slice(&blob.cid);
            out.extend_from_slice(&blob.byte_len.to_le_bytes());
            out.push(blob.kind as u8);
        }
        Ok(out)
    }
    pub fn sign(&mut self, key: &SigningKey) -> Result<(), WireError> {
        let bytes = self.payload_prefixed(INTENT_SIGN_DOMAIN)?;
        self.signature = key.sign(&bytes).to_bytes();
        Ok(())
    }
    /// Verify both delegation authority and the session signature before admission.
    pub fn verify_authorized(
        &self,
        cert: &SessionDelegationCert,
        tick: u64,
        current_epoch: u32,
        scope: u64,
        cumulative_spend: u64,
    ) -> Result<(), WireError> {
        cert.verify(tick, current_epoch, scope, cumulative_spend)?;
        self.verify_signature(cert)
    }
    pub fn verify_signature(&self, cert: &SessionDelegationCert) -> Result<(), WireError> {
        if self.world_id != cert.world_id
            || self.actor_id != cert.actor_id
            || self.session_epoch != cert.session_epoch
        {
            return Err(WireError::Unauthorized);
        }
        self.verify_session_signature_with_key(cert.session_pubkey)
    }
    /// Cryptographic check only. The caller must separately enforce world,
    /// actor, epoch, registered certificate, scope, expiry and quota authority.
    pub fn verify_session_signature_with_key(&self, key: [u8; 32]) -> Result<(), WireError> {
        let bytes = self.payload_prefixed(INTENT_SIGN_DOMAIN)?;
        verify(key, &bytes, self.signature)
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        if bytes.len() > MAX_INTENT_BYTES {
            return Err(WireError::Oversized);
        }
        let mut input = bytes;
        fn take<const N: usize>(input: &mut &[u8]) -> Result<[u8; N], WireError> {
            let (head, tail) = input.split_at_checked(N).ok_or(WireError::Invalid)?;
            *input = tail;
            head.try_into().map_err(|_| WireError::Invalid)
        }
        if take::<4>(&mut input)? != *b"O7I1" {
            return Err(WireError::Invalid);
        }
        let world_id = take(&mut input)?;
        let actor_id = take(&mut input)?;
        let session_epoch = u32::from_le_bytes(take(&mut input)?);
        let client_seq = u64::from_le_bytes(take(&mut input)?);
        let max_tick_expiry = u64::from_le_bytes(take(&mut input)?);
        let length = u32::from_le_bytes(take(&mut input)?) as usize;
        let (action_bytes, rest) = input.split_at_checked(length).ok_or(WireError::Invalid)?;
        crate::cbor_decode_preflight::preflight_definite_cbor_v1(
            action_bytes,
            &mut crate::cbor_decode_preflight::CborPreflightWorkV1 {
                bytes_remaining: MAX_INTENT_BYTES as u64,
                values_remaining: MAX_INTENT_BYTES as u64,
                max_depth: 16,
            },
            || false,
        )
        .map_err(|_| WireError::Invalid)?;
        let action = serde_cbor::from_slice(action_bytes).map_err(|_| WireError::Invalid)?;
        input = rest;
        let count = take::<1>(&mut input)?[0];
        if count > 8 {
            return Err(WireError::Oversized);
        }
        let mut blob_refs = BlobRefList::default();
        for _ in 0..count {
            let cid = take(&mut input)?;
            let byte_len = u32::from_le_bytes(take(&mut input)?);
            let kind = match take::<1>(&mut input)?[0] {
                1 => BlobKind::WasmModule,
                2 => BlobKind::Blueprint,
                3 => BlobKind::AgentArchive,
                _ => return Err(WireError::Invalid),
            };
            blob_refs.push(BlobRef {
                cid,
                byte_len,
                kind,
            })?;
        }
        let signature = take(&mut input)?;
        if !input.is_empty() {
            return Err(WireError::Invalid);
        }
        let value = Self {
            world_id,
            actor_id,
            session_epoch,
            client_seq,
            max_tick_expiry,
            action,
            blob_refs,
            signature,
        };
        if value.encode()? != bytes {
            return Err(WireError::Invalid);
        }
        Ok(value)
    }
}

struct BoundedWriter<'a> {
    bytes: &'a mut Vec<u8>,
    limit: usize,
}
impl std::io::Write for BoundedWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(std::io::Error::other("intent byte limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionAuthorityView {
    pub active: bool,
    pub active_session_epoch: u32,
    /// Derived from stored row.active, independently of effective time validity.
    /// None denotes an existing session whose registration epoch is exhausted.
    pub next_registration_epoch: Option<u32>,
    /// Stored last_revocation_nonce.checked_add(1), independent of time validity.
    /// No stored row starts at 1; None on an existing row denotes u64 exhaustion.
    pub next_revocation_nonce: Option<u64>,
    pub session_pubkey: [u8; 32],
    pub certificate_digest: [u8; 32],
    pub allowed_scope_mask: u64,
    pub cumulative_quota_spend: u64,
    pub max_quota_spend: u64,
    pub current_tick: u64,
}

/// Narrow read-only session authority projection contract so L1 orthogonal
/// HTTP/H2/TLS1.3 blob/control carriers do not depend on oasis7_runtime.
pub trait OrthogonalSessionWorld {
    fn session_world_identity(&self) -> (&str, Option<&str>);
    fn session_authority_view_at_host_tick(
        &self,
        world: [u8; 16],
        actor: [u8; 32],
        tick: u64,
    ) -> Result<Option<SessionAuthorityView>, String>;
    fn as_dyn_session_world(&self) -> &dyn OrthogonalSessionWorld;
}

#[derive(Clone, Copy)]
pub struct OrthogonalSessionLoan<'a> {
    world: &'a dyn OrthogonalSessionWorld,
    tick: u64,
}

impl<'a> OrthogonalSessionLoan<'a> {
    pub fn new(world: &'a dyn OrthogonalSessionWorld, tick: u64) -> Self {
        Self { world, tick }
    }

    pub fn identity(&self) -> (&str, Option<&str>) {
        self.world.session_world_identity()
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn session_authority_view(
        &self,
        world: [u8; 16],
        actor: [u8; 32],
    ) -> Result<Option<SessionAuthorityView>, String> {
        self.world
            .session_authority_view_at_host_tick(world, actor, self.tick)
    }
}

macro_rules! impl_orthogonal_session_world_deref {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl<T: OrthogonalSessionWorld + ?Sized> OrthogonalSessionWorld for $ty {
                fn session_world_identity(&self) -> (&str, Option<&str>) {
                    (**self).session_world_identity()
                }
                fn session_authority_view_at_host_tick(
                    &self,
                    world: [u8; 16],
                    actor: [u8; 32],
                    tick: u64,
                ) -> Result<Option<SessionAuthorityView>, String> {
                    (**self).session_authority_view_at_host_tick(world, actor, tick)
                }
                fn as_dyn_session_world(&self) -> &dyn OrthogonalSessionWorld {
                    self
                }
            }
        )+
    };
}

impl_orthogonal_session_world_deref!(
    &T,
    &mut T,
    Box<T>,
    std::sync::Arc<T>,
    std::sync::MutexGuard<'_, T>,
    std::sync::RwLockReadGuard<'_, T>,
    std::sync::RwLockWriteGuard<'_, T>,
);
