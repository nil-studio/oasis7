//! Linux sole-writer archive selection and post-publication namespace cleanup.
use super::{
    anchored_archive_source::{ArchiveBoundary, checkpoint_heads},
    anchored_metadata::{INVENTORY_LEN, PREFIX_LEN, invalid},
    anchored_writer::{
        AnchorRecoveryWork, AnchoredWriter, WalFence, WalScope, open_regular, segment_path,
        sync_directory,
    },
    archive_inventory::{ARCHIVE_INVENTORY_LEN, ArchiveInventoryV2, charge},
    fence_identity::same_file,
    sequencer::LocalFlockSequencer,
};
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

impl ArchiveInventoryV2 {
    /// The committed Inventory selects the recovery format. A malformed or
    /// absent archive must never be interpreted as an empty genesis history.
    pub fn selected_local_archive(
        directory: &Path,
        scope: WalScope,
        work: &mut AnchorRecoveryWork,
        lock: &LocalFlockSequencer,
    ) -> io::Result<Option<Self>> {
        let permit = lock.wal_permit();
        let (ops, bytes) = WalFence::Local(lock).binding_check_work();
        charge(work, ops + 4, bytes + 2 * ARCHIVE_INVENTORY_LEN as u64)?;
        permit.check(directory.parent().ok_or_else(invalid)?, scope.wire, None)?;
        if !directory.symlink_metadata()?.is_dir() {
            return Err(invalid());
        }
        let len = open_regular(&directory.join("INVENTORY"), false)?
            .metadata()?
            .len();
        if len == INVENTORY_LEN as u64 {
            // The normal genesis recovery path verifies the O7I1 packet.
            return Ok(None);
        }
        if len != ARCHIVE_INVENTORY_LEN as u64 {
            return Err(invalid());
        }
        Self::read_selected(
            directory.file_name().ok_or_else(invalid)?,
            scope,
            work,
            WalFence::Local(lock),
        )
        .map(Some)
    }
}

impl AnchoredWriter {
    /// Identity hints only. A caller must still check the fence and durable
    /// heads before using a selection to read or reclaim any original.
    pub fn archive_selection(&self) -> Option<ArchiveInventoryV2> {
        self.archive
    }

    pub fn wal_directory(&self) -> &Path {
        &self.directory
    }

    /// A seal can be durable even when its publisher died before the first
    /// checkpoint projection. The same boundary must be retried before writes.
    pub fn has_pending_local_seal(&self) -> bool {
        self.header.base_tick == self.guard.tick
            && self.guard.tick > self.archive.map_or(0, |v| v.checkpoint_tick())
    }

    /// The archive owner has already re-read this pinned CAS bundle. Compare
    /// its exact original hash once more under the lock, re-check both heads
    /// and the live successor, then remove only this exact physical original.
    pub fn retire_local_segment(
        &mut self,
        selected: ArchiveInventoryV2,
        index: u64,
        original_hash: [u8; 32],
        work: &mut AnchorRecoveryWork,
        lock: &LocalFlockSequencer,
    ) -> io::Result<()> {
        if self.poisoned
            || self.archive != Some(selected)
            || index == 0
            || index > selected.retired_up_to_index()
        {
            return Err(invalid());
        }
        let fence = WalFence::Local(lock);
        let (ops, bytes) = fence.binding_check_work();
        let (head_ops, head_bytes) = checkpoint_heads::CHECK_WORK;
        charge(
            work,
            2 * (ops + head_ops) + 96,
            2 * (bytes + head_bytes) + 16 * PREFIX_LEN + 4 * self.inventory_wire_len(),
        )?;
        let permit = lock.wal_permit();
        let parent = self.directory.parent().ok_or_else(invalid)?.to_owned();
        permit.check(&parent, self.scope.wire, None)?;
        self.checked_archive_successor(ArchiveBoundary::Retired(&selected), work, None)?;
        checkpoint_heads::check(&parent, self.scope, selected)?;
        let path = segment_path(&self.directory, index);
        let mut source = match open_regular(&path, false) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let length = source.metadata()?.len();
        if !(PREFIX_LEN + 1..=super::command_wal::SEGMENT_BYTES).contains(&length) {
            return Err(invalid());
        }
        charge(work, 4, 2 * length + 1)?;
        let mut hash = blake3::Hasher::new();
        if io::copy(&mut (&mut source).take(length + 1), &mut hash)? != length
            || hash.finalize().as_bytes() != &original_hash
        {
            return Err(invalid());
        }
        permit.check(&parent, self.scope.wire, None)?;
        self.check_live()?;
        checkpoint_heads::check(&parent, self.scope, selected)?;
        same_file(&source, &path)?;
        fs::remove_file(path)?;
        sync_directory(&self.directory)
    }
}
