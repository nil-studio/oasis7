//! Verified read and its actual funding/GC owners, held through final IO.
use super::*;

/// EOF receipt plus its original asset lease and same exclusive Ordinary phase.
/// This proves neither current World authority nor physical transport delivery.
/// Only the concrete transport consumer can establish those final conditions.
pub struct CompletedAssetRead<'scope> {
    pub(super) receipt: VerifiedAssetReadReceipt,
    // On error or unwind, return the phase while the underlying asset is pinned.
    pub(super) phase: OrdinaryPhase,
    pub(super) lease: AssetLease<'scope>,
}
impl CompletedAssetRead<'_> {
    pub fn receipt(&self) -> &VerifiedAssetReadReceipt {
        &self.receipt
    }
    pub fn transport_credit(
        &mut self,
        bytes: usize,
    ) -> std::result::Result<OrdinaryReservation, PhaseCreditError> {
        self.phase.transport_credit(bytes)
    }
    /// The caller checks current authority before this closure and performs
    /// the actual bounded final write inside it. No delivery assertion is minted
    /// by the closure API. Error/unwind releases owners without an EOF receipt.
    pub fn finish(
        self,
        write: impl FnOnce() -> std::io::Result<()>,
    ) -> std::io::Result<VerifiedAssetReadReceipt> {
        write()?;
        let Self {
            receipt,
            lease,
            phase,
        } = self;
        drop(phase);
        drop(lease);
        Ok(receipt)
    }
}
