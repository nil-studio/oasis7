//! Provisional output only: callers install bytes after the complete read succeeds.
use super::*;
use crate::local_blob_codec::{OnlineDecodeError, verify_online_with};
use oasis7_proto::orthogonal_intent::BlobRef;

/// Evidence of one complete read; this is not a business authorization grant.
/// ```compile_fail
/// use oasis7_cas::verified_retention::VerifiedAssetReadReceipt;
/// let forged = VerifiedAssetReadReceipt { cid: [0; 32], byte_len: 1 };
/// ```
#[derive(Debug)]
pub struct VerifiedAssetReadReceipt {
    cid: [u8; 32],
    byte_len: u32,
}
impl VerifiedAssetReadReceipt {
    pub fn cid(&self) -> [u8; 32] {
        self.cid
    }
    pub fn byte_len(&self) -> u32 {
        self.byte_len
    }
}
impl VerifiedAssetScope {
    /// Deliver provisional <=64KiB slices while holding a real asset lease.
    /// Only EOF, full CID/length verification and a healthy scope mint a receipt.
    /// The callback must not retain unbounded copies or publish unverified data.
    /// This reserves its own complete 512KiB phase from the scope's parent pool.
    pub fn stream_verified_asset(
        &self,
        asset: &BlobRef,
        tick: u64,
        mut deliver: impl FnMut(&[u8]) -> std::io::Result<()>,
    ) -> Result<VerifiedAssetReadReceipt> {
        if asset.byte_len == 0 {
            return Err(Error::Invalid);
        }
        let mut refs = BlobRefList::default();
        refs.push(*asset).map_err(|_| Error::Invalid)?;
        let lease = self.lease_assets(&refs, tick)?;
        let _workspace = lease.ticket.reserve_stream_workspace()?;
        let hash = hex::encode(asset.cid);
        let input = self
            .store
            .blob_path(&hash)
            .and_then(|path| crate::store::open_existing_blob(&path).map_err(Into::into));
        let input = match input {
            Ok(Some(file)) => file,
            result => {
                self.require_recovery();
                return Err(match result {
                    Ok(None) => Error::MissingBlob,
                    Err(error) => storage(error),
                    Ok(Some(_)) => unreachable!(),
                });
            }
        };
        let mut delivery_failed = false;
        let decoded = verify_online_with(&hash, input, asset.byte_len, |reader| {
            let mut output = [0; 64 * 1024];
            loop {
                let size = reader.read(&mut output)?;
                if size == 0 {
                    return Ok(());
                }
                if let Err(error) = deliver(&output[..size]) {
                    delivery_failed = true;
                    return Err(error);
                }
            }
        });
        match decoded {
            Ok(((), receipt)) if receipt.decoded_bytes == asset.byte_len as usize => {
                let _state = self.lock()?;
                Ok(VerifiedAssetReadReceipt {
                    cid: asset.cid,
                    byte_len: asset.byte_len,
                })
            }
            Err(OnlineDecodeError::Window(_)) => Err(Error::MaintenanceRequired),
            Err(OnlineDecodeError::Other(error)) if delivery_failed => Err(storage(error)),
            result => {
                self.require_recovery();
                Err(match result {
                    Err(OnlineDecodeError::Other(error)) => storage(error),
                    _ => Error::Invalid,
                })
            }
        }
    }
}

#[cfg(all(test, unix))]
#[path = "verified_read_tests.rs"]
mod tests;
