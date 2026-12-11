//! Resolve an actual Host's consumed input subset, preserving every unused TTL.
//! This transfers retained DATA; it does not prove WAL durability or business use.
use super::*;
use oasis7_proto::orthogonal_intent::BlobRef;

/// The actual leased inputs and the immutable subset staged for the original WAL.
// dark: #8601
pub struct PreparedConsumedAssetLease<'scope, 'consumed> {
    lease: AssetLease<'scope>,
    consumed: &'consumed BlobRefList,
}

/// Deferred promotion whose maximum work has been debited before WAL I/O.
// dark: #8601
pub struct ChargedConsumedAssetLease<'scope, 'consumed> {
    prepared: PreparedConsumedAssetLease<'scope, 'consumed>,
    _scratch: MemoryReservation,
}

impl ChargedConsumedAssetLease<'_, '_> {
    pub fn commit_after_durable(self) -> Result<()> {
        self.prepared.commit_after_durable()
    }

    pub fn require_recovery(self) {
        self.prepared.require_recovery();
    }
}

impl<'scope, 'consumed> PreparedConsumedAssetLease<'scope, 'consumed> {
    /// Debit promotion work before the Host writes its WAL. Other publications
    /// can grow the index, so admit the on-disk format at its maximum size.
    pub fn precharge_commit<E>(
        self,
        mut work: impl FnMut(u64, u64) -> std::result::Result<(), E>,
    ) -> std::result::Result<ChargedConsumedAssetLease<'scope, 'consumed>, MeteredAssetLeaseError<E>>
    {
        work(3, size_of::<ChargedConsumedAssetLease<'_, '_>>() as u64)
            .map_err(MeteredAssetLeaseError::Work)?;
        let index = &self.lease.ticket.core.index;
        let owner = &index.core._owner;
        let path_bytes = owner.lease_path_bytes()?;
        work(2, path_bytes as u64).map_err(MeteredAssetLeaseError::Work)?;
        let owner_work = owner.lease_check_work(path_bytes)?;
        let count = self.consumed.iter().count() as u64;
        let held = self.lease.refs.iter().count() as u64;
        let comparisons = held + 2 * 11 * MAX_INDEX_LOOKUP_NODES as u64;
        let (writes, write_bytes, write_scratch) = if count == 0 {
            (0, 0, 0)
        } else {
            let path = &index.core.lease_path;
            work(2, 2 * path.as_os_str().len() as u64).map_err(MeteredAssetLeaseError::Work)?;
            lease_store::save_work_bound(path)?
        };
        let owner_checks = if count == 0 { 1 } else { 3 };
        work(
            owner_checks * owner_work.visits + count * (comparisons + 16) + writes,
            owner_checks * owner_work.bytes
                + count * (64 * comparisons + size_of::<BlobDescriptor>() as u64)
                + write_bytes,
        )
        .map_err(MeteredAssetLeaseError::Work)?;
        let bytes = owner_work
            .temporary
            .checked_add(write_scratch)
            .and_then(|size| size.checked_add(512))
            .ok_or(Error::Backpressure)?;
        let scratch = reserve(&index.core.budget, bytes, MemoryClass::Ordinary)?;
        Ok(ChargedConsumedAssetLease {
            prepared: self,
            _scratch: scratch,
        })
    }
}

impl PreparedConsumedAssetLease<'_, '_> {
    /// Promote exactly the staged subset after the host has committed its WAL.
    pub fn commit_after_durable(mut self) -> Result<()> {
        self.lease
            .commit_consumed_with(self.consumed, VerifiedAssetScope::persist)
            .inspect_err(|_| self.lease.require_recovery())
    }

    /// Close retirement before releasing this lease on an unknown WAL outcome.
    pub fn require_recovery(self) {
        self.lease.require_recovery();
    }
}

impl<'scope> AssetLease<'scope> {
    /// Prove the original's selected subset before entering the durable path.
    /// A known pre-commit abort can simply drop this prepared lease.
    // dark: #8601
    pub fn prepare_consumed<'consumed, E>(
        self,
        consumed: &'consumed BlobRefList,
        mut work: impl FnMut(u64, u64) -> std::result::Result<(), E>,
    ) -> std::result::Result<PreparedConsumedAssetLease<'scope, 'consumed>, MeteredAssetLeaseError<E>>
    {
        work(
            9,
            (size_of::<PreparedConsumedAssetLease<'_, '_>>() + size_of::<BlobRefList>()) as u64,
        )
        .map_err(MeteredAssetLeaseError::Work)?;
        let held_count = self.refs.iter().count() as u64;
        for item in consumed.iter() {
            work(1 + held_count, 2 * held_count * size_of::<BlobRef>() as u64)
                .map_err(MeteredAssetLeaseError::Work)?;
            if !self.holds(item) {
                return Err(Error::Invalid.into());
            }
        }
        Ok(PreparedConsumedAssetLease {
            lease: self,
            consumed,
        })
    }

    /// Call only after the actual Host WAL durably records these exact consumed
    /// CID/length facts, before ACK. Known prepare aborts simply drop the lease;
    /// an unknown WAL outcome must call `require_recovery` instead.
    pub fn commit_consumed(mut self, consumed: &BlobRefList) -> Result<()> {
        self.commit_consumed_with(consumed, VerifiedAssetScope::persist)
    }

    fn commit_consumed_with(
        &mut self,
        consumed: &BlobRefList,
        persist: impl FnOnce(&VerifiedAssetScope, &State) -> Result<()>,
    ) -> Result<()> {
        let index = self.ticket.core.index.retained();
        let mut state = index.lock()?;
        // Both lists have at most eight entries. Validate ALL references before
        // touching one expiry; input kind is not a retention storage identity.
        for item in consumed.iter() {
            if !self.holds(item)
                || state
                    .entries
                    .get(&item.cid)
                    .is_none_or(|entry| entry.byte_len != item.byte_len)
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

    fn holds(&self, item: &BlobRef) -> bool {
        self.refs
            .iter()
            .any(|held| held.cid == item.cid && held.byte_len == item.byte_len)
    }
}

#[cfg(all(test, any(unix, windows)))]
#[path = "verified_consumed_tests.rs"]
mod tests;
