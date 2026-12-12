use super::*;
use crate::{operation_store::OperationStore, private_storage};
use std::{
    io::{Read, Write},
    sync::atomic::{AtomicBool, Ordering},
};
/// Only native durable commit/read constructs this; it grants no current authority.
pub struct DurablePacket {
    partition: OutboxPartition,
    record: PendingIntent,
}
impl DurablePacket {
    pub fn partition(&self) -> &OutboxPartition {
        &self.partition
    }
    pub fn original(&self) -> &[u8] {
        self.record.original()
    }
    pub fn certificate(&self) -> &[u8] {
        self.record.certificate()
    }
    pub fn sequence(&self) -> u64 {
        self.record.seq
    }
    pub fn epoch(&self) -> u32 {
        self.record.epoch
    }
}

/// Reporting data from one authenticated local outbox record, not a grant or proof.
#[derive(Debug, PartialEq, Eq)]
pub struct NativeContinueStatus {
    pub retained: usize,
    pub old_epoch_requires_proof: Vec<u32>,
    pub next_sequence: Option<u64>,
    pub server_tick: u64,
}

const MAGIC: &[u8; 8] = b"O7OUTBOX";
pub struct NativeOutbox<'a> {
    store: &'a OperationStore,
    partition: OutboxPartition,
    name: String,
    aad: Vec<u8>,
    identity: [u8; 32],
    failed: AtomicBool,
}
fn storage(error: String) -> OutboxError {
    OutboxError::Storage(error)
}
impl OperationStore {
    pub fn create_outbox(
        &self,
        partition: OutboxPartition,
        proof: &VerifiedResume,
    ) -> Result<NativeOutbox<'_>> {
        NativeOutbox::create(self, partition, proof)
    }
    pub fn open_outbox(&self, partition: OutboxPartition) -> Result<NativeOutbox<'_>> {
        let handle = NativeOutbox::handle(self, partition)?;
        handle.read()?;
        Ok(handle)
    }
}
impl<'a> NativeOutbox<'a> {
    fn handle(store: &'a OperationStore, partition: OutboxPartition) -> Result<Self> {
        let aad = serde_cbor::to_vec(&("oasis7/orthogonal-outbox/v1", &partition))
            .map_err(|_| OutboxError::Invalid)?;
        let key = Zeroizing::new(blake3::derive_key(
            "oasis7/orthogonal-outbox-index/v1",
            store.key.as_slice(),
        ));
        let identity = *blake3::keyed_hash(&key, &aad).as_bytes();
        Ok(Self {
            store,
            partition,
            name: format!("outbox-{}", hex::encode(identity)),
            aad,
            identity,
            failed: AtomicBool::new(false),
        })
    }
    fn create(
        store: &'a OperationStore,
        partition: OutboxPartition,
        proof: &VerifiedResume,
    ) -> Result<Self> {
        let state = OutboxState::initialize(partition.clone(), proof)?;
        let handle = Self::handle(store, partition)?;
        let (mut lock, created) = private_storage::lock_record(
            &store.directory,
            &store.key,
            &format!("{}.lock", handle.name),
        )
        .map_err(storage)?;
        if !created
            || private_storage::read_bounded_record(
                &store.directory,
                &store.key,
                &handle.name,
                MAGIC,
                &handle.aad,
                MAX_FILE,
            )
            .map_err(storage)?
            .is_some()
        {
            return Err(OutboxError::RecoveryRequired);
        }
        lock.write_all(&handle.identity)
            .and_then(|_| lock.sync_all())
            .map_err(|e| storage(e.to_string()))?;
        handle.persist(&state)?;
        Ok(handle)
    }
    fn lock(&self) -> Result<private_storage::RecordLock> {
        let (mut lock, created) = private_storage::lock_record(
            &self.store.directory,
            &self.store.key,
            &format!("{}.lock", self.name),
        )
        .map_err(storage)?;
        if self.failed.load(Ordering::Acquire)
            || created
            || lock.metadata().map_err(|e| storage(e.to_string()))?.len() != 32
        {
            return Err(OutboxError::RecoveryRequired);
        }
        let mut identity = [0; 32];
        lock.read_exact(&mut identity)
            .map_err(|e| storage(e.to_string()))?;
        if identity != self.identity {
            return Err(OutboxError::RecoveryRequired);
        }
        Ok(lock)
    }
    fn load(&self) -> Result<OutboxState> {
        let bytes = private_storage::read_bounded_record(
            &self.store.directory,
            &self.store.key,
            &self.name,
            MAGIC,
            &self.aad,
            MAX_FILE,
        )
        .map_err(storage)?
        .ok_or(OutboxError::RecoveryRequired)?;
        OutboxState::decode(&self.partition, &bytes)
    }
    fn read(&self) -> Result<OutboxState> {
        let _lock = self.lock()?;
        self.load()
            .inspect_err(|_| self.failed.store(true, Ordering::Release))
    }
    fn persist(&self, state: &OutboxState) -> Result<()> {
        let bytes = state.encode()?;
        private_storage::replace_bounded_record(
            &self.store.directory,
            &self.store.key,
            &self.name,
            MAGIC,
            &self.aad,
            &bytes,
            MAX_FILE,
        )
        .map_err(storage)
        .inspect_err(|_| self.failed.store(true, Ordering::Release))
    }
    pub(super) fn transact<T>(
        &self,
        change: impl FnOnce(&mut OutboxState) -> Result<T>,
    ) -> Result<T> {
        let _lock = self.lock()?;
        let mut state = self
            .load()
            .inspect_err(|_| self.failed.store(true, Ordering::Release))?;
        let result = change(&mut state)?;
        self.persist(&state)?;
        Ok(result)
    }
    pub fn enqueue(
        &self,
        authority: &VerifiedAuthority,
        certificate: &[u8],
        original: &[u8],
    ) -> Result<DurablePacket> {
        let record = self.transact(|state| state.insert(authority, certificate, original))?;
        Ok(DurablePacket {
            partition: self.partition.clone(),
            record,
        })
    }
    pub fn reconcile(&self, proof: &VerifiedResume) -> Result<usize> {
        self.transact(|state| state.reconcile(proof))
    }
    pub fn pending(&self) -> Result<Vec<DurablePacket>> {
        Ok(self
            .read()?
            .0
            .pending
            .into_iter()
            .map(|record| DurablePacket {
                partition: self.partition.clone(),
                record,
            })
            .collect())
    }
    pub fn next_sequence(&self, epoch: u32) -> Result<Option<u64>> {
        self.read()?.next_sequence(epoch)
    }
    /// Report a coherent persisted version without rewriting the sealed record.
    pub fn continuation_status(&self, epoch: u32) -> Result<NativeContinueStatus> {
        let state = self.read()?;
        let next_sequence = state.next_sequence(epoch)?;
        let pending = state.pending();
        let mut old_epoch_requires_proof: Vec<_> = pending
            .iter()
            .map(PendingIntent::epoch)
            .filter(|&pending_epoch| pending_epoch != epoch)
            .collect();
        old_epoch_requires_proof.sort_unstable();
        old_epoch_requires_proof.dedup();
        Ok(NativeContinueStatus {
            retained: pending.len(),
            old_epoch_requires_proof,
            next_sequence,
            server_tick: state.last_service_tick(),
        })
    }
    pub fn remember_certificate(
        &self,
        authority: &VerifiedAuthority,
        certificate: &[u8],
    ) -> Result<()> {
        self.transact(|state| state.remember_certificate(authority, certificate))
    }
    pub fn certificate(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.read()?.certificate().map(<[u8]>::to_vec))
    }
    pub fn cursor(&self) -> Result<Option<String>> {
        Ok(self.read()?.cursor().map(str::to_owned))
    }
    pub fn last_service_tick(&self) -> Result<u64> {
        Ok(self.read()?.last_service_tick())
    }
    pub fn set_cursor(&self, cursor: Option<String>) -> Result<()> {
        self.transact(|state| state.set_cursor(cursor))
    }
}
