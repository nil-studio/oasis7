//! Deferred, all-or-nothing visibility for guarded recovery.
use super::{
    anchored_archive_source::checkpoint_heads,
    anchored_metadata::*,
    anchored_writer::*,
    archive_inventory::{
        ARCHIVE_INVENTORY_LEN, ARCHIVE_INVENTORY_TEMP, ArchiveInventoryV2, archive_directory,
        charge,
    },
    command_wal::{self, ScanOptions, ScanWork, WalFrame},
};
use oasis7_proto::memory_budget::MemoryBudget;
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};
#[derive(Clone, Copy)]
struct ArchiveRecovery {
    selected: ArchiveInventoryV2,
    require_heads: bool,
    #[cfg(target_os = "linux")]
    retry_seal: bool,
}

struct RecoverySource<'a> {
    directory: &'a Path,
    scope: WalScope,
    initial_ledger: [u8; 32],
    archive: Option<ArchiveRecovery>,
    memory: Option<&'a MemoryBudget>,
    adopt_complete_suffix: bool,
}

impl AnchoredWriter {
    /// apply must mutate only an unpublished recovery candidate, discarded on
    /// ANY error. No bare caller floor/checkpoint tuple is accepted.
    pub fn recover_genesis(
        directory: &Path,
        scope: WalScope,
        initial_ledger: [u8; 32],
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        apply: impl FnMut(&WalFrame) -> io::Result<[u8; 32]>,
    ) -> io::Result<Self> {
        Self::recover_with_sync(
            directory,
            scope,
            initial_ledger,
            work,
            fence,
            apply,
            |file| file.sync_data(),
        )
    }
    fn recover_with_sync(
        directory: &Path,
        scope: WalScope,
        initial_ledger: [u8; 32],
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        mut apply: impl FnMut(&WalFrame) -> io::Result<[u8; 32]>,
        sync: impl FnMut(&File) -> io::Result<()>,
    ) -> io::Result<Self> {
        Self::recover_using(
            RecoverySource {
                directory,
                scope,
                initial_ledger,
                archive: None,
                memory: None,
                adopt_complete_suffix: true,
            },
            work,
            fence,
            |_, _, frame| apply(frame),
            sync,
        )
    }

    /// Recover the native anchored writer using the process Recovery budget.
    /// Each callback borrows an original while its frame payload remains paid.
    /// Caller state stays unpublished until this function returns the writer.
    // dark: #8601
    pub fn recover_genesis_paid(
        directory: &Path,
        scope: WalScope,
        initial_ledger: [u8; 32],
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        mut apply: impl FnMut(&WalFrame) -> io::Result<[u8; 32]>,
    ) -> io::Result<Self> {
        Self::recover_using(
            RecoverySource {
                directory,
                scope,
                initial_ledger,
                archive: None,
                memory: Some(memory),
                adopt_complete_suffix: true,
            },
            work,
            fence,
            |_, _, frame| apply(frame),
            |file| file.sync_data(),
        )
    }

    /// Rebuild a private host ledger from the actual native scope and linked
    /// committed originals. Complete frames above the durable guard require
    /// Runtime replay before adoption. Incomplete/zero-tail repair still uses
    /// the native rules and does not advance the acknowledged guard.
    // dark: #8601
    pub fn recover_genesis_paid_linked(
        directory: &Path,
        scope: WalScope,
        initial_ledger: [u8; 32],
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        apply: impl FnMut([u8; 16], [u8; 32], &WalFrame) -> io::Result<[u8; 32]>,
    ) -> io::Result<(Self, [u8; 32])> {
        let (fence_visits, fence_bytes) = fence.binding_check_work();
        let visits = work
            .metadata_ops
            .checked_sub(fence_visits + 8)
            .ok_or_else(|| io::Error::other("anchor recovery fence work exhausted"))?;
        charge_bytes(work, fence_bytes)?;
        work.metadata_ops = visits;
        let writer = Self::recover_using(
            RecoverySource {
                directory,
                scope,
                initial_ledger,
                archive: None,
                memory: Some(memory),
                adopt_complete_suffix: false,
            },
            work,
            fence,
            apply,
            |file| file.sync_data(),
        )?;
        let ledger = writer.guard.ledger;
        Ok((writer, ledger))
    }

    /// Reopen from the same selected archive after the caller authenticates
    /// its CAS checkpoint and prepares a private Runtime replay candidate.
    /// Only the still-committed suffix is applied before the writer is returned.
    // dark: #8601
    pub fn recover_selected_archive_paid_linked(
        directory_name: &OsStr,
        scope: WalScope,
        selected: ArchiveInventoryV2,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        apply: impl FnMut([u8; 16], [u8; 32], &WalFrame) -> io::Result<[u8; 32]>,
    ) -> io::Result<(Self, [u8; 32])> {
        Self::recover_selected_using(
            directory_name,
            scope,
            ArchiveRecovery {
                selected,
                require_heads: false,
                #[cfg(target_os = "linux")]
                retry_seal: false,
            },
            memory,
            work,
            fence,
            apply,
        )
    }

    /// Reopen after separately authenticating the exact selected CAS checkpoint.
    /// Moved inventory or provisional heads return WouldBlock before replay.
    /// A second check before repair protects against a change during replay.
    /// Apply must mutate only a private candidate, discarded on any error.
    // dark: #8601
    pub fn recover_selected_checkpoint_paid_linked(
        directory_name: &OsStr,
        scope: WalScope,
        selected: ArchiveInventoryV2,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        apply: impl FnMut([u8; 16], [u8; 32], &WalFrame) -> io::Result<[u8; 32]>,
    ) -> io::Result<(Self, [u8; 32])> {
        if selected.active_segment_for_scope(scope).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "foreign WAL checkpoint selection",
            ));
        }
        Self::recover_selected_using(
            directory_name,
            scope,
            ArchiveRecovery {
                selected,
                require_heads: true,
                #[cfg(target_os = "linux")]
                retry_seal: false,
            },
            memory,
            work,
            fence,
            apply,
        )
    }

    /// A local publication interrupted after ARCHIVE_HEAD can be
    /// retried only from its empty sealed successor. Check both proposed
    /// projections and the active segment before any repair or unlink.
    #[cfg(target_os = "linux")]
    pub fn recover_interrupted_local_checkpoint(
        directory_name: &OsStr,
        scope: WalScope,
        selected: ArchiveInventoryV2,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        lock: &super::sequencer::LocalFlockSequencer,
        apply: impl FnMut([u8; 16], [u8; 32], &WalFrame) -> io::Result<[u8; 32]>,
    ) -> io::Result<(Self, [u8; 32])> {
        Self::recover_selected_using(
            directory_name,
            scope,
            ArchiveRecovery {
                selected,
                require_heads: false,
                retry_seal: true,
            },
            memory,
            work,
            WalFence::Local(lock),
            apply,
        )
    }

    fn recover_selected_using(
        directory_name: &OsStr,
        scope: WalScope,
        archive: ArchiveRecovery,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        apply: impl FnMut([u8; 16], [u8; 32], &WalFrame) -> io::Result<[u8; 32]>,
    ) -> io::Result<(Self, [u8; 32])> {
        let (fence_visits, fence_bytes) = fence.binding_check_work();
        let visits = work
            .metadata_ops
            .checked_sub(fence_visits + 16)
            .ok_or_else(|| io::Error::other("anchor recovery fence work exhausted"))?;
        charge_bytes(work, fence_bytes)?;
        work.metadata_ops = visits;
        let writer = Self::recover_using(
            RecoverySource {
                directory: Path::new(directory_name),
                scope,
                initial_ledger: archive.selected.retired_ledger(),
                archive: Some(archive),
                memory: Some(memory),
                adopt_complete_suffix: false,
            },
            work,
            fence,
            apply,
            |file| file.sync_data(),
        )?;
        let ledger = writer.guard.ledger;
        Ok((writer, ledger))
    }

    fn recover_using(
        input: RecoverySource<'_>,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        mut apply: impl FnMut([u8; 16], [u8; 32], &WalFrame) -> io::Result<[u8; 32]>,
        mut sync: impl FnMut(&File) -> io::Result<()>,
    ) -> io::Result<Self> {
        let RecoverySource {
            directory,
            scope,
            initial_ledger,
            archive,
            memory,
            adopt_complete_suffix,
        } = input;
        #[cfg(target_os = "linux")]
        let retry_seal = archive.is_some_and(|a| a.retry_seal);
        let require_heads = archive.is_some_and(|archive| archive.require_heads);
        let archive = archive.map(|archive| archive.selected);
        let (fence_visits, fence_bytes) = fence.binding_check_work();
        supported()?;
        if archive.is_none() {
            super::local_files::validate_path(directory)?;
        }
        fence.run(|permit| {
            let directory = if archive.is_some() {
                archive_directory(permit.directory(), directory.as_os_str(), work)?
            } else {
                directory.canonicalize()?
            };
            let parent = directory.parent().ok_or_else(invalid)?;
            permit.check(parent, scope.wire, None)?;
            if require_heads {
                let (head_visits, head_bytes) = checkpoint_heads::cold_check_work(parent);
                // Reserve both head checks and the additional final permit and
                // inventory reads before a callback can spend the replay budget.
                let components = directory.components().count() as u64 + 1;
                let path_bytes = directory.as_os_str().len() as u64 + 11;
                charge(
                    work,
                    fence_visits + 2 * head_visits + components + 4,
                    fence_bytes
                        + 2 * head_bytes
                        + 2 * ARCHIVE_INVENTORY_LEN as u64
                        + 4 * path_bytes * components,
                )?;
            }
            let mut expected = Header {
                scope: scope.digest,
                index: 1,
                previous: 0,
                previous_seal: [0; 32],
                base_tick: 0,
                base_epoch: 0,
                base_ledger: initial_ledger,
            };
            let inventory = if let Some(selected) = archive {
                charge_bytes(work, ARCHIVE_INVENTORY_LEN as u64)?;
                let observed =
                    check_selected_inventory(&directory, scope, selected, require_heads)?;
                if require_heads {
                    checkpoint_heads::check_cold(parent, scope, observed)?;
                }
                charge_bytes(work, 4 * PREFIX_LEN)?;
                let first = observed.retired_up_to_index() + 1;
                let mut file = open_regular(&segment_path(&directory, first), false)?;
                expected = observed.read_first_retained(&mut file, work)?;
                observed.writer_inventory()
            } else {
                charge_bytes(work, INVENTORY_LEN as u64)?;
                read_inventory(&directory, scope)?
            };
            let pending = inspect_namespace(&directory, inventory, work)?;
            if pending.archive && (pending.next_segment || pending.rotation) {
                return Err(invalid());
            }
            let remaining = inventory
                .active
                .checked_sub(expected.index - 1)
                .ok_or_else(invalid)?;
            if remaining > work.metadata_ops {
                return Err(io::Error::other("anchor work exhausted"));
            }
            for index in expected.index..=inventory.active {
                if work.bytes < PREFIX_LEN {
                    return Err(io::Error::other("anchor work exhausted"));
                }
                work.metadata_ops -= 1;
                work.bytes -= PREFIX_LEN;
                let mut file = open_regular(&segment_path(&directory, index), false)?;
                let (header, guard) = read_prefix(&mut file, scope, index)?;
                let newest = index == inventory.active;
                if header != expected
                    || file.metadata()?.len() > command_wal::SEGMENT_BYTES
                    || (!newest && file.metadata()?.len() != guard.end)
                    || (newest && inventory.header_digest != header.digest())
                    || permit
                        .maximum_epoch()
                        .is_some_and(|epoch| guard.epoch > epoch)
                {
                    return Err(invalid());
                }
                let mut latest = Guard::initial(header);
                let minimum_epoch = if permit.maximum_epoch().is_some() {
                    header.base_epoch.max(1)
                } else {
                    header.base_epoch
                };
                let options = ScanOptions {
                    newest,
                    durable_floor: guard.tick,
                    previous_tick: header.base_tick,
                    data_start: PREFIX_LEN,
                    epochs: Some((minimum_epoch, permit.maximum_epoch().unwrap_or(u64::MAX))),
                };
                let mut scan_work = ScanWork {
                    frames: &mut work.frames,
                    bytes: &mut work.bytes,
                };
                let mut replay =
                    |frame: &WalFrame, raw_header: [u8; command_wal::HEADER_BYTES], end| {
                        if frame.epoch < latest.epoch
                            || permit
                                .maximum_epoch()
                                .is_some_and(|epoch| frame.epoch > epoch)
                        {
                            return Err(invalid());
                        }
                        if !adopt_complete_suffix && frame.tick > guard.tick {
                            return Err(io::Error::other(
                                "anchored WAL complete suffix requires Runtime replay",
                            ));
                        }
                        let ledger = apply(scope.wire, latest.ledger, frame)?;
                        let next = Guard {
                            tick: frame.tick,
                            epoch: frame.epoch,
                            end,
                            frame_digest: hash(&raw_header, &frame.payload),
                            ledger,
                        };
                        if frame.tick == guard.tick && next != guard {
                            return Err(invalid());
                        }
                        latest = next;
                        Ok(())
                    };
                let scan = if let Some(memory) = memory {
                    command_wal::scan_segment_for_anchored_recovery(
                        &mut file,
                        options,
                        &mut scan_work,
                        memory,
                        replay,
                    )?
                } else {
                    command_wal::scan_segment(
                        &mut file,
                        options,
                        &mut scan_work,
                        |frame, header, end| replay(&frame, header, end),
                    )?
                };
                if latest.tick < guard.tick || scan.end < guard.end || (!newest && latest != guard)
                {
                    return Err(invalid());
                }
                if newest {
                    let next_header = Header {
                        scope: scope.digest,
                        index: index.checked_add(1).ok_or_else(invalid)?,
                        previous: index,
                        previous_seal: guard.seal(header),
                        base_tick: guard.tick,
                        base_epoch: guard.epoch,
                        base_ledger: guard.ledger,
                    };
                    if pending.archive {
                        if latest != guard || scan.repair {
                            return Err(invalid());
                        }
                        charge_bytes(work, ARCHIVE_INVENTORY_LEN as u64 + HEADER_LEN as u64)?;
                        let staged = ArchiveInventoryV2::read_named(
                            &directory.join(ARCHIVE_INVENTORY_TEMP),
                            scope,
                        )?;
                        if !staged.matches_active(scope, header)
                            || staged.checkpoint_tick() > guard.tick
                            || archive.is_some_and(|current| {
                                staged.retired_up_to_index() <= current.retired_up_to_index()
                            })
                        {
                            return Err(invalid());
                        }
                    }
                    if pending.next_segment || pending.rotation {
                        // A rotation prefix cannot coexist with unguarded body
                        // adoption: it must seal this exact acknowledged guard.
                        if latest != guard || scan.repair || !pending.next_segment {
                            return Err(invalid());
                        }
                        charge_bytes(work, PREFIX_LEN)?;
                        let mut next =
                            open_regular(&segment_path(&directory, next_header.index), false)?;
                        if next.metadata()?.len() != PREFIX_LEN
                            || read_prefix(&mut next, scope, next_header.index)?
                                != (next_header, Guard::initial(next_header))
                        {
                            return Err(invalid());
                        }
                        if pending.rotation {
                            check_temporary_inventory(
                                &directory,
                                scope,
                                archive,
                                next_header,
                                work,
                            )?;
                        }
                    }
                    if let Some(selected) = archive.filter(|_| require_heads) {
                        permit.check(parent, scope.wire, None)?;
                        check_selected_inventory(&directory, scope, selected, true)?;
                        checkpoint_heads::check_cold(parent, scope, selected)?;
                    }
                    #[cfg(target_os = "linux")]
                    if retry_seal {
                        let selected = archive.ok_or_else(invalid)?;
                        if pending.rotation
                            || pending.next_segment
                            || scan.repair
                            || latest != guard
                            || guard != Guard::initial(header)
                            || file.metadata()?.len() != PREFIX_LEN
                            || header.base_tick <= selected.checkpoint_tick()
                            || header.previous <= selected.retired_up_to_index()
                        {
                            return Err(invalid());
                        }
                        let (visits, bytes) = checkpoint_heads::cold_check_work(parent);
                        charge(
                            work,
                            visits + fence_visits + 8,
                            bytes + fence_bytes + 4 * ARCHIVE_INVENTORY_LEN as u64 + 4 * PREFIX_LEN,
                        )?;
                        permit.check(parent, scope.wire, None)?;
                        check_selected_inventory(&directory, scope, selected, true)?;
                        let mut named = open_regular(&segment_path(&directory, index), false)?;
                        if named.metadata()?.len() != PREFIX_LEN
                            || read_prefix(&mut named, scope, index)? != (header, guard)
                        {
                            return Err(invalid());
                        }
                        let intended = checkpoint_heads::interrupted_projection(
                            parent, scope, selected, header, work,
                        )?;
                        if pending.archive
                            && ArchiveInventoryV2::read_named(
                                &directory.join(ARCHIVE_INVENTORY_TEMP),
                                scope,
                            )? != intended
                        {
                            return Err(invalid());
                        }
                    }
                    // All preceding segments and the entire newest suffix have
                    // passed callbacks before any repair or writer is exposed.
                    if scan.repair || latest != guard {
                        if scan.repair {
                            file.set_len(scan.end)?;
                        }
                        file.seek(SeekFrom::Start(HEADER_LEN as u64))?;
                        file.write_all(&latest.encode(header))?;
                    }
                    if pending.archive {
                        fs::remove_file(directory.join(ARCHIVE_INVENTORY_TEMP))?;
                    }
                    if pending.rotation {
                        fs::remove_file(directory.join("INVENTORY.tmp"))?;
                    }
                    if pending.next_segment {
                        fs::remove_file(segment_path(&directory, next_header.index))?;
                    }
                    // Complete a prior writer's uncertain flush/rename even
                    // when validation found no bytes to repair.
                    sync(&file)?;
                    super::local_files::confirm_namespace(
                        &directory,
                        &directory.join("INVENTORY"),
                    )?;
                    file.seek(SeekFrom::Start(latest.end))?;
                    return Ok(Self {
                        directory,
                        scope,
                        initial_ledger,
                        archive,
                        header,
                        guard: latest,
                        file,
                        poisoned: false,
                    });
                }
                expected = Header {
                    scope: scope.digest,
                    index: index.checked_add(1).ok_or_else(invalid)?,
                    previous: index,
                    previous_seal: guard.seal(header),
                    base_tick: guard.tick,
                    base_epoch: guard.epoch,
                    base_ledger: guard.ledger,
                };
            }
            Err(invalid())
        })
    }
}

fn check_selected_inventory(
    directory: &Path,
    scope: WalScope,
    selected: ArchiveInventoryV2,
    require_heads: bool,
) -> io::Result<ArchiveInventoryV2> {
    let observed = ArchiveInventoryV2::read_named(&directory.join("INVENTORY"), scope)?;
    if observed == selected {
        Ok(observed)
    } else if require_heads {
        Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "committed WAL checkpoint selection changed",
        ))
    } else {
        Err(invalid())
    }
}

fn check_temporary_inventory(
    directory: &Path,
    scope: WalScope,
    archive: Option<ArchiveInventoryV2>,
    next: Header,
    work: &mut AnchorRecoveryWork,
) -> io::Result<()> {
    let temporary = directory.join("INVENTORY.tmp");
    if let Some(mut expected) = archive {
        charge_bytes(work, ARCHIVE_INVENTORY_LEN as u64 + HEADER_LEN as u64)?;
        expected.advance_active(next);
        if ArchiveInventoryV2::read_named(&temporary, scope)? != expected {
            return Err(invalid());
        }
    } else {
        charge_bytes(work, INVENTORY_LEN as u64)?;
        let mut file = open_regular(&temporary, false)?;
        let mut bytes = [0; INVENTORY_LEN];
        file.read_exact(&mut bytes)?;
        if file.metadata()?.len() != INVENTORY_LEN as u64
            || Inventory::decode(bytes)?
                != (Inventory {
                    scope: scope.digest,
                    active: next.index,
                    header_digest: next.digest(),
                })
        {
            return Err(invalid());
        }
    }
    Ok(())
}

fn charge_bytes(work: &mut AnchorRecoveryWork, bytes: u64) -> io::Result<()> {
    work.bytes = work
        .bytes
        .checked_sub(bytes)
        .ok_or_else(|| io::Error::other("anchor work exhausted"))?;
    Ok(())
}
// Enumerate without allocating a directory-sized collection. Every entry costs
// the same continuous recovery work budget as later prefix validation.
#[derive(Default)]
pub(super) struct PendingNamespace {
    next_segment: bool,
    rotation: bool,
    archive: bool,
}

impl PendingNamespace {
    pub(super) fn is_empty(&self) -> bool {
        !(self.next_segment || self.rotation || self.archive)
    }
}

pub(super) fn inspect_namespace(
    directory: &Path,
    inventory: Inventory,
    work: &mut AnchorRecoveryWork,
) -> io::Result<PendingNamespace> {
    let mut pending = PendingNamespace::default();
    for entry in fs::read_dir(directory)? {
        work.metadata_ops = work
            .metadata_ops
            .checked_sub(1)
            .ok_or_else(|| io::Error::other("anchor work exhausted"))?;
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(invalid)?;
        if name == "INVENTORY" {
            continue;
        }
        if name == "INVENTORY.tmp" {
            pending.rotation = true;
            continue;
        }
        if name == ARCHIVE_INVENTORY_TEMP {
            pending.archive = true;
            continue;
        }
        let index = name
            .strip_prefix("wal_")
            .and_then(|n| n.strip_suffix(".seg"))
            .filter(|n| n.len() == 20 && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse::<u64>().ok())
            .ok_or_else(invalid)?;
        if index == 0 || index > inventory.active.checked_add(1).ok_or_else(invalid)? {
            return Err(invalid());
        }
        if index > inventory.active {
            pending.next_segment = true;
        }
    }
    Ok(pending)
}

#[cfg(all(test, unix))]
#[path = "anchored_recovery_tests.rs"]
mod tests;
