//! An explicit segment boundary at the current durable checkpoint.
use super::{
    anchored_archive_source::open_predecessor,
    anchored_metadata::{HEADER_LEN, PREFIX_LEN, invalid},
    anchored_writer::{AnchorRecoveryWork, AnchoredWriter, WalFence},
    owned_lock,
};
use std::io;

impl AnchoredWriter {
    /// Seal through the exact already committed checkpoint. A retry verifies
    /// the same sealed predecessor while the successor remains empty.
    // dark: #8601
    pub fn seal_at_checkpoint(
        &mut self,
        tick: u64,
        ledger: [u8; 32],
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
    ) -> io::Result<u64> {
        self.seal_checkpoint_with_io(tick, ledger, work, fence, &mut |_| Ok(()))
    }

    pub(super) fn seal_checkpoint_with_io(
        &mut self,
        tick: u64,
        ledger: [u8; 32],
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        hook: &mut dyn FnMut(u8) -> io::Result<()>,
    ) -> io::Result<u64> {
        if self.poisoned {
            return Err(invalid());
        }
        if tick == 0 || (tick, ledger) != (self.guard.tick, self.guard.ledger) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "checkpoint is not the current durable WAL tip",
            ));
        }
        let empty = self.guard.tick == self.header.base_tick;
        let (fence_visits, fence_bytes) = fence.binding_check_work();
        // Admit the shared writer lookup and, for a new boundary, the exact
        // fixed segment/inventory writes and seal computation before the lock.
        let visits = fence_visits + 32 + if empty { 0 } else { 32 };
        let inventory_bytes = self.inventory_wire_len();
        let bytes = fence_bytes
            + inventory_bytes
            + PREFIX_LEN
            + if empty {
                0
            } else {
                inventory_bytes + 3 * PREFIX_LEN + HEADER_LEN as u64
            };
        let exhausted = || io::Error::other("anchor work exhausted");
        let remaining_visits = work
            .metadata_ops
            .checked_sub(visits)
            .ok_or_else(exhausted)?;
        let remaining_bytes = work.bytes.checked_sub(bytes).ok_or_else(exhausted)?;
        work.metadata_ops = remaining_visits;
        work.bytes = remaining_bytes;
        let result = fence.run(|permit| {
            let parent = self.directory.parent().ok_or_else(invalid)?;
            permit.check(parent, self.scope.wire, None)?;
            self.check_live().inspect_err(|_| self.poisoned = true)?;
            if permit
                .maximum_epoch()
                .is_some_and(|epoch| self.guard.epoch > epoch)
            {
                return Err(invalid());
            }
            if empty {
                if let Some(archive) = self
                    .archive
                    .filter(|archive| archive.retired_up_to_index() == self.header.previous)
                {
                    if !archive.matches_retirement(self.header) {
                        return Err(invalid());
                    }
                } else {
                    open_predecessor(&self.directory, self.scope, self.header, work)?;
                }
                return Ok(self.header.previous);
            }
            let index = self.header.index;
            self.poisoned = true;
            self.rotate(hook)?;
            self.poisoned = false;
            Ok(index)
        });
        if result.as_ref().is_err_and(|error| {
            error.kind() == io::ErrorKind::InvalidData || owned_lock::release_unknown(error)
        }) {
            self.poisoned = true;
        }
        result
    }
}

#[cfg(all(test, unix))]
#[path = "anchored_checkpoint_seal_tests.rs"]
mod tests;
