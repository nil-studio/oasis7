//! Bounded, domain-separated session delegation and intent wire primitives.
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

pub const MAX_INTENT_BYTES: usize = 4096;
pub const MAX_BLOB_REFS_PER_INTENT: usize = 8;
pub const SESSION_CERT_DOMAIN: &[u8] = b"oasis7.session_delegation.v1";
pub const INTENT_SIGN_DOMAIN: &[u8] = b"oasis7.intent_envelope.v1";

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
        let mut bytes = self.payload();
        bytes.extend(self.master_signature);
        bytes
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        if bytes.len() != SESSION_CERT_DOMAIN.len() + 180 {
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

    fn payload(&self) -> Vec<u8> {
        let mut out = SESSION_CERT_DOMAIN.to_vec();
        out.extend(self.world_id);
        out.extend(self.actor_id);
        out.extend(self.session_pubkey);
        out.extend(self.session_epoch.to_le_bytes());
        for n in [
            self.issued_at_tick,
            self.expires_at_tick,
            self.allowed_scope_mask,
            self.max_quota_spend,
        ] {
            out.extend(n.to_le_bytes());
        }
        out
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
        if tick < self.issued_at_tick
            || tick > self.expires_at_tick
            || self.session_epoch != current_epoch
            || scope == 0
            || scope & !self.allowed_scope_mask != 0
            || spend > self.max_quota_spend
        {
            return Err(WireError::Unauthorized);
        }
        verify(self.actor_id, &self.payload(), self.master_signature)
    }
}
fn verify(key: [u8; 32], bytes: &[u8], signature: [u8; 64]) -> Result<(), WireError> {
    VerifyingKey::from_bytes(&key)
        .map_err(|_| WireError::Signature)?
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
        if self.client_seq == 0 {
            return Err(WireError::Invalid);
        }
        let action = serde_cbor::to_vec(&self.action).map_err(|_| WireError::Invalid)?;
        let mut out = Vec::new();
        out.extend_from_slice(b"O7I1");
        out.extend_from_slice(&self.world_id);
        out.extend_from_slice(&self.actor_id);
        out.extend_from_slice(&self.session_epoch.to_le_bytes());
        out.extend_from_slice(&self.client_seq.to_le_bytes());
        out.extend_from_slice(&self.max_tick_expiry.to_le_bytes());
        out.extend_from_slice(
            &(u32::try_from(action.len()).map_err(|_| WireError::Oversized)?).to_le_bytes(),
        );
        out.extend_from_slice(&action);
        out.push(self.blob_refs.len as u8);
        for blob in self.blob_refs.iter() {
            out.extend_from_slice(&blob.cid);
            out.extend_from_slice(&blob.byte_len.to_le_bytes());
            out.push(blob.kind as u8);
        }
        if out.len() + 64 > MAX_INTENT_BYTES {
            return Err(WireError::Oversized);
        }
        Ok(out)
    }
    pub fn sign(&mut self, key: &SigningKey) -> Result<(), WireError> {
        let mut bytes = INTENT_SIGN_DOMAIN.to_vec();
        bytes.extend(self.payload()?);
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
        let mut bytes = INTENT_SIGN_DOMAIN.to_vec();
        bytes.extend(self.payload()?);
        verify(cert.session_pubkey, &bytes, self.signature)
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
