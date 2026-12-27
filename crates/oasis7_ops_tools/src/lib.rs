use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

pub fn write_bytes_atomic_with_label(path: &Path, bytes: &[u8], label: &str) -> Result<(), String> {
    static NEXT_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    let parent = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent).map_err(|err| {
        format!(
            "create {label} parent dir {} failed: {err}",
            parent.display()
        )
    })?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| format!("write {label} {} failed: missing file name", path.display()))?;
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = NEXT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp_path = parent.join(format!(".{file_name}.tmp.{pid}.{nanos}.{seq}"));

    let write_result = (|| -> io::Result<()> {
        let mut temp_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        temp_file.write_all(bytes)?;
        temp_file.sync_all()?;
        drop(temp_file);
        fs::rename(&temp_path, path)?;
        #[cfg(unix)]
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(format!("write {label} {} failed: {err}", path.display()));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum PublicManifest<E> {
    Entries(Vec<E>),
    Document { entries: Vec<E> },
}

impl<E> PublicManifest<E> {
    pub fn into_entries(self) -> Vec<E> {
        match self {
            Self::Entries(entries) | Self::Document { entries } => entries,
        }
    }
}

pub fn validate_manifest_signer_fields(
    slot_id: &str,
    signer_label: &str,
    scheme: &str,
    public_key_hex: &str,
    threshold: Option<u16>,
) -> Result<(), String> {
    if !scheme.trim().eq_ignore_ascii_case("ed25519") {
        return Err(format!(
            "unsupported signer scheme slot_id={slot_id} signer_id={signer_label} scheme={scheme}"
        ));
    }
    let trimmed_pk = public_key_hex.trim();
    if trimmed_pk.len() != 64 || !trimmed_pk.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err(format!(
            "manifest entry public_key_hex must be 32-byte hex slot_id={slot_id} signer_id={signer_label}"
        ));
    }
    if threshold.is_some_and(|value| value == 0) {
        return Err(format!(
            "manifest entry threshold must be > 0 slot_id={slot_id} signer_id={signer_label}"
        ));
    }
    Ok(())
}

pub fn parse_required_cli_value<'a>(
    iter: &mut Peekable<impl Iterator<Item = &'a str>>,
    flag: &str,
) -> Result<String, String> {
    iter.next()
        .map(|value| value.to_string())
        .ok_or_else(|| format!("{flag} requires a value"))
}

#[doc(hidden)]
pub fn unique_temp_dir(tool_slug: &str, prefix: &str, create: bool) -> PathBuf {
    static NEXT_DIR_SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = NEXT_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "oasis7-{tool_slug}-{prefix}-{}-{nanos}-{seq}",
        std::process::id()
    ));
    if create {
        fs::create_dir_all(&path).expect("create temp dir");
    }
    path
}
