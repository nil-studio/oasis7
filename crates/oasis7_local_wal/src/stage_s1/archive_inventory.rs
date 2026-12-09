//! A fixed archive checkpoint and the WAL prefix it can replace.
use super::{
    anchored_metadata::{
        HEADER_LEN, Header, PREFIX_LEN, WalScope, invalid, number, packet, verify,
    },
    anchored_writer::{AnchorRecoveryWork, read_prefix},
    archived_wal_scan::ArchivedWalLink,
    command_wal::SEGMENT_BYTES,
};
use std::{fs::File, io};

pub const ARCHIVE_INVENTORY_LEN: usize = 288;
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
        let index = self.retired.segment.checked_add(1).ok_or_else(invalid)?;
        let is_active = index == self.active_segment;
        charge(
            work,
            2,
            PREFIX_LEN + u64::from(is_active) * HEADER_LEN as u64,
        )?;
        let (header, guard) = read_prefix(file, self.scope, index)?;
        if header.previous_seal != self.retired.seal
            || header.base_tick != self.retired.tick
            || header.base_epoch != self.retired.epoch
            || header.base_ledger != self.retired.ledger
            || (is_active && header.digest() != self.active_header)
            || !(guard.end..=SEGMENT_BYTES).contains(&file.metadata()?.len())
        {
            return Err(invalid());
        }
        Ok(())
    }
}

fn charge(work: &mut AnchorRecoveryWork, operations: u64, bytes: u64) -> io::Result<()> {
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
