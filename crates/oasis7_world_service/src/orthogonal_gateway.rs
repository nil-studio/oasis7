//! Host-facing bounded orthogonal admission and CAS staging.
use crate::orthogonal_verified_index::{BlobDescriptor, VerifiedIndex};
use oasis7_cas::{BlobStore, LocalCasStore, bao_stream::BaoVerifiedStreamWriter};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_proto::orthogonal_intent::{IntentEnvelope, MAX_INTENT_BYTES, SessionDelegationCert};
use std::{
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

pub const PRESIGN_PATH: &str = "/v1/blobs/presign";
pub const RESUME_PATH: &str = "/v1/sessions/resume";
pub const INTENT_PATH: &str = "/v1/intents";
pub const MAX_CONCURRENT_BLOB_STREAMS: usize = 16;
#[derive(Debug, PartialEq, Eq)]
pub enum GatewayError {
    TooLarge,
    Backpressure,
    Unauthorized,
    MissingBlob,
    Invalid,
    Storage(String),
}
impl GatewayError {
    pub fn http_status(&self) -> u16 {
        match self {
            Self::TooLarge => 413,
            Self::Backpressure => 429,
            Self::Unauthorized => 403,
            Self::MissingBlob => 422,
            Self::Invalid => 400,
            Self::Storage(_) => 503,
        }
    }
}
pub fn read_intent(mut input: impl Read) -> Result<IntentEnvelope, GatewayError> {
    let mut bytes = Vec::with_capacity(MAX_INTENT_BYTES + 1);
    input
        .by_ref()
        .take((MAX_INTENT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| GatewayError::Invalid)?;
    if bytes.len() > MAX_INTENT_BYTES {
        return Err(GatewayError::TooLarge);
    }
    IntentEnvelope::decode(&bytes).map_err(|_| GatewayError::Invalid)
}
#[derive(Clone)]
pub struct BlobGateway {
    store: LocalCasStore,
    streams: Arc<AtomicUsize>,
    verified: Arc<VerifiedIndex>,
    stream_budget: MemoryBudget,
}
pub struct BlobUpload {
    writer: BaoVerifiedStreamWriter,
    streams: Arc<AtomicUsize>,
    verified: Arc<VerifiedIndex>,
    _memory: MemoryReservation,
}
impl Drop for BlobUpload {
    fn drop(&mut self) {
        self.streams.fetch_sub(1, Ordering::AcqRel);
    }
}
pub enum PresignResult {
    AlreadyPresent,
    Upload(BlobUpload),
}
impl BlobGateway {
    pub fn prepare(
        store: LocalCasStore,
        budget: &MemoryBudget,
        world_wire_id: [u8; 16],
        descriptors: impl IntoIterator<Item = BlobDescriptor>,
        tick: u64,
    ) -> Result<Self, GatewayError> {
        let verified = Arc::new(VerifiedIndex::prepare(
            store.clone(),
            budget,
            world_wire_id,
            descriptors,
            tick,
        )?);
        Ok(Self {
            store,
            streams: Arc::new(AtomicUsize::new(0)),
            verified,
            stream_budget: MemoryBudget::new(8 * 1024 * 1024, 0)
                .map_err(|_| GatewayError::Invalid)?,
        })
    }
    #[cfg(test)]
    fn new(store: LocalCasStore) -> Self {
        Self::prepare(
            store,
            &MemoryBudget::new(16 * 1024 * 1024, 0).unwrap(),
            [0; 16],
            [],
            0,
        )
        .unwrap()
    }
    pub fn expire_staging(&self, tick: u64) -> Result<usize, GatewayError> {
        self.verified.expire(tick)
    }
    pub fn with_verified_refs<T, E>(
        &self,
        refs: &oasis7_proto::orthogonal_intent::BlobRefList,
        tick: u64,
        commit: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, crate::orthogonal_verified_index::RetainedCommitError<E>> {
        self.verified.with_verified_refs(refs, tick, commit)
    }
    pub fn presign(
        &self,
        cid: [u8; 32],
        root: [u8; 32],
        byte_len: u32,
        current_tick: u64,
    ) -> Result<PresignResult, GatewayError> {
        if self.verified.contains(&cid, byte_len, current_tick)? {
            return Ok(PresignResult::AlreadyPresent);
        }
        if !self.verified.has_capacity()? {
            return Err(GatewayError::Backpressure);
        }
        let memory = self
            .stream_budget
            .reserve(512 * 1024, MemoryClass::Ordinary)
            .map_err(|_| GatewayError::Backpressure)?;
        self.streams
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_CONCURRENT_BLOB_STREAMS).then_some(n + 1)
            })
            .map_err(|_| GatewayError::Backpressure)?;
        let result = (|| {
            let mut nonce = [0; 16];
            getrandom::fill(&mut nonce).map_err(|_| GatewayError::Invalid)?;
            std::fs::create_dir_all(self.store.root()).map_err(storage)?;
            let path = self
                .store
                .root()
                .join(format!(".upload-{}", hex::encode(nonce)));
            let writer = BaoVerifiedStreamWriter::new(path, cid, root, u64::from(byte_len))
                .map_err(storage)?;
            Ok(PresignResult::Upload(BlobUpload {
                writer,
                streams: self.streams.clone(),
                verified: self.verified.clone(),
                _memory: memory,
            }))
        })();
        if result.is_err() {
            self.streams.fetch_sub(1, Ordering::AcqRel);
        }
        result
    }
    pub fn validate(
        &self,
        intent: &IntentEnvelope,
        cert: &SessionDelegationCert,
        tick: u64,
        epoch: u32,
        scope: u64,
        cumulative_spend: u64,
    ) -> Result<(), GatewayError> {
        intent
            .verify_authorized(cert, tick, epoch, scope, cumulative_spend)
            .map_err(|_| GatewayError::Unauthorized)?;
        for blob in intent.blob_refs.iter() {
            if !self.verified.contains(&blob.cid, blob.byte_len, tick)? {
                return Err(GatewayError::MissingBlob);
            }
        }
        Ok(())
    }
}
impl BlobUpload {
    pub fn push_chunk(&mut self, bytes: &[u8], siblings: &[[u8; 32]]) -> Result<(), GatewayError> {
        self.writer
            .push_chunk(bytes, siblings)
            .map_err(|_| GatewayError::Invalid)
    }
    pub fn finish(mut self, current_tick: u64) -> Result<(), GatewayError> {
        self.verified.publish(&mut self.writer, current_tick)
    }
}
fn storage(error: impl std::fmt::Debug) -> GatewayError {
    GatewayError::Storage(format!("{error:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> std::path::PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        std::env::temp_dir().join(format!(
            "o7-gateway-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }
    #[test]
    fn oversized_control_stops_at_4097_bytes() {
        let mut input = std::io::Cursor::new(vec![0; 8192]);
        assert_eq!(read_intent(&mut input), Err(GatewayError::TooLarge));
        assert_eq!(input.position(), 4097);
    }
    #[test]
    fn streams_are_bounded_and_failed_upload_releases_permit() {
        let root = root();
        let gateway = BlobGateway::new(LocalCasStore::new(&root));
        let mut uploads = Vec::new();
        for _ in 0..16 {
            uploads.push(gateway.presign([0; 32], [0; 32], 1, 0).unwrap());
        }
        assert!(matches!(
            gateway.presign([0; 32], [0; 32], 1, 0),
            Err(GatewayError::Backpressure)
        ));
        drop(uploads.pop());
        assert!(matches!(
            gateway.presign([0; 32], [0; 32], 1, 0),
            Ok(PresignResult::Upload(_))
        ));
        drop(uploads);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn presign_hit_is_pinned_across_real_gc() {
        let root = root();
        let store = LocalCasStore::new(&root);
        let bytes = vec![7; 262145];
        let hash = store.put_bytes(&bytes).unwrap();
        let cid: [u8; 32] = hex::decode(&hash).unwrap().try_into().unwrap();
        let gateway = BlobGateway::prepare(
            store.clone(),
            &MemoryBudget::new(16 * 1024 * 1024, 0).unwrap(),
            [0; 16],
            [BlobDescriptor {
                cid,
                byte_len: bytes.len() as u32,
                expires_at_tick: None,
            }],
            0,
        )
        .unwrap();
        let result = gateway.presign(cid, [0; 32], bytes.len() as u32, 0);
        if let Err(error) = &result {
            panic!("presign failed: {error:?}");
        }
        assert!(matches!(result, Ok(PresignResult::AlreadyPresent)));
        store.prune_orphan_blobs().unwrap();
        assert_eq!(store.get_verified(&hash).unwrap(), bytes);
        std::fs::remove_dir_all(root).unwrap();
    }
}
