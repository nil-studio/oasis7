use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::WorldError;

use super::{MAX_RECORD_BYTES, TEMP_FILE_NAME};

pub(in super::super) fn canonical_cbor<T: Serialize>(value: &T) -> Result<Vec<u8>, WorldError> {
    crate::util::to_canonical_cbor(value)
}

pub(super) fn ensure_record_capacity(bytes: usize) -> Result<(), WorldError> {
    if bytes > MAX_RECORD_BYTES {
        return Err(protocol_error("peer record capacity exceeded".into()));
    }
    Ok(())
}

pub(in super::super) fn ensure_private_directory(directory: &Path) -> Result<(), WorldError> {
    let absolute = absolute_path(directory)?;
    let mut current = PathBuf::new();
    for component in absolute.components() {
        if matches!(component, std::path::Component::CurDir) {
            continue;
        }
        current.push(component.as_os_str());
        match fs::symlink_metadata(&current) {
            Ok(metadata) => ensure_directory_component(&current, &metadata)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let parent = current
                    .parent()
                    .ok_or_else(|| protocol_error("publication directory has no parent".into()))?;
                fs::create_dir(&current)
                    .map_err(|error| io_error("create publication directory", &current, error))?;
                set_private_directory_permissions(&current)?;
                sync_directory(&current)?;
                sync_directory(parent)?;
            }
            Err(error) => {
                return Err(io_error(
                    "inspect publication directory component",
                    &current,
                    error,
                ));
            }
        }
    }
    let metadata = fs::symlink_metadata(&absolute)
        .map_err(|error| io_error("inspect publication directory", &absolute, error))?;
    ensure_directory_component(&absolute, &metadata)?;
    ensure_private_mode(metadata.permissions().mode(), "publication directory")?;
    Ok(())
}

pub(in super::super) fn ensure_existing_private_directory(
    directory: &Path,
    state_name: &str,
) -> Result<(), WorldError> {
    let absolute = absolute_path(directory)?;
    let mut current = PathBuf::new();
    for component in absolute.components() {
        if matches!(component, std::path::Component::CurDir) {
            continue;
        }
        current.push(component.as_os_str());
        match fs::symlink_metadata(&current) {
            Ok(metadata) => ensure_directory_component(&current, &metadata)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(protocol_error(format!(
                    "{state_name} directory is missing; restore the original {state_name} state instead of reinitializing"
                )));
            }
            Err(error) => {
                return Err(io_error(
                    &format!("inspect existing {state_name} directory"),
                    &current,
                    error,
                ));
            }
        }
    }
    let metadata = match fs::symlink_metadata(&absolute) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(protocol_error(format!(
                "{state_name} directory is missing; restore the original {state_name} state instead of reinitializing"
            )));
        }
        Err(error) => {
            return Err(io_error(
                &format!("inspect existing {state_name} directory"),
                &absolute,
                error,
            ));
        }
    };
    ensure_directory_component(&absolute, &metadata)?;
    ensure_private_mode(
        metadata.permissions().mode(),
        &format!("{state_name} directory"),
    )
}

fn absolute_path(path: &Path) -> Result<PathBuf, WorldError> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    std::env::current_dir()
        .map(|current| current.join(path))
        .map_err(|error| io_error("resolve publication directory", path, error))
}

fn ensure_directory_component(path: &Path, metadata: &fs::Metadata) -> Result<(), WorldError> {
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(protocol_error(format!(
            "publication path component must be a real directory: {}",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(unix)]
pub(in super::super) fn require_private_persistence_platform() -> Result<(), WorldError> {
    Ok(())
}

#[cfg(not(unix))]
pub(in super::super) fn require_private_persistence_platform() -> Result<(), WorldError> {
    Err(protocol_error(
        "durable peer publication V2 is unsupported on this platform".into(),
    ))
}

pub(in super::super) fn ensure_not_symlink(path: &Path) -> Result<(), WorldError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(protocol_error(format!(
            "publication path must not be a symlink: {}",
            path.display()
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error("inspect publication path", path, error)),
    }
}

pub(in super::super) fn path_exists(path: &Path) -> Result<bool, WorldError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error("inspect publication path", path, error)),
    }
}

pub(in super::super) fn ensure_private_regular_file(path: &Path) -> Result<(), WorldError> {
    ensure_not_symlink(path)?;
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| io_error("inspect publication file", path, error))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(protocol_error(format!(
            "publication path must be a regular file: {}",
            path.display()
        )));
    }
    ensure_private_mode(metadata.permissions().mode(), "publication file")
}

pub(in super::super) fn ensure_private_open_file(
    file: &File,
    path: &Path,
) -> Result<(), WorldError> {
    let metadata = file
        .metadata()
        .map_err(|error| io_error("inspect publication file", path, error))?;
    if !metadata.is_file() {
        return Err(protocol_error(
            "publication lock is not a regular file".into(),
        ));
    }
    ensure_private_mode(metadata.permissions().mode(), "publication lock")
}

pub(in super::super) fn ensure_file_is_current_path(
    file: &File,
    path: &Path,
) -> Result<(), WorldError> {
    super::initialization::ensure_file_is_current_path(file, path)
}

pub(in super::super) fn read_bounded_private_file(
    path: &Path,
    maximum: usize,
) -> Result<Vec<u8>, WorldError> {
    ensure_private_regular_file(path)?;
    let metadata =
        fs::metadata(path).map_err(|error| io_error("stat publication state", path, error))?;
    if metadata.len() > maximum as u64 {
        return Err(protocol_error(
            "durable publication state is oversized".into(),
        ));
    }
    let file = File::open(path).map_err(|error| io_error("open publication state", path, error))?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take((maximum + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| io_error("read publication state", path, error))?;
    if bytes.len() > maximum {
        return Err(protocol_error(
            "durable publication state is oversized".into(),
        ));
    }
    Ok(bytes)
}

pub(super) fn atomic_write_private_file(
    directory: &Path,
    target: &Path,
    bytes: &[u8],
) -> Result<(), WorldError> {
    atomic_write_private_file_named(directory, target, TEMP_FILE_NAME, bytes)
}

pub(in super::super) fn atomic_write_private_file_named(
    directory: &Path,
    target: &Path,
    temp_name: &str,
    bytes: &[u8],
) -> Result<(), WorldError> {
    let temp = directory.join(temp_name);
    ensure_not_symlink(target)?;
    if path_exists(target)? {
        ensure_private_regular_file(target)?;
    }
    ensure_not_symlink(&temp)?;
    if path_exists(&temp)? {
        ensure_private_regular_file(&temp)?;
        fs::remove_file(&temp).map_err(|error| io_error("remove stale temp", &temp, error))?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    set_private_file_mode(&mut options);
    let mut file = options
        .open(&temp)
        .map_err(|error| io_error("create publication temp", &temp, error))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| io_error("persist publication temp", &temp, error))?;
    #[cfg(all(test, unix))]
    super::state_write_test_hook::pause(&temp);
    fs::rename(&temp, target)
        .map_err(|error| io_error("replace publication state", target, error))?;
    sync_directory(directory)
}

pub(in super::super) fn sync_directory(directory: &Path) -> Result<(), WorldError> {
    let dir = File::open(directory)
        .map_err(|error| io_error("open publication directory", directory, error))?;
    dir.sync_all()
        .map_err(|error| io_error("sync publication directory", directory, error))
}

#[cfg(unix)]
pub(in super::super) fn set_private_file_mode(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600);
}

#[cfg(not(unix))]
pub(in super::super) fn set_private_file_mode(_options: &mut OpenOptions) {}

#[cfg(unix)]
fn set_private_directory_permissions(directory: &Path) -> Result<(), WorldError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
        .map_err(|error| io_error("secure publication directory", directory, error))
}

#[cfg(not(unix))]
fn set_private_directory_permissions(_directory: &Path) -> Result<(), WorldError> {
    Ok(())
}

#[cfg(unix)]
pub(super) fn ensure_private_mode(mode: u32, kind: &str) -> Result<(), WorldError> {
    if mode & 0o077 != 0 {
        return Err(protocol_error(format!(
            "{kind} permissions must not grant group or other access"
        )));
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn ensure_private_mode(_mode: u32, _kind: &str) -> Result<(), WorldError> {
    Ok(())
}

#[cfg(unix)]
trait FilePermissionsMode {
    fn mode(&self) -> u32;
}

#[cfg(unix)]
impl FilePermissionsMode for fs::Permissions {
    fn mode(&self) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        PermissionsExt::mode(self)
    }
}

#[cfg(not(unix))]
trait FilePermissionsMode {
    fn mode(&self) -> u32;
}

#[cfg(not(unix))]
impl FilePermissionsMode for fs::Permissions {
    fn mode(&self) -> u32 {
        0
    }
}

pub(in super::super) fn protocol_error(message: String) -> WorldError {
    WorldError::NetworkProtocolUnavailable { protocol: message }
}

pub(in super::super) fn io_error(
    operation: &str,
    path: &Path,
    error: std::io::Error,
) -> WorldError {
    protocol_error(format!(
        "{operation} failed for {}: {error}",
        path.display()
    ))
}
