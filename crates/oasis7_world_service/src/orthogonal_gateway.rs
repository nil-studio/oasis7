//! Host-facing bounded orthogonal admission and CAS staging.
use oasis7_cas::{BlobStore, LocalCasStore, bao_stream::BaoVerifiedStreamWriter};
use oasis7_proto::orthogonal_intent::{IntentEnvelope, MAX_INTENT_BYTES, SessionDelegationCert};
use std::{io::Read, sync::{Arc, atomic::{AtomicUsize, Ordering}}};

pub const PRESIGN_PATH: &str = "/v1/blobs/presign";
pub const RESUME_PATH: &str = "/v1/sessions/resume";
pub const INTENT_PATH: &str = "/v1/intents";
pub const MAX_CONCURRENT_BLOB_STREAMS: usize = 16;
#[derive(Debug, PartialEq, Eq)]
pub enum GatewayError { TooLarge, Backpressure, Unauthorized, MissingBlob, Invalid, Storage(String) }
impl GatewayError {
    pub fn http_status(&self) -> u16 { match self { Self::TooLarge => 413, Self::Backpressure => 429, Self::Unauthorized => 403, Self::MissingBlob => 422, Self::Invalid => 400, Self::Storage(_) => 503 } }
}
pub fn read_intent(mut input: impl Read) -> Result<IntentEnvelope, GatewayError> {
    let mut bytes = Vec::with_capacity(MAX_INTENT_BYTES + 1);
    input.by_ref().take((MAX_INTENT_BYTES + 1) as u64).read_to_end(&mut bytes).map_err(|_| GatewayError::Invalid)?;
    if bytes.len() > MAX_INTENT_BYTES { return Err(GatewayError::TooLarge); }
    IntentEnvelope::decode(&bytes).map_err(|_| GatewayError::Invalid)
}
#[derive(Clone)]
pub struct BlobGateway { store: LocalCasStore, streams: Arc<AtomicUsize> }
pub struct BlobUpload { writer: BaoVerifiedStreamWriter, store: LocalCasStore, streams: Arc<AtomicUsize> }
impl Drop for BlobUpload { fn drop(&mut self) { self.streams.fetch_sub(1, Ordering::AcqRel); } }
pub enum PresignResult { AlreadyPresent, Upload(BlobUpload) }
impl BlobGateway {
    pub fn new(store: LocalCasStore) -> Self { Self { store, streams: Arc::new(AtomicUsize::new(0)) } }
    pub fn presign(&self, cid: [u8;32], root: [u8;32], byte_len: u32) -> Result<PresignResult, GatewayError> {
        let hash = hex::encode(cid);
        if self.store.has(&hash).map_err(storage)? { return Ok(PresignResult::AlreadyPresent); }
        self.streams.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < MAX_CONCURRENT_BLOB_STREAMS).then_some(n+1)).map_err(|_| GatewayError::Backpressure)?;
        let result = (|| {
            let mut nonce = [0;16]; getrandom::fill(&mut nonce).map_err(|_| GatewayError::Invalid)?;
            std::fs::create_dir_all(self.store.root()).map_err(storage)?;
            let path = self.store.root().join(format!(".upload-{}", hex::encode(nonce)));
            let writer = BaoVerifiedStreamWriter::new(path, cid, root, u64::from(byte_len)).map_err(storage)?;
            Ok(PresignResult::Upload(BlobUpload { writer, store: self.store.clone(), streams: self.streams.clone() }))
        })();
        if result.is_err() { self.streams.fetch_sub(1, Ordering::AcqRel); }
        result
    }
    pub fn validate(&self, intent: &IntentEnvelope, cert: &SessionDelegationCert, tick: u64, epoch: u32, scope: u64, cumulative_spend: u64) -> Result<(), GatewayError> {
        intent.verify_authorized(cert, tick, epoch, scope, cumulative_spend).map_err(|_| GatewayError::Unauthorized)?;
        for blob in intent.blob_refs.iter() { if !self.store.has(&hex::encode(blob.cid)).map_err(storage)? { return Err(GatewayError::MissingBlob); } }
        Ok(())
    }
}
impl BlobUpload {
    pub fn push_chunk(&mut self, bytes: &[u8], siblings: &[[u8;32]]) -> Result<(), GatewayError> { self.writer.push_chunk(bytes,siblings).map_err(|_| GatewayError::Invalid) }
    pub fn finish(mut self, staging_scope: &str) -> Result<(), GatewayError> { self.writer.publish(&self.store, staging_scope).map_err(storage) }
}
fn storage(error: impl std::fmt::Display) -> GatewayError { GatewayError::Storage(error.to_string()) }
