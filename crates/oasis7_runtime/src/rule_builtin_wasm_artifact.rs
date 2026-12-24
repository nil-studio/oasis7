//! Versioned `rule_plan` builtin WASM artifact and signed `schema_version: 2`
//! release identity support (`module.rule_plan.factory_wear_v1` `0.1.0`, #9175).
//!
//! Historical M1/M4/M5 builtin module manifests (37 modules total, including M4's
//! 22 frozen IDs) remain completely untouched. New governed `RulePlan` business
//! modules live under the dedicated `"rule_plan"` builtin module set with real
//! Ed25519 `modsig:ed25519:v1:` release signatures and DistFS CAS hydration.
//!
//! Runtime delegates Ed25519 release signature verification, non-symlink atomic
//! `module_hash_index.txt` persistence, and SHA-256 DistFS CAS hydration directly to
//! [`oasis7_wasm_materializer::builtin_rule_release`].

use std::collections::BTreeMap;
use std::path::Path;

use oasis7_wasm_materializer::builtin_rule_release::{
    DistfsRuleReleaseReport, VersionedBuiltinRuleRelease, hydrate_versioned_rule_release_to_distfs,
    load_verified_builtin_wasm_from_distfs_cas, verify_rule_release_ed25519_signature,
    verify_versioned_rule_release_in_distfs,
};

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

impl From<DistfsRuleReleaseReport> for RuleBuiltinDistfsReport {
    fn from(report: DistfsRuleReleaseReport) -> Self {
        Self {
            module_id: report.module_id,
            version: report.version,
            sha256: report.sha256,
            byte_len: report.byte_len,
            preserved_index_entries: report.preserved_index_entries,
        }
    }
}

fn invalid_module_change(reason: impl Into<String>) -> WorldError {
    WorldError::ModuleChangeInvalid {
        reason: reason.into(),
    }
}

fn map_rule_release_error(err: impl Into<WorldError>) -> WorldError {
    match err.into() {
        WorldError::DistributedValidationFailed { reason } => invalid_module_change(reason),
        WorldError::SignatureKeyInvalid => invalid_module_change("invalid release verifying key"),
        other => other,
    }
}

fn build_factory_wear_release_descriptor<'a>(
    expected_sha256: &'a str,
    wasm_bytes: &'a [u8],
    identity: &'a ModuleArtifactIdentity,
) -> Result<VersionedBuiltinRuleRelease<'a>, WorldError> {
    if identity.signature_scheme != ModuleArtifactIdentity::SIGNATURE_SCHEME_ED25519 {
        return Err(invalid_module_change(format!(
            "expected ed25519 signature_scheme for {RULE_FACTORY_WEAR_V1_MODULE_ID}, got {}",
            identity.signature_scheme
        )));
    }
    Ok(VersionedBuiltinRuleRelease {
        module_id: RULE_FACTORY_WEAR_V1_MODULE_ID,
        version: RULE_FACTORY_WEAR_V0_1_0_VERSION,
        expected_sha256,
        wasm_bytes,
        source_hash: &identity.source_hash,
        build_manifest_hash: &identity.build_manifest_hash,
        signer_node_id: &identity.signer_node_id,
        signer_public_key_hex: RULE_FACTORY_WEAR_RELEASE_SIGNER_PUBLIC_KEY_HEX,
        artifact_signature: &identity.artifact_signature,
    })
}

/// Loads and verifies a `"rule_plan"` builtin WASM artifact strictly from local
/// DistFS (`module_hash_index.txt` + SHA-256 `LocalCasStore`) without invoking
/// external fetchers or runtime source-compiler subprocesses.
pub(crate) fn load_verified_rule_plan_wasm_from_distfs_cas(
    distfs_root: &Path,
    module_id: &str,
    expected_hashes: &[&str],
) -> Result<Vec<u8>, WorldError> {
    load_verified_builtin_wasm_from_distfs_cas(distfs_root, module_id, expected_hashes)
        .map_err(map_rule_release_error)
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
    let release = build_factory_wear_release_descriptor(
        &actual_sha256,
        RULE_FACTORY_WEAR_V0_1_0_ARTIFACT_BYTES,
        &identity,
    )?;
    verify_rule_release_ed25519_signature(&release).map_err(map_rule_release_error)?;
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
    let identity =
        rule_builtin_module_artifact_identity(RULE_FACTORY_WEAR_V1_MODULE_ID, expected_sha256)?;
    let release = build_factory_wear_release_descriptor(expected_sha256, &bytes, &identity)?;
    hydrate_versioned_rule_release_to_distfs(distfs_root, &release)
        .map(RuleBuiltinDistfsReport::from)
        .map_err(map_rule_release_error)
}

/// Verifies that `distfs_root` contains an intact, Ed25519-signed
/// `module.rule_plan.factory_wear_v1` (`0.1.0`) CAS blob and hash index entry.
pub fn verify_rule_factory_wear_v0_1_0_in_distfs(
    distfs_root: &Path,
) -> Result<RuleBuiltinDistfsReport, WorldError> {
    let expected_sha256 = rule_factory_wear_v0_1_0_expected_sha256()?;
    let bytes = rule_builtin_wasm_module_artifact_bytes(RULE_FACTORY_WEAR_V1_MODULE_ID)?;
    let identity =
        rule_builtin_module_artifact_identity(RULE_FACTORY_WEAR_V1_MODULE_ID, expected_sha256)?;
    let release = build_factory_wear_release_descriptor(expected_sha256, &bytes, &identity)?;
    verify_versioned_rule_release_in_distfs(distfs_root, &release)
        .map(RuleBuiltinDistfsReport::from)
        .map_err(map_rule_release_error)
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
    use std::fs;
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
