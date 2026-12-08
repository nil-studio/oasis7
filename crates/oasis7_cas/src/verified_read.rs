//! Provisional output only: callers install bytes after the complete read succeeds.
use super::*;
#[path = "verified_owned.rs"]
mod owned;
use crate::local_blob_codec::{OnlineDecodeError, verify_online_with};
use oasis7_proto::orthogonal_intent::BlobRef;
pub use owned::OwnedVerifiedChunk;
#[path = "verified_read_completion.rs"]
mod completion;
pub use completion::CompletedAssetRead;

/// A physical consumer of the original verified decoder. `begin_phase` runs
/// after acquiring the real exclusive phase, before output/decoder allocation.
/// It may partition only that phase's actual class-preserving credit. This
/// interface does not qualify arbitrary downstream allocations or grant World
/// authority. Consumers must destroy their flow backings before releasing the
/// outer IO slot, including on errors and unwind.
pub trait VerifiedAssetReadSink {
    fn begin_phase(&mut self, phase: &mut OrdinaryPhase) -> std::io::Result<()>;
    fn deliver(&mut self, chunk: OwnedVerifiedChunk) -> std::io::Result<()>;
    /// Runs with this read's asset lease still alive, outside scope locks.
    /// A normal failure may write its actual rejection before destroying flow
    /// storage. It must not publish a successful EOF or mint a receipt.
    fn failed(&mut self, error: &RetentionError);
    /// Idempotent physical cleanup, with no IO, for normal failure or unwind.
    fn abort_phase(&mut self);
}
struct SinkPhase<'a, S: VerifiedAssetReadSink> {
    sink: &'a mut S,
    active: bool,
}
impl<S: VerifiedAssetReadSink> VerifiedAssetReadSink for SinkPhase<'_, S> {
    fn begin_phase(&mut self, phase: &mut OrdinaryPhase) -> std::io::Result<()> {
        // Arm before a partial handoff or a callback panic can occur.
        self.active = true;
        self.sink.begin_phase(phase)
    }
    fn deliver(&mut self, chunk: OwnedVerifiedChunk) -> std::io::Result<()> {
        self.sink.deliver(chunk)
    }
    fn failed(&mut self, error: &RetentionError) {
        self.sink.failed(error);
    }
    fn abort_phase(&mut self) {
        self.sink.abort_phase();
    }
}
impl<S: VerifiedAssetReadSink> Drop for SinkPhase<'_, S> {
    fn drop(&mut self) {
        if self.active {
            self.sink.abort_phase();
        }
    }
}
struct CallbackSink<F>(F);
impl<F: FnMut(OwnedVerifiedChunk) -> std::io::Result<()>> VerifiedAssetReadSink
    for CallbackSink<F>
{
    fn begin_phase(&mut self, _: &mut OrdinaryPhase) -> std::io::Result<()> {
        Ok(())
    }
    fn deliver(&mut self, chunk: OwnedVerifiedChunk) -> std::io::Result<()> {
        self.0(chunk)
    }
    fn failed(&mut self, _: &RetentionError) {}
    fn abort_phase(&mut self) {}
}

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
impl<'scope> AssetLease<'scope> {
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
        self.stream_owned(asset, None, || false, |chunk| deliver(chunk.as_ref()))
    }
    /// Static immutable output for a bounded handoff on an owned blocking worker.
    /// The callback must return promptly (e.g. bounded enqueue); this cannot
    /// preempt an arbitrary callback or filesystem syscall. Cancellation is
    /// sampled outside World/state/credit locks, including while awaiting drop.
    pub fn stream_owned_verified_asset(
        &mut self,
        asset: &BlobRef,
        deadline: std::time::Instant,
        cancelled: impl Fn() -> bool,
        deliver: impl FnMut(owned::OwnedVerifiedChunk) -> std::io::Result<()>,
    ) -> Result<VerifiedAssetReadReceipt> {
        self.stream_owned(asset, Some(deadline), cancelled, deliver)
    }
    /// Borrowed-output counterpart of the original synchronous stream. Unlike
    /// `stream_verified_asset`, verified EOF returns the real phase together
    /// with this lease so the transport can finish its physical terminal write
    /// before returning either admission. No deadline or cancellation behavior
    /// is added to the legacy synchronous decoder.
    pub fn stream_to_completion(
        mut self,
        asset: &BlobRef,
        mut deliver: impl FnMut(&[u8]) -> std::io::Result<()>,
    ) -> Result<CompletedAssetRead<'scope>> {
        let (receipt, phase) =
            self.stream_owned_complete(asset, None, || false, |chunk| deliver(chunk.as_ref()))?;
        Ok(CompletedAssetRead {
            receipt,
            lease: self,
            phase,
        })
    }
    /// Same synchronous kernel, with a concrete sink receiving phase admission
    /// before the first decoder allocation. No deadline or cancellation policy
    /// is added; an admitted transport enforces its original absolute deadline.
    pub fn stream_to_completion_with_sink(
        mut self,
        asset: &BlobRef,
        sink: &mut impl VerifiedAssetReadSink,
    ) -> Result<CompletedAssetRead<'scope>> {
        let (receipt, phase) = self.stream_sink_complete(asset, None, || false, sink)?;
        Ok(CompletedAssetRead {
            receipt,
            lease: self,
            phase,
        })
    }
    /// Complete the same original decoder while retaining its real phase and
    /// asset lease for the caller's final authorization and physical write.
    pub fn stream_owned_to_completion(
        mut self,
        asset: &BlobRef,
        deadline: std::time::Instant,
        cancelled: impl Fn() -> bool,
        deliver: impl FnMut(owned::OwnedVerifiedChunk) -> std::io::Result<()>,
    ) -> Result<CompletedAssetRead<'scope>> {
        let (receipt, phase) =
            self.stream_owned_complete(asset, Some(deadline), cancelled, deliver)?;
        Ok(CompletedAssetRead {
            receipt,
            lease: self,
            phase,
        })
    }
    fn stream_owned(
        &mut self,
        asset: &BlobRef,
        deadline: Option<std::time::Instant>,
        cancelled: impl Fn() -> bool,
        deliver: impl FnMut(owned::OwnedVerifiedChunk) -> std::io::Result<()>,
    ) -> Result<VerifiedAssetReadReceipt> {
        self.stream_owned_complete(asset, deadline, cancelled, deliver)
            .map(|(receipt, _phase)| receipt)
    }
    fn stream_owned_complete(
        &mut self,
        asset: &BlobRef,
        deadline: Option<std::time::Instant>,
        cancelled: impl Fn() -> bool,
        deliver: impl FnMut(owned::OwnedVerifiedChunk) -> std::io::Result<()>,
    ) -> Result<(VerifiedAssetReadReceipt, OrdinaryPhase)> {
        self.stream_sink_complete(asset, deadline, cancelled, &mut CallbackSink(deliver))
    }
    fn stream_sink_complete(
        &mut self,
        asset: &BlobRef,
        deadline: Option<std::time::Instant>,
        cancelled: impl Fn() -> bool,
        sink: &mut impl VerifiedAssetReadSink,
    ) -> Result<(VerifiedAssetReadReceipt, OrdinaryPhase)> {
        if asset.byte_len == 0
            || !self.refs.iter().any(|item| {
                item.cid == asset.cid && item.byte_len == asset.byte_len && item.kind == asset.kind
            })
        {
            return Err(Error::Invalid);
        }
        owned::check(deadline, &cancelled).map_err(storage)?;
        let scope = self.ticket.core.index.retained();
        drop(scope.lock()?);
        let mut phase = self.ticket.phase()?;
        // The physical sink guard must die before the read phase on every
        // path. Keep it local to the scope that acquired the actual phase.
        let mut guarded = SinkPhase {
            sink,
            active: false,
        };
        let decoded = (|| {
            guarded.begin_phase(&mut phase).map_err(storage)?;
            let output = owned::OutputSlot::new(&mut phase.workspace)?;
            let hash = hex::encode(asset.cid);
            let input = scope
                .core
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
                loop {
                    let mut buffer = output
                        .take(deadline, &cancelled)
                        .inspect_err(|_| delivery_failed = true)?;
                    // Decoder/storage errors retain their fail-closed classification.
                    let size = reader.read(&mut buffer.bytes[..])?;
                    if size == 0 {
                        break;
                    }
                    owned::check(deadline, &cancelled).inspect_err(|_| delivery_failed = true)?;
                    guarded
                        .deliver(owned::OwnedVerifiedChunk::new(buffer, size, &output))
                        .inspect_err(|_| delivery_failed = true)?;
                }
                owned::check(deadline, &cancelled).inspect_err(|_| delivery_failed = true)
            });
            match decoded {
                Ok(((), receipt)) if receipt.decoded_bytes == asset.byte_len as usize => {
                    drop(scope.lock()?);
                    owned::check(deadline, &cancelled).map_err(storage)?;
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
        })();
        match decoded {
            Ok(receipt) => {
                guarded.active = false;
                Ok((receipt, phase))
            }
            Err(error) => {
                guarded.failed(&error);
                Err(error)
            }
        }
    }
}

#[cfg(all(test, any(unix, windows)))]
#[path = "verified_read_tests.rs"]
mod tests;
