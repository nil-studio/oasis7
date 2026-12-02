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
fn open(path: &Path, create: bool, write: bool) -> Result<File> {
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
fn identity(metadata: &std::fs::Metadata) -> Result<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.is_file() && metadata.nlink() == 1 {
            return Ok((metadata.dev(), metadata.ino()));
        }
    }
    #[cfg(not(unix))]
    let _ = metadata;
    Err(Error::RecoveryRequired)
}
fn named(file: &File, path: &Path, length: u64) -> Result<(u64, u64)> {
    let held = file.metadata().map_err(storage)?;
    let current = std::fs::symlink_metadata(path).map_err(|_| Error::RecoveryRequired)?;
    let id = identity(&held)?;
    if held.len() != length || current.len() != length || identity(&current)? != id {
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
        let inode = named(&file, &path, 0)?.1;
        if create {
            file.sync_all().map_err(storage)?;
            lease_store::sync_parent(&path)?;
        }
        let mut binding = open(&binding_path, create, create)?;
        if create {
            let mut record = [0; 28];
            record[..4].copy_from_slice(b"O7C1");
            record[4..20].copy_from_slice(&world);
            record[20..].copy_from_slice(&inode.to_le_bytes());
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
        let inode = named(&self.file, &self.path, 0)?.1;
        named(&self.binding, &self.binding_path, 28)?;
        let mut reader = &self.binding;
        reader.rewind().map_err(storage)?;
        let mut record = [0; 28];
        reader.read_exact(&mut record).map_err(storage)?;
        let mut tail = [0];
        if reader.read(&mut tail).map_err(storage)? != 0
            || record[..4] != *b"O7C1"
            || record[4..20] != self.world
            || record[20..] != inode.to_le_bytes()
        {
            return Err(Error::RecoveryRequired);
        }
        Ok(())
    }
}
