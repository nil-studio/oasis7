//! A fixed archive checkpoint and the WAL prefix it can replace.
use super::{
    anchored_archive_source::checkpoint_heads,
    anchored_metadata::{
        HEADER_LEN, Header, Inventory, PREFIX_LEN, WalScope, invalid, number, packet, verify,
    },
    anchored_writer::{AnchorRecoveryWork, WalFence, open_regular, read_prefix, segment_path},
    archived_wal_scan::ArchivedWalLink,
    command_wal::SEGMENT_BYTES,
};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

pub const ARCHIVE_INVENTORY_LEN: usize = 288;
pub(super) const ARCHIVE_INVENTORY_TEMP: &str = "INVENTORY.archive.tmp";
const MAGIC: &[u8; 4] = b"O7I2";
const USED: usize = 228;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RetiredArchivePrefix {
    pub(super) segment: u64,
    pub(super) tick: u64,
    pub(super) epoch: u64,
    pub(super) ledger: [u8; 32],
    pub(super) seal: [u8; 32],
}

/// The combined local inventory image. A validated image describes a replay
/// boundary. Its CAS retention and durable installation are separate checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchiveInventoryV2 {
    scope: WalScope,
    active_segment: u64,
    active_header: [u8; 32],
    retired: RetiredArchivePrefix,
    archive_manifest_digest: [u8; 32],
    latest_checkpoint_cid: [u8; 32],
}

impl ArchiveInventoryV2 {
    /// Read the selected archive from the named WAL child of the fenced World.
    /// The fence protects the inventory and the active and first retained
    /// headers. The caller separately authenticates CAS and replays the suffix.
    // dark: #8601
    pub fn read_selected(
        directory_name: &OsStr,
        scope: WalScope,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
    ) -> io::Result<Self> {
        Self::read_selected_using(directory_name, scope, work, fence, false)
    }

    /// Select a cold checkpoint only if both names agree with the committed
    /// inventory under the same fence. Authenticate the selected CAS separately;
    /// a later reopen must requalify this selection under its own fence.
    // dark: #8601
    pub fn read_selected_checkpoint(
        directory_name: &OsStr,
        scope: WalScope,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
    ) -> io::Result<Self> {
        Self::read_selected_using(directory_name, scope, work, fence, true)
    }

    fn read_selected_using(
        directory_name: &OsStr,
        scope: WalScope,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        require_heads: bool,
    ) -> io::Result<Self> {
        let (fence_visits, fence_bytes) = fence.binding_check_work();
        charge(
            work,
            fence_visits + 24,
            fence_bytes + 2 * ARCHIVE_INVENTORY_LEN as u64 + 8 * PREFIX_LEN,
        )?;
        fence.run(|permit| {
            let parent = permit.directory();
            let directory = archive_directory(parent, directory_name, work)?;
            permit.check(parent, scope.wire, None)?;
            let inventory = Self::read_named(&directory.join("INVENTORY"), scope)?;
            let active_index = inventory.active_segment;
            let mut active = open_regular(&segment_path(&directory, active_index), false)?;
            let (header, guard) = read_prefix(&mut active, scope, active_index)?;
            if !inventory.matches_active(scope, header)
                || !(guard.end..=SEGMENT_BYTES).contains(&active.metadata()?.len())
                || permit
                    .maximum_epoch()
                    .is_some_and(|epoch| guard.epoch > epoch)
            {
                return Err(invalid());
            }
            let first_index = inventory.retired.segment + 1;
            if first_index == active_index {
                if !inventory.matches_retirement(header) {
                    return Err(invalid());
                }
            } else {
                let mut first = open_regular(&segment_path(&directory, first_index), false)?;
                inventory.verify_first_retained(&mut first, work)?;
            }
            if require_heads {
                let (visits, bytes) = checkpoint_heads::cold_check_work(parent);
                charge(work, visits, bytes)?;
                checkpoint_heads::check_cold(parent, scope, inventory)?;
            }
            Ok(inventory)
        })
    }

    pub(super) fn read_named(path: &Path, scope: WalScope) -> io::Result<Self> {
        let mut selected = open_regular(path, false)?;
        if selected.metadata()?.len() != ARCHIVE_INVENTORY_LEN as u64 {
            return Err(invalid());
        }
        let mut bytes = [0; ARCHIVE_INVENTORY_LEN];
        selected.read_exact(&mut bytes)?;
        Self::decode(bytes, scope)
    }

    pub(super) fn writer_inventory(self) -> Inventory {
        Inventory {
            scope: self.scope.digest,
            active: self.active_segment,
            header_digest: self.active_header,
        }
    }

    pub(super) fn retired_ledger(&self) -> [u8; 32] {
        self.retired.ledger
    }

    pub(super) fn advance_active(&mut self, header: Header) {
        self.active_segment = header.index;
        self.active_header = header.digest();
    }

    pub(super) fn for_sealed_segment(
        scope: WalScope,
        active: Header,
        retired: RetiredArchivePrefix,
        archive_manifest_digest: [u8; 32],
        latest_checkpoint_cid: [u8; 32],
        work: &mut AnchorRecoveryWork,
    ) -> io::Result<Self> {
        charge(work, 0, HEADER_LEN as u64)?;
        let inventory = Self {
            scope,
            active_segment: active.index,
            active_header: active.digest(),
            retired,
            archive_manifest_digest,
            latest_checkpoint_cid,
        };
        inventory.validate()?;
        Ok(inventory)
    }

    fn validate(&self) -> io::Result<()> {
        if self.retired.segment == 0
            || self.retired.segment >= self.active_segment
            || self.retired.tick < self.retired.segment
            || self.retired.seal == [0; 32]
            || self.archive_manifest_digest == [0; 32]
            || self.latest_checkpoint_cid == [0; 32]
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub fn retired_up_to_index(&self) -> u64 {
        self.retired.segment
    }

    pub fn checkpoint_tick(&self) -> u64 {
        self.retired.tick
    }

    pub fn archive_manifest_digest(&self) -> [u8; 32] {
        self.archive_manifest_digest
    }

    pub fn latest_checkpoint_cid(&self) -> [u8; 32] {
        self.latest_checkpoint_cid
    }

    pub(super) fn active_segment_for_scope(&self, scope: WalScope) -> Option<u64> {
        (self.scope == scope).then_some(self.active_segment)
    }

    pub(super) fn matches_active(&self, scope: WalScope, header: Header) -> bool {
        self.scope == scope
            && self.active_segment == header.index
            && self.active_header == header.digest()
    }

    pub(super) fn matches_retired(&self, retired: RetiredArchivePrefix) -> bool {
        self.retired == retired
    }

    /// Compare the retained replay's physical endpoint with this wire image.
    /// The live writer and the CAS source must still be checked independently.
    // dark: #8601
    pub fn matches_replayed_prefix(
        &self,
        scope: WalScope,
        index: u64,
        tick: u64,
        ledger: [u8; 32],
        link: ArchivedWalLink,
    ) -> bool {
        self.scope == scope
            && self.matches_retired(RetiredArchivePrefix {
                segment: index,
                tick,
                epoch: link.epoch,
                ledger,
                seal: link.seal,
            })
    }

    pub fn encode(&self) -> [u8; ARCHIVE_INVENTORY_LEN] {
        packet(
            MAGIC,
            &[
                &self.scope.digest,
                &self.active_segment.to_le_bytes(),
                &self.active_header,
                &self.retired.segment.to_le_bytes(),
                &self.retired.tick.to_le_bytes(),
                &self.retired.epoch.to_le_bytes(),
                &self.archive_manifest_digest,
                &self.latest_checkpoint_cid,
                &self.retired.ledger,
                &self.retired.seal,
            ],
            &[],
        )
    }

    pub fn decode(bytes: [u8; ARCHIVE_INVENTORY_LEN], scope: WalScope) -> io::Result<Self> {
        verify(&bytes, MAGIC, USED, &[])?;
        if bytes[4..36] != scope.digest {
            return Err(invalid());
        }
        let inventory = Self {
            scope,
            active_segment: number(&bytes, 36),
            active_header: bytes[44..76].try_into().unwrap(),
            retired: RetiredArchivePrefix {
                segment: number(&bytes, 76),
                tick: number(&bytes, 84),
                epoch: number(&bytes, 92),
                ledger: bytes[164..196].try_into().unwrap(),
                seal: bytes[196..228].try_into().unwrap(),
            },
            archive_manifest_digest: bytes[100..132].try_into().unwrap(),
            latest_checkpoint_cid: bytes[132..164].try_into().unwrap(),
        };
        inventory.validate()?;
        Ok(inventory)
    }

    /// Verify the physical WAL boundary immediately after the checkpoint. If
    /// this is the active segment, also verify its inventory header commitment.
    pub fn verify_first_retained(
        &self,
        file: &mut File,
        work: &mut AnchorRecoveryWork,
    ) -> io::Result<()> {
        self.read_first_retained(file, work).map(drop)
    }

    pub(super) fn read_first_retained(
        &self,
        file: &mut File,
        work: &mut AnchorRecoveryWork,
    ) -> io::Result<Header> {
        let index = self.retired.segment.checked_add(1).ok_or_else(invalid)?;
        let is_active = index == self.active_segment;
        charge(
            work,
            2,
            PREFIX_LEN + u64::from(is_active) * HEADER_LEN as u64,
        )?;
        let (header, guard) = read_prefix(file, self.scope, index)?;
        if !self.matches_retirement(header)
            || (is_active && header.digest() != self.active_header)
            || !(guard.end..=SEGMENT_BYTES).contains(&file.metadata()?.len())
        {
            return Err(invalid());
        }
        Ok(header)
    }

    pub(super) fn matches_retirement(&self, header: Header) -> bool {
        self.matches_retired(RetiredArchivePrefix {
            segment: header.previous,
            tick: header.base_tick,
            epoch: header.base_epoch,
            ledger: header.base_ledger,
            seal: header.previous_seal,
        })
    }
}

pub(super) fn archive_directory(
    parent: &Path,
    directory_name: &OsStr,
    work: &mut AnchorRecoveryWork,
) -> io::Result<PathBuf> {
    let leaf_bytes = directory_name.len() as u64;
    if leaf_bytes > 255 {
        return Err(invalid());
    }
    let path_bytes = 8 * (parent.as_os_str().len() as u64 + leaf_bytes + 1);
    charge(work, 0, path_bytes)?;
    if directory_name
        .as_encoded_bytes()
        .iter()
        .any(|&b| b == b'\\' || b < 0x20 || b == 0x7f)
    {
        return Err(invalid());
    }
    let mut name = Path::new(directory_name).components();
    if !matches!((name.next(), name.next()), (Some(Component::Normal(leaf)), None) if leaf == directory_name)
    {
        return Err(invalid());
    }
    // Path validation on Windows checks every prefix for reparse points.
    let components = parent.components().count() as u64 + 1;
    charge(work, 3 * components + 1, path_bytes * components)?;
    let directory = parent.join(directory_name);
    super::local_files::validate_path(&directory)?;
    if !fs::symlink_metadata(&directory)?.is_dir() {
        return Err(invalid());
    }
    Ok(directory)
}

pub(super) fn charge(work: &mut AnchorRecoveryWork, operations: u64, bytes: u64) -> io::Result<()> {
    let exhausted = || io::Error::other("anchor work exhausted");
    let metadata_ops = work
        .metadata_ops
        .checked_sub(operations)
        .ok_or_else(exhausted)?;
    let bytes = work.bytes.checked_sub(bytes).ok_or_else(exhausted)?;
    work.metadata_ops = metadata_ops;
    work.bytes = bytes;
    Ok(())
}

#[cfg(test)]
mod archive_directory_name_tests {
    use super::*;

    #[test]
    fn archive_directory_rejects_backslashes_and_control_characters() {
        let dir = std::env::temp_dir().join(format!(
            "o7-wal-arch-dir-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        for bad in ["a\\b", "wal\n", "wal\t", "wal\x7f"] {
            let mut work = AnchorRecoveryWork {
                frames: 1_000,
                metadata_ops: 10_000,
                bytes: 1_000_000,
            };
            assert!(
                archive_directory(&dir, OsStr::new(bad), &mut work).is_err(),
                "expected archive directory {bad:?} to be rejected"
            );
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
