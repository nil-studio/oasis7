//! The two checkpoint names project the committed inventory's archive suffix.
use super::super::{
    anchored_metadata::{WalScope, invalid, number, packet, verify},
    anchored_writer::open_regular,
    archive_inventory::ArchiveInventoryV2,
    local_files,
};
use std::{
    fs::OpenOptions,
    io::{self, Read, Write},
    path::Path,
};

const LENGTH: usize = 152;
const DOMAIN: &[u8] = b"oasis7.stage-s1.archive-head.v1";
pub(super) const WORK: (u64, u64) = (68, (16 * LENGTH) as u64);
pub(in super::super) const CHECK_WORK: (u64, u64) = (12, (4 * LENGTH) as u64);
const HEADS: [CheckpointHead; 2] = [
    CheckpointHead {
        name: "ARCHIVE_HEAD",
        temporary: "ARCHIVE_HEAD.tmp",
        magic: b"O7AH",
    },
    CheckpointHead {
        name: "LATEST_CHECKPOINT",
        temporary: "LATEST_CHECKPOINT.tmp",
        magic: b"O7LC",
    },
];

struct CheckpointHead {
    name: &'static str,
    temporary: &'static str,
    magic: &'static [u8; 4],
}

impl CheckpointHead {
    fn image(&self, scope: WalScope, inventory: ArchiveInventoryV2) -> [u8; LENGTH] {
        packet(
            self.magic,
            &[
                &scope.scope_digest(),
                &inventory.retired_up_to_index().to_le_bytes(),
                &inventory.checkpoint_tick().to_le_bytes(),
                &inventory.archive_manifest_digest(),
                &inventory.latest_checkpoint_cid(),
            ],
            DOMAIN,
        )
    }
}

fn read(path: &Path) -> io::Result<Option<[u8; LENGTH]>> {
    let mut file = match open_regular(path, false) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if file.metadata()?.len() != LENGTH as u64 {
        return Err(invalid());
    }
    let mut bytes = [0; LENGTH];
    file.read_exact(&mut bytes)?;
    Ok(Some(bytes))
}

pub(in super::super) fn check(
    parent: &Path,
    scope: WalScope,
    inventory: ArchiveInventoryV2,
) -> io::Result<()> {
    for head in HEADS {
        if read(&parent.join(head.name))? != Some(head.image(scope, inventory)) {
            return Err(invalid());
        }
    }
    Ok(())
}

/// Bound opens, metadata and fixed packet work. Path validation can visit
/// every prefix on Windows; charge it even on native Linux.
pub(in super::super) fn cold_check_work(world: &Path) -> (u64, u64) {
    let components = world.components().count() as u64 + 1;
    let path_bytes = world.as_os_str().len() as u64 + 18;
    (
        20 + 4 * components,
        6 * LENGTH as u64 + 8 * path_bytes * components,
    )
}

/// A valid different projection or missing name is not a broken packet. It
/// can be an interrupted publish: neither head is allowed to choose a fallback.
pub(in super::super) fn check_cold(
    world: &Path,
    scope: WalScope,
    inventory: ArchiveInventoryV2,
) -> io::Result<()> {
    let mut pending = false;
    for head in HEADS {
        let Some(bytes) = read(&world.join(head.name))? else {
            pending = true;
            continue;
        };
        if bytes != head.image(scope, inventory) {
            verify(&bytes, head.magic, 116, DOMAIN)?;
            let index = number(&bytes, 36);
            if bytes[4..36] != scope.scope_digest()
                || index == 0
                || number(&bytes, 44) < index
                || bytes[52..84] == [0; 32]
                || bytes[84..116] == [0; 32]
            {
                return Err(invalid());
            }
            pending = true;
        }
    }
    if pending {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "WAL checkpoint heads do not match committed inventory",
        ));
    }
    Ok(())
}

/// The first rename must have published a valid projection of this
/// precise sealed successor. The other name may still be the old one.
/// Neither name is ever used to select a recovery base.
#[cfg(target_os = "linux")]
pub(in super::super) fn interrupted_projection(
    parent: &Path,
    scope: WalScope,
    current: ArchiveInventoryV2,
    active: super::super::anchored_metadata::Header,
    work: &mut super::super::anchored_writer::AnchorRecoveryWork,
) -> io::Result<ArchiveInventoryV2> {
    use super::super::archive_inventory::RetiredArchivePrefix;
    let raw = read(&parent.join(HEADS[0].name))?.ok_or_else(invalid)?;
    let retired = RetiredArchivePrefix {
        segment: active.previous,
        tick: active.base_tick,
        epoch: active.base_epoch,
        ledger: active.base_ledger,
        seal: active.previous_seal,
    };
    let intended = ArchiveInventoryV2::for_sealed_segment(
        scope,
        active,
        retired,
        raw[52..84].try_into().map_err(|_| invalid())?,
        raw[84..116].try_into().map_err(|_| invalid())?,
        work,
    )?;
    if raw != HEADS[0].image(scope, intended) {
        return Err(invalid());
    }
    let other = read(&parent.join(HEADS[1].name))?.ok_or_else(invalid)?;
    if other != HEADS[1].image(scope, current) && other != HEADS[1].image(scope, intended) {
        return Err(invalid());
    }
    for head in HEADS {
        if read(&parent.join(head.temporary))?
            .is_some_and(|bytes| bytes != head.image(scope, intended))
        {
            return Err(invalid());
        }
    }
    Ok(intended)
}

/// Trial checkpoint projections can be ahead after an interruption. Admit
/// only the current Inventory or the exact intended retry before writing.
pub(super) fn publish(
    parent: &Path,
    scope: WalScope,
    current: Option<ArchiveInventoryV2>,
    intended: ArchiveInventoryV2,
    hook: &mut dyn FnMut(u8) -> io::Result<()>,
) -> io::Result<()> {
    for head in &HEADS {
        let next = head.image(scope, intended);
        let previous = current.map(|inventory| head.image(scope, inventory));
        if read(&parent.join(head.name))?
            .is_some_and(|found| found != next && Some(found) != previous)
            || read(&parent.join(head.temporary))?.is_some_and(|found| found != next)
        {
            return Err(invalid());
        }
    }
    for head in &HEADS {
        let next = head.image(scope, intended);
        let temporary = parent.join(head.temporary);
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(mut created) => {
                created.write_all(&next)?;
                created
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let mut existing = open_regular(&temporary, false)?;
                let mut observed = [0; LENGTH];
                existing.read_exact(&mut observed)?;
                if observed != next || existing.metadata()?.len() != LENGTH as u64 {
                    return Err(invalid());
                }
                existing
            }
            Err(error) => return Err(error),
        };
        file.flush()?;
        file.sync_all()?;
    }
    hook(10)?;
    for (index, head) in HEADS.iter().enumerate() {
        let target = parent.join(head.name);
        local_files::publish(&parent.join(head.temporary), &target)?;
        local_files::confirm_namespace(parent, &target)?;
        hook(11 + index as u8)?;
    }
    check(parent, scope, intended)
}

#[cfg(test)]
mod reopen_existing_tests {
    use super::*;

    #[test]
    fn open_regular_without_create_does_not_leak_empty_temp_file_when_missing() {
        let dir = std::env::temp_dir().join(format!(
            "o7-wal-head-reopen-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let temp_head = dir.join("ARCHIVE_HEAD.tmp");
        let err = open_regular(&temp_head, false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(!temp_head.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
