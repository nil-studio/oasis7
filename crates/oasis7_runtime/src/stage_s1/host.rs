//! Durable host kernel. Engines supply actual authority and prepared original events.
use super::{
    command_wal::{CommandWal, WalFrame, recover_segment},
    dedup_table::{DedupSlot64, DedupTable, SequenceDecision},
    host_contract::*,
    sequencer::LocalFlockSequencer,
};
use serde::{Deserialize, Serialize};
use std::{io, path::Path};
pub const OUTCOME_EXPIRED_NOOP: u16 = 1;
#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum AuthorityOperation {
    Register,
    Revoke,
}
pub struct PreparedHostCommit<C> {
    pub candidate: C,
    pub actor_pubkey: [u8; 32],
    pub state_root: [u8; 32],
    pub receipts_root: [u8; 32],
    pub original_events: Vec<u8>,
    pub receipt_bytes: Vec<u8>,
    pub outcome_code: u16,
    pub authority_result_epoch: Option<u32>,
    pub repeated: bool,
    pub required_scope: u64,
    pub cumulative_quota_after: u64,
}
/// Preparation must be immutable. Installation is one already-validated nofail
/// publication; original replay must suppress historical external effects.
pub trait StageS1HostEngine {
    type Candidate;
    fn current_tick(&self) -> u64;
    fn state_root(&self) -> [u8; 32];
    fn authority(&self, actor: [u8; 32])
    -> Result<Option<SessionAuthorityView>, crate::WorldError>;
    fn prepare_intent(
        &self,
        intent: &VerifiedIntent<'_>,
        tick: u64,
    ) -> Result<PreparedHostCommit<Self::Candidate>, crate::WorldError>;
    fn prepare_expired_receipt(
        &self,
        intent: &VerifiedIntent<'_>,
        tick: u64,
    ) -> Result<PreparedHostCommit<Self::Candidate>, crate::WorldError>;
    fn prepare_authority(
        &self,
        operation: AuthorityOperation,
        bytes: &[u8],
        tick: u64,
    ) -> Result<PreparedHostCommit<Self::Candidate>, crate::WorldError>;
    fn install(&mut self, candidate: Self::Candidate);
    fn replay_original(
        &mut self,
        tick: u64,
        events: &[u8],
        receipt: &[u8],
    ) -> Result<([u8; 32], [u8; 32]), crate::WorldError>;
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HostRecord {
    version: u8,
    world: [u8; 16],
    actor: [u8; 32],
    session_epoch: u32,
    client_seq: u64,
    #[serde(with = "byte_vec")]
    signed_bytes: Vec<u8>,
    #[serde(with = "byte_vec")]
    events: Vec<u8>,
    #[serde(with = "byte_vec")]
    receipt: Vec<u8>,
    outcome: u16,
    state_root: [u8; 32],
    receipts_root: [u8; 32],
}
pub struct StageS1RuntimeHost<E> {
    world: [u8; 16],
    epoch: u64,
    tick: u64,
    engine: E,
    wal: CommandWal,
    dedup: DedupTable,
    poisoned: bool,
    _guard: LocalFlockSequencer,
}
fn persistence(error: io::Error) -> HostAdmissionError {
    HostAdmissionError::Persistence(error)
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn slot(record: &HostRecord) -> DedupSlot64 {
    DedupSlot64 {
        last_seq: record.client_seq,
        session_epoch: record.session_epoch,
        outcome_code: record.outcome,
        last_active_window: 0,
        actor_key_digest: actor_key_digest(record.world, record.actor),
        receipt_hash: *blake3::hash(&record.receipt).as_bytes(),
    }
}
impl<E: StageS1HostEngine> StageS1RuntimeHost<E> {
    /// Genesis recovery entry. A checkpoint-based entry must separately validate
    /// its exact selected baseline; this constructor never accepts a complete T snapshot.
    pub fn open_genesis(
        directory: &Path,
        world: [u8; 16],
        epoch: u64,
        mut engine: E,
        known_committed_tick: u64,
    ) -> Result<Self, HostAdmissionError> {
        if engine.current_tick() != 0 {
            return Err(HostAdmissionError::Invalid("genesis engine tick"));
        }
        let guard = LocalFlockSequencer::acquire(directory).map_err(persistence)?;
        let mut segments = Vec::new();
        for entry in std::fs::read_dir(directory).map_err(persistence)? {
            let entry = entry.map_err(persistence)?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("wal_") && name.ends_with(".seg") {
                let index = name[4..name.len() - 4]
                    .parse::<u64>()
                    .map_err(|_| HostAdmissionError::Invalid("WAL segment name"))?;
                if !entry.file_type().map_err(persistence)?.is_file() {
                    return Err(HostAdmissionError::Invalid("WAL segment type"));
                }
                segments.push((index, entry.path()));
            }
        }
        segments.sort_by_key(|item| item.0);
        let mut tick = 0;
        let mut dedup = DedupTable::new();
        let mut replay_error = None;
        for (position, (_, path)) in segments.iter().enumerate() {
            tick = recover_segment(
                path,
                position + 1 == segments.len(),
                known_committed_tick,
                tick,
                |frame| {
                    use oasis7_proto::cbor_decode_preflight::{
                        CborPreflightWorkV1, preflight_definite_cbor_v1,
                    };
                    preflight_definite_cbor_v1(
                        &frame.payload,
                        &mut CborPreflightWorkV1 {
                            bytes_remaining: frame.payload.len() as u64,
                            values_remaining: 1024,
                            max_depth: 8,
                        },
                        || false,
                    )
                    .map_err(|_| invalid("host record CBOR bound"))?;
                    let record: HostRecord = serde_cbor::from_slice(&frame.payload)
                        .map_err(|_| invalid("host original record"))?;
                    if record.version != 1
                        || record.signed_bytes.is_empty()
                        || record.signed_bytes.len() > 4096
                    {
                        return Err(invalid("host record version/input"));
                    }
                    if record.world != world {
                        return Err(invalid("host world mismatch"));
                    }
                    let roots = engine
                        .replay_original(frame.tick, &record.events, &record.receipt)
                        .map_err(|error| {
                            replay_error = Some(error);
                            invalid("host original replay failed")
                        })?;
                    if roots != (record.state_root, record.receipts_root) {
                        return Err(invalid("host replay roots"));
                    }
                    if record.client_seq != 0 {
                        dedup
                            .publish(slot(&record))
                            .map_err(|_| invalid("host replay sequence"))?;
                    }
                    Ok(())
                },
            )
            .map_err(|error| match replay_error.take() {
                Some(original) => HostAdmissionError::Execution(original),
                None => persistence(error),
            })?;
        }
        if tick < known_committed_tick {
            return Err(HostAdmissionError::Invalid("missing confirmed WAL suffix"));
        }
        let next = segments
            .last()
            .map_or(Some(0), |s| s.0.checked_add(1))
            .ok_or(HostAdmissionError::Invalid("WAL segment exhausted"))?;
        let wal = CommandWal::create(directory, next, tick).map_err(persistence)?;
        Ok(Self {
            world,
            epoch,
            tick,
            engine,
            wal,
            dedup,
            poisoned: false,
            _guard: guard,
        })
    }
    fn check(&self, world: [u8; 16]) -> Result<(), HostAdmissionError> {
        if self.poisoned {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        if world != self.world {
            return Err(HostAdmissionError::Unauthorized("world mismatch"));
        }
        Ok(())
    }
    fn publish(
        &mut self,
        record: HostRecord,
        candidate: E::Candidate,
        tick: u64,
    ) -> Result<(), HostAdmissionError> {
        let encoded_bound = record
            .signed_bytes
            .len()
            .checked_add(record.events.len())
            .and_then(|n| n.checked_add(record.receipt.len()))
            .and_then(|n| n.checked_add(1024));
        if encoded_bound.is_none_or(|n| n > super::command_wal::MAX_PAYLOAD) {
            return Err(HostAdmissionError::Invalid("host record bound"));
        }
        let payload = serde_cbor::to_vec(&record)
            .map_err(|_| HostAdmissionError::Invalid("host record encoding"))?;
        self.poisoned = true;
        self.wal
            .commit(&WalFrame {
                epoch: self.epoch,
                tick,
                payload,
            })
            .map_err(persistence)?;
        self.engine.install(candidate);
        if record.client_seq != 0 {
            self.dedup
                .publish(slot(&record))
                .map_err(HostAdmissionError::Sequence)?;
        }
        self.tick = tick;
        self.poisoned = false;
        Ok(())
    }
    fn authority_operation(
        &mut self,
        operation: AuthorityOperation,
        bytes: &[u8],
    ) -> Result<AuthorityOperationResult, HostAdmissionError> {
        self.check(self.world)?;
        if bytes.len() > 4096 {
            return Err(HostAdmissionError::Invalid("authority operation bound"));
        }
        let tick = self
            .tick
            .checked_add(1)
            .ok_or(HostAdmissionError::Invalid("tick exhausted"))?;
        let prepared = self
            .engine
            .prepare_authority(operation, bytes, tick)
            .map_err(HostAdmissionError::Execution)?;
        let actor = prepared.actor_pubkey;
        let result_epoch = prepared
            .authority_result_epoch
            .ok_or(HostAdmissionError::Invalid("authority result epoch"))?;
        let receipt_hash = *blake3::hash(&prepared.receipt_bytes).as_bytes();
        if prepared.repeated {
            return Ok(AuthorityOperationResult {
                current_tick: self.tick,
                actor_pubkey: actor,
                session_epoch: result_epoch,
                receipt_hash,
                repeated: true,
            });
        }
        self.publish(
            HostRecord {
                version: 1,
                world: self.world,
                actor,
                session_epoch: 0,
                client_seq: 0,
                signed_bytes: bytes.to_vec(),
                events: prepared.original_events,
                receipt: prepared.receipt_bytes,
                outcome: prepared.outcome_code,
                state_root: prepared.state_root,
                receipts_root: prepared.receipts_root,
            },
            prepared.candidate,
            tick,
        )?;
        Ok(AuthorityOperationResult {
            current_tick: self.tick,
            actor_pubkey: actor,
            session_epoch: result_epoch,
            receipt_hash,
            repeated: false,
        })
    }
}
impl<E: StageS1HostEngine> StageS1AdmissionHost for StageS1RuntimeHost<E> {
    fn authority_view(
        &self,
        world: [u8; 16],
        actor: [u8; 32],
    ) -> Result<Option<SessionAuthorityView>, HostAdmissionError> {
        self.check(world)?;
        let mut view = self
            .engine
            .authority(actor)
            .map_err(HostAdmissionError::Execution)?;
        if let Some(view) = &mut view {
            view.current_tick = self.tick;
        }
        Ok(view)
    }
    fn resume(
        &self,
        world: [u8; 16],
        actor: [u8; 32],
        epoch: u32,
    ) -> Result<ResumeView, HostAdmissionError> {
        self.check(world)?;
        Ok(ResumeView {
            current_tick: self.tick,
            slot: self.dedup.latest(&actor_key_digest(world, actor), epoch),
        })
    }
    fn admit_verified(
        &mut self,
        intent: VerifiedIntent<'_>,
    ) -> Result<DurableIntentResult, HostAdmissionError> {
        self.check(intent.world_wire_id)?;
        if intent.signed_bytes.is_empty()
            || intent.signed_bytes.len() > 4096
            || intent.client_seq == 0
        {
            return Err(HostAdmissionError::Invalid("intent bound/sequence"));
        }
        let authority = self
            .authority_view(self.world, intent.actor_pubkey)?
            .ok_or(HostAdmissionError::Unauthorized("unregistered session"))?;
        if !authority.active
            || authority.active_session_epoch != intent.session_epoch
            || authority.session_pubkey != intent.delegation.session_pubkey
            || authority.certificate_digest != intent.delegation.certificate_digest
        {
            return Err(HostAdmissionError::Unauthorized("inactive session"));
        }
        let key = actor_key_digest(self.world, intent.actor_pubkey);
        match self
            .dedup
            .classify(&key, intent.session_epoch, intent.client_seq)
        {
            SequenceDecision::Execute => {}
            SequenceDecision::Cached(slot) => {
                return Ok(DurableIntentResult {
                    current_tick: self.tick,
                    slot,
                    repeated: true,
                });
            }
            other => return Err(HostAdmissionError::Sequence(other)),
        }
        let tick = self
            .tick
            .checked_add(1)
            .ok_or(HostAdmissionError::Invalid("tick exhausted"))?;
        let expired = intent.max_tick_expiry < tick;
        let prepared = if expired {
            self.engine.prepare_expired_receipt(&intent, tick)
        } else {
            self.engine.prepare_intent(&intent, tick)
        }
        .map_err(HostAdmissionError::Execution)?;
        if prepared.actor_pubkey != intent.actor_pubkey {
            return Err(HostAdmissionError::Invalid("prepared actor mismatch"));
        }
        if expired {
            if prepared.outcome_code != OUTCOME_EXPIRED_NOOP
                || prepared.state_root != self.engine.state_root()
                || !prepared.original_events.is_empty()
                || prepared.cumulative_quota_after != authority.cumulative_quota_spend
            {
                return Err(HostAdmissionError::Invalid(
                    "expired no-op changed business state",
                ));
            }
        } else if prepared.required_scope == 0
            || prepared.required_scope & !authority.allowed_scope_mask != 0
            || prepared.required_scope & !intent.delegation.allowed_scope_mask != 0
            || prepared.cumulative_quota_after < authority.cumulative_quota_spend
            || prepared.cumulative_quota_after > intent.delegation.max_quota_spend
            || prepared.cumulative_quota_after > authority.max_quota_spend
        {
            return Err(HostAdmissionError::Unauthorized("prepared scope/quota"));
        }
        let record = HostRecord {
            version: 1,
            world: self.world,
            actor: intent.actor_pubkey,
            session_epoch: intent.session_epoch,
            client_seq: intent.client_seq,
            signed_bytes: intent.signed_bytes.to_vec(),
            events: prepared.original_events,
            receipt: prepared.receipt_bytes,
            outcome: prepared.outcome_code,
            state_root: prepared.state_root,
            receipts_root: prepared.receipts_root,
        };
        let result = slot(&record);
        self.publish(record, prepared.candidate, tick)?;
        Ok(DurableIntentResult {
            current_tick: self.tick,
            slot: result,
            repeated: false,
        })
    }
    fn register_session(
        &mut self,
        bytes: &[u8],
    ) -> Result<AuthorityOperationResult, HostAdmissionError> {
        self.authority_operation(AuthorityOperation::Register, bytes)
    }
    fn revoke_session(
        &mut self,
        bytes: &[u8],
    ) -> Result<AuthorityOperationResult, HostAdmissionError> {
        self.authority_operation(AuthorityOperation::Revoke, bytes)
    }
}

mod byte_vec {
    use serde::{
        Deserializer, Serializer,
        de::{Error, Visitor},
    };
    pub fn serialize<S: Serializer>(value: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(value)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        struct Bytes;
        impl<'de> Visitor<'de> for Bytes {
            type Value = Vec<u8>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("bounded byte string")
            }
            fn visit_bytes<E: Error>(self, value: &[u8]) -> Result<Self::Value, E> {
                Ok(value.to_vec())
            }
            fn visit_byte_buf<E: Error>(self, value: Vec<u8>) -> Result<Self::Value, E> {
                Ok(value)
            }
        }
        deserializer.deserialize_byte_buf(Bytes)
    }
}
