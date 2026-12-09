//! Live-owner committed cold reads. No repair, namespace publication or sync.
use super::{
    anchored_metadata::*,
    anchored_writer::*,
    command_wal::{self, ScanOptions, ScanWork, WalFrame},
};
use oasis7_proto::memory_budget::MemoryBudget;
use std::io;

impl AnchoredWriter {
    /// Host holds its actual process lock for this entire writer lifetime. The
    /// existing fence is checked under its own permit; this grants no new lock.
    /// Visitor must recompute the Host ledger transition from canonical original
    /// DATA, not echo a caller hash. Its outputs remain unpublished until the
    /// entire scan matches every sealed guard and the actual live endpoint.
    /// The borrowed frame cannot escape its charged physical payload lifetime.
    pub fn scan_committed(
        &mut self,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        mut visit: impl FnMut(&WalFrame) -> io::Result<[u8; 32]>,
    ) -> io::Result<()> {
        self.scan_committed_linked(memory, work, fence, |frame, _| visit(frame))
    }

    /// Feed each frame's actual guarded preceding ledger into the paid original
    /// reader. The visitor's recomputed ledger extends that link provisionally.
    // dark: #8601
    pub fn scan_committed_linked(
        &mut self,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        mut visit: impl FnMut(&WalFrame, [u8; 32]) -> io::Result<[u8; 32]>,
    ) -> io::Result<()> {
        if self.poisoned {
            return Err(invalid());
        }
        let (fence_visits, fence_bytes) = fence.binding_check_work();
        // The two live checks each check the named inventory and current
        // segment. Charge both plus the separate scan inventory before I/O.
        let endpoint_visits = 2 * 32 + 8;
        work.metadata_ops = work
            .metadata_ops
            .checked_sub(fence_visits + endpoint_visits)
            .ok_or_else(exhausted)?;
        charge(
            work,
            fence_bytes + 3 * INVENTORY_LEN as u64 + 2 * PREFIX_LEN,
        )?;
        let result = fence.run(|permit| {
            let parent = self.directory.parent().ok_or_else(invalid)?;
            // The active permit authorizes reading history from older epochs.
            permit.check(parent, self.scope.wire, None)?;
            self.check_live().inspect_err(|_| self.poisoned = true)?;
            let inventory = read_inventory(&self.directory, self.scope)?;
            let (orphan, temporary) =
                super::anchored_recovery::inspect_namespace(&self.directory, inventory, work)?;
            if orphan || temporary {
                return Err(invalid());
            }
            let mut expected = Header {
                scope: self.scope.digest,
                index: 1,
                previous: 0,
                previous_seal: [0; 32],
                base_tick: 0,
                base_epoch: 0,
                base_ledger: self.initial_ledger,
            };
            for index in 1..=inventory.active {
                work.metadata_ops = work.metadata_ops.checked_sub(1).ok_or_else(exhausted)?;
                charge(work, PREFIX_LEN)?;
                let mut file = open_regular(&segment_path(&self.directory, index), false)
                    .inspect_err(|_| self.poisoned = true)?;
                let (header, guard) = read_prefix(&mut file, self.scope, index)?;
                if header != expected
                    || file.metadata()?.len() != guard.end
                    || guard.end > command_wal::SEGMENT_BYTES
                    || permit
                        .maximum_epoch()
                        .is_some_and(|maximum| guard.epoch > maximum)
                    || index == inventory.active && (header != self.header || guard != self.guard)
                {
                    return Err(invalid());
                }
                // The physical scanner pays header/payload reads. Cover its
                // CRC pass and our replay-side frame digests before either.
                charge(work, 2 * (guard.end - PREFIX_LEN))?;
                let mut latest = Guard::initial(header);
                let scan = command_wal::scan_segment_paid(
                    &mut file,
                    ScanOptions {
                        newest: false,
                        durable_floor: guard.tick,
                        previous_tick: header.base_tick,
                        data_start: PREFIX_LEN,
                        epochs: Some((
                            if permit.maximum_epoch().is_some() {
                                header.base_epoch.max(1)
                            } else {
                                header.base_epoch
                            },
                            permit.maximum_epoch().unwrap_or(u64::MAX),
                        )),
                    },
                    &mut ScanWork {
                        frames: &mut work.frames,
                        bytes: &mut work.bytes,
                    },
                    memory,
                    |frame, raw_header, end| {
                        if frame.epoch < latest.epoch {
                            return Err(invalid());
                        }
                        let ledger = visit(frame, latest.ledger)?;
                        latest = Guard {
                            tick: frame.tick,
                            epoch: frame.epoch,
                            end,
                            frame_digest: hash(&raw_header, &frame.payload),
                            ledger,
                        };
                        Ok(())
                    },
                )?;
                if latest != guard
                    || scan.repair
                    || scan.end != guard.end
                    || scan.tick != guard.tick
                {
                    return Err(invalid());
                }
                expected = Header {
                    scope: self.scope.digest,
                    index: index.checked_add(1).ok_or_else(invalid)?,
                    previous: index,
                    previous_seal: guard.seal(header),
                    base_tick: guard.tick,
                    base_epoch: guard.epoch,
                    base_ledger: guard.ledger,
                };
            }
            self.check_live().inspect_err(|_| self.poisoned = true)
        });
        // A failed read never repairs or publishes a partly verified proof.
        // Any storage inconsistency prevents service until full recovery.
        if result.as_ref().is_err_and(|error| {
            error.kind() == io::ErrorKind::InvalidData || super::owned_lock::release_unknown(error)
        }) {
            self.poisoned = true;
        }
        result
    }
}
fn exhausted() -> io::Error {
    io::Error::other("cold WAL work exhausted")
}
fn charge(work: &mut AnchorRecoveryWork, bytes: u64) -> io::Result<()> {
    work.bytes = work.bytes.checked_sub(bytes).ok_or_else(exhausted)?;
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "anchored_cold_read_tests.rs"]
mod tests;
