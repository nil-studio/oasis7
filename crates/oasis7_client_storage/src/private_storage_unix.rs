//! Existing Unix private filesystem driver; payloads and authorization remain with callers.
use super::{encode_record, io_error, random, validate_record_name, verify_key};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{
    Dir, DirBuilder, DirBuilderExt, MetadataExt, OpenOptions, OpenOptionsExt, PermissionsExt,
};
use std::{
    io::{Read, Write},
    path::{Component, Path},
};

pub(super) fn sync(dir: &Dir) -> Result<(), String> {
    // cap-std directory handles are O_PATH on Linux, which cannot fsync.
    // Reopen the held directory itself, without resolving an ambient path,
    // as a readable directory descriptor. Setting only the custom DIRECTORY
    // flag avoids cap-primitives' dir_required -> O_PATH optimization.
    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .custom_flags(libc::O_DIRECTORY);
    dir.open_with(".", &options)
        .map_err(io_error)?
        .sync_all()
        .map_err(io_error)
}

fn private_file(metadata: &cap_std::fs::Metadata) -> Result<(), String> {
    if !metadata.is_file()
        || metadata.permissions().mode() & 0o7777 != 0o600
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.nlink() != 1
    {
        return Err("private goal file permissions or type invalid".into());
    }
    Ok(())
}

pub fn private_directory(dir: &Dir) -> Result<(), String> {
    let metadata = dir.dir_metadata().map_err(io_error)?;
    if metadata.permissions().mode() & 0o7777 != 0o700
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err("private goal directory must be owned by operator with mode 0700".into());
    }
    Ok(())
}

pub fn open_root(root: &Path) -> Result<Dir, String> {
    if !root.is_absolute() {
        return Err("private goal root must be an absolute operator-private path".into());
    }
    let components = root.components().collect::<Vec<_>>();
    if components.len() < 2
        || components
            .iter()
            .skip(1)
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("invalid private goal root path".into());
    }
    let mut parent = Dir::open_ambient_dir("/", cap_std::ambient_authority()).map_err(io_error)?;
    for component in &components[1..components.len() - 1] {
        parent = parent
            .open_dir_nofollow(component.as_os_str())
            .map_err(io_error)?;
    }
    let name = components
        .last()
        .expect("root has final component")
        .as_os_str();
    let mut builder = DirBuilder::new();
    builder.mode(0o700);
    match parent.create_dir_with(name, &builder) {
        Ok(()) => sync(&parent)?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(io_error(e)),
    }
    let directory = parent.open_dir_nofollow(name).map_err(io_error)?;
    private_directory(&directory)?;
    sync(&directory)?;
    Ok(directory)
}

pub fn read_private(dir: &Dir, name: &str, limit: usize) -> Result<Vec<u8>, String> {
    validate_record_name(name)?;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .custom_flags(libc::O_NONBLOCK);
    let file = dir.open_with(name, &options).map_err(io_error)?;
    let metadata = file.metadata().map_err(io_error)?;
    private_file(&metadata)?;
    if metadata.len() > limit as u64 {
        return Err("private goal file exceeds byte limit".into());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() > limit {
        return Err("private goal file exceeds byte limit".into());
    }
    Ok(bytes)
}

// Shared durable, immutable publication. A collision never replaces the winner.
pub fn publish_immutable(dir: &Dir, name: &str, bytes: &[u8]) -> Result<bool, String> {
    validate_record_name(name)?;
    for _ in 0..8 {
        let temp = format!(".{}.tmp", hex::encode(random::<32>()?));
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .mode(0o600)
            .follow(FollowSymlinks::No);
        let mut file = match dir.open_with(&temp, &options) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io_error(e)),
        };
        if let Err(error) = file
            .metadata()
            .map_err(io_error)
            .and_then(|metadata| private_file(&metadata))
        {
            let _ = dir.remove_file(&temp);
            return Err(error);
        }
        let publication = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            dir.hard_link(&temp, dir, name)
        })();
        let cleanup = dir.remove_file(&temp);
        match publication {
            Ok(()) => {
                cleanup.map_err(io_error)?;
                sync(dir)?;
                return Ok(true);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                cleanup.map_err(io_error)?;
                sync(dir)?;
                return Ok(false);
            }
            Err(e) => {
                let _ = cleanup;
                return Err(io_error(e));
            }
        }
    }
    Err("private goal temporary collision retry budget exhausted".into())
}

/// Lock a private regular file relative to the held directory. The returned
/// handle must remain alive through the complete local read-modify-write.
pub fn lock_record(dir: &Dir, key: &[u8; 32], name: &str) -> Result<(std::fs::File, bool), String> {
    validate_record_name(name)?;
    private_directory(dir)?;
    verify_key(dir, key)?;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .follow(FollowSymlinks::No)
        .custom_flags(libc::O_NONBLOCK);
    let (file, created) = match dir.open_with(name, &options) {
        Ok(file) => (file, true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let mut existing = OpenOptions::new();
            existing
                .read(true)
                .write(true)
                .follow(FollowSymlinks::No)
                .custom_flags(libc::O_NONBLOCK);
            (dir.open_with(name, &existing).map_err(io_error)?, false)
        }
        Err(error) => return Err(io_error(error)),
    };
    private_file(&file.metadata().map_err(io_error)?)?;
    let file = file.into_std();
    file.lock().map_err(io_error)?;
    sync(dir)?;
    Ok((file, created))
}

/// Atomic encrypted replacement for executor-local counters. Callers must
/// hold lock_record for this namespace; immutable operation records use publish.
pub fn replace_bounded_record(
    dir: &Dir,
    key: &[u8; 32],
    name: &str,
    magic: &[u8; 8],
    aad: &[u8],
    plaintext: &[u8],
    maximum: usize,
) -> Result<(), String> {
    validate_record_name(name)?;
    private_directory(dir)?;
    verify_key(dir, key)?;
    let bytes = encode_record(key, magic, aad, plaintext, maximum)?;
    let temp = format!(".{}.tmp", hex::encode(random::<32>()?));
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .follow(FollowSymlinks::No);
    let mut file = dir.open_with(&temp, &options).map_err(io_error)?;
    let result = (|| {
        private_file(&file.metadata().map_err(io_error)?)?;
        file.write_all(&bytes).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        dir.rename(&temp, dir, name).map_err(io_error)?;
        sync(dir)
    })();
    if result.is_err() {
        let _ = dir.remove_file(&temp);
    }
    result
}

#[path = "private_storage_unix_tests.rs"]
pub(crate) mod tests;
