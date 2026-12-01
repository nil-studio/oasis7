//! Bounded crash-persistent staging leases, private to one locked world owner.
use super::BlobDescriptor;
use crate::orthogonal_gateway::GatewayError;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 8] = b"O7LEASE1";
const RECORD_BYTES: usize = 48;

fn storage(error: impl std::fmt::Debug) -> GatewayError {
    GatewayError::Storage(format!("{error:?}"))
}

pub(super) fn path(root: &Path, world: [u8; 16]) -> PathBuf {
    root.join(format!(".orthogonal-leases-{}", hex::encode(world)))
}

pub(super) fn load(path: &Path, maximum: usize) -> Result<Vec<BlobDescriptor>, GatewayError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(storage(error)),
    };
    let metadata = file.metadata().map_err(storage)?;
    if !metadata.is_file() || metadata.len() > (48 + maximum * RECORD_BYTES) as u64 {
        return Err(GatewayError::Invalid);
    }
    let mut header = [0; 48];
    file.read_exact(&mut header).map_err(storage)?;
    let count = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
    if &header[..8] != MAGIC
        || header[12..16] != [0; 4]
        || count > maximum
        || metadata.len() != (48 + count * RECORD_BYTES) as u64
    {
        return Err(GatewayError::Invalid);
    }
    let mut entries = Vec::with_capacity(count);
    let mut hash = blake3::Hasher::new();
    hash.update(&header[..16]);
    for _ in 0..count {
        let mut record = [0; RECORD_BYTES];
        file.read_exact(&mut record).map_err(storage)?;
        hash.update(&record);
        if record[44] > 1 || record[45..] != [0; 3] {
            return Err(GatewayError::Invalid);
        }
        entries.push(BlobDescriptor {
            cid: record[..32].try_into().unwrap(),
            byte_len: u32::from_le_bytes(record[32..36].try_into().unwrap()),
            expires_at_tick: (record[44] == 1)
                .then(|| u64::from_le_bytes(record[36..44].try_into().unwrap())),
        });
    }
    if hash.finalize().as_bytes() != &header[16..48] {
        return Err(GatewayError::Invalid);
    }
    Ok(entries)
}

/// The existing pin is durable before this manifest grants an upload ACK.
pub(super) fn save<'a>(
    path: &Path,
    entries: impl ExactSizeIterator<Item = &'a BlobDescriptor> + Clone,
) -> Result<(), GatewayError> {
    if !cfg!(unix) {
        return Err(GatewayError::Storage(
            "lease directory durability backend unavailable".into(),
        ));
    }
    let count = u32::try_from(entries.len()).map_err(|_| GatewayError::Invalid)?;
    let mut header = [0; 48];
    header[..8].copy_from_slice(MAGIC);
    header[8..12].copy_from_slice(&count.to_le_bytes());
    let mut hash = blake3::Hasher::new();
    hash.update(&header[..16]);
    for descriptor in entries.clone() {
        hash.update(&encode(descriptor));
    }
    header[16..].copy_from_slice(hash.finalize().as_bytes());
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(storage)?;
    let temporary = path.with_extension(format!("{}-tmp", hex::encode(nonce)));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(storage)?;
        file.write_all(&header).map_err(storage)?;
        for descriptor in entries {
            file.write_all(&encode(descriptor)).map_err(storage)?;
        }
        file.sync_all().map_err(storage)?;
        drop(file);
        std::fs::rename(&temporary, path).map_err(storage)?;
        sync_parent(path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

fn encode(descriptor: &BlobDescriptor) -> [u8; RECORD_BYTES] {
    let mut bytes = [0; RECORD_BYTES];
    bytes[..32].copy_from_slice(&descriptor.cid);
    bytes[32..36].copy_from_slice(&descriptor.byte_len.to_le_bytes());
    if let Some(expiry) = descriptor.expires_at_tick {
        bytes[36..44].copy_from_slice(&expiry.to_le_bytes());
        bytes[44] = 1;
    }
    bytes
}

#[cfg(unix)]
fn sync_parent(path: &Path) -> Result<(), GatewayError> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path.parent().ok_or(GatewayError::Invalid)?)
        .map_err(storage)?
        .sync_all()
        .map_err(storage)
}
#[cfg(not(unix))]
fn sync_parent(_path: &Path) -> Result<(), GatewayError> {
    Err(GatewayError::Storage(
        "lease directory durability backend unavailable".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lease_file_rejects_corruption_truncation_and_excess_count() {
        let path = std::env::temp_dir().join(format!("o7-lease-corruption-{}", std::process::id()));
        let descriptor = BlobDescriptor {
            cid: [9; 32],
            byte_len: 17,
            expires_at_tick: Some(600),
        };
        let result = save(&path, [&descriptor].into_iter());
        if !cfg!(unix) {
            assert!(result.is_err());
            assert!(!path.exists());
            return;
        }
        result.unwrap();
        let original = std::fs::read(&path).unwrap();
        let loaded = load(&path, 1).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].cid, descriptor.cid);
        assert_eq!(loaded[0].expires_at_tick, Some(600));
        assert!(load(&path, 0).is_err());
        let mut damaged = original.clone();
        damaged[48] ^= 1;
        std::fs::write(&path, damaged).unwrap();
        assert!(load(&path, 1).is_err());
        for len in [0, 47, original.len() - 1] {
            std::fs::write(&path, &original[..len]).unwrap();
            assert!(load(&path, 1).is_err());
        }
        std::fs::remove_file(path).unwrap();
    }
}
