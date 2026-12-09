//! The two checkpoint names project the committed inventory's archive suffix.
use super::super::{
    anchored_metadata::{WalScope, invalid, packet},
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
pub(super) const WORK: (u64, u64) = (68, (16 * LENGTH) as u64);
pub(super) const CHECK_WORK: (u64, u64) = (12, (4 * LENGTH) as u64);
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
            b"oasis7.stage-s1.archive-head.v1",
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

pub(super) fn check(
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
                let mut existing = open_regular(&temporary, true)?;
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
