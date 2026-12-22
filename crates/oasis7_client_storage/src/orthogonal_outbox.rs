//! Raw signed client operations; neither persistence nor watermarks grant World authority.
use oasis7_client_api::{
    orthogonal_response::{ControlResult, VerifiedAuthority, VerifiedResume},
    world_service::WorldIdentity,
};
use oasis7_proto::orthogonal_intent::{
    IntentEnvelope, MAX_INTENT_BYTES, SCOPE_GAMEPLAY, SessionDelegationCert, world_wire_id,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;
pub const MAX_PENDING: usize = 64;
pub const MAX_FILE: usize = (1 << 20) - 1;
#[derive(Debug, PartialEq, Eq)]
pub enum OutboxError {
    Invalid,
    Conflict,
    Backpressure,
    RecoveryRequired,
    Storage(String),
}
type Result<T> = std::result::Result<T, OutboxError>;
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutboxPartition {
    world: WorldIdentity,
    service: String,
    actor: [u8; 32],
}
impl OutboxPartition {
    pub fn new(world: WorldIdentity, service: String, actor: [u8; 32]) -> Result<Self> {
        world.validate().map_err(|_| OutboxError::Invalid)?;
        let key = hex::decode(&service).map_err(|_| OutboxError::Invalid)?;
        if world.world_id.len() > 512
            || world.genesis_digest.len() > 512
            || key.len() != 32
            || hex::encode(key) != service
        {
            return Err(OutboxError::Invalid);
        }
        Ok(Self {
            world,
            service,
            actor,
        })
    }
    fn matches(&self, response: &oasis7_client_api::orthogonal_response::ControlResponse) -> bool {
        self.world == response.world && self.service == response.service_public_key
    }
    pub fn world(&self) -> &WorldIdentity {
        &self.world
    }
    pub fn service(&self) -> &str {
        &self.service
    }
    pub fn actor(&self) -> [u8; 32] {
        self.actor
    }
    fn cert(&self, raw: &[u8], scope: Option<u64>) -> Result<SessionDelegationCert> {
        let cert = SessionDelegationCert::decode(raw).map_err(|_| OutboxError::Invalid)?;
        if cert.world_id != world_wire_id(&self.world.world_id, &self.world.genesis_digest)
            || cert.actor_id != self.actor
        {
            return Err(OutboxError::Invalid);
        }
        cert.verify(
            cert.issued_at_tick,
            cert.session_epoch,
            scope.unwrap_or(cert.allowed_scope_mask),
            0,
        )
        .map_err(|_| OutboxError::Invalid)?;
        Ok(cert)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingIntent {
    epoch: u32,
    seq: u64,
    certificate: Vec<u8>,
    original: Vec<u8>,
}
impl PendingIntent {
    pub fn epoch(&self) -> u32 {
        self.epoch
    }
    pub fn sequence(&self) -> u64 {
        self.seq
    }
    pub fn certificate(&self) -> &[u8] {
        &self.certificate
    }
    pub fn original(&self) -> &[u8] {
        &self.original
    }
    fn validate(&self, partition: &OutboxPartition) -> Result<IntentEnvelope> {
        let cert = partition.cert(&self.certificate, Some(SCOPE_GAMEPLAY))?;
        let intent = IntentEnvelope::decode(&self.original).map_err(|_| OutboxError::Invalid)?;
        intent
            .verify_signature(&cert)
            .map_err(|_| OutboxError::Invalid)?;
        if self.epoch != intent.session_epoch || self.seq != intent.client_seq || self.seq == 0 {
            return Err(OutboxError::Invalid);
        }
        Ok(intent)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Epoch {
    epoch: u32,
    issued: u64,
    committed: u64,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    version: u32,
    partition: OutboxPartition,
    epochs: Vec<Epoch>,
    pending: Vec<PendingIntent>,
    certificate: Option<Vec<u8>>,
    last_tick: u64,
    cursor: Option<String>,
}
#[derive(Clone)]
pub struct OutboxState(Stored);
impl OutboxState {
    pub fn initialize(partition: OutboxPartition, resume: &VerifiedResume) -> Result<Self> {
        let mut state = Self(Stored {
            version: 1,
            partition,
            epochs: Vec::new(),
            pending: Vec::new(),
            certificate: None,
            last_tick: 0,
            cursor: None,
        });
        state.reconcile(resume)?;
        Ok(state)
    }
    pub fn partition(&self) -> &OutboxPartition {
        &self.0.partition
    }
    pub fn pending(&self) -> &[PendingIntent] {
        &self.0.pending
    }
    pub fn certificate(&self) -> Option<&[u8]> {
        self.0.certificate.as_deref()
    }
    pub fn next_sequence(&self, epoch: u32) -> Result<Option<u64>> {
        Ok(self
            .0
            .epochs
            .iter()
            .find(|row| row.epoch == epoch)
            .ok_or(OutboxError::RecoveryRequired)?
            .issued
            .checked_add(1))
    }
    pub fn enqueue(
        &mut self,
        authority: &VerifiedAuthority,
        cert: &[u8],
        original: &[u8],
    ) -> Result<()> {
        self.insert(authority, cert, original).map(|_| ())
    }
    pub fn remember_certificate(
        &mut self,
        authority: &VerifiedAuthority,
        raw: &[u8],
    ) -> Result<()> {
        self.registered_certificate(authority, raw, None)?;
        self.0.certificate = Some(raw.to_vec());
        self.0.last_tick = authority.payload().current_tick.get();
        Ok(())
    }
    fn registered_certificate(
        &self,
        authority: &VerifiedAuthority,
        cert_raw: &[u8],
        scope: Option<u64>,
    ) -> Result<SessionDelegationCert> {
        let payload = authority.payload();
        if !self.0.partition.matches(payload) || payload.current_tick.get() < self.0.last_tick {
            return Err(OutboxError::Invalid);
        }
        let ControlResult::Authority {
            actor_pubkey,
            authority: Some(view),
            ..
        } = &payload.result
        else {
            return Err(OutboxError::Invalid);
        };
        let cert = self.0.partition.cert(cert_raw, scope)?;
        if *actor_pubkey != self.0.partition.actor
            || !view.active
            || view.active_session_epoch != cert.session_epoch
            || view.session_pubkey != cert.session_pubkey
            || view.certificate_digest != *blake3::hash(cert_raw).as_bytes()
            || view.allowed_scope_mask.get() != cert.allowed_scope_mask
            || view.max_quota_spend.get() != cert.max_quota_spend
        {
            return Err(OutboxError::Invalid);
        }
        cert.verify(
            payload.current_tick.get(),
            view.active_session_epoch,
            scope.unwrap_or(cert.allowed_scope_mask),
            view.cumulative_quota_spend.get(),
        )
        .map_err(|_| OutboxError::Invalid)?;
        Ok(cert)
    }
    fn insert(
        &mut self,
        authority: &VerifiedAuthority,
        cert_raw: &[u8],
        original: &[u8],
    ) -> Result<PendingIntent> {
        let cert = self.registered_certificate(authority, cert_raw, Some(SCOPE_GAMEPLAY))?;
        let payload = authority.payload();
        let intent = IntentEnvelope::decode(original).map_err(|_| OutboxError::Invalid)?;
        intent
            .verify_signature(&cert)
            .map_err(|_| OutboxError::Invalid)?;
        if intent.client_seq == 0 {
            return Err(OutboxError::Invalid);
        }
        let record = PendingIntent {
            epoch: cert.session_epoch,
            seq: intent.client_seq,
            certificate: cert_raw.to_vec(),
            original: original.to_vec(),
        };
        if let Some(old) = self
            .0
            .pending
            .iter()
            .find(|old| old.epoch == record.epoch && old.seq == record.seq)
        {
            return if old.original == record.original && old.certificate == record.certificate {
                self.0.last_tick = payload.current_tick.get();
                Ok(old.clone())
            } else {
                Err(OutboxError::Conflict)
            };
        }
        if self.0.pending.len() == MAX_PENDING {
            return Err(OutboxError::Backpressure);
        }
        if self.next_sequence(record.epoch)? != Some(record.seq) {
            return Err(OutboxError::Conflict);
        }
        // A newer certificate or a bare watermark cannot settle another
        // epoch's retained original in this same durable partition.
        if self.0.pending.iter().any(|old| old.epoch != record.epoch) {
            return Err(OutboxError::RecoveryRequired);
        }
        self.0
            .epochs
            .iter_mut()
            .find(|row| row.epoch == record.epoch)
            .unwrap()
            .issued = record.seq;
        self.0.last_tick = payload.current_tick.get();
        self.0.certificate = Some(cert_raw.to_vec());
        self.0.pending.push(record.clone());
        Ok(record)
    }
    pub fn reconcile(&mut self, proof: &VerifiedResume) -> Result<usize> {
        let payload = proof.payload();
        if !self.0.partition.matches(payload) || payload.current_tick.get() < self.0.last_tick {
            return Err(OutboxError::Invalid);
        }
        let ControlResult::Resume(resume) = &payload.result else {
            return Err(OutboxError::Invalid);
        };
        if resume.actor_pubkey != self.0.partition.actor {
            return Err(OutboxError::Invalid);
        }
        let committed = resume.last_committed_seq.map_or(0, |seq| seq.get());
        if self
            .0
            .epochs
            .iter()
            .any(|row| row.epoch == resume.session_epoch && committed < row.committed)
        {
            return Err(OutboxError::Conflict);
        }
        // Check every signed proof before changing metadata or moving any pending record.
        let pending = &mut self.0.pending;
        let mut keep = [true; MAX_PENDING];
        let keep = keep.get_mut(..pending.len()).ok_or(OutboxError::Invalid)?;
        let mut removed = 0;
        for (record, keep) in pending.iter().zip(keep.iter_mut()) {
            if record.epoch != resume.session_epoch {
                continue;
            }
            // A closed epoch must name the exact certificate used to issue
            // this packet. Closure alone says nothing about its outcome.
            if proof.closed_epoch().is_some_and(|closed| {
                closed.registration_digest != *blake3::hash(record.certificate()).as_bytes()
            }) {
                return Err(OutboxError::Conflict);
            }
            if proof.proves(record.seq, &record.original).is_some() {
                *keep = false;
                removed += 1;
                continue;
            }
            if resume
                .records
                .iter()
                .any(|receipt| receipt.client_seq.get() == record.seq)
            {
                return Err(OutboxError::Conflict);
            }
        }
        let newest = self
            .0
            .epochs
            .iter()
            .map(|row| row.epoch)
            .chain([resume.session_epoch])
            .max()
            .unwrap();
        self.0.epochs.retain(|row| {
            row.epoch == newest
                || pending
                    .iter()
                    .zip(keep.iter())
                    .any(|(record, &kept)| kept && record.epoch == row.epoch)
        });
        let issued = resume.last_committed_seq.map_or(0, |seq| seq.get());
        if let Some(row) = self
            .0
            .epochs
            .iter_mut()
            .find(|row| row.epoch == resume.session_epoch)
        {
            row.issued = row.issued.max(issued);
            row.committed = committed;
        } else if resume.session_epoch == newest {
            self.0.epochs.push(Epoch {
                epoch: resume.session_epoch,
                issued,
                committed,
            });
        }
        if removed != 0 {
            let mut decisions = keep.iter().copied();
            pending.retain(|_| decisions.next().expect("one decision per pending record"));
        }
        self.0.last_tick = payload.current_tick.get();
        Ok(removed)
    }
    pub fn cursor(&self) -> Option<&str> {
        self.0.cursor.as_deref()
    }
    pub fn last_service_tick(&self) -> u64 {
        self.0.last_tick
    }
    pub fn set_cursor(&mut self, cursor: Option<String>) -> Result<()> {
        if cursor.as_ref().is_some_and(|value| value.len() > 2048) {
            return Err(OutboxError::Backpressure);
        }
        self.0.cursor = cursor;
        Ok(())
    }
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let bytes = Zeroizing::new(serde_cbor::to_vec(&self.0).map_err(|_| OutboxError::Invalid)?);
        if bytes.len() + 48 > MAX_FILE {
            return Err(OutboxError::Backpressure);
        }
        Ok(bytes)
    }
    /// Restore authenticated backend plaintext; this never grants server authority.
    pub fn decode(partition: &OutboxPartition, bytes: &[u8]) -> Result<Self> {
        use oasis7_proto::cbor_decode_preflight::{
            CborPreflightWorkV1, preflight_definite_cbor_v1,
        };
        if bytes.len() + 48 > MAX_FILE {
            return Err(OutboxError::Backpressure);
        }
        preflight_definite_cbor_v1(
            bytes,
            &mut CborPreflightWorkV1 {
                bytes_remaining: MAX_FILE as u64,
                // Closed schema: raw+cert values per record plus epoch/header metadata.
                values_remaining: (MAX_PENDING * (MAX_INTENT_BYTES + 256) + 2048) as u64,
                max_depth: 16,
            },
            || false,
        )
        .map_err(|_| OutboxError::Invalid)?;
        let state: Stored = serde_cbor::from_slice(bytes).map_err(|_| OutboxError::Invalid)?;
        if state.version != 1
            || state.partition != *partition
            || state.pending.len() > MAX_PENDING
            || state.epochs.len() > MAX_PENDING + 1
            || state.cursor.as_ref().is_some_and(|v| v.len() > 2048)
        {
            return Err(OutboxError::Invalid);
        }
        let mut keys = std::collections::BTreeSet::new();
        for row in &state.epochs {
            if row.committed > row.issued
                || !keys.insert(row.epoch)
                || row.issued - row.committed
                    != state
                        .pending
                        .iter()
                        .filter(|record| record.epoch == row.epoch && record.seq > row.committed)
                        .count() as u64
            {
                return Err(OutboxError::Invalid);
            }
        }
        let mut operations = std::collections::BTreeSet::new();
        for record in &state.pending {
            record.validate(partition)?;
            if !operations.insert((record.epoch, record.seq))
                || !state
                    .epochs
                    .iter()
                    .any(|row| row.epoch == record.epoch && row.issued >= record.seq)
            {
                return Err(OutboxError::Invalid);
            }
        }
        if let Some(cert) = &state.certificate {
            partition.cert(cert, None)?;
        }
        Ok(Self(state))
    }
}
#[cfg(test)]
#[path = "orthogonal_outbox_tests.rs"]
mod tests;

#[cfg(any(unix, windows))]
#[path = "orthogonal_outbox_native.rs"]
mod native;
#[cfg(any(unix, windows))]
pub use native::{DurablePacket, NativeContinueStatus, NativeOutbox};
