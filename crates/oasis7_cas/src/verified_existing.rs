//! Full verification, private pinning and finite TTL publication are one operation.
use super::*;
fn validation(error: crate::local_blob_codec::OnlineDecodeError) -> RetentionError {
    use crate::{WorldError, local_blob_codec::OnlineDecodeError};
    match error {
        OnlineDecodeError::Window(_) => Error::MaintenanceRequired,
        OnlineDecodeError::Other(
            WorldError::BlobHashMismatch { .. }
            | WorldError::DistributedValidationFailed { .. }
            | WorldError::BlobHashInvalid { .. },
        ) => Error::Invalid,
        OnlineDecodeError::Other(error) => storage(error),
    }
}
impl VerifiedAssetScope {
    pub(super) fn install_existing_receipt(
        &self,
        state: &mut State,
        receipt: PublishedBlob,
        expiry: u64,
    ) -> Result<()> {
        if !receipt.belongs_to(&self.core.store, &self.core.scope) {
            return Err(Error::Invalid);
        }
        let mut blob = BlobDescriptor {
            cid: receipt.cid(),
            byte_len: receipt.byte_len(),
            expiry: Some(expiry),
        };
        if let Some(old) = state.entries.get(&blob.cid) {
            if old.byte_len != blob.byte_len {
                return Err(Error::Invalid);
            }
            blob.expiry = merge_expiry(old.expiry, blob.expiry);
        }
        state.entries.insert(blob.cid, blob);
        self.persist(state)
    }
    /// Explicit serial preparation only. The owner must drain online admission;
    /// this lock excludes every publication/asset lease until preparation ends.
    pub fn prepare_existing_legacy(&self, cid: [u8; 32], length: u32, tick: u64) -> Result<bool> {
        let expiry = tick.checked_add(600).ok_or(Error::Invalid)?;
        if length == 0 {
            return Err(Error::Invalid);
        }
        let mut state = self.lock()?;
        if state.publications != 0 || state.leases != 0 {
            return Err(Error::Backpressure);
        }
        if !state.entries.contains_key(&cid) && state.entries.len() == MAX_VERIFIED_BLOBS {
            return Err(Error::Backpressure);
        }
        if state
            .entries
            .get(&cid)
            .is_some_and(|old| old.byte_len != length)
        {
            return Err(Error::Invalid);
        }
        let _scratch = reserve(&self.core.budget, PREPARATION_BYTES, MemoryClass::Recovery)?;
        let Some(proof) = self
            .core
            .store
            .verified_existing(&cid, length, true)
            .map_err(validation)?
        else {
            return Ok(false);
        };
        let result = proof
            .pin(&self.core.scope)
            .map_err(storage)
            .and_then(|receipt| self.install_existing_receipt(&mut state, receipt, expiry));
        if result.is_err() {
            self.core.failed.store(true, Ordering::Release);
        }
        result.map(|_| true)
    }
}
impl Publication<'_> {
    /// Online raw/window16 admission. The complete decoder is charged to this
    /// scope's parent budget; a transport must not also reserve that same phase.
    pub fn commit_existing(mut self, cid: [u8; 32], length: u32) -> Result<bool> {
        if length == 0 {
            return Err(Error::Invalid);
        }
        let index = self.ticket.core.index.retained();
        let _decoder = self.reserve_stream_workspace()?;
        let Some(proof) = index
            .core
            .store
            .verified_existing(&cid, length, false)
            .map_err(validation)?
        else {
            return Ok(false);
        };
        self.ticket.attempted = true;
        let receipt = proof.pin(&index.core.scope).map_err(storage)?;
        self.commit(receipt).map(|_| true)
    }
}
#[cfg(all(test, unix))]
#[path = "verified_existing_tests.rs"]
mod tests;
