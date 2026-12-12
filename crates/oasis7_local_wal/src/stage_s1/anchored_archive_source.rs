//! A bounded read-only source for the original bytes of a sealed WAL segment.
use super::{
    anchored_metadata::{GUARD_LEN, Guard, Header, PREFIX_LEN, WalScope, hash, invalid},
    anchored_writer::{
        AnchorRecoveryWork, AnchoredWriter, WalFence, open_regular, read_prefix, segment_path,
    },
    archive_inventory::{
        ARCHIVE_INVENTORY_LEN, ARCHIVE_INVENTORY_TEMP, ArchiveInventoryV2, RetiredArchivePrefix,
    },
    command_wal::{self, ScanOptions, ScanWork, WalFrame},
    owned_lock,
};
use oasis7_proto::memory_budget::MemoryBudget;
use std::{
    fs::File,
    io::{self, Read, Seek},
    path::Path,
};

#[path = "archive_checkpoint_heads.rs"]
pub(super) mod checkpoint_heads;

// Two live endpoint checks and their fixed packet digests, before opening a
// segment in the predecessor walk. The walk charges each link separately.
pub(super) fn archive_live_work(inventory_bytes: u64) -> (u64, u64) {
    (2 * 32, 2 * (inventory_bytes + 8 * PREFIX_LEN))
}

pub(super) enum ArchiveBoundary<'a> {
    Sealed(&'a ArchiveInventoryV2),
    Retired(&'a ArchiveInventoryV2),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SealedWalSegmentInfo {
    pub scope_digest: [u8; 32],
    pub segment_index: u64,
    pub first_tick: u64,
    pub last_tick: u64,
    pub byte_len: u32,
    pub byte_digest: [u8; 32],
    pub previous_ledger: [u8; 32],
    pub last_ledger: [u8; 32],
}

/// A read-only descriptor limited to the checked physical length. Archive
/// storage must compare the returned byte digest at EOF before publishing.
pub struct SealedWalSegment {
    info: SealedWalSegmentInfo,
    file: io::Take<File>,
    scope: WalScope,
    active: Header,
    retired: RetiredArchivePrefix,
}

impl SealedWalSegment {
    pub fn info(&self) -> SealedWalSegmentInfo {
        self.info
    }

    /// Prepare the inventory proposal for this exact sealed prefix. Publication
    /// after CAS retention must still confirm the active header is current.
    // dark: #8601
    pub fn prepare_archive_inventory(
        &self,
        archive_manifest_digest: [u8; 32],
        latest_checkpoint_cid: [u8; 32],
        work: &mut AnchorRecoveryWork,
    ) -> io::Result<ArchiveInventoryV2> {
        ArchiveInventoryV2::for_sealed_segment(
            self.scope,
            self.active,
            self.retired,
            archive_manifest_digest,
            latest_checkpoint_cid,
            work,
        )
    }
}

impl Read for SealedWalSegment {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.file.read(output)
    }
}

impl AnchoredWriter {
    /// Publish a combined archive and active-segment inventory while keeping
    /// the physical writer fence. The caller authenticates the exact retained
    /// CAS manifest and checkpoint before calling. WAL retirement is separate.
    // dark: #8601
    pub fn publish_archive_inventory(
        &mut self,
        inventory: ArchiveInventoryV2,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
    ) -> io::Result<()> {
        self.publish_archive_with(inventory, work, fence, &mut |_| Ok(()))
    }

    pub(super) fn publish_archive_with(
        &mut self,
        inventory: ArchiveInventoryV2,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        hook: &mut dyn FnMut(u8) -> io::Result<()>,
    ) -> io::Result<()> {
        self.publish_archive_selection(inventory, work, fence, false, hook)
    }

    /// Publish both World checkpoint names before committing their common
    /// selection in the WAL Inventory. Readers qualify both names against
    /// the committed Inventory before following either reference.
    // dark: #8601
    pub fn publish_archive_with_checkpoint_heads(
        &mut self,
        inventory: ArchiveInventoryV2,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
    ) -> io::Result<()> {
        self.publish_archive_selection(inventory, work, fence, true, &mut |_| Ok(()))
    }

    /// Check the two durable names against the original writer's current
    /// selection. No checkpoint capability is obtained from the names alone.
    // dark: #8601
    pub fn check_archive_checkpoint_heads(
        &mut self,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
    ) -> io::Result<ArchiveInventoryV2> {
        let inventory = self.archive.ok_or_else(invalid)?;
        if self.poisoned {
            return Err(invalid());
        }
        let (fence_visits, fence_bytes) = fence.binding_check_work();
        let (live_visits, live_bytes) = archive_live_work(self.inventory_wire_len());
        let (head_visits, head_bytes) = checkpoint_heads::CHECK_WORK;
        charge(
            work,
            fence_visits + live_visits + head_visits,
            fence_bytes + live_bytes + head_bytes,
        )?;
        fence.run(|permit| {
            let parent = permit.directory();
            permit.check(
                self.directory.parent().ok_or_else(invalid)?,
                self.scope.wire,
                None,
            )?;
            self.checked_archive_successor(
                ArchiveBoundary::Retired(&inventory),
                work,
                permit.maximum_epoch(),
            )?;
            checkpoint_heads::check(parent, self.scope, inventory)?;
            Ok(inventory)
        })
    }

    /// Lend one still-present physical original below the exact selected
    /// archive. The reader must consume its entire paid extent under the same
    /// fence. The caller separately verifies it against retained CAS bytes.
    // dark: #8601
    pub fn read_retired_archive_original<T>(
        &mut self,
        inventory: ArchiveInventoryV2,
        index: u64,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        consume: impl FnOnce(u64, &mut dyn Read) -> io::Result<T>,
    ) -> io::Result<Option<T>> {
        if self.poisoned || self.archive != Some(inventory) {
            return Err(invalid());
        }
        if index == 0 || index > inventory.retired_up_to_index() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "segment is not retired",
            ));
        }
        let (fence_visits, fence_bytes) = fence.binding_check_work();
        let (live_visits, live_bytes) = archive_live_work(self.inventory_wire_len());
        let (head_visits, head_bytes) = checkpoint_heads::CHECK_WORK;
        charge(
            work,
            2 * (fence_visits + live_visits + head_visits) + 16,
            2 * (fence_bytes + live_bytes + head_bytes) + 4 * PREFIX_LEN,
        )?;
        let result = fence.run(|permit| {
            let parent = permit.directory();
            permit.check(
                self.directory.parent().ok_or_else(invalid)?,
                self.scope.wire,
                None,
            )?;
            self.checked_archive_successor(
                ArchiveBoundary::Retired(&inventory),
                work,
                permit.maximum_epoch(),
            )?;
            checkpoint_heads::check(parent, self.scope, inventory)?;
            let path = segment_path(&self.directory, index);
            let mut file = match open_regular(&path, false) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error),
            };
            let (header, guard) = read_prefix(&mut file, self.scope, index)?;
            if file.metadata()?.len() != guard.end
                || guard.tick <= header.base_tick
                || permit
                    .maximum_epoch()
                    .is_some_and(|epoch| guard.epoch > epoch)
                || (index == inventory.retired_up_to_index()
                    && !inventory.matches_retired(RetiredArchivePrefix {
                        segment: index,
                        tick: guard.tick,
                        epoch: guard.epoch,
                        ledger: guard.ledger,
                        seal: guard.seal(header),
                    }))
            {
                return Err(invalid());
            }
            charge(work, 0, guard.end + 1)?;
            file.rewind()?;
            let mut source = (&mut file).take(guard.end);
            let observed = consume(guard.end, &mut source)?;
            if source.limit() != 0 || file.read(&mut [0])? != 0 {
                return Err(invalid());
            }
            super::fence_identity::same_file(&file, &path)?;
            permit.check(parent, self.scope.wire, None)?;
            self.check_live().inspect_err(|_| self.poisoned = true)?;
            checkpoint_heads::check(parent, self.scope, inventory)?;
            Ok(Some(observed))
        });
        if result.as_ref().is_err_and(owned_lock::release_unknown) {
            self.poisoned = true;
        }
        result
    }

    pub(super) fn publish_archive_selection(
        &mut self,
        inventory: ArchiveInventoryV2,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        with_heads: bool,
        hook: &mut dyn FnMut(u8) -> io::Result<()>,
    ) -> io::Result<()> {
        if self.poisoned {
            return Err(invalid());
        }
        let (fence_visits, fence_bytes) = fence.binding_check_work();
        let (live_visits, live_bytes) = archive_live_work(self.inventory_wire_len());
        let (head_visits, head_bytes) = if with_heads {
            checkpoint_heads::WORK
        } else {
            (0, 0)
        };
        charge(
            work,
            fence_visits + live_visits + 16 + head_visits,
            fence_bytes + live_bytes + 3 * ARCHIVE_INVENTORY_LEN as u64 + head_bytes,
        )?;
        let result = fence.run(|permit| {
            let parent = permit.directory();
            permit.check(
                self.directory.parent().ok_or_else(invalid)?,
                self.scope.wire,
                None,
            )?;
            let previously_selected = self.archive == Some(inventory);
            let boundary = if previously_selected {
                ArchiveBoundary::Retired(&inventory)
            } else {
                ArchiveBoundary::Sealed(&inventory)
            };
            self.checked_archive_successor(boundary, work, permit.maximum_epoch())?;
            if with_heads {
                self.poisoned = true;
                checkpoint_heads::publish(parent, self.scope, self.archive, inventory, hook)?;
                self.poisoned = false;
            }
            if previously_selected {
                return Ok(());
            }
            self.poisoned = true;
            self.archive = Some(inventory);
            self.publish_inventory_with(ARCHIVE_INVENTORY_TEMP, hook)?;
            self.poisoned = false;
            Ok(())
        });
        if result.as_ref().is_err_and(|error| {
            error.kind() == io::ErrorKind::InvalidData || owned_lock::release_unknown(error)
        }) {
            self.poisoned = true;
        }
        result
    }

    /// Recheck a prepared archive boundary against the current writer. The
    /// result describes the files observed under this fence. An archive
    /// publisher must still qualify CAS retention and hold its own fence
    /// through durable publication.
    // dark: #8601
    pub fn check_archive_boundary(
        &mut self,
        inventory: &ArchiveInventoryV2,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
    ) -> io::Result<()> {
        if self.poisoned {
            return Err(invalid());
        }
        let (fence_visits, fence_bytes) = fence.binding_check_work();
        let (live_visits, live_bytes) = archive_live_work(self.inventory_wire_len());
        charge(work, fence_visits + live_visits, fence_bytes + live_bytes)?;
        let result = fence.run(|permit| {
            let parent = self.directory.parent().ok_or_else(invalid)?;
            permit.check(parent, self.scope.wire, None)?;
            self.checked_archive_successor(
                ArchiveBoundary::Sealed(inventory),
                work,
                permit.maximum_epoch(),
            )
            .map(drop)
        });
        if result.as_ref().is_err_and(|error| {
            error.kind() == io::ErrorKind::InvalidData || owned_lock::release_unknown(error)
        }) {
            self.poisoned = true;
        }
        result
    }

    /// Resolve the first retained header inside the caller's acquired fence.
    pub(super) fn checked_archive_successor(
        &mut self,
        archive: ArchiveBoundary<'_>,
        work: &mut AnchorRecoveryWork,
        maximum_epoch: Option<u64>,
    ) -> io::Result<Header> {
        let stale = || io::Error::new(io::ErrorKind::InvalidInput, "WAL archive boundary is stale");
        self.check_live().inspect_err(|_| self.poisoned = true)?;
        if maximum_epoch.is_some_and(|epoch| self.guard.epoch > epoch) {
            return Err(invalid());
        }
        let inventory = match archive {
            ArchiveBoundary::Sealed(inventory) | ArchiveBoundary::Retired(inventory) => inventory,
        };
        let retired = matches!(archive, ArchiveBoundary::Retired(_));
        let named_active = inventory
            .active_segment_for_scope(self.scope)
            .ok_or_else(stale)?;
        if named_active > self.header.index || (!retired && named_active != self.header.index) {
            return Err(stale());
        }

        let retired_index = inventory.retired_up_to_index();
        if let Some(selected) = self.archive {
            let selected_index = selected.retired_up_to_index();
            if retired_index < selected_index || (!retired && retired_index == selected_index) {
                return Err(stale());
            }
        }
        let mut successor = self.header;
        loop {
            if successor.index == named_active && !inventory.matches_active(self.scope, successor) {
                return Err(stale());
            }
            if retired && successor.previous == retired_index {
                break;
            }
            // Bound the named lookup, exact descriptor length, packet
            // verification and seal digests before each physical link.
            charge(work, 16, 8 * PREFIX_LEN)?;
            let (_, predecessor, guard) = read_predecessor(&self.directory, self.scope, successor)
                .inspect_err(|_| self.poisoned = true)?;
            if predecessor.index == retired_index {
                if guard.tick == predecessor.base_tick {
                    return Err(stale());
                }
                break;
            }
            successor = predecessor;
        }
        if !inventory.matches_retired(RetiredArchivePrefix {
            segment: successor.previous,
            tick: successor.base_tick,
            epoch: successor.base_epoch,
            ledger: successor.base_ledger,
            seal: successor.previous_seal,
        }) {
            return Err(stale());
        }
        self.check_live().inspect_err(|_| self.poisoned = true)?;
        Ok(successor)
    }

    /// Follow the current anchored directory's seal chain back to a closed
    /// segment. The visitor recomputes the ledger from each original frame.
    /// Any final evidence from the visitor stays provisional until this call
    /// returns successfully.
    // dark: #8601
    pub fn open_sealed_segment(
        &mut self,
        index: u64,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        mut ledger_after: impl FnMut([u8; 32], &WalFrame) -> io::Result<[u8; 32]>,
    ) -> io::Result<SealedWalSegment> {
        if self.poisoned {
            return Err(invalid());
        }
        if index == 0 || index >= self.header.index {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "WAL segment is not sealed",
            ));
        }
        if self
            .archive
            .is_some_and(|selected| index <= selected.retired_up_to_index())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "WAL segment has been retired",
            ));
        }
        let result = fence.run(|permit| {
            let parent = self.directory.parent().ok_or_else(invalid)?;
            permit.check(parent, self.scope.wire, None)?;
            let maximum_epoch = permit.maximum_epoch();
            charge(work, 2, self.inventory_wire_len() + PREFIX_LEN)?;
            self.check_live().inspect_err(|_| self.poisoned = true)?;
            if maximum_epoch.is_some_and(|epoch| self.guard.epoch > epoch) {
                return Err(invalid());
            }

            let mut successor = self.header;
            while successor.previous > index {
                let (_, predecessor, _) =
                    open_predecessor(&self.directory, self.scope, successor, work)?;
                successor = predecessor;
            }
            let (mut file, header, guard) =
                open_predecessor(&self.directory, self.scope, successor, work)?;
            let first_tick = header.base_tick.checked_add(1).ok_or_else(invalid)?;
            if first_tick > guard.tick {
                return Err(invalid());
            }
            // Prepay the raw digest and the replay-side frame digest. Hash the
            // authenticated canonical prefix and the same bytes that pass replay.
            charge(work, 0, 2 * guard.end)?;
            let mut digest = blake3::Hasher::new();
            digest.update(&header.encode());
            digest.update(&guard.encode(header));
            let minimum_epoch = if maximum_epoch.is_some() {
                header.base_epoch.max(1)
            } else {
                header.base_epoch
            };
            let mut observed = Guard::initial(header);
            let scan = command_wal::scan_segment_paid(
                &mut file,
                ScanOptions {
                    newest: false,
                    durable_floor: guard.tick,
                    previous_tick: header.base_tick,
                    data_start: PREFIX_LEN,
                    epochs: Some((minimum_epoch, maximum_epoch.unwrap_or(u64::MAX))),
                },
                &mut ScanWork {
                    frames: &mut work.frames,
                    bytes: &mut work.bytes,
                },
                memory,
                |frame, raw_header, end| {
                    if frame.epoch < observed.epoch {
                        return Err(invalid());
                    }
                    observed = Guard {
                        tick: frame.tick,
                        epoch: frame.epoch,
                        end,
                        frame_digest: hash(&raw_header, &frame.payload),
                        ledger: ledger_after(observed.ledger, frame)?,
                    };
                    digest.update(&raw_header);
                    digest.update(&frame.payload);
                    Ok(())
                },
            )?;
            if scan.repair || scan.tick != guard.tick || scan.end != guard.end || observed != guard
            {
                return Err(invalid());
            }
            charge(work, 2, self.inventory_wire_len() + PREFIX_LEN)?;
            self.check_live().inspect_err(|_| self.poisoned = true)?;
            file.rewind()?;
            Ok(SealedWalSegment {
                info: SealedWalSegmentInfo {
                    scope_digest: self.scope.digest,
                    segment_index: index,
                    first_tick,
                    last_tick: guard.tick,
                    byte_len: u32::try_from(guard.end).map_err(|_| invalid())?,
                    byte_digest: *digest.finalize().as_bytes(),
                    previous_ledger: header.base_ledger,
                    last_ledger: guard.ledger,
                },
                file: file.take(guard.end),
                scope: self.scope,
                active: self.header,
                retired: RetiredArchivePrefix {
                    segment: index,
                    tick: guard.tick,
                    epoch: guard.epoch,
                    ledger: guard.ledger,
                    seal: successor.previous_seal,
                },
            })
        });
        if result
            .as_ref()
            .is_err_and(|error| error.kind() == io::ErrorKind::InvalidData)
        {
            self.poisoned = true;
        }
        result
    }
}

pub(super) fn open_predecessor(
    directory: &Path,
    scope: WalScope,
    next: Header,
    work: &mut AnchorRecoveryWork,
) -> io::Result<(File, Header, Guard)> {
    charge(work, 1, PREFIX_LEN + GUARD_LEN as u64)?;
    read_predecessor(directory, scope, next)
}

fn read_predecessor(
    directory: &Path,
    scope: WalScope,
    next: Header,
) -> io::Result<(File, Header, Guard)> {
    let mut file =
        open_regular(&segment_path(directory, next.previous), false).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                invalid()
            } else {
                error
            }
        })?;
    let (header, guard) = read_prefix(&mut file, scope, next.previous).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            invalid()
        } else {
            error
        }
    })?;
    if file.metadata()?.len() != guard.end
        || next.previous_seal != guard.seal(header)
        || next.base_tick != guard.tick
        || next.base_epoch != guard.epoch
        || next.base_ledger != guard.ledger
    {
        return Err(invalid());
    }
    Ok((file, header, guard))
}

fn charge(work: &mut AnchorRecoveryWork, metadata: u64, bytes: u64) -> io::Result<()> {
    let exhausted = || io::Error::other("anchor work exhausted");
    work.metadata_ops = work
        .metadata_ops
        .checked_sub(metadata)
        .ok_or_else(exhausted)?;
    work.bytes = work.bytes.checked_sub(bytes).ok_or_else(exhausted)?;
    Ok(())
}
