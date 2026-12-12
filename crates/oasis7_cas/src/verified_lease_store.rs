//! Bounded crash-persistent staging leases, private to one locked world owner.
#[cfg(unix)]
use super::OpenOptions;
use super::{BlobDescriptor, Entries, RetentionCheckpoint};
use super::{RetentionError, storage};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 8] = b"O7LEASE2";
const HEADER_BYTES: usize = 88;
const RECORD_BYTES: usize = 48;

pub(super) fn save_work_bound(path: &Path) -> Result<(u64, u64, usize), RetentionError> {
    let count = super::MAX_VERIFIED_BLOBS as u64;
    let attempts = crate::ATOMIC_TEMP_CREATE_ATTEMPTS as u64;
    // The fixed temporary is a sibling with its extension replaced.
    let length = path
        .as_os_str()
        .len()
        .checked_add(".pending".len() + 1)
        .ok_or(RetentionError::Backpressure)?;
    let (prefixes, path_scratch) = if cfg!(windows) {
        // The atomic entry point validates its target, then native publish
        // qualifies target, parent, source and reopened target again. Each
        // check scans components twice and walks the cumulative prefixes.
        (10 * path.components().count() as u64, 24)
    } else {
        (0, 8)
    };
    let temporary = length
        .checked_mul(path_scratch)
        .ok_or(RetentionError::Backpressure)?;
    let path_bytes = (4 * attempts + 8 + 4 * prefixes)
        .checked_mul(length as u64)
        .ok_or(RetentionError::Backpressure)?;
    // One encode-and-hash pass, one encode-and-write pass, and atomic
    // temp-file allocation/open attempts, publication and its barrier.
    Ok((
        24 + 2 * count + 3 * attempts + prefixes,
        3 * HEADER_BYTES as u64 + 4 * count * RECORD_BYTES as u64 + path_bytes,
        temporary,
    ))
}

pub(super) fn path(root: &Path, world: [u8; 16]) -> PathBuf {
    root.join(format!(".orthogonal-leases-{}", hex::encode(world)))
}

/// The existing pin is durable before this manifest grants an upload ACK.
pub(super) fn save(path: &Path, entries: &Entries) -> Result<(), RetentionError> {
    save_with_checkpoint(path, None, entries)
}
pub(super) fn save_with_checkpoint(
    path: &Path,
    checkpoint: Option<RetentionCheckpoint>,
    entries: &Entries,
) -> Result<(), RetentionError> {
    if !cfg!(any(unix, windows)) {
        return Err(RetentionError::Storage(
            "lease directory durability backend unavailable".into(),
        ));
    }
    let count = u32::try_from(entries.len()).map_err(|_| RetentionError::Invalid)?;
    let mut header = [0; HEADER_BYTES];
    header[..8].copy_from_slice(MAGIC);
    header[8..12].copy_from_slice(&count.to_le_bytes());
    if let Some(checkpoint) = checkpoint {
        header[12..16].copy_from_slice(&1u32.to_le_bytes());
        header[16..24].copy_from_slice(&checkpoint.commit_tick.to_le_bytes());
        header[24..56].copy_from_slice(&checkpoint.root_digest);
    }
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
#[cfg(windows)]
pub(super) fn sync_parent(path: &Path) -> Result<(), RetentionError> {
    crate::windows_local::confirm_namespace(path.parent().ok_or(RetentionError::Invalid)?, path)
        .map_err(storage)
}
#[cfg(not(any(unix, windows)))]
pub(super) fn sync_parent(_path: &Path) -> Result<(), RetentionError> {
    Err(RetentionError::Storage(
        "lease directory durability backend unavailable".into(),
    ))
}

type LoadedManifest = (Option<RetentionCheckpoint>, Vec<BlobDescriptor>);
pub(super) fn load(path: &Path) -> Result<Option<LoadedManifest>, RetentionError> {
    let Some(mut file) = crate::store::open_existing_blob(path).map_err(storage)? else {
        return Ok(None);
    };
    let metadata = file.metadata().map_err(storage)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(RetentionError::Invalid);
        }
    }
    #[cfg(windows)]
    crate::windows_local::one_link(&file).map_err(storage)?;
    if metadata.len() > (HEADER_BYTES + super::MAX_VERIFIED_BLOBS * RECORD_BYTES) as u64 {
        return Err(RetentionError::Invalid);
    }
    let mut header = [0; HEADER_BYTES];
    file.read_exact(&mut header).map_err(storage)?;
    let count = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
    let flags = u32::from_le_bytes(header[12..16].try_into().unwrap());
    if &header[..8] != MAGIC
        || flags > 1
        || (flags == 0 && header[16..56] != [0; 40])
        || count > super::MAX_VERIFIED_BLOBS
        || metadata.len() != (HEADER_BYTES + count * RECORD_BYTES) as u64
    {
        return Err(RetentionError::Invalid);
    }
    let mut entries = Vec::with_capacity(count);
    let mut hash = blake3::Hasher::new();
    hash.update(&header[..56]);
    for _ in 0..count {
        let mut record = [0; RECORD_BYTES];
        file.read_exact(&mut record).map_err(storage)?;
        hash.update(&record);
        if record[44] > 1 || record[45..] != [0; 3] || (record[44] == 0 && record[36..44] != [0; 8])
        {
            return Err(RetentionError::Invalid);
        }
        entries.push(BlobDescriptor {
            cid: record[..32].try_into().unwrap(),
            byte_len: u32::from_le_bytes(record[32..36].try_into().unwrap()),
            expiry: (record[44] == 1)
                .then(|| u64::from_le_bytes(record[36..44].try_into().unwrap())),
        });
    }
    if hash.finalize().as_bytes() != &header[56..] {
        return Err(RetentionError::Invalid);
    }
    let checkpoint = (flags == 1).then(|| RetentionCheckpoint {
        commit_tick: u64::from_le_bytes(header[16..24].try_into().unwrap()),
        root_digest: header[24..56].try_into().unwrap(),
    });
    Ok(Some((checkpoint, entries)))
}
