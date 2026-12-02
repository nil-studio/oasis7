//! Bounded crash-persistent staging leases, private to one locked world owner.
use super::{BlobDescriptor, Entries};
use super::{OpenOptions, RetentionError, storage};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 8] = b"O7LEASE2";
const RECORD_BYTES: usize = 48;

pub(super) fn path(root: &Path, world: [u8; 16]) -> PathBuf {
    root.join(format!(".orthogonal-leases-{}", hex::encode(world)))
}

/// The existing pin is durable before this manifest grants an upload ACK.
pub(super) fn save(path: &Path, entries: &Entries) -> Result<(), RetentionError> {
    if !cfg!(unix) {
        return Err(RetentionError::Storage(
            "lease directory durability backend unavailable".into(),
        ));
    }
    let count = u32::try_from(entries.len()).map_err(|_| RetentionError::Invalid)?;
    let mut header = [0; 88];
    header[..8].copy_from_slice(MAGIC);
    header[8..12].copy_from_slice(&count.to_le_bytes());
    // Reserved checkpoint tick/root are zero for a newly created scope.
    let mut hash = blake3::Hasher::new();
    hash.update(&header[..56]);
    for entry in entries.values() {
        hash.update(&encode(entry));
    }
    header[56..].copy_from_slice(hash.finalize().as_bytes());
    crate::write_file_atomic_with_temp(
        path,
        || path.with_extension("pending"),
        |file| {
            file.write_all(&header)?;
            for entry in entries.values() {
                file.write_all(&encode(entry))?;
            }
            Ok(())
        },
    )
    .map_err(storage)
}

fn encode(descriptor: &BlobDescriptor) -> [u8; RECORD_BYTES] {
    let mut bytes = [0; RECORD_BYTES];
    bytes[..32].copy_from_slice(&descriptor.cid);
    bytes[32..36].copy_from_slice(&descriptor.byte_len.to_le_bytes());
    if let Some(expiry) = descriptor.expiry {
        bytes[36..44].copy_from_slice(&expiry.to_le_bytes());
        bytes[44] = 1;
    }
    bytes
}

#[cfg(unix)]
pub(super) fn sync_parent(path: &Path) -> Result<(), RetentionError> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path.parent().ok_or(RetentionError::Invalid)?)
        .map_err(storage)?
        .sync_all()
        .map_err(storage)
}
#[cfg(not(unix))]
pub(super) fn sync_parent(_path: &Path) -> Result<(), RetentionError> {
    Err(RetentionError::Storage(
        "lease directory durability backend unavailable".into(),
    ))
}
