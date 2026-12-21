//! Versioned `rule_plan` builtin WASM artifact hydration and Ed25519 release
//! verification over [`LocalCasStore`] and `module_hash_index.txt`.
//!
//! Historical M1/M4/M5 builtin release sets remain frozen; installing a
//! versioned `rule_plan` artifact appends or re-verifies its own `module_id`
//! entry without overwriting or dropping any pre-existing index entries.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use oasis7_cas::{BlobStore, HashAlgorithm, LocalCasStore};
use oasis7_proto::world_error::WorldError;
use sha2::{Digest, Sha256};

pub const BUILTIN_MODULE_HASH_INDEX_FILENAME: &str = "module_hash_index.txt";
pub const RULE_RELEASE_SIGNATURE_PREFIX_ED25519_V1: &str = "modsig:ed25519:v1:";

/// Immutable release descriptor for a versioned `rule_plan` builtin WASM module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionedBuiltinRuleRelease<'a> {
    pub module_id: &'a str,
    pub version: &'a str,
    pub expected_sha256: &'a str,
    pub wasm_bytes: &'a [u8],
    pub source_hash: &'a str,
    pub build_manifest_hash: &'a str,
    pub signer_node_id: &'a str,
    pub signer_public_key_hex: &'a str,
    pub artifact_signature: &'a str,
}

/// Verified hydration / audit report for a versioned `rule_plan` artifact in DistFS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistfsRuleReleaseReport {
    pub module_id: String,
    pub version: String,
    pub sha256: String,
    pub byte_len: usize,
    pub preserved_index_entries: usize,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

pub fn is_canonical_lower_hex32(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn is_valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
}

fn validation_error(reason: impl Into<String>) -> WorldError {
    WorldError::DistributedValidationFailed {
        reason: reason.into(),
    }
}

fn decode_lower_hex_exact<const N: usize>(value: &str, field: &str) -> Result<[u8; N], WorldError> {
    if value.len() != N * 2
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(validation_error(format!(
            "invalid canonical lowercase hex for {field}"
        )));
    }
    let mut out = [0_u8; N];
    hex::decode_to_slice(value, &mut out)
        .map_err(|error| validation_error(format!("failed to decode {field}: {error}")))?;
    Ok(out)
}

fn signing_payload_v1(
    wasm_hash: &str,
    source_hash: &str,
    build_manifest_hash: &str,
    signer_node_id: &str,
) -> Vec<u8> {
    format!("modsig:ed25519:v1|{wasm_hash}|{source_hash}|{build_manifest_hash}|{signer_node_id}")
        .into_bytes()
}

/// Verifies the WASM SHA-256 digest and `modsig:ed25519:v1:` signature for a
/// versioned `rule_plan` builtin release descriptor.
pub fn verify_rule_release_ed25519_signature(
    release: &VersionedBuiltinRuleRelease<'_>,
) -> Result<(), WorldError> {
    if !is_valid_token(release.module_id) {
        return Err(validation_error("invalid rule release module_id"));
    }
    if !is_valid_token(release.version) {
        return Err(validation_error("invalid rule release version"));
    }
    if !is_valid_token(release.signer_node_id) {
        return Err(validation_error("invalid rule release signer_node_id"));
    }
    if !is_canonical_lower_hex32(release.expected_sha256) {
        return Err(WorldError::BlobHashInvalid {
            content_hash: release.expected_sha256.to_string(),
        });
    }
    if release.wasm_bytes.is_empty() {
        return Err(validation_error("empty rule release wasm artifact bytes"));
    }
    let actual_sha256 = sha256_hex(release.wasm_bytes);
    if actual_sha256 != release.expected_sha256 {
        return Err(WorldError::BlobHashMismatch {
            expected: release.expected_sha256.to_string(),
            actual: actual_sha256,
        });
    }
    if !is_canonical_lower_hex32(release.source_hash) {
        return Err(validation_error("invalid rule release source_hash"));
    }
    if !is_canonical_lower_hex32(release.build_manifest_hash) {
        return Err(validation_error("invalid rule release build_manifest_hash"));
    }
    let public_key_bytes =
        decode_lower_hex_exact::<32>(release.signer_public_key_hex, "signer_public_key_hex")?;
    let signature_hex = release
        .artifact_signature
        .strip_prefix(RULE_RELEASE_SIGNATURE_PREFIX_ED25519_V1)
        .ok_or_else(|| {
            validation_error("rule release signature missing modsig:ed25519:v1: prefix")
        })?;
    let signature_bytes = decode_lower_hex_exact::<64>(signature_hex, "artifact_signature")?;
    let verifying_key =
        VerifyingKey::from_bytes(&public_key_bytes).map_err(|_| WorldError::SignatureKeyInvalid)?;
    let signature = Signature::from_bytes(&signature_bytes);
    let payload = signing_payload_v1(
        release.expected_sha256,
        release.source_hash,
        release.build_manifest_hash,
        release.signer_node_id,
    );
    verifying_key
        .verify(payload.as_slice(), &signature)
        .map_err(|error| {
            validation_error(format!(
                "rule release ed25519 signature verification failed for {}: {error}",
                release.module_id
            ))
        })
}

fn ensure_non_symlink_distfs_root(distfs_root: &Path) -> Result<(), WorldError> {
    match fs::symlink_metadata(distfs_root) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(validation_error(
                    "distfs_root must be a regular non-symlink directory",
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(WorldError::from(err)),
    }
}

/// Parses `module_hash_index.txt` under `distfs_root`, failing closed on
/// symlinks, non-regular files, malformed lines, or non-canonical SHA-256 digests.
pub fn read_distfs_module_hash_index(
    distfs_root: &Path,
) -> Result<BTreeMap<String, String>, WorldError> {
    ensure_non_symlink_distfs_root(distfs_root)?;
    let index_path = distfs_root.join(BUILTIN_MODULE_HASH_INDEX_FILENAME);
    match fs::symlink_metadata(&index_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err(validation_error(format!(
                    "{} must be a regular non-symlink file",
                    BUILTIN_MODULE_HASH_INDEX_FILENAME
                )));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(err) => return Err(WorldError::from(err)),
    }

    let content = fs::read_to_string(&index_path)?;
    let mut index = BTreeMap::new();
    for (line_no, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let (Some(module_id), Some(hash), None) = (parts.next(), parts.next(), parts.next()) else {
            return Err(validation_error(format!(
                "malformed {} line {}",
                BUILTIN_MODULE_HASH_INDEX_FILENAME,
                line_no + 1
            )));
        };
        if !is_valid_token(module_id) || !is_canonical_lower_hex32(hash) {
            return Err(validation_error(format!(
                "invalid entry in {} line {}",
                BUILTIN_MODULE_HASH_INDEX_FILENAME,
                line_no + 1
            )));
        }
        if let Some(existing) = index.insert(module_id.to_string(), hash.to_string())
            && existing != hash
        {
            return Err(validation_error(format!(
                "conflicting duplicate module_id={module_id} in {}",
                BUILTIN_MODULE_HASH_INDEX_FILENAME
            )));
        }
    }
    Ok(index)
}

fn write_distfs_module_hash_index(
    distfs_root: &Path,
    index: &BTreeMap<String, String>,
) -> Result<(), WorldError> {
    ensure_non_symlink_distfs_root(distfs_root)?;
    fs::create_dir_all(distfs_root)?;
    ensure_non_symlink_distfs_root(distfs_root)?;

    let index_path = distfs_root.join(BUILTIN_MODULE_HASH_INDEX_FILENAME);
    match fs::symlink_metadata(&index_path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
            return Err(validation_error(format!(
                "refusing to replace non-regular {} target",
                BUILTIN_MODULE_HASH_INDEX_FILENAME
            )));
        }
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(WorldError::from(err)),
    }

    let mut content = String::new();
    for (module_id, hash) in index {
        content.push_str(module_id);
        content.push(' ');
        content.push_str(hash);
        content.push('\n');
    }

    static NEXT_TMP_ID: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT_TMP_ID.fetch_add(1, Ordering::Relaxed);
    let tmp_path = distfs_root.join(format!(
        ".{}.tmp.{}.{}",
        BUILTIN_MODULE_HASH_INDEX_FILENAME,
        std::process::id(),
        seq
    ));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_res = (|| -> io::Result<()> {
        let mut tmp_file = opts.open(&tmp_path)?;
        tmp_file.write_all(content.as_bytes())?;
        tmp_file.sync_all()?;
        drop(tmp_file);
        fs::rename(&tmp_path, &index_path)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(WorldError::from(err));
    }
    Ok(())
}

/// Loads and verifies a builtin WASM artifact strictly from local DistFS
/// (`module_hash_index.txt` + SHA-256 [`LocalCasStore`]) without invoking any
/// external fetcher or runtime source compiler subprocess.
pub fn load_verified_builtin_wasm_from_distfs_cas(
    distfs_root: &Path,
    module_id: &str,
    expected_hashes: &[&str],
) -> Result<Vec<u8>, WorldError> {
    if !is_valid_token(module_id) {
        return Err(validation_error("invalid builtin module_id"));
    }
    if expected_hashes.is_empty()
        || expected_hashes
            .iter()
            .any(|hash| !is_canonical_lower_hex32(hash))
    {
        return Err(validation_error("invalid expected SHA-256 hash list"));
    }
    let index = read_distfs_module_hash_index(distfs_root)?;
    let Some(indexed_hash) = index.get(module_id) else {
        return Err(validation_error(format!(
            "missing module_id={module_id} in {}",
            BUILTIN_MODULE_HASH_INDEX_FILENAME
        )));
    };
    if !expected_hashes.contains(&indexed_hash.as_str()) {
        return Err(WorldError::BlobHashMismatch {
            expected: expected_hashes.join(","),
            actual: indexed_hash.clone(),
        });
    }
    let cas = LocalCasStore::new_with_hash_algorithm(distfs_root, HashAlgorithm::Sha256);
    cas.get_verified(indexed_hash)
}

/// Verifies `release`, stores its SHA-256 blob in [`LocalCasStore`], and records
/// `module_id -> expected_sha256` in `module_hash_index.txt` atomically without
/// modifying any pre-existing historical module entries.
pub fn hydrate_versioned_rule_release_to_distfs(
    distfs_root: &Path,
    release: &VersionedBuiltinRuleRelease<'_>,
) -> Result<DistfsRuleReleaseReport, WorldError> {
    verify_rule_release_ed25519_signature(release)?;
    let mut index = read_distfs_module_hash_index(distfs_root)?;
    if let Some(existing_hash) = index.get(release.module_id)
        && existing_hash != release.expected_sha256
    {
        return Err(validation_error(format!(
            "refusing to overwrite existing DistFS hash index entry for module_id={} existing={} candidate={}",
            release.module_id, existing_hash, release.expected_sha256
        )));
    }
    let preserved_index_entries = index
        .keys()
        .filter(|key| key.as_str() != release.module_id)
        .count();

    let cas = LocalCasStore::new_with_hash_algorithm(distfs_root, HashAlgorithm::Sha256);
    cas.put(release.expected_sha256, release.wasm_bytes)?;
    let verified = cas.get_verified(release.expected_sha256)?;
    if verified != release.wasm_bytes {
        return Err(WorldError::BlobHashMismatch {
            expected: release.expected_sha256.to_string(),
            actual: sha256_hex(&verified),
        });
    }

    index.insert(
        release.module_id.to_string(),
        release.expected_sha256.to_string(),
    );
    write_distfs_module_hash_index(distfs_root, &index)?;

    Ok(DistfsRuleReleaseReport {
        module_id: release.module_id.to_string(),
        version: release.version.to_string(),
        sha256: release.expected_sha256.to_string(),
        byte_len: verified.len(),
        preserved_index_entries,
    })
}

/// Audits an existing `distfs_root` to confirm `release` is indexed in
/// `module_hash_index.txt`, passes Ed25519 release signature checks, and loads
/// intact from [`LocalCasStore`].
pub fn verify_versioned_rule_release_in_distfs(
    distfs_root: &Path,
    release: &VersionedBuiltinRuleRelease<'_>,
) -> Result<DistfsRuleReleaseReport, WorldError> {
    verify_rule_release_ed25519_signature(release)?;
    let index = read_distfs_module_hash_index(distfs_root)?;
    let Some(indexed_hash) = index.get(release.module_id) else {
        return Err(validation_error(format!(
            "missing module_id={} in {}",
            release.module_id, BUILTIN_MODULE_HASH_INDEX_FILENAME
        )));
    };
    if indexed_hash != release.expected_sha256 {
        return Err(WorldError::BlobHashMismatch {
            expected: release.expected_sha256.to_string(),
            actual: indexed_hash.clone(),
        });
    }
    let verified = load_verified_builtin_wasm_from_distfs_cas(
        distfs_root,
        release.module_id,
        &[release.expected_sha256],
    )?;
    if verified != release.wasm_bytes {
        return Err(WorldError::BlobHashMismatch {
            expected: release.expected_sha256.to_string(),
            actual: sha256_hex(&verified),
        });
    }
    let preserved_index_entries = index
        .keys()
        .filter(|key| key.as_str() != release.module_id)
        .count();

    Ok(DistfsRuleReleaseReport {
        module_id: release.module_id.to_string(),
        version: release.version.to_string(),
        sha256: release.expected_sha256.to_string(),
        byte_len: verified.len(),
        preserved_index_entries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "oasis7_distfs_rule_release_{label}_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    struct SignedFixture {
        wasm_bytes: Vec<u8>,
        expected_sha256: String,
        source_hash: String,
        build_manifest_hash: String,
        signer_node_id: String,
        signer_public_key_hex: String,
        artifact_signature: String,
    }

    impl SignedFixture {
        fn new() -> Self {
            let wasm_bytes = b"\0asm\x01\x00\x00\x00factory-wear-v0.1.0".to_vec();
            let expected_sha256 = sha256_hex(&wasm_bytes);
            let source_hash = sha256_hex(b"factory_wear_v1_template.rs");
            let build_manifest_hash = sha256_hex(b"build_recipe_v1");
            let signer_node_id = "builtin.rule_plan.release.signer.v1".to_string();
            let signing_key = SigningKey::from_bytes(&[0x42; 32]);
            let signer_public_key_hex = hex::encode(signing_key.verifying_key().to_bytes());
            let payload = signing_payload_v1(
                &expected_sha256,
                &source_hash,
                &build_manifest_hash,
                &signer_node_id,
            );
            let artifact_signature = format!(
                "{RULE_RELEASE_SIGNATURE_PREFIX_ED25519_V1}{}",
                hex::encode(signing_key.sign(&payload).to_bytes())
            );
            Self {
                wasm_bytes,
                expected_sha256,
                source_hash,
                build_manifest_hash,
                signer_node_id,
                signer_public_key_hex,
                artifact_signature,
            }
        }

        fn as_release(&self) -> VersionedBuiltinRuleRelease<'_> {
            VersionedBuiltinRuleRelease {
                module_id: "module.rule_plan.factory_wear_v1",
                version: "0.1.0",
                expected_sha256: &self.expected_sha256,
                wasm_bytes: &self.wasm_bytes,
                source_hash: &self.source_hash,
                build_manifest_hash: &self.build_manifest_hash,
                signer_node_id: &self.signer_node_id,
                signer_public_key_hex: &self.signer_public_key_hex,
                artifact_signature: &self.artifact_signature,
            }
        }
    }

    #[test]
    fn hydrate_and_verify_preserves_37_historical_builtin_index_entries() {
        let dir = unique_temp_dir("preserve_37");
        let mut historical = BTreeMap::new();
        for idx in 0..37 {
            let id = format!("legacy.builtin.module.{idx:02}");
            let digest = sha256_hex(id.as_bytes());
            historical.insert(id, digest);
        }
        write_distfs_module_hash_index(&dir, &historical).expect("seed 37 historical entries");

        let fixture = SignedFixture::new();
        let release = fixture.as_release();
        let hydrated =
            hydrate_versioned_rule_release_to_distfs(&dir, &release).expect("hydrate release");
        assert_eq!(hydrated.preserved_index_entries, 37);
        assert_eq!(hydrated.byte_len, fixture.wasm_bytes.len());

        let hydrated_again =
            hydrate_versioned_rule_release_to_distfs(&dir, &release).expect("idempotent hydrate");
        assert_eq!(hydrated_again, hydrated);

        let verified =
            verify_versioned_rule_release_in_distfs(&dir, &release).expect("verify release");
        assert_eq!(verified, hydrated);

        let loaded = load_verified_builtin_wasm_from_distfs_cas(
            &dir,
            release.module_id,
            &[release.expected_sha256],
        )
        .expect("strict local CAS + index load");
        assert_eq!(loaded, fixture.wasm_bytes);

        let index = read_distfs_module_hash_index(&dir).expect("read index");
        assert_eq!(index.len(), 38);
        for (legacy_id, legacy_hash) in &historical {
            assert_eq!(index.get(legacy_id), Some(legacy_hash));
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_conflicting_hash_overwrite_symlinks_and_tampered_signature_or_blob() {
        let dir = unique_temp_dir("negative");
        let fixture = SignedFixture::new();
        let release = fixture.as_release();

        let mut bad_sig = release;
        let wrong_key = hex::encode(
            SigningKey::from_bytes(&[0x99; 32])
                .verifying_key()
                .to_bytes(),
        );
        bad_sig.signer_public_key_hex = &wrong_key;
        assert!(matches!(
            hydrate_versioned_rule_release_to_distfs(&dir, &bad_sig),
            Err(WorldError::DistributedValidationFailed { .. })
        ));

        let mut bad_bytes = release;
        bad_bytes.wasm_bytes = b"\0asm\x01\x00\x00\x00tampered";
        assert!(matches!(
            hydrate_versioned_rule_release_to_distfs(&dir, &bad_bytes),
            Err(WorldError::BlobHashMismatch { .. })
        ));

        #[cfg(unix)]
        {
            let dangling = dir.join(BUILTIN_MODULE_HASH_INDEX_FILENAME);
            std::os::unix::fs::symlink(dir.join("nonexistent-target"), &dangling)
                .expect("create dangling symlink");
            assert!(matches!(
                read_distfs_module_hash_index(&dir),
                Err(WorldError::DistributedValidationFailed { .. })
            ));
            assert!(matches!(
                hydrate_versioned_rule_release_to_distfs(&dir, &release),
                Err(WorldError::DistributedValidationFailed { .. })
            ));
            fs::remove_file(&dangling).expect("remove symlink");
        }

        hydrate_versioned_rule_release_to_distfs(&dir, &release).expect("initial hydrate");

        let mut preexisting = read_distfs_module_hash_index(&dir).expect("index");
        preexisting.insert(
            release.module_id.to_string(),
            sha256_hex(b"conflicting-historical-digest"),
        );
        write_distfs_module_hash_index(&dir, &preexisting).expect("write conflicting index");
        assert!(matches!(
            hydrate_versioned_rule_release_to_distfs(&dir, &release),
            Err(WorldError::DistributedValidationFailed { .. })
        ));
        assert!(matches!(
            verify_versioned_rule_release_in_distfs(&dir, &release),
            Err(WorldError::BlobHashMismatch { .. })
        ));
        assert!(matches!(
            load_verified_builtin_wasm_from_distfs_cas(
                &dir,
                release.module_id,
                &[release.expected_sha256],
            ),
            Err(WorldError::BlobHashMismatch { .. })
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
