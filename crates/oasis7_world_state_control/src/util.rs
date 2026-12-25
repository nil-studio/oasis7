//! Utility functions for the runtime module.

use serde::de::{DeserializeOwned, Deserializer, Error as DeError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static ATOMIC_WRITE_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

use super::error::WorldError;

#[cfg(windows)]
fn platform_atomic_replace(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let source = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let destination = destination
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let replaced = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if replaced == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn platform_atomic_replace(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::rename(source, destination)
}

#[cfg(unix)]
pub fn sync_directory(path: &Path) -> Result<(), WorldError> {
    fs::File::open(path)?.sync_all()?;
    Ok(())
}

#[cfg(not(unix))]
pub fn sync_directory(_path: &Path) -> Result<(), WorldError> {
    Ok(())
}

pub fn deserialize_btreemap_u64_keys<'de, D, V>(
    deserializer: D,
) -> Result<BTreeMap<u64, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    #[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
    #[serde(untagged)]
    enum NumericMapKey {
        String(String),
        U64(u64),
        I64(i64),
    }

    let raw = BTreeMap::<NumericMapKey, V>::deserialize(deserializer)?;
    raw.into_iter()
        .map(|(key, value)| {
            let parsed = match key {
                NumericMapKey::String(key) => key.parse::<u64>().map_err(|err| {
                    D::Error::custom(format!("invalid numeric map key `{key}`: {err}"))
                })?,
                NumericMapKey::U64(key) => key,
                NumericMapKey::I64(key) => u64::try_from(key).map_err(|_| {
                    D::Error::custom(format!("invalid numeric map key `{key}`: must be >= 0"))
                })?,
            };
            Ok((parsed, value))
        })
        .collect()
}

/// Compute SHA256 hash of a serializable value.
#[path = "util_json_hash_work.rs"]
mod json_hash_work;
pub use json_hash_work::{JsonHashWorkErrorV1, hash_json_with_work_v1, measure_json_with_work_v1};
pub fn hash_json<T: Serialize>(value: &T) -> Result<String, WorldError> {
    match hash_json_with_work_v1(value, &mut |_, _| Ok::<(), std::convert::Infallible>(())) {
        Ok(value) => Ok(value),
        Err(JsonHashWorkErrorV1::Codec(error)) => Err(error.into()),
        Err(JsonHashWorkErrorV1::Work(never)) => match never {},
    }
}

/// Serialize a value into canonical CBOR bytes using deterministic ordering.
pub fn to_canonical_cbor<T: Serialize>(value: &T) -> Result<Vec<u8>, WorldError> {
    let mut buf = Vec::with_capacity(256);
    let canonical_value = serde_cbor::value::to_value(value)?;
    let mut serializer = serde_cbor::ser::Serializer::new(&mut buf);
    serializer.self_describe()?;
    canonical_value.serialize(&mut serializer)?;
    Ok(buf)
}

/// Compute SHA256 hash of bytes and return as hex string.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// Write a serializable value to a JSON file atomically.
pub fn write_json_to_path<T: Serialize>(value: &T, path: &Path) -> Result<(), WorldError> {
    atomic_write_json_to_path(value, path)
}

fn open_unique_atomic_temp_file(
    parent: &Path,
    path: &Path,
) -> Result<(PathBuf, fs::File), WorldError> {
    let file_name = path
        .file_name()
        .ok_or_else(|| WorldError::DistributedValidationFailed {
            reason: format!("atomic write path has no file name: {}", path.display()),
        })?
        .to_string_lossy();
    let pid = std::process::id();
    for _ in 0..32 {
        let seq = ATOMIC_WRITE_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_name}.tmp-{pid}-{seq}"));
        match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(candidate.as_path())
        {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!("exhausted atomic temp file retries for {}", path.display()),
    )
    .into())
}

/// Atomically replace a file and make both its contents and directory entry durable.
pub fn atomic_write_bytes_to_path(data: &[u8], path: &Path) -> Result<(), WorldError> {
    let parent = path
        .parent()
        .ok_or_else(|| WorldError::DistributedValidationFailed {
            reason: format!("atomic write path has no parent: {}", path.display()),
        })?;
    fs::create_dir_all(parent)?;
    let (tmp, mut file) = open_unique_atomic_temp_file(parent, path)?;
    let write_and_replace = (|| -> Result<(), WorldError> {
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        platform_atomic_replace(tmp.as_path(), path)?;
        Ok(())
    })();
    if let Err(err) = write_and_replace {
        let _ = fs::remove_file(tmp.as_path());
        return Err(err);
    }
    sync_directory(parent)?;
    Ok(())
}

pub fn atomic_write_json_to_path<T: Serialize>(value: &T, path: &Path) -> Result<(), WorldError> {
    atomic_write_bytes_to_path(serde_json::to_vec_pretty(value)?.as_slice(), path)
}

/// Read a JSON file and deserialize it.
pub fn read_json_from_path<T: DeserializeOwned>(path: &Path) -> Result<T, WorldError> {
    let data = fs::read(path)?;
    Ok(serde_json::from_slice(&data)?)
}

#[cfg(test)]
mod tests {
    use super::{atomic_write_bytes_to_path, sync_directory};
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!("oasis7-runtime-util-{label}-{unique}"));
        fs::create_dir_all(&path).expect("create tempdir");
        path
    }

    #[test]
    fn atomic_write_replaces_an_existing_destination() {
        let temp = temp_dir("replace");
        let path = temp.join("state.json");
        fs::write(&path, b"old").expect("write existing destination");

        atomic_write_bytes_to_path(b"new", &path).expect("replace existing destination");

        assert_eq!(fs::read(path).expect("read replaced destination"), b"new");
        fs::remove_dir_all(temp).expect("remove tempdir");
    }

    #[test]
    fn syncing_a_directory_uses_supported_platform_semantics() {
        let temp = temp_dir("sync-directory");
        sync_directory(&temp).expect("sync directory");
        fs::remove_dir_all(temp).expect("remove tempdir");
    }

    #[test]
    fn atomic_write_isolates_sibling_stems_and_concurrent_same_process_writers() {
        use std::sync::Arc;
        use std::thread;

        let temp = Arc::new(temp_dir("concurrent-stems"));
        let mut handles = Vec::new();
        for worker in 0..6u32 {
            let dir = Arc::clone(&temp);
            handles.push(thread::spawn(move || {
                let json_path = dir.join("state.json");
                let cbor_path = dir.join("state.cbor");
                for round in 0..16u32 {
                    let json_payload =
                        serde_json::to_vec(&serde_json::json!({"worker": worker, "round": round}))
                            .expect("serialize test json");
                    atomic_write_bytes_to_path(&json_payload, &json_path)
                        .expect("atomic json write");
                    let cbor_payload = format!("cbor-{worker}-{round}");
                    atomic_write_bytes_to_path(cbor_payload.as_bytes(), &cbor_path)
                        .expect("atomic cbor write");
                }
            }));
        }
        for handle in handles {
            handle.join().expect("writer thread");
        }
        super::write_json_to_path(&serde_json::json!({"ok": true}), &temp.join("final.json"))
            .expect("atomic write_json_to_path");

        let leftovers: Vec<_> = fs::read_dir(temp.as_ref())
            .expect("read tempdir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "unexpected temp files: {leftovers:?}");
        let parsed: serde_json::Value =
            serde_json::from_slice(&fs::read(temp.join("state.json")).expect("read state.json"))
                .expect("valid json after concurrent writes");
        assert!(parsed.get("worker").is_some());
        fs::remove_dir_all(temp.as_ref()).expect("remove tempdir");
    }
}
