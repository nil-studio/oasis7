//! Versioned `rule_plan` builtin WASM artifact and signed `schema_version: 2`
//! release identity support (`module.rule_plan.factory_wear_v1` `0.1.0`, #9175).
//!
//! Historical M1/M4/M5 builtin module manifests (37 modules total, including M4's
//! 22 frozen IDs) remain completely untouched. New governed `RulePlan` business
//! modules live under the dedicated `"rule_plan"` builtin module set with real
//! Ed25519 `modsig:ed25519:v1:` release signatures and DistFS CAS hydration.
//!
//! To preserve the `cargo-dev-architecture.json` ring boundary (`oasis7_runtime`
//! must not depend on `oasis7_distfs` in non-test `[dependencies]`), Runtime
//! executes local SHA-256 [`oasis7_cas::LocalCasStore`], non-symlink atomic
//! `module_hash_index.txt`, and Ed25519 release signature verification directly
//! over `oasis7_cas` and `ed25519_dalek`, matching `oasis7_wasm_materializer::builtin_rule_release`
//! byte-for-byte.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use oasis7_cas::{BlobStore, HashAlgorithm, LocalCasStore};

use super::{
    BuiltinReleaseManifestEntry, GovernanceFinalityCertificate, Manifest, ModuleAbiContract,
    ModuleArtifactIdentity, ModuleChangeSet, ModuleKind, ModuleLimits, ModuleManifest,
    ModuleRegistry, ModuleRole, ProposalDecision, ProposalId, WorldError,
    builtin_wasm_materializer::{hash_manifest_for_module, parse_builtin_module_ids_manifest},
    util::sha256_hex,
    world::World,
};

pub const RULE_PLAN_BUILTIN_MODULE_SET: &str = "rule_plan";
pub const RULE_FACTORY_WEAR_V1_MODULE_ID: &str = "module.rule_plan.factory_wear_v1";
pub const RULE_FACTORY_WEAR_V0_1_0_VERSION: &str = "0.1.0";
pub const RULE_FACTORY_WEAR_RELEASE_SIGNER_NODE_ID: &str = "builtin.rule_plan.release.signer.v1";
pub const RULE_FACTORY_WEAR_RELEASE_SIGNER_PUBLIC_KEY_HEX: &str =
    "2cba27882e45293ce6a2aa9a69ea7334d80f9bb37ad53961c65636ed23085d13";

const BUILTIN_MODULE_HASH_INDEX_FILENAME: &str = "module_hash_index.txt";

const RULE_FACTORY_WEAR_V0_1_0_HASH_MANIFEST: &str =
    include_str!("world/artifacts/rule_factory_wear_v0_1_0.sha256");
const RULE_FACTORY_WEAR_V0_1_0_MODULE_IDS_MANIFEST: &str =
    include_str!("world/artifacts/rule_factory_wear_v0_1_0_module_ids.txt");
const RULE_FACTORY_WEAR_V0_1_0_IDENTITY_MANIFEST: &str =
    include_str!("world/fixtures/rule_factory_wear_v0_1_0/rule_factory_wear_v0_1_0.identity.json");
const RULE_FACTORY_WEAR_V0_1_0_ARTIFACT_BYTES: &[u8] =
    include_bytes!("world/fixtures/rule_factory_wear_v0_1_0/rule_factory_wear_v0_1_0.bin");

const RULE_FACTORY_WEAR_DEFAULT_MAX_MEM_BYTES: u64 = 16 * 1024 * 1024;
const RULE_FACTORY_WEAR_DEFAULT_MAX_GAS: u64 = 2_000_000;
const RULE_FACTORY_WEAR_DEFAULT_MAX_CALL_RATE: u32 = 64;
const RULE_FACTORY_WEAR_DEFAULT_MAX_OUTPUT_BYTES: u64 = 262_144;
const RULE_FACTORY_WEAR_DEFAULT_MAX_EMITS: u32 = 1;

/// Verified hydration / audit report for a versioned `rule_plan` artifact in DistFS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleBuiltinDistfsReport {
    pub module_id: String,
    pub version: String,
    pub sha256: String,
    pub byte_len: usize,
    pub preserved_index_entries: usize,
}

fn is_canonical_lower_hex32(value: &str) -> bool {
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

fn invalid_module_change(reason: impl Into<String>) -> WorldError {
    WorldError::ModuleChangeInvalid {
        reason: reason.into(),
    }
}

fn decode_lower_hex_exact<const N: usize>(value: &str, field: &str) -> Result<[u8; N], WorldError> {
    if value.len() != N * 2
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(invalid_module_change(format!(
            "invalid canonical lowercase hex for {field}"
        )));
    }
    let mut out = [0_u8; N];
    hex::decode_to_slice(value, &mut out)
        .map_err(|error| invalid_module_change(format!("failed to decode {field}: {error}")))?;
    Ok(out)
}

fn verify_ed25519_release_identity(
    module_id: &str,
    wasm_hash: &str,
    identity: &ModuleArtifactIdentity,
    signer_public_key_hex: &str,
) -> Result<(), WorldError> {
    if !is_valid_token(module_id) || !is_canonical_lower_hex32(wasm_hash) {
        return Err(invalid_module_change(
            "invalid rule_plan release digest or module_id",
        ));
    }
    if identity.signature_scheme != ModuleArtifactIdentity::SIGNATURE_SCHEME_ED25519 {
        return Err(invalid_module_change(format!(
            "expected ed25519 signature_scheme for {module_id}, got {}",
            identity.signature_scheme
        )));
    }
    if !is_canonical_lower_hex32(&identity.source_hash)
        || !is_canonical_lower_hex32(&identity.build_manifest_hash)
    {
        return Err(invalid_module_change(format!(
            "non-canonical source_hash or build_manifest_hash for {module_id}"
        )));
    }
    let sig_hex = identity
        .artifact_signature
        .strip_prefix(ModuleArtifactIdentity::SIGNATURE_PREFIX_ED25519_V1)
        .ok_or_else(|| {
            invalid_module_change(format!("missing modsig:ed25519:v1: prefix for {module_id}"))
        })?;
    let pub_bytes = decode_lower_hex_exact::<32>(signer_public_key_hex, "signer_public_key")?;
    let sig_bytes = decode_lower_hex_exact::<64>(sig_hex, "artifact_signature")?;
    let verifying_key = VerifyingKey::from_bytes(&pub_bytes)
        .map_err(|err| invalid_module_change(format!("invalid release verifying key: {err}")))?;
    let signature = Signature::from_bytes(&sig_bytes);
    let payload = ModuleArtifactIdentity::signing_payload_v1(
        wasm_hash,
        &identity.source_hash,
        &identity.build_manifest_hash,
        &identity.signer_node_id,
    );
    verifying_key
        .verify(payload.as_slice(), &signature)
        .map_err(|err| {
            invalid_module_change(format!(
                "rule_plan release signature verification failed for {module_id}: {err}"
            ))
        })
}

fn ensure_non_symlink_distfs_root(distfs_root: &Path) -> Result<(), WorldError> {
    match fs::symlink_metadata(distfs_root) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(invalid_module_change(
                    "distfs_root must be a regular non-symlink directory",
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(WorldError::Io(err.to_string())),
    }
}

fn read_distfs_hash_index_strict(
    distfs_root: &Path,
) -> Result<BTreeMap<String, String>, WorldError> {
    ensure_non_symlink_distfs_root(distfs_root)?;
    let index_path = distfs_root.join(BUILTIN_MODULE_HASH_INDEX_FILENAME);
    match fs::symlink_metadata(&index_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err(invalid_module_change(format!(
                    "{BUILTIN_MODULE_HASH_INDEX_FILENAME} must be a regular non-symlink file"
                )));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(err) => return Err(WorldError::Io(err.to_string())),
    }
    let content = fs::read_to_string(&index_path).map_err(|e| WorldError::Io(e.to_string()))?;
    let mut index = BTreeMap::new();
    for (line_no, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let (Some(module_id), Some(hash), None) = (parts.next(), parts.next(), parts.next()) else {
            return Err(invalid_module_change(format!(
                "malformed {BUILTIN_MODULE_HASH_INDEX_FILENAME} line {}",
                line_no + 1
            )));
        };
        if !is_valid_token(module_id) || !is_canonical_lower_hex32(hash) {
            return Err(invalid_module_change(format!(
                "invalid entry in {BUILTIN_MODULE_HASH_INDEX_FILENAME} line {}",
                line_no + 1
            )));
        }
        if let Some(existing) = index.insert(module_id.to_string(), hash.to_string())
            && existing != hash
        {
            return Err(invalid_module_change(format!(
                "conflicting duplicate module_id={module_id} in {BUILTIN_MODULE_HASH_INDEX_FILENAME}"
            )));
        }
    }
    Ok(index)
}

fn write_distfs_hash_index_atomic(
    distfs_root: &Path,
    index: &BTreeMap<String, String>,
) -> Result<(), WorldError> {
    ensure_non_symlink_distfs_root(distfs_root)?;
    fs::create_dir_all(distfs_root).map_err(|e| WorldError::Io(e.to_string()))?;
    ensure_non_symlink_distfs_root(distfs_root)?;
    let index_path = distfs_root.join(BUILTIN_MODULE_HASH_INDEX_FILENAME);
    match fs::symlink_metadata(&index_path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
            return Err(invalid_module_change(format!(
                "refusing to replace non-regular {BUILTIN_MODULE_HASH_INDEX_FILENAME} target"
            )));
        }
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(WorldError::Io(err.to_string())),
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
        ".{BUILTIN_MODULE_HASH_INDEX_FILENAME}.rt_tmp.{}.{seq}",
        std::process::id()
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
        return Err(WorldError::Io(err.to_string()));
    }
    Ok(())
}

/// Loads and verifies a `"rule_plan"` builtin WASM artifact strictly from local
/// DistFS (`module_hash_index.txt` + SHA-256 [`LocalCasStore`]) without invoking
/// external fetchers or runtime source-compiler subprocesses.
pub(crate) fn load_verified_rule_plan_wasm_from_distfs_cas(
    distfs_root: &Path,
    module_id: &str,
    expected_hashes: &[&str],
) -> Result<Vec<u8>, WorldError> {
    if !is_valid_token(module_id) {
        return Err(invalid_module_change("invalid rule_plan module_id"));
    }
    if expected_hashes.is_empty()
        || expected_hashes
            .iter()
            .any(|hash| !is_canonical_lower_hex32(hash))
    {
        return Err(invalid_module_change("invalid expected SHA-256 hash list"));
    }
    let index = read_distfs_hash_index_strict(distfs_root)?;
    let Some(indexed_hash) = index.get(module_id) else {
        return Err(invalid_module_change(format!(
            "missing module_id={module_id} in {BUILTIN_MODULE_HASH_INDEX_FILENAME}"
        )));
    };
    if !expected_hashes.contains(&indexed_hash.as_str()) {
        return Err(WorldError::BlobHashMismatch {
            expected: expected_hashes.join(","),
            actual: indexed_hash.clone(),
        });
    }
    let cas = LocalCasStore::new_with_hash_algorithm(distfs_root, HashAlgorithm::Sha256);
    Ok(cas.get_verified(indexed_hash)?)
}

pub fn rule_factory_wear_v0_1_0_module_ids() -> Vec<&'static str> {
    parse_builtin_module_ids_manifest(RULE_FACTORY_WEAR_V0_1_0_MODULE_IDS_MANIFEST)
}

pub fn rule_builtin_manifest_hash_tokens(module_id: &str) -> Option<Vec<String>> {
    hash_manifest_for_module(RULE_FACTORY_WEAR_V0_1_0_HASH_MANIFEST, module_id)
        .map(|tokens| tokens.into_iter().map(str::to_string).collect())
}

pub fn rule_factory_wear_v0_1_0_expected_sha256() -> Result<&'static str, WorldError> {
    let hashes = hash_manifest_for_module(
        RULE_FACTORY_WEAR_V0_1_0_HASH_MANIFEST,
        RULE_FACTORY_WEAR_V1_MODULE_ID,
    )
    .ok_or_else(|| {
        invalid_module_change(format!(
            "missing rule_plan builtin hash manifest entry for module_id={RULE_FACTORY_WEAR_V1_MODULE_ID}"
        ))
    })?;
    hashes.first().copied().ok_or_else(|| {
        invalid_module_change(format!(
            "empty rule_plan builtin hash manifest entry for module_id={RULE_FACTORY_WEAR_V1_MODULE_ID}"
        ))
    })
}

/// Returns verified embedded artifact bytes for a `"rule_plan"` builtin module,
/// checking both the `.sha256` manifest digest and the Ed25519 release signature.
pub(crate) fn rule_builtin_wasm_module_artifact_bytes(
    module_id: &str,
) -> Result<Vec<u8>, WorldError> {
    let expected_hashes =
        hash_manifest_for_module(RULE_FACTORY_WEAR_V0_1_0_HASH_MANIFEST, module_id).ok_or_else(
            || {
                invalid_module_change(format!(
                    "missing builtin wasm hash manifest entry for module_id={module_id}"
                ))
            },
        )?;
    if module_id != RULE_FACTORY_WEAR_V1_MODULE_ID {
        return Err(invalid_module_change(format!(
            "unsupported rule_plan builtin module_id={module_id}"
        )));
    }
    let actual_sha256 = sha256_hex(RULE_FACTORY_WEAR_V0_1_0_ARTIFACT_BYTES);
    if !expected_hashes.contains(&actual_sha256.as_str()) {
        return Err(WorldError::BlobHashMismatch {
            expected: expected_hashes.join(","),
            actual: actual_sha256,
        });
    }
    let identity = rule_builtin_module_artifact_identity(module_id, &actual_sha256)?;
    verify_ed25519_release_identity(
        module_id,
        &actual_sha256,
        &identity,
        RULE_FACTORY_WEAR_RELEASE_SIGNER_PUBLIC_KEY_HEX,
    )?;
    Ok(RULE_FACTORY_WEAR_V0_1_0_ARTIFACT_BYTES.to_vec())
}

pub fn rule_builtin_module_artifact_identity(
    module_id: &str,
    wasm_hash: &str,
) -> Result<ModuleArtifactIdentity, WorldError> {
    super::builtin_wasm_identity_manifest::module_artifact_identity_from_manifest(
        RULE_FACTORY_WEAR_V0_1_0_IDENTITY_MANIFEST,
        "rule_factory_wear_v0_1_0.identity.json",
        module_id,
        wasm_hash,
    )
}

/// Hydrates `module.rule_plan.factory_wear_v1` (`0.1.0`) into `distfs_root`'s
/// SHA-256 [`LocalCasStore`] and `module_hash_index.txt` atomically without
/// modifying any pre-existing historical M1/M4/M5 index entries.
pub fn hydrate_rule_factory_wear_v0_1_0_to_distfs(
    distfs_root: &Path,
) -> Result<RuleBuiltinDistfsReport, WorldError> {
    let expected_sha256 = rule_factory_wear_v0_1_0_expected_sha256()?;
    let bytes = rule_builtin_wasm_module_artifact_bytes(RULE_FACTORY_WEAR_V1_MODULE_ID)?;
    let mut index = read_distfs_hash_index_strict(distfs_root)?;
    if let Some(existing) = index.get(RULE_FACTORY_WEAR_V1_MODULE_ID)
        && existing != expected_sha256
    {
        return Err(invalid_module_change(format!(
            "refusing to overwrite existing DistFS hash index entry for module_id={RULE_FACTORY_WEAR_V1_MODULE_ID}"
        )));
    }
    let preserved_index_entries = index
        .keys()
        .filter(|k| k.as_str() != RULE_FACTORY_WEAR_V1_MODULE_ID)
        .count();

    let cas = LocalCasStore::new_with_hash_algorithm(distfs_root, HashAlgorithm::Sha256);
    cas.put(expected_sha256, &bytes)?;
    let verified = cas.get_verified(expected_sha256)?;
    if verified != bytes {
        return Err(WorldError::BlobHashMismatch {
            expected: expected_sha256.to_string(),
            actual: sha256_hex(&verified),
        });
    }
    index.insert(
        RULE_FACTORY_WEAR_V1_MODULE_ID.to_string(),
        expected_sha256.to_string(),
    );
    write_distfs_hash_index_atomic(distfs_root, &index)?;

    Ok(RuleBuiltinDistfsReport {
        module_id: RULE_FACTORY_WEAR_V1_MODULE_ID.to_string(),
        version: RULE_FACTORY_WEAR_V0_1_0_VERSION.to_string(),
        sha256: expected_sha256.to_string(),
        byte_len: verified.len(),
        preserved_index_entries,
    })
}

/// Verifies that `distfs_root` contains an intact, Ed25519-signed
/// `module.rule_plan.factory_wear_v1` (`0.1.0`) CAS blob and hash index entry.
pub fn verify_rule_factory_wear_v0_1_0_in_distfs(
    distfs_root: &Path,
) -> Result<RuleBuiltinDistfsReport, WorldError> {
    let expected_sha256 = rule_factory_wear_v0_1_0_expected_sha256()?;
    let expected_bytes = rule_builtin_wasm_module_artifact_bytes(RULE_FACTORY_WEAR_V1_MODULE_ID)?;
    let index = read_distfs_hash_index_strict(distfs_root)?;
    let verified = load_verified_rule_plan_wasm_from_distfs_cas(
        distfs_root,
        RULE_FACTORY_WEAR_V1_MODULE_ID,
        &[expected_sha256],
    )?;
    if verified != expected_bytes {
        return Err(WorldError::BlobHashMismatch {
            expected: expected_sha256.to_string(),
            actual: sha256_hex(&verified),
        });
    }
    let preserved_index_entries = index
        .keys()
        .filter(|k| k.as_str() != RULE_FACTORY_WEAR_V1_MODULE_ID)
        .count();

    Ok(RuleBuiltinDistfsReport {
        module_id: RULE_FACTORY_WEAR_V1_MODULE_ID.to_string(),
        version: RULE_FACTORY_WEAR_V0_1_0_VERSION.to_string(),
        sha256: expected_sha256.to_string(),
        byte_len: verified.len(),
        preserved_index_entries,
    })
}

/// Builds the canonical [`ModuleManifest`] for `module.rule_plan.factory_wear_v1`
/// (`0.1.0`), satisfying `RulePlan` pure-domain `wasm-1` candidate constraints.
pub fn build_rule_factory_wear_v0_1_0_module_manifest(
    wasm_hash: String,
    artifact_identity: ModuleArtifactIdentity,
) -> ModuleManifest {
    ModuleManifest {
        module_id: RULE_FACTORY_WEAR_V1_MODULE_ID.to_string(),
        name: "Factory Wear Pure Rule v1".to_string(),
        version: RULE_FACTORY_WEAR_V0_1_0_VERSION.to_string(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Domain,
        wasm_hash,
        interface_version: "wasm-1".to_string(),
        exports: vec!["call".to_string()],
        subscriptions: Vec::new(),
        required_caps: Vec::new(),
        abi_contract: ModuleAbiContract {
            abi_version: Some(1),
            input_schema: Some("runtime.rule_batch.v1".to_string()),
            output_schema: Some("runtime.rule_result.v1".to_string()),
            cap_slots: BTreeMap::new(),
            policy_hooks: Vec::new(),
            gameplay: None,
            declarations: Default::default(),
        },
        artifact_identity: Some(artifact_identity),
        limits: ModuleLimits {
            max_mem_bytes: RULE_FACTORY_WEAR_DEFAULT_MAX_MEM_BYTES,
            max_gas: RULE_FACTORY_WEAR_DEFAULT_MAX_GAS,
            max_call_rate: RULE_FACTORY_WEAR_DEFAULT_MAX_CALL_RATE,
            max_output_bytes: RULE_FACTORY_WEAR_DEFAULT_MAX_OUTPUT_BYTES,
            max_effects: 0,
            max_emits: RULE_FACTORY_WEAR_DEFAULT_MAX_EMITS,
        },
    }
}

/// Verifies release signer binding, online `"rule_plan"` manifest entry, and
/// DistFS CAS/index state (when `distfs_root` is supplied), then stages and
/// approves an **inactive** registration proposal (`Active-Path-Impact: None`)
/// without forging local finality.
pub fn stage_rule_factory_wear_v0_1_0_inactive_proposal(
    world: &mut World,
    actor: impl Into<String>,
    distfs_root: Option<&Path>,
) -> Result<(Option<ProposalId>, String), WorldError> {
    let actor = actor.into();
    if let Some(existing_key) =
        world.node_identity_public_key(RULE_FACTORY_WEAR_RELEASE_SIGNER_NODE_ID)
    {
        if existing_key != RULE_FACTORY_WEAR_RELEASE_SIGNER_PUBLIC_KEY_HEX {
            return Err(invalid_module_change(format!(
                "conflicting signer public key bound for {RULE_FACTORY_WEAR_RELEASE_SIGNER_NODE_ID}"
            )));
        }
    } else {
        world.bind_node_identity(
            RULE_FACTORY_WEAR_RELEASE_SIGNER_NODE_ID,
            RULE_FACTORY_WEAR_RELEASE_SIGNER_PUBLIC_KEY_HEX,
        )?;
    }

    let expected_sha256 = rule_factory_wear_v0_1_0_expected_sha256()?.to_string();
    let identity =
        rule_builtin_module_artifact_identity(RULE_FACTORY_WEAR_V1_MODULE_ID, &expected_sha256)?;
    let mut artifact_identities = BTreeMap::new();
    artifact_identities.insert(expected_sha256.clone(), identity);
    world.upsert_builtin_release_manifest_entry(
        RULE_PLAN_BUILTIN_MODULE_SET,
        RULE_FACTORY_WEAR_V1_MODULE_ID,
        BuiltinReleaseManifestEntry {
            hash_tokens: vec![expected_sha256.clone()],
            artifact_identities,
        },
    )?;

    let artifact_bytes = match distfs_root {
        Some(root) => {
            verify_rule_factory_wear_v0_1_0_in_distfs(root)?;
            world.load_builtin_wasm_artifact_for_module_from_distfs(
                RULE_PLAN_BUILTIN_MODULE_SET,
                RULE_FACTORY_WEAR_V1_MODULE_ID,
                root,
            )?
        }
        None => rule_builtin_wasm_module_artifact_bytes(RULE_FACTORY_WEAR_V1_MODULE_ID)?,
    };
    let wasm_hash = sha256_hex(&artifact_bytes);
    if wasm_hash != expected_sha256 {
        return Err(WorldError::BlobHashMismatch {
            expected: expected_sha256,
            actual: wasm_hash,
        });
    }

    let record_key = ModuleRegistry::record_key(
        RULE_FACTORY_WEAR_V1_MODULE_ID,
        RULE_FACTORY_WEAR_V0_1_0_VERSION,
    );
    if world.module_registry.records.contains_key(&record_key) {
        return Ok((None, wasm_hash));
    }

    world.register_module_artifact(wasm_hash.clone(), &artifact_bytes)?;
    let resolved_identity = world.resolve_builtin_module_artifact_identity(
        RULE_PLAN_BUILTIN_MODULE_SET,
        RULE_FACTORY_WEAR_V1_MODULE_ID,
        &wasm_hash,
    )?;
    let module_manifest =
        build_rule_factory_wear_v0_1_0_module_manifest(wasm_hash.clone(), resolved_identity);

    let mut changes = ModuleChangeSet::default();
    changes.register.push(module_manifest);
    let mut content = serde_json::Map::new();
    content.insert(
        "module_changes".to_string(),
        serde_json::to_value(&changes)?,
    );
    let manifest = Manifest {
        version: world.manifest().version.saturating_add(1),
        content: serde_json::Value::Object(content),
    };
    let proposal_id = world.propose_manifest_update(manifest, actor.clone())?;
    world.shadow_proposal(proposal_id)?;
    world.approve_proposal(proposal_id, actor, ProposalDecision::Approve)?;

    Ok((Some(proposal_id), wasm_hash))
}

/// Registers `module.rule_plan.factory_wear_v1` (`0.1.0`) **inactive** using an
/// explicit [`GovernanceFinalityCertificate`] builder (required when
/// `ReleaseSecurityPolicy::allow_local_finality_signing == false`).
pub fn register_rule_factory_wear_v0_1_0_inactive_with_finality(
    world: &mut World,
    actor: impl Into<String>,
    distfs_root: Option<&Path>,
    build_finality: impl FnOnce(&World, ProposalId) -> Result<GovernanceFinalityCertificate, WorldError>,
) -> Result<String, WorldError> {
    let (staged_proposal, wasm_hash) =
        stage_rule_factory_wear_v0_1_0_inactive_proposal(world, actor, distfs_root)?;
    if let Some(proposal_id) = staged_proposal {
        let certificate = build_finality(world, proposal_id)?;
        world.apply_proposal_with_finality(proposal_id, &certificate)?;
    }
    Ok(wasm_hash)
}

/// Registers `module.rule_plan.factory_wear_v1` (`0.1.0`) **inactive** via the
/// local proposal application path (permitted only when
/// `allow_local_finality_signing == true`; fails closed under production policy
/// without external finality).
pub fn register_rule_factory_wear_v0_1_0_inactive(
    world: &mut World,
    actor: impl Into<String>,
    distfs_root: Option<&Path>,
) -> Result<String, WorldError> {
    let (staged_proposal, wasm_hash) =
        stage_rule_factory_wear_v0_1_0_inactive_proposal(world, actor, distfs_root)?;
    if let Some(proposal_id) = staged_proposal {
        world.apply_proposal(proposal_id)?;
    }
    Ok(wasm_hash)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_wasm_materializer::builtin_rule_release::{
        VersionedBuiltinRuleRelease, hydrate_versioned_rule_release_to_distfs,
        verify_versioned_rule_release_in_distfs,
    };
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_distfs(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "oasis7_runtime_rule_factory_wear_{label}_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp distfs");
        dir
    }

    #[test]
    fn versioned_factory_wear_identity_and_distfs_production_registration_stay_inactive() {
        assert_eq!(
            rule_factory_wear_v0_1_0_module_ids(),
            vec![RULE_FACTORY_WEAR_V1_MODULE_ID]
        );
        let expected_hash = rule_factory_wear_v0_1_0_expected_sha256().expect("expected sha256");
        let bytes =
            rule_builtin_wasm_module_artifact_bytes(RULE_FACTORY_WEAR_V1_MODULE_ID).expect("bytes");
        assert_eq!(bytes.get(..4), Some(b"\0asm".as_slice()));
        assert_eq!(sha256_hex(&bytes), expected_hash);

        let identity =
            rule_builtin_module_artifact_identity(RULE_FACTORY_WEAR_V1_MODULE_ID, expected_hash)
                .expect("schema v2 ed25519 identity");
        assert!(identity.is_complete());
        assert_eq!(identity.signature_scheme, "ed25519");
        assert_eq!(
            identity.signer_node_id,
            RULE_FACTORY_WEAR_RELEASE_SIGNER_NODE_ID
        );
        assert!(
            identity
                .artifact_signature
                .starts_with("modsig:ed25519:v1:")
        );

        // Cross-crate interoperability: hydrate via `oasis7_wasm_materializer::builtin_rule_release`
        // and verify/register via `oasis7_runtime`!
        let distfs_dir = unique_temp_distfs("prod_policy");
        let distfs_release = VersionedBuiltinRuleRelease {
            module_id: RULE_FACTORY_WEAR_V1_MODULE_ID,
            version: RULE_FACTORY_WEAR_V0_1_0_VERSION,
            expected_sha256: expected_hash,
            wasm_bytes: &bytes,
            source_hash: &identity.source_hash,
            build_manifest_hash: &identity.build_manifest_hash,
            signer_node_id: &identity.signer_node_id,
            signer_public_key_hex: RULE_FACTORY_WEAR_RELEASE_SIGNER_PUBLIC_KEY_HEX,
            artifact_signature: &identity.artifact_signature,
        };
        let distfs_report =
            hydrate_versioned_rule_release_to_distfs(&distfs_dir, &distfs_release).expect("distfs");
        assert_eq!(distfs_report.sha256, expected_hash);
        assert_eq!(
            verify_versioned_rule_release_in_distfs(&distfs_dir, &distfs_release)
                .expect("distfs verify"),
            distfs_report
        );
        let rt_report =
            verify_rule_factory_wear_v0_1_0_in_distfs(&distfs_dir).expect("runtime verify");
        assert_eq!(rt_report.sha256, expected_hash);
        assert_eq!(rt_report.byte_len, bytes.len());

        // Under strict production release security policy (`allow_local_finality_signing == false`),
        // `register_rule_factory_wear_v0_1_0_inactive` fails closed without external finality.
        let mut blocked_world = World::new();
        blocked_world.enable_production_release_policy();
        assert!(matches!(
            register_rule_factory_wear_v0_1_0_inactive(
                &mut blocked_world,
                "governance",
                Some(&distfs_dir)
            ),
            Err(WorldError::GovernancePolicyInvalid { .. })
        ));

        // With an explicit GovernanceFinalityCertificate under production release policy,
        // registration materializes strictly from DistFS (`module_hash_index.txt` + CAS),
        // verifies the Ed25519 signature, records the versioned manifest, and keeps the
        // module INACTIVE (`Active-Path-Impact: None`).
        let mut world = World::new();
        world.enable_production_release_policy();
        let registered_hash = register_rule_factory_wear_v0_1_0_inactive_with_finality(
            &mut world,
            "governance",
            Some(&distfs_dir),
            |w, proposal_id| w.build_local_finality_certificate(proposal_id),
        )
        .expect("register inactive with finality under production release policy");
        assert_eq!(registered_hash, expected_hash);

        let record_key = ModuleRegistry::record_key(
            RULE_FACTORY_WEAR_V1_MODULE_ID,
            RULE_FACTORY_WEAR_V0_1_0_VERSION,
        );
        assert!(world.module_registry().records.contains_key(&record_key));
        assert!(
            !world
                .module_registry()
                .active
                .contains_key(RULE_FACTORY_WEAR_V1_MODULE_ID),
            "versioned rule_plan artifact registration must not activate production WASM execution"
        );

        // Removing `module_hash_index.txt` must fail closed even though the CAS blob still exists.
        fs::remove_file(distfs_dir.join("module_hash_index.txt")).expect("remove index");
        let mut missing_index_world = World::new();
        missing_index_world.enable_production_release_policy();
        assert!(
            stage_rule_factory_wear_v0_1_0_inactive_proposal(
                &mut missing_index_world,
                "governance",
                Some(&distfs_dir),
            )
            .is_err()
        );

        // Historical M1, M4 (22 IDs), and M5 (total 37 legacy modules) remain intact.
        let m4_ids: Vec<&str> = include_str!("world/artifacts/m4_builtin_module_ids.txt")
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        let m1_ids: Vec<&str> = include_str!("world/artifacts/m1_builtin_module_ids.txt")
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        let m5_ids: Vec<&str> = include_str!("world/artifacts/m5_builtin_module_ids.txt")
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        assert_eq!(m4_ids.len(), 22);
        assert_eq!(m1_ids.len() + m4_ids.len() + m5_ids.len(), 37);
        assert!(!m4_ids.contains(&RULE_FACTORY_WEAR_V1_MODULE_ID));

        let _ = fs::remove_dir_all(&distfs_dir);
    }
}
