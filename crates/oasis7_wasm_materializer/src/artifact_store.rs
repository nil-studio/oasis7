//! Narrow artifact storage abstraction decoupling builtin WASM lookup,
//! SHA-256 verification, and `module_id -> sha256` index persistence from a
//! concrete `oasis7_cas::LocalCasStore` directory.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::RwLock;

use oasis7_cas::{BlobStore, HashAlgorithm, LocalCasStore};
#[cfg(test)]
use oasis7_proto::world_error::WorldError;

#[cfg(test)]
use crate::sha256_hex;
use crate::{BUILTIN_MODULE_HASH_INDEX_PATH, MaterializeError, is_sha256_hex};

/// Verified storage contract for host-side builtin WASM artifacts and their
/// `module_id -> sha256` fallback index.
pub trait WasmArtifactStore {
    /// Probes whether an artifact blob exists under `expected_sha256`.
    fn has_blob(&self, expected_sha256: &str) -> Result<bool, MaterializeError>;

    /// Loads and verifies the artifact bytes addressed by `expected_sha256`,
    /// failing closed on missing or hash-mismatched content.
    fn get_verified(&self, expected_sha256: &str) -> Result<Vec<u8>, MaterializeError>;

    /// Stores `bytes` under `expected_sha256` after verifying its SHA-256 digest.
    fn put_verified(&self, expected_sha256: &str, bytes: &[u8]) -> Result<(), MaterializeError>;

    /// Returns the most recently recorded SHA-256 digest for `module_id`, if any.
    fn cached_module_hash(&self, module_id: &str) -> Option<String>;

    /// Records `sha256` as the latest verified artifact digest for `module_id`.
    fn record_module_hash(&self, module_id: &str, sha256: &str) -> Result<(), MaterializeError>;
}

/// Filesystem-backed [`WasmArtifactStore`] storing SHA-256 blobs in
/// [`LocalCasStore`] alongside `module_hash_index.txt`.
#[derive(Debug, Clone)]
pub struct LocalCasWasmArtifactStore {
    root: PathBuf,
    cas: LocalCasStore,
}

impl LocalCasWasmArtifactStore {
    pub fn new(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref().to_path_buf();
        let cas = LocalCasStore::new_with_hash_algorithm(&root, HashAlgorithm::Sha256);
        Self { root, cas }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl WasmArtifactStore for LocalCasWasmArtifactStore {
    fn has_blob(&self, expected_sha256: &str) -> Result<bool, MaterializeError> {
        self.cas
            .has(expected_sha256)
            .map_err(MaterializeError::from)
    }

    fn get_verified(&self, expected_sha256: &str) -> Result<Vec<u8>, MaterializeError> {
        self.cas
            .get_verified(expected_sha256)
            .map_err(MaterializeError::from)
    }

    fn put_verified(&self, expected_sha256: &str, bytes: &[u8]) -> Result<(), MaterializeError> {
        self.cas
            .put(expected_sha256, bytes)
            .map_err(MaterializeError::from)
    }

    fn cached_module_hash(&self, module_id: &str) -> Option<String> {
        cached_module_hash_for(module_id, &self.root)
    }

    fn record_module_hash(&self, module_id: &str, sha256: &str) -> Result<(), MaterializeError> {
        persist_cached_module_hash(module_id, sha256, &self.root)
    }
}

/// Deterministic in-memory [`WasmArtifactStore`] enforcing SHA-256 verification
/// on both writes and reads without touching disk.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct MemoryWasmArtifactStore {
    inner: RwLock<MemoryArtifactState>,
}

#[cfg(test)]
#[derive(Debug, Default)]
struct MemoryArtifactState {
    blobs: BTreeMap<String, Vec<u8>>,
    module_hashes: BTreeMap<String, String>,
}

#[cfg(test)]
impl MemoryWasmArtifactStore {
    pub(crate) fn new() -> Self {
        Self::default()
    }
}

#[cfg(test)]
impl WasmArtifactStore for MemoryWasmArtifactStore {
    fn has_blob(&self, expected_sha256: &str) -> Result<bool, MaterializeError> {
        let guard = self
            .inner
            .read()
            .map_err(|_| MaterializeError::Io("memory wasm artifact store poisoned".to_string()))?;
        Ok(guard.blobs.contains_key(expected_sha256))
    }

    fn get_verified(&self, expected_sha256: &str) -> Result<Vec<u8>, MaterializeError> {
        let guard = self
            .inner
            .read()
            .map_err(|_| MaterializeError::Io("memory wasm artifact store poisoned".to_string()))?;
        let Some(bytes) = guard.blobs.get(expected_sha256) else {
            return Err(MaterializeError::Store(WorldError::BlobNotFound {
                content_hash: expected_sha256.to_string(),
            }));
        };
        let actual_hash = sha256_hex(bytes);
        if actual_hash != expected_sha256 {
            return Err(MaterializeError::Store(WorldError::BlobHashMismatch {
                expected: expected_sha256.to_string(),
                actual: actual_hash,
            }));
        }
        Ok(bytes.clone())
    }

    fn put_verified(&self, expected_sha256: &str, bytes: &[u8]) -> Result<(), MaterializeError> {
        let actual_hash = sha256_hex(bytes);
        if actual_hash != expected_sha256 {
            return Err(MaterializeError::Store(WorldError::BlobHashMismatch {
                expected: expected_sha256.to_string(),
                actual: actual_hash,
            }));
        }
        let mut guard = self
            .inner
            .write()
            .map_err(|_| MaterializeError::Io("memory wasm artifact store poisoned".to_string()))?;
        guard
            .blobs
            .insert(expected_sha256.to_string(), bytes.to_vec());
        Ok(())
    }

    fn cached_module_hash(&self, module_id: &str) -> Option<String> {
        let guard = self.inner.read().ok()?;
        guard.module_hashes.get(module_id).cloned()
    }

    fn record_module_hash(&self, module_id: &str, sha256: &str) -> Result<(), MaterializeError> {
        if !is_valid_module_id(module_id) || !is_sha256_hex(sha256) {
            return Ok(());
        }
        let mut guard = self
            .inner
            .write()
            .map_err(|_| MaterializeError::Io("memory wasm artifact store poisoned".to_string()))?;
        guard
            .module_hashes
            .insert(module_id.to_string(), sha256.to_string());
        Ok(())
    }
}

pub(crate) fn is_valid_module_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.starts_with('#')
        && !value
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
}

pub(crate) fn cached_module_hash_for(module_id: &str, distfs_root: &Path) -> Option<String> {
    if !is_valid_module_id(module_id) {
        return None;
    }
    let index = read_module_hash_index(distfs_root);
    index.get(module_id).cloned()
}

pub(crate) fn persist_cached_module_hash(
    module_id: &str,
    hash: &str,
    distfs_root: &Path,
) -> Result<(), MaterializeError> {
    if !is_valid_module_id(module_id) || !is_sha256_hex(hash) {
        return Ok(());
    }

    let mut index = read_module_hash_index(distfs_root);
    index.insert(module_id.to_string(), hash.to_string());
    write_module_hash_index(distfs_root, &index)
}

fn read_module_hash_index(distfs_root: &Path) -> BTreeMap<String, String> {
    let index_path = distfs_root.join(BUILTIN_MODULE_HASH_INDEX_PATH);
    let Ok(content) = fs::read_to_string(index_path) else {
        return BTreeMap::new();
    };

    let mut index = BTreeMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let (Some(module_id), Some(hash), None) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if !is_valid_module_id(module_id) || !is_sha256_hex(hash) {
            continue;
        }
        index.insert(module_id.to_string(), hash.to_string());
    }
    index
}

fn write_module_hash_index(
    distfs_root: &Path,
    index: &BTreeMap<String, String>,
) -> Result<(), MaterializeError> {
    fs::create_dir_all(distfs_root)?;
    let index_path = distfs_root.join(BUILTIN_MODULE_HASH_INDEX_PATH);
    let mut content = String::new();
    for (module_id, hash) in index {
        content.push_str(module_id);
        content.push(' ');
        content.push_str(hash);
        content.push('\n');
    }
    oasis7_cas::write_bytes_atomic(&index_path, content.as_bytes())?;
    Ok(())
}
