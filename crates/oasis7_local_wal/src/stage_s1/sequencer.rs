//! Single-writer guards. The local lock is held through recovery and all writes.
#[cfg(all(test, unix))]
#[path = "lock_release_tests.rs"]
mod lock_release_tests;
use super::fence_identity::{Binding, coordinate};
use super::owned_lock::{OwnedLock, release_unknown};
use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};
pub(super) fn open_regular(path: &Path, create: bool) -> io::Result<File> {
    super::local_files::validate_path(path)?;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(create)
        .truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    super::local_files::windows::options(&mut options);
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("invalid fence file"));
    }
    #[cfg(windows)]
    super::local_files::windows::identity(&file)?;
    Ok(file)
}
/// Owns the lock file without exposing an unlockable raw handle.
/// ```compile_fail
/// # use oasis7_runtime::stage_s1::sequencer::LocalFlockSequencer;
/// fn unlock(lock: &LocalFlockSequencer) { lock.lock_file().unlock().unwrap(); }
/// ```
pub struct LocalFlockSequencer {
    lock: OwnedLock,
    binding: Binding,
    directory: std::path::PathBuf,
}
impl LocalFlockSequencer {
    pub fn acquire(directory: &Path) -> io::Result<Self> {
        super::local_files::validate_path(directory)?;
        std::fs::create_dir_all(directory)?;
        let directory = directory.canonicalize()?;
        let lock = coordinate(&directory)?;
        let binding = Binding::acquire(&directory, None, &lock)?;
        Ok(Self {
            lock,
            binding,
            directory,
        })
    }
    pub(super) fn binding_record_bytes(&self) -> u64 {
        self.binding.record_bytes()
    }

    pub(super) fn wal_permit(&self) -> WalWritePermit<'_> {
        WalWritePermit {
            file: &self.lock,
            binding: &self.binding,
            coordination: None,
            path: self.directory.join("LOCK"),
            directory: self.directory.clone(),
            lease: None,
        }
    }
    pub fn commit(
        &self,
        wal: &mut super::command_wal::CommandWal,
        frame: &super::command_wal::WalFrame,
    ) -> io::Result<()> {
        self.wal_permit().check(wal.directory(), [0; 16], None)?;
        wal.commit(frame)
    }
}
/// Borrowed evidence that the actual local/lease lock outlives WAL sync.
pub(super) struct WalWritePermit<'a> {
    file: &'a File,
    binding: &'a Binding,
    coordination: Option<&'a File>,
    path: std::path::PathBuf,
    directory: std::path::PathBuf,
    lease: Option<EpochLease>,
}
impl WalWritePermit<'_> {
    pub fn maximum_epoch(&self) -> Option<u64> {
        self.lease.map(|value| value.active_epoch)
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }
    pub fn check(&self, directory: &Path, wire: [u8; 16], epoch: Option<u64>) -> io::Result<()> {
        self.binding.check()?;
        self.binding
            .check_coordination(self.coordination.unwrap_or(self.file))?;
        if let Some(coordination) = self.coordination {
            super::fence_identity::same_file(coordination, &self.directory.join("LOCK"))?;
        }
        let canonical = directory.canonicalize()?;
        if canonical != self.directory {
            return Err(io::Error::other("WAL fence directory mismatch"));
        }
        let named = std::fs::symlink_metadata(&self.path)?;
        let held = self.file.metadata()?;
        if !named.is_file() || !held.is_file() {
            return Err(io::Error::other("WAL fence identity"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if named.dev() != held.dev() || named.ino() != held.ino() {
                return Err(io::Error::other("WAL fence replaced"));
            }
        }
        #[cfg(windows)]
        super::fence_identity::same_file(self.file, &self.path)?;
        if let Some(lease) = self.lease
            && (lease.world_id != wire || epoch.is_some_and(|value| value != lease.active_epoch))
        {
            return Err(io::Error::other("StaleEpochRejected"));
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EpochLease {
    pub world_id: [u8; 16],
    pub active_epoch: u64,
    pub lease_deadline_ms: u64,
}
impl EpochLease {
    pub fn encode(self) -> [u8; 32] {
        let mut b = [0; 32];
        b[..16].copy_from_slice(&self.world_id);
        b[16..24].copy_from_slice(&self.active_epoch.to_le_bytes());
        b[24..].copy_from_slice(&self.lease_deadline_ms.to_le_bytes());
        b
    }
    pub fn decode(b: [u8; 32]) -> Self {
        Self {
            world_id: b[..16].try_into().unwrap(),
            active_epoch: u64::from_le_bytes(b[16..24].try_into().unwrap()),
            lease_deadline_ms: u64::from_le_bytes(b[24..].try_into().unwrap()),
        }
    }
}
/// Shared-volume lease adapter: the same OS lock covers lease inspection and WAL sync.
/// Deploy only on storage that provides coherent cross-host locking and durable writes.
pub struct EpochFencedSequencer {
    identity: File,
    binding: Binding,
    lease_path: std::path::PathBuf,
    lease: EpochLease,
}
impl EpochFencedSequencer {
    pub fn acquire(
        path: &Path,
        world_id: [u8; 16],
        now_ms: u64,
        deadline_ms: u64,
    ) -> io::Result<Self> {
        use std::io::{Read, Seek, SeekFrom, Write};
        super::local_files::validate_path(path)?;
        if deadline_ms <= now_ms {
            return Err(io::Error::other("invalid lease deadline"));
        }
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("lease directory"))?
            .canonicalize()?;
        let mut coordination = coordinate(&parent)?;
        let new_profile = match std::fs::symlink_metadata(parent.join("BINDING")) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(io::Error::other("RecoveryRequired: WAL fence identity"));
            }
            Ok(_) => false,
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Err(error) => return Err(error),
        };
        let leaf = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or_else(|| io::Error::other("lease filename"))?;
        let binding = Binding::acquire(&parent, Some(leaf), &coordination)?;
        let path = parent.join(leaf);
        let file = OwnedLock::acquire(open_regular(&path, new_profile)?, false)?;
        let mut stream = &*file;
        let len = file.metadata()?.len();
        let epoch = if len == 0 && new_profile {
            1
        } else {
            if len != 32 {
                return Err(io::Error::other("corrupt lease"));
            }
            let mut bytes = [0; 32];
            stream.read_exact(&mut bytes)?;
            let current = EpochLease::decode(bytes);
            if current.active_epoch == 0 {
                return Err(io::Error::other("corrupt zero epoch"));
            }
            if current.world_id != world_id || now_ms <= current.lease_deadline_ms {
                return Err(io::Error::other("lease active or world mismatch"));
            }
            current
                .active_epoch
                .checked_add(1)
                .ok_or_else(|| io::Error::other("epoch exhausted"))?
        };
        let lease = EpochLease {
            world_id,
            active_epoch: epoch,
            lease_deadline_ms: deadline_ms,
        };
        stream.seek(SeekFrom::Start(0))?;
        stream.write_all(&lease.encode())?;
        file.sync_data()?;
        if let Some(parent) = path.parent() {
            super::local_files::confirm_namespace(parent, &path)?;
        }
        let identity = file.into_unlocked()?;
        coordination.release()?;
        Ok(Self {
            identity,
            binding,
            lease_path: path,
            lease,
        })
    }
    pub(super) fn binding_record_bytes(&self) -> u64 {
        self.binding.record_bytes()
    }

    pub fn lease(&self) -> EpochLease {
        self.lease
    }
    pub fn commit(
        &self,
        wal: &mut super::command_wal::CommandWal,
        frame: &super::command_wal::WalFrame,
        now_ms: u64,
    ) -> io::Result<()> {
        self.commit_with_sync(wal, frame, now_ms, |file| file.sync_data())
    }
    pub(super) fn commit_with_sync(
        &self,
        wal: &mut super::command_wal::CommandWal,
        frame: &super::command_wal::WalFrame,
        now_ms: u64,
        sync: impl FnMut(&File) -> io::Result<()>,
    ) -> io::Result<()> {
        let result = self.with_wal_write(now_ms, |permit| {
            permit.check(wal.directory(), self.lease.world_id, Some(frame.epoch))?;
            wal.commit_with_sync(frame, sync)
        });
        if result.as_ref().is_err_and(release_unknown) {
            wal.require_recovery();
        }
        result
    }
    pub(super) fn with_wal_write<T>(
        &self,
        now_ms: u64,
        action: impl FnOnce(WalWritePermit<'_>) -> io::Result<T>,
    ) -> io::Result<T> {
        use std::io::Read;
        let parent = self
            .lease_path
            .parent()
            .ok_or_else(|| io::Error::other("lease directory"))?;
        let mut _coordination = coordinate(parent)?;
        self.binding.check_coordination(&_coordination)?;
        self.binding.check()?;
        let mut file = OwnedLock::acquire(open_regular(&self.lease_path, false)?, false)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let expected = self.identity.metadata()?;
            let actual = file.metadata()?;
            if actual.dev() != expected.dev() || actual.ino() != expected.ino() {
                return Err(io::Error::other("WAL lease replaced"));
            }
        }
        #[cfg(windows)]
        if super::local_files::windows::identity(&self.identity)?
            != super::local_files::windows::identity(&file)?
        {
            return Err(io::Error::other("WAL lease replaced"));
        }
        #[cfg(not(any(unix, windows)))]
        let _ = &self.identity;
        if file.metadata()?.len() != 32 || !file.metadata()?.is_file() {
            return Err(io::Error::other("corrupt lease"));
        }
        let mut bytes = [0; 32];
        (&*file).read_exact(&mut bytes)?;
        let current = EpochLease::decode(bytes);
        if current != self.lease || now_ms > current.lease_deadline_ms {
            return Err(io::Error::other("StaleEpochRejected"));
        }
        let parent = self
            .lease_path
            .parent()
            .ok_or_else(|| io::Error::other("lease directory"))?;
        let result = action(WalWritePermit {
            file: &file,
            binding: &self.binding,
            coordination: Some(&_coordination),
            path: self.lease_path.clone(),
            directory: parent.canonicalize()?,
            lease: Some(current),
        });
        // Both releases are attempted even if the first has an unknown result.
        let lease_release = file.release();
        let coordination_release = _coordination.release();
        lease_release?;
        coordination_release?;
        result
    }
}

#[cfg(all(test, unix))]
mod dangling_binding_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn acquire_rejects_dangling_binding_symlink_without_creating_lease() {
        let dir = std::env::temp_dir().join(format!(
            "o7-wal-seq-dangling-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        symlink(dir.join("missing_binding"), dir.join("BINDING")).unwrap();
        let lease_path = dir.join("LEASE");
        assert!(EpochFencedSequencer::acquire(&lease_path, [7; 16], 0, 100).is_err());
        assert!(!lease_path.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
