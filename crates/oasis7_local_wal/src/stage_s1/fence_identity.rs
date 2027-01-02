//! One immutable local coordination identity; no implicit legacy migration.
use super::{owned_lock::OwnedLock, sequencer::open_regular};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
const COORDINATION_ID_BYTES: usize = if cfg!(windows) { 24 } else { 8 };
const MAX_LEAF_BYTES: usize = 255;
const MAX_BINDING_RECORD_BYTES: usize = 4 + COORDINATION_ID_BYTES + 1 + 2 + MAX_LEAF_BYTES;

pub(super) fn coordinate(directory: &Path) -> io::Result<OwnedLock> {
    let create = match fs::symlink_metadata(directory.join("BINDING")) {
        Ok(_) => false,
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(error) => return Err(error),
    };
    if create {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if name != "LOCK" && !(name == "BINDING.tmp" && entry.file_type()?.is_file()) {
                return Err(invalid());
            }
        }
    }
    let path = directory.join("LOCK");
    let file = OwnedLock::acquire(open_regular(&path, create)?, true)?;
    same_file(&file, &path)?;
    Ok(file)
}
pub(super) fn same_file(held: &File, path: &Path) -> io::Result<()> {
    let named = fs::symlink_metadata(path)?;
    let held_metadata = held.metadata()?;
    if !named.is_file() || !held_metadata.is_file() {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if named.dev() != held_metadata.dev() || named.ino() != held_metadata.ino() {
            return Err(invalid());
        }
    }
    #[cfg(windows)]
    if super::local_files::windows::identity(held)?
        != super::local_files::windows::identity(&open_regular(path, false)?)?
    {
        return Err(invalid());
    }
    Ok(())
}
fn invalid() -> io::Error {
    io::Error::other("RecoveryRequired: WAL fence identity")
}
pub(super) struct Binding {
    file: File,
    path: PathBuf,
    record: Vec<u8>,
    coordination_id: [u8; COORDINATION_ID_BYTES],
}
impl Binding {
    pub fn acquire(directory: &Path, leaf: Option<&str>, coordination: &File) -> io::Result<Self> {
        let directory = directory.canonicalize()?;
        #[cfg(unix)]
        super::command_wal::sync_ancestors(&directory, sync_directory)?;
        Self::acquire_with_sync(&directory, leaf, coordination, |directory| {
            super::local_files::confirm_namespace(directory, &directory.join("BINDING"))
        })
    }
    fn acquire_with_sync(
        directory: &Path,
        leaf: Option<&str>,
        coordination: &File,
        mut sync: impl FnMut(&Path) -> io::Result<()>,
    ) -> io::Result<Self> {
        let name = leaf.unwrap_or("");
        if name.len() > MAX_LEAF_BYTES
            || leaf.is_some_and(|v| {
                v.is_empty()
                    || matches!(v, "." | ".." | "LOCK" | "BINDING" | "BINDING.tmp")
                    || v.contains(['/', '\\'])
                    || v.bytes().any(|b| b < 0x20 || b == 0x7f)
            })
        {
            return Err(invalid());
        }
        same_file(coordination, &directory.join("LOCK"))?;
        let coordination_id = coordination_identity(coordination)?;
        let mut record = if cfg!(windows) { b"O7F2" } else { b"O7F1" }.to_vec();
        record.extend_from_slice(&coordination_id);
        record.push(u8::from(leaf.is_some()));
        record.extend_from_slice(&(name.len() as u16).to_le_bytes());
        record.extend_from_slice(name.as_bytes());
        let path = directory.join("BINDING");
        match fs::symlink_metadata(&path) {
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // Old epochs did not hold LOCK. Never infer their absence or
                // migrate an existing profile merely by creating this record.
                let mut stale_temp = false;
                for entry in fs::read_dir(directory)? {
                    let entry = entry?;
                    let name = entry.file_name();
                    if name == "LOCK" {
                        if entry.metadata()?.len() != 0 {
                            return Err(invalid());
                        }
                    } else if name == "BINDING.tmp" {
                        let meta = fs::symlink_metadata(entry.path())?;
                        if !meta.is_file() || meta.len() > MAX_BINDING_RECORD_BYTES as u64 {
                            return Err(invalid());
                        }
                        stale_temp = true;
                    } else {
                        return Err(invalid());
                    }
                }
                let temporary = directory.join("BINDING.tmp");
                if stale_temp {
                    fs::remove_file(&temporary)?;
                    sync(directory)?;
                }
                struct TempCleanup<'a> {
                    path: &'a Path,
                    armed: bool,
                }
                impl Drop for TempCleanup<'_> {
                    fn drop(&mut self) {
                        if self.armed {
                            let _ = fs::remove_file(self.path);
                        }
                    }
                }
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&temporary)?;
                let mut cleanup = TempCleanup {
                    path: &temporary,
                    armed: true,
                };
                file.write_all(&record)?;
                file.sync_all()?;
                drop(file);
                super::local_files::publish(&temporary, &path)?;
                cleanup.armed = false;
                sync(directory)?;
            }
            Err(error) => return Err(error),
        }
        let binding = Self {
            file: open_regular(&path, false)?,
            path,
            record,
            coordination_id,
        };
        binding.check()?;
        // Also complete a prior publisher's uncertain directory flush.
        sync(directory)?;
        Ok(binding)
    }
    pub fn check_coordination(&self, file: &File) -> io::Result<()> {
        if coordination_identity(file)? != self.coordination_id {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn record_bytes(&self) -> u64 {
        self.record.len() as u64
    }

    pub fn check(&self) -> io::Result<()> {
        same_file(&self.file, &self.path)?;
        let mut file = open_regular(&self.path, false)?;
        if file.metadata()?.len() != self.record.len() as u64 {
            return Err(invalid());
        }
        let mut buffer = [0; MAX_BINDING_RECORD_BYTES];
        let bytes = buffer.get_mut(..self.record.len()).ok_or_else(invalid)?;
        file.read_exact(bytes)?;
        if &*bytes != self.record.as_slice() {
            return Err(invalid());
        }
        Ok(())
    }
}

pub(super) fn coordination_identity(file: &File) -> io::Result<[u8; COORDINATION_ID_BYTES]> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(file.metadata()?.ino().to_le_bytes())
    }
    #[cfg(windows)]
    {
        super::local_files::windows::identity(file)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "WAL fence identity backend",
        ))
    }
}
#[cfg(unix)]
pub(super) fn sync_directory(directory: &Path) -> io::Result<()> {
    super::command_wal::sync_directory(directory)
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::{
        command_wal::{CommandWal, WalFrame},
        sequencer::{EpochFencedSequencer, LocalFlockSequencer},
    };
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fn root() -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "o7-binding-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&p).unwrap();
        p
    }
    fn frame(tick: u64) -> WalFrame {
        WalFrame {
            epoch: 1,
            tick,
            payload: vec![1],
        }
    }
    #[test]
    fn different_modes_and_epoch_leaves_never_create_a_second_writer() {
        let path = root();
        let local = LocalFlockSequencer::acquire(&path).unwrap();
        let mut wal = CommandWal::create(&path, 1, 0).unwrap();
        let contention =
            EpochFencedSequencer::acquire(&path.join("LEASE"), [1; 16], 0, 10)
                .err()
                .unwrap();
        assert_eq!(contention.kind(), io::ErrorKind::Other);
        assert!(matches!(
            contention
                .get_ref()
                .and_then(|err| err.downcast_ref::<std::fs::TryLockError>()),
            Some(std::fs::TryLockError::WouldBlock)
        ));
        local.commit(&mut wal, &frame(1)).unwrap();
        drop(local);
        assert!(
            EpochFencedSequencer::acquire(&path.join("LEASE"), [1; 16], 0, 10)
                .err()
                .unwrap()
                .to_string()
                .contains("RecoveryRequired: WAL fence identity")
        );
        assert!(!path.join("LEASE").exists());
        LocalFlockSequencer::acquire(&path)
            .unwrap()
            .commit(&mut wal, &frame(2))
            .unwrap();
        fs::remove_dir_all(path).unwrap();
        for replace in [false, true] {
            let path = root();
            let local = LocalFlockSequencer::acquire(&path).unwrap();
            let mut wal = CommandWal::create(&path, 1, 0).unwrap();
            fs::rename(path.join("LOCK"), path.join("old-lock")).unwrap();
            if replace {
                fs::write(path.join("LOCK"), []).unwrap();
            }
            let acquire_err = LocalFlockSequencer::acquire(&path).err().unwrap();
            let commit_err = local.commit(&mut wal, &frame(1)).unwrap_err();
            if replace {
                assert!(
                    acquire_err
                        .to_string()
                        .contains("RecoveryRequired: WAL fence identity"),
                    "{acquire_err}"
                );
                assert!(commit_err.to_string().contains("WAL fence"), "{commit_err}");
            } else {
                assert_eq!(acquire_err.kind(), io::ErrorKind::NotFound);
                assert_eq!(commit_err.kind(), io::ErrorKind::NotFound);
            }
            assert_eq!(
                fs::metadata(path.join("wal_00000000000000000001.seg"))
                    .unwrap()
                    .len(),
                0
            );
            if !replace {
                assert!(!path.join("LOCK").exists());
            }
            fs::remove_dir_all(path).unwrap();
        }
        let path = root();
        let epoch = EpochFencedSequencer::acquire(&path.join("LEASE_A"), [1; 16], 0, 10).unwrap();
        let mut wal = CommandWal::create(&path, 1, 0).unwrap();
        assert!(
            EpochFencedSequencer::acquire(&path.join("LEASE_B"), [1; 16], 0, 10)
                .err()
                .unwrap()
                .to_string()
                .contains("RecoveryRequired: WAL fence identity")
        );
        assert!(
            LocalFlockSequencer::acquire(&path)
                .err()
                .unwrap()
                .to_string()
                .contains("RecoveryRequired: WAL fence identity")
        );
        epoch.commit(&mut wal, &frame(1), 1).unwrap();
        let mut saw = false;
        epoch
            .commit_with_sync(&mut wal, &frame(2), 1, |file| {
                saw = true;
                let local_err = LocalFlockSequencer::acquire(&path).err().unwrap();
                assert_eq!(local_err.kind(), io::ErrorKind::Other);
                assert!(matches!(
                    local_err
                        .get_ref()
                        .and_then(|err| err.downcast_ref::<std::fs::TryLockError>()),
                    Some(std::fs::TryLockError::WouldBlock)
                ));
                let coord_err = coordinate(&path).err().unwrap();
                assert_eq!(coord_err.kind(), io::ErrorKind::Other);
                assert!(matches!(
                    coord_err
                        .get_ref()
                        .and_then(|err| err.downcast_ref::<std::fs::TryLockError>()),
                    Some(std::fs::TryLockError::WouldBlock)
                ));
                file.sync_data()
            })
            .unwrap();
        assert!(saw);
        assert!(!path.join("LEASE_B").exists());
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn missing_corrupt_replaced_and_legacy_bindings_do_not_heal() {
        for damage in 0..7 {
            let path = root();
            let _first =
                EpochFencedSequencer::acquire(&path.join("LEASE"), [1; 16], 0, 10).unwrap();
            let epoch =
                EpochFencedSequencer::acquire(&path.join("LEASE"), [1; 16], 11, 20).unwrap();
            let mut wal = CommandWal::create(&path, 1, 0).unwrap();
            let mut committed = frame(1);
            committed.epoch = epoch.lease().active_epoch;
            epoch.commit(&mut wal, &committed, 12).unwrap();
            let wal_path = path.join("wal_00000000000000000001.seg");
            let original = fs::read(&wal_path).unwrap();
            let binding = path.join("BINDING");
            match damage {
                0 => fs::remove_file(&binding).unwrap(),
                1 => fs::write(&binding, b"bad").unwrap(),
                2 => {
                    fs::rename(&binding, path.join("saved")).unwrap();
                    fs::copy(path.join("saved"), &binding).unwrap();
                }
                3 => {
                    fs::remove_file(&binding).unwrap();
                    std::os::unix::fs::symlink(path.join("LEASE"), &binding).unwrap();
                }
                4 => fs::remove_file(path.join("LEASE")).unwrap(),
                5 => fs::write(path.join("LEASE"), []).unwrap(),
                _ => {
                    let mut lease = fs::read(path.join("LEASE")).unwrap();
                    lease[16..24].fill(0);
                    fs::write(path.join("LEASE"), lease).unwrap();
                }
            }
            let damaged_lease = fs::read(path.join("LEASE")).ok();
            committed.tick = 2;
            let commit_err = epoch.commit(&mut wal, &committed, 12).unwrap_err();
            assert!(
                matches!(
                    commit_err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::Other
                ),
                "unexpected commit error for damage={damage}: {commit_err:?}"
            );
            if damage != 2 {
                let reacquire_err =
                    EpochFencedSequencer::acquire(&path.join("LEASE"), [1; 16], 21, 30)
                        .err()
                        .unwrap();
                assert!(
                    matches!(
                        reacquire_err.kind(),
                        io::ErrorKind::NotFound
                            | io::ErrorKind::Other
                            | io::ErrorKind::InvalidInput
                    ),
                    "unexpected reacquire error for damage={damage}: {reacquire_err:?}"
                );
            }
            assert_eq!(fs::read(path.join("LEASE")).ok(), damaged_lease);
            assert_eq!(fs::read(&wal_path).unwrap(), original);
            fs::remove_dir_all(path).unwrap();
        }
        let path = root();
        fs::write(path.join("wal_00000000000000000001.seg"), b"old").unwrap();
        assert!(
            LocalFlockSequencer::acquire(&path)
                .err()
                .unwrap()
                .to_string()
                .contains("RecoveryRequired: WAL fence identity")
        );
        assert!(!path.join("BINDING").exists());
        assert!(!path.join("LOCK").exists());
        assert_eq!(
            fs::read(path.join("wal_00000000000000000001.seg")).unwrap(),
            b"old"
        );
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn failed_binding_directory_sync_never_publishes_a_sequencer() {
        let path = root();
        let _lock = coordinate(&path).unwrap();
        assert!(
            Binding::acquire_with_sync(&path, None, &_lock, |_| Err(io::Error::other(
                "injected directory sync"
            )))
            .err()
            .unwrap()
            .to_string()
            .contains("injected directory sync")
        );
        // Complete the uncertain prior rename under the same coordination lock.
        let binding = Binding::acquire(&path, None, &_lock).unwrap();
        binding.check().unwrap();
        use std::os::unix::fs::MetadataExt;
        let bytes = fs::read(path.join("BINDING")).unwrap();
        assert_eq!(bytes.len(), 15);
        assert_eq!(
            &bytes[4..12],
            &_lock.metadata().unwrap().ino().to_le_bytes()
        );
        assert!(
            Binding::acquire(&path, Some("LEASE"), &_lock)
                .err()
                .unwrap()
                .to_string()
                .contains("RecoveryRequired: WAL fence identity")
        );
        fs::remove_dir_all(path).unwrap();
    }
    #[test]
    fn orphaned_regular_binding_tmp_on_fresh_lock_directory_recovers_cleanly() {
        let path = root();
        fs::write(path.join("BINDING.tmp"), b"partial").unwrap();
        let lock = coordinate(&path).unwrap();
        let binding = Binding::acquire(&path, None, &lock).unwrap();
        binding.check().unwrap();
        assert!(!path.join("BINDING.tmp").exists());
        assert!(path.join("BINDING").is_file());
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn acquire_rejects_traversal_separators_and_control_bytes_in_leaf() {
        let path = root();
        let lock = coordinate(&path).unwrap();
        for bad in [".", "..", "a/b", "a\\b", "LEASE\0", "LEASE\n", "LEASE\x7f"] {
            assert!(
                Binding::acquire(&path, Some(bad), &lock)
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("RecoveryRequired: WAL fence identity"),
                "expected {bad:?} to be rejected"
            );
            assert!(!path.join("BINDING").exists());
        }
        fs::remove_dir_all(path).unwrap();
    }
}
