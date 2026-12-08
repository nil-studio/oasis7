//! Resolve an actual Host's consumed input subset, preserving every unused TTL.
//! This transfers retained DATA; it does not prove WAL durability or business use.
use super::*;

impl AssetLease<'_> {
    /// Call only after the actual Host WAL durably records these exact consumed
    /// CID/length facts, before ACK. Known prepare aborts simply drop the lease;
    /// an unknown WAL outcome must call `require_recovery` instead.
    pub fn commit_consumed(self, consumed: &BlobRefList) -> Result<()> {
        self.commit_consumed_with(consumed, VerifiedAssetScope::persist)
    }

    fn commit_consumed_with(
        mut self,
        consumed: &BlobRefList,
        persist: impl FnOnce(&VerifiedAssetScope, &State) -> Result<()>,
    ) -> Result<()> {
        let index = self.ticket.core.index.retained();
        let mut state = index.lock()?;
        // Both lists have at most eight entries. Validate ALL references before
        // touching one expiry; input kind is not a retention storage identity.
        for item in consumed.iter() {
            if !self
                .refs
                .iter()
                .any(|held| held.cid == item.cid && held.byte_len == item.byte_len)
                || !state
                    .entries
                    .get(&item.cid)
                    .is_some_and(|entry| entry.byte_len == item.byte_len)
            {
                return Err(Error::Invalid);
            }
        }
        let mut changed = false;
        for item in consumed.iter() {
            let entry = state
                .entries
                .get_mut(&item.cid)
                .expect("validated held asset");
            if entry.expiry.take().is_some() {
                changed = true;
            }
        }
        // No restore writes for unused inputs: lease_assets never changed them.
        // Preserve concurrent valid renewals, existing permanent references and
        // the existing checkpoint marker. Only a real promotion writes metadata.
        if changed {
            persist(&index, &state).inspect_err(|_| index.require_recovery())?;
        }
        self.ticket.done();
        Ok(())
    }
}

#[cfg(all(test, any(unix, windows)))]
#[path = "verified_consumed_tests.rs"]
mod tests;
