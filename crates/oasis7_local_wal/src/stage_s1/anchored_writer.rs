//! Genesis-only durable ACK protection. No checkpoint retirement or GC API.
pub use super::anchored_metadata::WalScope;
use super::{
    anchored_metadata::*,
    archive_inventory::{ARCHIVE_INVENTORY_LEN, ArchiveInventoryV2},
    command_wal::{self, PreparedWalFrame, WalFrame},
    sequencer::{EpochFencedSequencer, LocalFlockSequencer, WalWritePermit},
};
use oasis7_proto::memory_budget::MemoryBudget;
use std::{
    borrow::Cow,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
pub enum WalFence<'a> {
    Local(&'a LocalFlockSequencer),
    Fenced(&'a EpochFencedSequencer, u64),
}
impl WalFence<'_> {
    pub(super) fn binding_check_work(&self) -> (u64, u64) {
        // Permit validation reads the binding once. The epoch lock also
        // verifies the binding and reads the lease before granting a permit.
        match self {
            Self::Local(lock) => (32, lock.binding_record_bytes()),
            Self::Fenced(lock, _) => (64, 2 * lock.binding_record_bytes() + 32),
        }
    }

    pub(super) fn run<T>(
        &self,
        action: impl FnOnce(WalWritePermit<'_>) -> io::Result<T>,
    ) -> io::Result<T> {
        match self {
            Self::Local(local) => action(local.wal_permit()),
            Self::Fenced(epoch, now) => epoch.with_wal_write(*now, action),
        }
    }
}
/// Continuous recovery admission, never reset between segments.
pub struct AnchorRecoveryWork {
    pub metadata_ops: u64,
    pub frames: u64,
    pub bytes: u64,
}

/// Durable values observed from one live writer under its actual fence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QualifiedIntentTip {
    scope: WalScope,
    tick: u64,
    ledger: [u8; 32],
    committed_epoch: u64,
    fence_epoch: Option<u64>,
}

impl QualifiedIntentTip {
    pub fn world(&self) -> [u8; 16] {
        self.scope.wire
    }

    /// Identity of the actual held stream at qualification, including genesis.
    pub fn dedup_binding(&self) -> super::dedup_table::DedupCheckpointBinding {
        super::dedup_table::DedupCheckpointBinding {
            scope: self.scope,
            tick: self.tick,
            ledger: self.ledger,
        }
    }
    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn ledger(&self) -> [u8; 32] {
        self.ledger
    }

    pub fn committed_epoch(&self) -> u64 {
        self.committed_epoch
    }

    pub fn fence_epoch(&self) -> Option<u64> {
        self.fence_epoch
    }
}

/// Holds the original writer exclusively while the next frame is prepared.
/// Dropping the loan leaves the durable parent unchanged.
// dark: #8601
pub struct QualifiedIntentAppend<'writer> {
    writer: &'writer mut AnchoredWriter,
    tip: QualifiedIntentTip,
}

/// Evidence returned only after the actual prepared append is synced and the
/// writer fence finishes. Consumers must match the exact staged original.
// dark: #8601
pub struct ConfirmedIntentAppend(PreparedIntentAppendIdentity);

/// Identity of one actual prepared frame in the original writer's scope.
// dark: #8601
#[derive(PartialEq, Eq)]
pub struct PreparedIntentAppendIdentity {
    scope: WalScope,
    tick: u64,
    epoch: u64,
    ledger: [u8; 32],
    frame_digest: [u8; 32],
}

impl ConfirmedIntentAppend {
    pub fn matches(&self, expected: &PreparedIntentAppendIdentity) -> bool {
        &self.0 == expected
    }
}

/// Failure at the qualified append boundary, including the state of the writer.
// dark: #8601
#[derive(Debug)]
pub enum PreparedAppendError {
    /// The writer remains available and this append changed no durable state.
    Rejected(io::Error),
    /// Stop using the writer and retain the input pins for authoritative recovery.
    RecoveryRequired(io::Error),
}

impl QualifiedIntentAppend<'_> {
    pub fn tip(&self) -> &QualifiedIntentTip {
        &self.tip
    }

    /// Consume the writer loan in the original history path without exposing
    /// unqualified append access to callers holding the loan.
    pub fn scan_committed_linked(
        self,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        visit: impl FnMut(&WalFrame, [u8; 32]) -> io::Result<[u8; 32]>,
    ) -> io::Result<()> {
        self.writer
            .scan_committed_linked(memory, work, fence, visit)
    }

    /// Visit the archive chosen by this append loan before any retained
    /// suffix. Both head checks bracket the entire provisional read.
    #[cfg(target_os = "linux")]
    pub fn scan_local_history(
        self,
        memory: &MemoryBudget,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        mut visit: impl FnMut(&WalFrame, [u8; 32]) -> io::Result<[u8; 32]>,
        archived: impl FnOnce(
            &Path,
            WalScope,
            ArchiveInventoryV2,
            &mut AnchorRecoveryWork,
            &mut dyn FnMut(&WalFrame, [u8; 32]) -> io::Result<[u8; 32]>,
        ) -> io::Result<()>,
    ) -> io::Result<()> {
        let Some(inventory) = self.writer.archive else {
            return self.scan_committed_linked(memory, work, fence, visit);
        };
        let WalFence::Local(lock) = fence else {
            return Err(invalid());
        };
        self.writer
            .check_archive_checkpoint_heads(work, WalFence::Local(lock))?;
        archived(
            &self.writer.directory,
            self.tip.scope,
            inventory,
            work,
            &mut visit,
        )?;
        self.writer.scan_after_retired_archive_boundary(
            &inventory,
            memory,
            work,
            WalFence::Local(lock),
            visit,
        )?;
        self.writer
            .check_archive_checkpoint_heads(work, WalFence::Local(lock))?;
        Ok(())
    }

    /// Reacquire the physical fence and write the staged frame under the same
    /// lease generation observed before preparation.
    pub fn commit_prepared(
        self,
        frame: PreparedWalFrame,
        ledger: [u8; 32],
        fence: WalFence<'_>,
        work: impl FnOnce(u64, u64) -> io::Result<()>,
    ) -> io::Result<()> {
        self.commit_prepared_with_outcome(frame, ledger, fence, work)
            .map_err(|error| match error {
                PreparedAppendError::Rejected(error)
                | PreparedAppendError::RecoveryRequired(error) => error,
            })
    }

    /// Report whether the actual writer needs recovery so a caller can keep
    /// its input retention closed after an uncertain write or release.
    pub fn commit_prepared_with_outcome(
        self,
        frame: PreparedWalFrame,
        ledger: [u8; 32],
        fence: WalFence<'_>,
        work: impl FnOnce(u64, u64) -> io::Result<()>,
    ) -> Result<(), PreparedAppendError> {
        let prefix_and_inventory = PREFIX_LEN + self.writer.inventory_wire_len();
        // In addition to the endpoint I/O, bound the live metadata digest
        // checks and the header digest, guard digest, and guard write.
        let mut extra_visits = 8;
        let mut extra_bytes =
            3 * prefix_and_inventory + (2 * HEADER_LEN - 32 + 2 * GUARD_LEN) as u64;
        if self.writer.needs_rotation(frame.encoded().len()) {
            // Rotation seals the old guard, builds and flushes a new prefix,
            // then writes, flushes, and renames the new named inventory.
            extra_visits += 32;
            extra_bytes += 12 * prefix_and_inventory;
        }
        work_for_intent_endpoint(&fence, self.writer.inventory_wire_len(), |visits, bytes| {
            work(visits + extra_visits, bytes + extra_bytes)
        })
        .map_err(PreparedAppendError::Rejected)?;
        let result = self.writer.commit_frame_with_io(
            AppendFrame::Qualified(&frame, self.tip),
            ledger,
            fence,
            |file| file.sync_data(),
            &mut |_| Ok(()),
        );
        result.map_err(|error| {
            if self.writer.is_poisoned() {
                PreparedAppendError::RecoveryRequired(error)
            } else {
                PreparedAppendError::Rejected(error)
            }
        })
    }

    /// Produce confirmation from this same writer after the native durability
    /// path succeeds. An unknown release withholds confirmation even when the
    /// original bytes survived and will be adopted by recovery.
    // dark: #8601
    pub fn commit_prepared_confirmed(
        self,
        frame: PreparedWalFrame,
        ledger: [u8; 32],
        fence: WalFence<'_>,
        work: impl FnOnce(u64, u64) -> io::Result<()>,
    ) -> Result<ConfirmedIntentAppend, PreparedAppendError> {
        let writer = self.writer;
        QualifiedIntentAppend {
            writer: &mut *writer,
            tip: self.tip,
        }
        .commit_prepared_with_outcome(frame, ledger, fence, |visits, bytes| {
            work(
                visits + 1,
                bytes + size_of::<ConfirmedIntentAppend>() as u64,
            )
        })?;
        Ok(ConfirmedIntentAppend(PreparedIntentAppendIdentity {
            scope: writer.scope,
            tick: writer.guard.tick,
            epoch: writer.guard.epoch,
            ledger: writer.guard.ledger,
            frame_digest: writer.guard.frame_digest,
        }))
    }

    /// Bind the exact encoded original without re-reading its already paid bytes.
    // dark: #8601
    pub fn prepared_identity(
        &self,
        frame: &PreparedWalFrame,
        ledger: [u8; 32],
        work: impl FnOnce(u64, u64) -> io::Result<()>,
    ) -> io::Result<PreparedIntentAppendIdentity> {
        work(1, size_of::<PreparedIntentAppendIdentity>() as u64)?;
        let (tick, epoch) = frame.tick_epoch();
        Ok(PreparedIntentAppendIdentity {
            scope: self.writer.scope,
            tick,
            epoch,
            ledger,
            frame_digest: frame.digest(),
        })
    }
}

fn work_for_intent_endpoint(
    fence: &WalFence<'_>,
    inventory_bytes: u64,
    work: impl FnOnce(u64, u64) -> io::Result<()>,
) -> io::Result<()> {
    // The permit checks the real binding. A fenced permit also reads the
    // lease. Both paths inspect the named inventory and live file header.
    let (fence_visits, fence_bytes) = fence.binding_check_work();
    work(
        32 + fence_visits,
        fence_bytes + inventory_bytes + PREFIX_LEN,
    )
}

pub struct AnchoredWriter {
    pub(super) directory: PathBuf,
    pub(super) scope: WalScope,
    pub(super) initial_ledger: [u8; 32],
    pub(super) archive: Option<ArchiveInventoryV2>,
    pub(super) header: Header,
    pub(super) guard: Guard,
    pub(super) file: File,
    pub(super) poisoned: bool,
}
pub(super) use super::sequencer::open_regular;
pub(super) fn supported() -> io::Result<()> {
    if cfg!(any(unix, windows)) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "anchored WAL durability backend",
        ))
    }
}
#[cfg(unix)]
pub(super) use super::fence_identity::sync_directory;
pub(super) fn segment_path(directory: &Path, index: u64) -> PathBuf {
    directory.join(format!("wal_{index:020}.seg"))
}
pub(super) fn read_inventory(directory: &Path, scope: WalScope) -> io::Result<Inventory> {
    let mut file = open_regular(&directory.join("INVENTORY"), false)?;
    if file.metadata()?.len() != INVENTORY_LEN as u64 {
        return Err(invalid());
    }
    let mut bytes = [0; INVENTORY_LEN];
    file.read_exact(&mut bytes)?;
    let inventory = Inventory::decode(bytes)?;
    if inventory.scope != scope.digest {
        return Err(invalid());
    }
    Ok(inventory)
}
pub(super) fn read_prefix(
    file: &mut File,
    scope: WalScope,
    index: u64,
) -> io::Result<(Header, Guard)> {
    file.seek(SeekFrom::Start(0))?;
    let mut h = [0; HEADER_LEN];
    file.read_exact(&mut h)?;
    let header = Header::decode(h)?;
    if header.scope != scope.digest || header.index != index {
        return Err(invalid());
    }
    let mut g = [0; GUARD_LEN];
    file.read_exact(&mut g)?;
    Ok((header, Guard::decode(g, header)?))
}
enum AppendFrame<'a> {
    Legacy(&'a WalFrame),
    Prepared(&'a PreparedWalFrame),
    Qualified(&'a PreparedWalFrame, QualifiedIntentTip),
}
impl AppendFrame<'_> {
    fn tick_epoch(&self) -> (u64, u64) {
        match self {
            Self::Legacy(frame) => (frame.tick, frame.epoch),
            Self::Prepared(frame) | Self::Qualified(frame, _) => frame.tick_epoch(),
        }
    }

    fn bytes(&self) -> io::Result<Cow<'_, [u8]>> {
        match self {
            Self::Legacy(frame) => frame.encode().map(Cow::Owned),
            Self::Prepared(frame) | Self::Qualified(frame, _) => Ok(Cow::Borrowed(frame.encoded())),
        }
    }

    fn digest(&self, bytes: &[u8]) -> [u8; 32] {
        match self {
            Self::Legacy(_) => hash(&[], bytes),
            Self::Prepared(frame) | Self::Qualified(frame, _) => frame.digest(),
        }
    }
}
impl AnchoredWriter {
    /// Only for explicit new-profile bootstrap. Existing missing metadata is an
    /// error. This writer has no reopen path and cannot bypass recovery.
    pub fn create_genesis(
        directory: &Path,
        scope: WalScope,
        initial_ledger: [u8; 32],
        fence: WalFence<'_>,
    ) -> io::Result<Self> {
        Self::create_with_io(directory, scope, initial_ledger, fence, &mut |_| Ok(()))
    }
    pub(super) fn create_with_io(
        directory: &Path,
        scope: WalScope,
        initial_ledger: [u8; 32],
        fence: WalFence<'_>,
        hook: &mut dyn FnMut(u8) -> io::Result<()>,
    ) -> io::Result<Self> {
        supported()?;
        super::local_files::validate_path(directory)?;
        fence.run(|permit| {
            let parent = directory.parent().ok_or_else(invalid)?.canonicalize()?;
            if parent != permit.directory() {
                return Err(invalid());
            }
            permit.check(&parent, scope.wire, None)?;
            let directory = parent.join(directory.file_name().ok_or_else(invalid)?);
            fs::create_dir(&directory).map_err(|error| {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    io::Error::other("RecoveryRequired: existing anchored profile")
                } else {
                    error
                }
            })?;
            #[cfg(unix)]
            command_wal::sync_ancestors(&directory, sync_directory)?;
            let header = Header {
                scope: scope.digest,
                index: 1,
                previous: 0,
                previous_seal: [0; 32],
                base_tick: 0,
                base_epoch: 0,
                base_ledger: initial_ledger,
            };
            let file = Self::prepare_segment(&directory, header, hook)?;
            let wal = Self {
                directory,
                scope,
                initial_ledger,
                archive: None,
                header,
                guard: Guard::initial(header),
                file,
                poisoned: false,
            };
            wal.publish_inventory(hook)?;
            Ok(wal)
        })
    }
    fn prepare_segment(
        directory: &Path,
        header: Header,
        hook: &mut dyn FnMut(u8) -> io::Result<()>,
    ) -> io::Result<File> {
        let path = segment_path(directory, header.index);
        // New-only writer: an existing segment always needs the Reader.
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(windows)]
        super::local_files::windows::options(&mut options);
        let mut file = options.open(&path)?;
        file.write_all(&header.encode())?;
        file.write_all(&Guard::initial(header).encode(header))?;
        file.sync_all()?;
        hook(0)?;
        file.seek(SeekFrom::Start(PREFIX_LEN))?;
        Ok(file)
    }
    fn publish_inventory(&self, hook: &mut dyn FnMut(u8) -> io::Result<()>) -> io::Result<()> {
        self.publish_inventory_with("INVENTORY.tmp", hook)
    }

    pub(super) fn publish_inventory_with(
        &self,
        temporary_name: &str,
        hook: &mut dyn FnMut(u8) -> io::Result<()>,
    ) -> io::Result<()> {
        let temporary = self.directory.join(temporary_name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        if let Some(archive) = self.archive {
            file.write_all(&archive.encode())?;
        } else {
            file.write_all(
                &Inventory {
                    scope: self.scope.digest,
                    active: self.header.index,
                    header_digest: self.header.digest(),
                }
                .encode(),
            )?;
        }
        file.sync_all()?;
        hook(1)?;
        super::local_files::publish(&temporary, &self.directory.join("INVENTORY"))?;
        hook(2)?;
        super::local_files::confirm_namespace(&self.directory, &self.directory.join("INVENTORY"))?;
        hook(3)
    }

    pub(super) fn rotate(&mut self, hook: &mut dyn FnMut(u8) -> io::Result<()>) -> io::Result<()> {
        let header = Header {
            scope: self.scope.digest,
            index: self.header.index.checked_add(1).ok_or_else(invalid)?,
            previous: self.header.index,
            previous_seal: self.guard.seal(self.header),
            base_tick: self.guard.tick,
            base_epoch: self.guard.epoch,
            base_ledger: self.guard.ledger,
        };
        let file = Self::prepare_segment(&self.directory, header, hook)?;
        let old = std::mem::replace(&mut self.file, file);
        self.header = header;
        self.guard = Guard::initial(header);
        if let Some(archive) = &mut self.archive {
            archive.advance_active(header);
        }
        self.publish_inventory(hook)?;
        drop(old);
        Ok(())
    }
    pub(super) fn check_live(&mut self) -> io::Result<()> {
        let inventory = self.read_current_inventory()?;
        if inventory.active != self.header.index || inventory.header_digest != self.header.digest()
        {
            return Err(invalid());
        }
        let path = segment_path(&self.directory, self.header.index);
        super::fence_identity::same_file(&self.file, &path)?;
        let mut named = open_regular(&path, false)?;
        if read_prefix(&mut named, self.scope, self.header.index)? != (self.header, self.guard)
            || named.metadata()?.len() != self.guard.end
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn inventory_wire_len(&self) -> u64 {
        if self.archive.is_some() {
            ARCHIVE_INVENTORY_LEN as u64
        } else {
            INVENTORY_LEN as u64
        }
    }

    pub(super) fn read_current_inventory(&self) -> io::Result<Inventory> {
        if let Some(expected) = self.archive {
            let observed =
                ArchiveInventoryV2::read_named(&self.directory.join("INVENTORY"), self.scope)?;
            if observed != expected {
                return Err(invalid());
            }
            Ok(observed.writer_inventory())
        } else {
            read_inventory(&self.directory, self.scope)
        }
    }

    fn needs_rotation(&self, frame_len: usize) -> bool {
        self.guard.end + frame_len as u64 > command_wal::SEGMENT_BYTES
    }

    pub fn commit(
        &mut self,
        frame: &WalFrame,
        ledger: [u8; 32],
        fence: WalFence<'_>,
    ) -> io::Result<()> {
        self.commit_with_io(frame, ledger, fence, |file| file.sync_data(), &mut |_| {
            Ok(())
        })
    }
    /// Append the same bytes that were metered before taking the writer fence.
    // dark: #8601
    pub fn commit_prepared(
        &mut self,
        frame: PreparedWalFrame,
        ledger: [u8; 32],
        fence: WalFence<'_>,
    ) -> io::Result<()> {
        self.commit_frame_with_io(
            AppendFrame::Prepared(&frame),
            ledger,
            fence,
            |file| file.sync_data(),
            &mut |_| Ok(()),
        )
    }

    pub(super) fn commit_with_io(
        &mut self,
        frame: &WalFrame,
        ledger: [u8; 32],
        fence: WalFence<'_>,
        sync: impl FnMut(&File) -> io::Result<()>,
        hook: &mut dyn FnMut(u8) -> io::Result<()>,
    ) -> io::Result<()> {
        self.commit_frame_with_io(AppendFrame::Legacy(frame), ledger, fence, sync, hook)
    }

    fn commit_frame_with_io(
        &mut self,
        frame: AppendFrame<'_>,
        ledger: [u8; 32],
        fence: WalFence<'_>,
        mut sync: impl FnMut(&File) -> io::Result<()>,
        hook: &mut dyn FnMut(u8) -> io::Result<()>,
    ) -> io::Result<()> {
        supported()?;
        let (tick, epoch) = frame.tick_epoch();
        if self.poisoned || Some(tick) != self.guard.tick.checked_add(1) || epoch < self.guard.epoch
        {
            return Err(invalid());
        }
        let result = fence.run(|permit| {
            let parent = self.directory.parent().ok_or_else(invalid)?;
            permit.check(parent, self.scope.wire, Some(epoch))?;
            if let AppendFrame::Qualified(_, tip) = frame
                && tip.fence_epoch() != permit.maximum_epoch()
            {
                return Err(io::Error::other("StaleEpochRejected"));
            }
            let bytes = frame.bytes()?;
            if let Err(error) = self.check_live() {
                self.poisoned = true;
                return Err(error);
            }
            self.poisoned = true;
            if self.needs_rotation(bytes.len()) {
                self.rotate(hook)?;
            }
            self.file.seek(SeekFrom::Start(self.guard.end))?;
            self.file.write_all(&bytes)?;
            hook(4)?;
            let guard = Guard {
                tick,
                epoch,
                end: self.guard.end + bytes.len() as u64,
                frame_digest: frame.digest(&bytes),
                ledger,
            };
            self.file.seek(SeekFrom::Start(HEADER_LEN as u64))?;
            self.file.write_all(&guard.encode(self.header))?;
            hook(5)?;
            sync(&self.file)?;
            hook(6)?;
            self.guard = guard;
            self.poisoned = false;
            Ok(())
        });
        if result
            .as_ref()
            .is_err_and(super::owned_lock::release_unknown)
        {
            self.poisoned = true;
        }
        result
    }
    /// Check the actual live endpoint before a Host attempts CAS admission.
    /// The returned world and tick describe this writer; they do not authorize
    /// a later append, which must perform its own durable fence check.
    // dark: #8601
    pub fn qualify_intent_endpoint(
        &mut self,
        fence: WalFence<'_>,
        work: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> io::Result<([u8; 16], u64)> {
        self.inspect_intent_endpoint(fence, work, |writer, _| {
            (writer.scope.wire, writer.guard.tick)
        })
    }

    /// Qualify the exact parent ledger and active fence before constructing
    /// original WAL data. Appending still needs a fresh durable fence check.
    // dark: #8601
    pub fn qualify_intent_tip(
        &mut self,
        fence: WalFence<'_>,
        mut work: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> io::Result<QualifiedIntentTip> {
        self.inspect_intent_endpoint(
            fence,
            |visits, bytes| work(visits + 1, bytes + size_of::<QualifiedIntentTip>() as u64),
            |writer, fence_epoch| QualifiedIntentTip {
                scope: writer.scope,
                tick: writer.guard.tick,
                ledger: writer.guard.ledger,
                committed_epoch: writer.guard.epoch,
                fence_epoch,
            },
        )
    }

    /// Lend this writer to preparation after observing the actual durable tip.
    // dark: #8601
    pub fn qualify_intent_append(
        &mut self,
        fence: WalFence<'_>,
        mut work: impl FnMut(u64, u64) -> io::Result<()>,
    ) -> io::Result<QualifiedIntentAppend<'_>> {
        let tip = self.qualify_intent_tip(fence, |visits, bytes| {
            let loan_bytes =
                size_of::<QualifiedIntentAppend<'_>>() - size_of::<QualifiedIntentTip>();
            work(visits + 1, bytes + loan_bytes as u64)
        })?;
        Ok(QualifiedIntentAppend { writer: self, tip })
    }

    fn inspect_intent_endpoint<T>(
        &mut self,
        fence: WalFence<'_>,
        work: impl FnMut(u64, u64) -> io::Result<()>,
        read: impl FnOnce(&Self, Option<u64>) -> T,
    ) -> io::Result<T> {
        if self.poisoned {
            return Err(invalid());
        }
        work_for_intent_endpoint(&fence, self.inventory_wire_len(), work)?;
        let result = fence.run(|permit| {
            let parent = self.directory.parent().ok_or_else(invalid)?;
            permit.check(parent, self.scope.wire, None)?;
            let fence_epoch = permit.maximum_epoch();
            if fence_epoch.is_some_and(|epoch| self.guard.epoch > epoch) {
                return Err(invalid());
            }
            self.check_live().inspect_err(|_| self.poisoned = true)?;
            Ok(read(self, fence_epoch))
        });
        if result
            .as_ref()
            .is_err_and(super::owned_lock::release_unknown)
        {
            self.poisoned = true;
        }
        result
    }

    pub fn last_tick(&self) -> u64 {
        self.guard.tick
    }
    /// A Host that detects an irreconcilable durable/live publication endpoint
    /// must close this writer until full original recovery. This grants no reopen.
    // dark: #8601
    pub fn require_recovery(&mut self) {
        self.poisoned = true;
    }
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }
}

#[cfg(all(test, unix))]
#[path = "anchored_writer_tests.rs"]
pub(super) mod tests;

#[cfg(test)]
#[path = "windows_process_tests.rs"]
mod windows_process_tests;
