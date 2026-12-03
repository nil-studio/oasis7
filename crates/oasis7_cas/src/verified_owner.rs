//! Local scope coordination; the immutable binding is not asset authority.
use super::*;
use std::{
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
};

pub(super) struct Owner {
    file: File,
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
impl Owner {
    pub(super) fn acquire(path: PathBuf, world: [u8; 16], create: bool) -> Result<Self> {
        let binding_path = path.with_extension("binding");
        if create {
            match std::fs::symlink_metadata(&binding_path) {
                Ok(_) => return Err(Error::RecoveryRequired),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(storage(error)),
            }
        }
        let file = open(&path, create, true)?;
        file.try_lock().map_err(|_| Error::Backpressure)?;
        let record = binding_record(&world, &named(&file, &path, 0)?);
        if create {
            file.sync_all().map_err(storage)?;
            lease_store::sync_parent(&path)?;
        }
        let mut binding = open(&binding_path, create, create)?;
        if create {
            binding.write_all(&record).map_err(storage)?;
            binding.sync_all().map_err(storage)?;
            lease_store::sync_parent(&binding_path)?;
        }
        let owner = Self {
            file,
            binding,
            path,
            binding_path,
            world,
        };
        owner.check()?;
        Ok(owner)
    }
    pub(super) fn check(&self) -> Result<()> {
        let expected = binding_record(&self.world, &named(&self.file, &self.path, 0)?);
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
