//! Local scope coordination; the immutable binding is not asset authority.
use super::*;
use std::{
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
};

// A scope owns the kernel lock, not every descriptor inherited by a
// concurrent fork. Release explicitly on the acquiring process's last drop.
struct OwnerLock {
    file: File,
    process: u32,
}
impl OwnerLock {
    fn acquire(file: File) -> Result<Self> {
        file.try_lock().map_err(|_| Error::Backpressure)?;
        Ok(Self {
            file,
            process: std::process::id(),
        })
    }

    fn check_process(&self) -> Result<()> {
        if self.process != std::process::id() {
            return Err(Error::RecoveryRequired);
        }
        Ok(())
    }
}
impl Drop for OwnerLock {
    fn drop(&mut self) {
        // A fork child's cleanup cannot release the parent's shared lock.
        if self.process == std::process::id() {
            let _ = self.file.unlock();
        }
    }
}

pub(super) struct Owner {
    lock: OwnerLock,
    binding: File,
    path: PathBuf,
    binding_path: PathBuf,
    world: [u8; 16],
}
pub(super) fn open(path: &Path, create: bool, write: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(write);
    if create {
        options.create_new(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        crate::windows_local::validate_path(path).map_err(storage)?;
        crate::windows_local::options(&mut options);
    }
    options.open(path).map_err(|error| {
        if matches!(
            error.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::AlreadyExists
        ) {
            Error::RecoveryRequired
        } else {
            storage(error)
        }
    })
}
pub(super) fn identity(file: &File) -> Result<Vec<u8>> {
    let metadata = file.metadata().map_err(storage)?;
    if !metadata.is_file() {
        return Err(Error::RecoveryRequired);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.is_file() && metadata.nlink() == 1 {
            let mut id = metadata.dev().to_le_bytes().to_vec();
            id.extend_from_slice(&metadata.ino().to_le_bytes());
            return Ok(id);
        }
    }
    #[cfg(windows)]
    {
        crate::windows_local::one_link(file).map_err(storage)?;
        crate::windows_local::identity(file).map_err(storage)
    }
    #[cfg(not(windows))]
    {
        Err(Error::RecoveryRequired)
    }
}
fn named(file: &File, path: &Path, length: u64) -> Result<Vec<u8>> {
    let held = file.metadata().map_err(storage)?;
    let current = open(path, false, false)?;
    let id = identity(file)?;
    if held.len() != length
        || current.metadata().map_err(storage)?.len() != length
        || identity(&current)? != id
    {
        return Err(Error::RecoveryRequired);
    }
    Ok(id)
}
pub(super) struct LeaseCheckWork {
    pub(super) visits: u64,
    pub(super) bytes: u64,
    pub(super) temporary: usize,
}

impl Owner {
    pub(super) fn world(&self) -> [u8; 16] {
        self.world
    }

    pub(super) fn lease_path_bytes(&self) -> Result<usize> {
        self.path
            .as_os_str()
            .len()
            .checked_add(self.binding_path.as_os_str().len())
            .ok_or(Error::Backpressure)
    }

    pub(super) fn lease_check_work(&self, path_bytes: usize) -> Result<LeaseCheckWork> {
        // Two named identities are qualified both by held descriptor and by
        // the current name. They use at most 24 bytes each, with a bounded
        // 44-byte binding and its one-byte EOF proof.
        let identities = 4 * 24_usize;
        let record = 44;
        // Windows additionally queries link count, file ID and handle metadata
        // on both sides of each named identity comparison.
        let mut visits = if cfg!(windows) { 40_u64 } else { 20_u64 };
        let mut bytes = (identities + 2 * record + 1) as u64;
        let mut temporary = identities + record;
        if cfg!(windows) {
            // Native path validation walks each prefix and forms one uppercase
            // component at a time. Bound cumulative prefix comparisons and
            // fund the transient PathBuf, case copy and Windows name buffer.
            for path in [&self.path, &self.binding_path] {
                let components = path.components().count();
                visits = visits
                    .checked_add((components as u64).saturating_mul(2))
                    .ok_or(Error::Backpressure)?;
                let prefix_bytes = components
                    .checked_mul(path.as_os_str().len())
                    .ok_or(Error::Backpressure)?;
                bytes = bytes
                    .checked_add(prefix_bytes as u64)
                    .ok_or(Error::Backpressure)?;
            }
            temporary = temporary
                .checked_add(path_bytes.checked_mul(8).ok_or(Error::Backpressure)?)
                .ok_or(Error::Backpressure)?;
        } else {
            // Native open may need its own terminated path buffer.
            temporary = temporary
                .checked_add(path_bytes)
                .and_then(|bytes| bytes.checked_add(2))
                .ok_or(Error::Backpressure)?;
        }
        Ok(LeaseCheckWork {
            visits,
            bytes,
            temporary,
        })
    }

    pub(super) fn acquire(path: PathBuf, world: [u8; 16], create: bool) -> Result<Self> {
        let binding_path = path.with_extension("binding");
        if create {
            match std::fs::symlink_metadata(&binding_path) {
                Ok(_) => return Err(Error::RecoveryRequired),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(storage(error)),
            }
        }
        let lock = OwnerLock::acquire(open(&path, create, true)?)?;
        let record = binding_record(&world, &named(&lock.file, &path, 0)?);
        if create {
            lock.file.sync_all().map_err(storage)?;
            lease_store::sync_parent(&path)?;
        }
        let mut binding = open(&binding_path, create, create)?;
        if create {
            binding.write_all(&record).map_err(storage)?;
            binding.sync_all().map_err(storage)?;
            lease_store::sync_parent(&binding_path)?;
        }
        let owner = Self {
            lock,
            binding,
            path,
            binding_path,
            world,
        };
        owner.check()?;
        Ok(owner)
    }
    pub(super) fn check(&self) -> Result<()> {
        self.lock.check_process()?;
        let expected = binding_record(&self.world, &named(&self.lock.file, &self.path, 0)?);
        named(&self.binding, &self.binding_path, expected.len() as u64)?;
        let mut reader = &self.binding;
        reader.rewind().map_err(storage)?;
        let mut buffer = [0; 44];
        let record = &mut buffer[..expected.len()];
        reader.read_exact(record).map_err(storage)?;
        let mut tail = [0];
        if reader.read(&mut tail).map_err(storage)? != 0 || record != expected.as_slice() {
            return Err(Error::RecoveryRequired);
        }
        Ok(())
    }
}

fn binding_record(world: &[u8; 16], identity: &[u8]) -> Vec<u8> {
    let (magic, id): (&[u8], &[u8]) = if cfg!(windows) {
        (b"O7C2", identity)
    } else {
        (b"O7C1", &identity[8..])
    };
    [magic, world.as_slice(), id].concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verified_retention::tests::{Fixture, WORLD};

    #[test]
    fn owner_drop_releases_lock_even_with_inherited_descriptor() {
        let mut f = Fixture::new();
        // Both the live owner and a recovery attempt can afford their
        // complete reservations, so rejection is from the real owner lock.
        f.budget = MemoryBudget::new(32 << 20, 0).unwrap();
        let scope = f.create().unwrap();
        f.publish(&scope, 0);
        let lock = &scope.core._owner.lock;
        let inherited = lock.file.try_clone().unwrap();
        let child = OwnerLock {
            file: inherited.try_clone().unwrap(),
            process: 0,
        };
        assert_eq!(child.check_process(), Err(Error::RecoveryRequired));
        drop(child);
        let recover = || {
            VerifiedAssetScope::recover(
                f.store.clone(),
                &f.budget,
                WORLD,
                Some(Recovery {
                    checkpoint: RetentionCheckpoint {
                        commit_tick: 1,
                        root_digest: [1; 32],
                    },
                    references: [],
                }),
                1,
            )
        };
        assert!(matches!(recover(), Err(Error::Backpressure)));
        assert_eq!(f.budget.used(), INDEX_BYTES);
        drop(scope);
        assert_eq!(f.budget.used(), 0);
        // A duplicate descriptor models a concurrent fork prior to exec.
        // It stays open across real recovery; no retry or timeout is needed.
        let recovered = recover().unwrap();
        assert_eq!(recovered.lock().unwrap().entries.len(), 1);
        assert!(matches!(recover(), Err(Error::Backpressure)));
        f.alive();
        drop(inherited);
        drop(recovered);
        assert_eq!(f.budget.used(), 0);
    }
}
