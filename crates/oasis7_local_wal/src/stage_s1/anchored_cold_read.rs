//! Live-owner committed cold reads. No repair, namespace publication or sync.
use super::{
    anchored_archive_source::{ArchiveBoundary, archive_live_work},
    anchored_metadata::*,
    anchored_writer::*,
    archive_inventory::ArchiveInventoryV2,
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
        visit: impl FnMut(&WalFrame, [u8; 32]) -> io::Result<[u8; 32]>,
    ) -> io::Result<()> {
        self.scan_linked_from(None, memory, work, fence, visit)
    }

    /// Read only committed frames after a physically checked archive prefix.
    /// Uses the still-retained sealed boundary and original live WAL fence.
    /// The caller separately verifies the checkpoint and archived records.
    // dark: #8601
    pub fn scan_after_archive_boundary(
        &mut self,
        inventory: &ArchiveInventoryV2,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        visit: impl FnMut(&WalFrame, [u8; 32]) -> io::Result<[u8; 32]>,
    ) -> io::Result<()> {
        self.scan_linked_from(
            Some(ArchiveBoundary::Sealed(inventory)),
            memory,
            work,
            fence,
            visit,
        )
    }

    /// Read committed frames after the first retained WAL header. The caller
    /// supplies the exact durably selected archive inventory after authenticating
    /// the archive manifest and checkpoint. Its named active header must still
    /// belong to the retained chain, even after rotation. The original fence
    /// covers the live guard and suffix without opening the retired segment.
    // dark: #8601
    pub fn scan_after_retired_archive_boundary(
        &mut self,
        inventory: &ArchiveInventoryV2,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        visit: impl FnMut(&WalFrame, [u8; 32]) -> io::Result<[u8; 32]>,
    ) -> io::Result<()> {
        self.scan_linked_from(
            Some(ArchiveBoundary::Retired(inventory)),
            memory,
            work,
            fence,
            visit,
        )
    }

    fn scan_linked_from(
        &mut self,
        archive: Option<ArchiveBoundary<'_>>,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        mut visit: impl FnMut(&WalFrame, [u8; 32]) -> io::Result<[u8; 32]>,
    ) -> io::Result<()> {
        if self.poisoned {
            return Err(invalid());
        }
        if archive.is_none() && self.archive.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "archive checkpoint required",
            ));
        }
        let (fence_visits, fence_bytes) = fence.binding_check_work();
        // The two live checks each check the named inventory and current
        // segment. Charge both plus the separate scan inventory before I/O.
        let endpoint_visits = 2 * 32 + 8;
        let archive_checks = u64::from(archive.is_some());
        let inventory_bytes = self.inventory_wire_len();
        let (live_visits, live_bytes) = archive_live_work(inventory_bytes);
        work.metadata_ops = work
            .metadata_ops
            .checked_sub(fence_visits + endpoint_visits + archive_checks * live_visits)
            .ok_or_else(exhausted)?;
        charge(
            work,
            fence_bytes + 3 * inventory_bytes + 2 * PREFIX_LEN + archive_checks * live_bytes,
        )?;
        let result = fence.run(|permit| {
            let parent = self.directory.parent().ok_or_else(invalid)?;
            // The active permit authorizes reading history from older epochs.
            permit.check(parent, self.scope.wire, None)?;
            self.check_live().inspect_err(|_| self.poisoned = true)?;
            let inventory = self.read_current_inventory()?;
            let (orphan, temporary) =
                super::anchored_recovery::inspect_namespace(&self.directory, inventory, work)?;
            if orphan || temporary {
                return Err(invalid());
            }
            let mut expected = match archive {
                Some(archive) => {
                    self.checked_archive_successor(archive, work, permit.maximum_epoch())?
                }
                None => Header {
                    scope: self.scope.digest,
                    index: 1,
                    previous: 0,
                    previous_seal: [0; 32],
                    base_tick: 0,
                    base_epoch: 0,
                    base_ledger: self.initial_ledger,
                },
            };
            for index in expected.index..=inventory.active {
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
