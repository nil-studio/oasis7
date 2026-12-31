use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use oasis7_bft_protocol::BFT_MAX_COMMIT_HISTORY_CBOR_BYTES_V1;

use crate::NodeError;

use super::{BFT_WAL_FILE, BFT_WAL_LOCK_FILE, BftWalStateV1};

pub(super) fn wal_invalid(reason: String) -> NodeError {
    NodeError::Consensus {
        reason: format!("invalid signed BFT WAL event; preserve evidence and stop: {reason}"),
    }
}

pub(super) fn ensure_directory(directory: &Path) -> Result<(), NodeError> {
    if let Ok(metadata) = fs::symlink_metadata(directory)
        && (metadata.file_type().is_symlink() || !metadata.is_dir())
    {
        return Err(NodeError::Consensus {
            reason: "BFT WAL directory must be a real directory, not a symlink or file".into(),
        });
    }
    fs::create_dir_all(directory).map_err(|error| wal_io("create BFT WAL directory", error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))
            .map_err(|error| wal_io("set BFT WAL directory permissions", error))?;
    }
    Ok(())
}

pub(super) fn acquire_wal_lock(directory: &Path) -> Result<File, NodeError> {
    let lock_path = directory.join(BFT_WAL_LOCK_FILE);
    if let Ok(metadata) = fs::symlink_metadata(&lock_path)
        && (metadata.file_type().is_symlink() || !metadata.is_file())
    {
        return Err(NodeError::Consensus {
            reason: "BFT WAL lock must be a real regular file".into(),
        });
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .map_err(|error| wal_io("open BFT WAL lock", error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        lock.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|error| wal_io("set BFT WAL lock permissions", error))?;
    }
    lock.try_lock().map_err(|error| NodeError::Consensus {
        reason: format!("BFT signer WAL is already in use or cannot be locked: {error}"),
    })?;
    Ok(lock)
}

pub(super) fn path_exists_without_following(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

pub(super) fn read_state(path: &Path) -> Result<BftWalStateV1, NodeError> {
    let bytes = read_bounded_file(path, "BFT WAL")?;
    serde_cbor::from_slice(bytes.as_slice()).map_err(|error| NodeError::Consensus {
        reason: format!("decode BFT signer WAL; preserve evidence and stop: {error}"),
    })
}

pub(super) fn read_bounded_file(path: &Path, label: &str) -> Result<Vec<u8>, NodeError> {
    read_bounded_file_with_limit(path, label, BFT_MAX_COMMIT_HISTORY_CBOR_BYTES_V1)
}

pub(super) fn read_bounded_file_with_limit(
    path: &Path,
    label: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, NodeError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| wal_io("stat BFT WAL", error))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(NodeError::Consensus {
            reason: format!("{label} must be a real regular file"),
        });
    }
    if usize::try_from(metadata.len()).unwrap_or(usize::MAX) > max_bytes {
        return Err(NodeError::Consensus {
            reason: format!("{label} exceeds its bounded storage capacity"),
        });
    }
    let file = File::open(path).map_err(|error| wal_io("open BFT WAL", error))?;
    let initial_capacity = usize::try_from(metadata.len())
        .unwrap_or(max_bytes)
        .min(max_bytes);
    read_bounded_reader(file, label, max_bytes, initial_capacity)
}

pub(super) fn read_bounded_reader(
    reader: impl Read,
    label: &str,
    max_bytes: usize,
    initial_capacity: usize,
) -> Result<Vec<u8>, NodeError> {
    let read_limit = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut bytes = Vec::with_capacity(initial_capacity);
    let mut bounded = reader.take(read_limit);
    bounded
        .read_to_end(&mut bytes)
        .map_err(|error| wal_io("read BFT WAL", error))?;
    if bytes.len() > max_bytes {
        return Err(NodeError::Consensus {
            reason: format!("{label} exceeds its bounded storage capacity"),
        });
    }
    Ok(bytes)
}

pub(super) fn persist_state(directory: &Path, state: &BftWalStateV1) -> Result<(), NodeError> {
    let bytes = serde_cbor::to_vec(state).map_err(|error| NodeError::Consensus {
        reason: format!("encode BFT signer WAL: {error}"),
    })?;
    if bytes.len() > BFT_MAX_COMMIT_HISTORY_CBOR_BYTES_V1 {
        return Err(NodeError::Consensus {
            reason: "BFT signer WAL capacity exhausted; preserve lock and stop signing".into(),
        });
    }
    persist_bytes(directory, BFT_WAL_FILE, bytes.as_slice())
}

pub(super) fn open_unique_wal_temp_file(
    directory: &Path,
    name: &str,
) -> Result<(PathBuf, File), NodeError> {
    static BFT_WAL_TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let pid = std::process::id();
    for _ in 0..32 {
        let seq = BFT_WAL_TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let candidate = directory.join(format!(".{name}.tmp-{pid}-{seq}"));
        match OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(wal_io("create BFT WAL temporary file", error)),
        }
    }
    Err(wal_io(
        "create BFT WAL temporary file",
        std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "exhausted unique BFT WAL temporary file attempts",
        ),
    ))
}

pub(super) fn persist_bytes(directory: &Path, name: &str, bytes: &[u8]) -> Result<(), NodeError> {
    let state_path = directory.join(name);
    let (temp_path, mut file) = open_unique_wal_temp_file(directory, name)?;
    let write_and_replace = (|| -> Result<(), NodeError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|error| wal_io("set BFT WAL permissions", error))?;
        }
        file.write_all(bytes)
            .map_err(|error| wal_io("write BFT WAL", error))?;
        file.sync_all()
            .map_err(|error| wal_io("sync BFT WAL", error))?;
        drop(file);
        fs::rename(&temp_path, &state_path).map_err(|error| wal_io("replace BFT WAL", error))?;
        Ok(())
    })();
    if let Err(error) = write_and_replace {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    File::open(directory)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| wal_io("sync BFT WAL directory", error))
}

pub(super) fn wal_io(operation: &str, error: std::io::Error) -> NodeError {
    NodeError::Consensus {
        reason: format!("{operation} failed; preserve BFT signer state and stop: {error}"),
    }
}
