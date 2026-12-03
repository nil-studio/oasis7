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
        deliver: impl FnMut(&[u8]) -> std::io::Result<()>,
    ) -> Result<VerifiedAssetReadReceipt> {
        if asset.byte_len == 0 {
            return Err(Error::Invalid);
        }
        let mut refs = BlobRefList::default();
        refs.push(*asset).map_err(|_| Error::Invalid)?;
        let mut lease = self.lease_assets(&refs, tick)?;
        lease.stream_verified_asset(asset, deliver)
    }
}
impl AssetLease<'_> {
    /// Read one exact leased reference, retaining this lease after verified EOF.
    /// The exclusive borrow permits only one decoder workspace per charged lease.
    /// Output remains provisional until this method returns a verified receipt;
    /// the caller may then hold the lease across its final authorization and ACK.
    /// The same-parent complete 512KiB phase emits provisional <=64KiB slices.
    pub fn stream_verified_asset(
        &mut self,
        asset: &BlobRef,
        mut deliver: impl FnMut(&[u8]) -> std::io::Result<()>,
    ) -> Result<VerifiedAssetReadReceipt> {
        if asset.byte_len == 0
            || !self.refs.iter().any(|item| {
                item.cid == asset.cid && item.byte_len == asset.byte_len && item.kind == asset.kind
            })
        {
            return Err(Error::Invalid);
        }
        let scope = self.ticket.index;
        drop(scope.lock()?);
        let _workspace = self.ticket.reserve_stream_workspace()?;
        let hash = hex::encode(asset.cid);
        let input = scope
            .store
            .blob_path(&hash)
            .and_then(|path| crate::store::open_existing_blob(&path).map_err(Into::into));
        let input = match input {
            Ok(Some(file)) => file,
            result => {
                scope.require_recovery();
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
                let _state = scope.lock()?;
                Ok(VerifiedAssetReadReceipt {
                    cid: asset.cid,
                    byte_len: asset.byte_len,
                })
            }
            Err(OnlineDecodeError::Window(_)) => Err(Error::MaintenanceRequired),
            Err(OnlineDecodeError::Other(error)) if delivery_failed => Err(storage(error)),
            result => {
                scope.require_recovery();
                Err(match result {
                    Err(OnlineDecodeError::Other(error)) => storage(error),
                    _ => Error::Invalid,
                })
            }
        }
    }
}

#[cfg(all(test, any(unix, windows)))]
#[path = "verified_read_tests.rs"]
mod tests;
