//! Network-tier release-candidate bundle verification shared by CLI startup
//! and local node lifecycle package admission.

use oasis7_chain_host_services::runtime_file_io::{sha256_dir_tree_hex, sha256_file_hex};
use oasis7_client_api::network_tier_manifest::LoadedNetworkTierManifest;
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

fn is_sha256_hex(raw: &str) -> bool {
    raw.len() == 64 && raw.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[derive(Debug, Deserialize)]
struct NetworkTierReleaseCandidateBundle {
    runtime_build: NetworkTierRuntimeBuildRef,
    generated_world_sidecar: Option<NetworkTierArtifactRef>,
    world_generation_provenance: Option<NetworkTierArtifactRef>,
}

#[derive(Debug, Deserialize)]
struct NetworkTierRuntimeBuildRef {
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct NetworkTierArtifactRef {
    #[serde(default)]
    resolved_path: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    sha256_tree: Option<String>,
    #[serde(default)]
    file_count: Option<u64>,
    #[serde(default)]
    total_bytes: Option<u64>,
}

/// Return the executable digest from the exact manifest-bound runtime bundle
/// after applying the same attachment integrity checks used by normal startup.
/// Package admission uses this to reject a binary replacement before it stops
/// the currently valid runtime; callers must still preserve the original chain
/// manifest pin when no candidate-authority transaction is present.
pub fn approved_runtime_sha256_for_network_tier_bundle(
    manifest_path: &Path,
    loaded: &LoadedNetworkTierManifest,
) -> Result<(PathBuf, String), String> {
    let bundle_path = resolve_network_tier_runtime_ref_path(
        manifest_path,
        loaded
            .manifest
            .runtime_refs
            .release_candidate_bundle_ref
            .as_str(),
    );
    let bundle_bytes = fs::read(bundle_path.as_path()).map_err(|err| {
        format!(
            "read network tier release_candidate_bundle_ref {} failed: {err}",
            bundle_path.display()
        )
    })?;
    let bundle: NetworkTierReleaseCandidateBundle = serde_json::from_slice(bundle_bytes.as_slice())
        .map_err(|err| {
            format!(
                "parse network tier release_candidate_bundle_ref {} failed: {err}",
                bundle_path.display()
            )
        })?;
    if loaded.manifest.tier == "public_testnet" {
        validate_network_tier_bundle_artifact(
            bundle_path.as_path(),
            "generated_world_sidecar",
            bundle.generated_world_sidecar.as_ref().ok_or_else(|| {
                format!(
                    "network tier release_candidate_bundle_ref {} missing generated_world_sidecar",
                    bundle_path.display()
                )
            })?,
            "directory",
        )?;
        validate_network_tier_bundle_artifact(
            bundle_path.as_path(),
            "world_generation_provenance",
            bundle.world_generation_provenance.as_ref().ok_or_else(|| {
                format!(
                    "network tier release_candidate_bundle_ref {} missing world_generation_provenance",
                    bundle_path.display()
                )
            })?,
            "file",
        )?;
    }
    let expected_sha256 = bundle.runtime_build.sha256.trim().to_ascii_lowercase();
    if expected_sha256.is_empty() {
        return Err(format!(
            "network tier release_candidate_bundle_ref {} missing runtime_build.sha256",
            bundle_path.display()
        ));
    }
    if !is_sha256_hex(expected_sha256.as_str()) {
        return Err(format!(
            "network tier release_candidate_bundle_ref {} has invalid runtime_build.sha256: expected 64 lowercase hex characters",
            bundle_path.display()
        ));
    }

    Ok((bundle_path, expected_sha256))
}

fn validate_network_tier_bundle_artifact(
    bundle_path: &Path,
    label: &str,
    artifact: &NetworkTierArtifactRef,
    expected_kind: &str,
) -> Result<(), String> {
    if artifact.resolved_path.trim().is_empty() {
        return Err(format!(
            "network tier release_candidate_bundle_ref {} missing {label}.resolved_path",
            bundle_path.display()
        ));
    }
    if artifact.kind.trim() != expected_kind {
        return Err(format!(
            "network tier release_candidate_bundle_ref {} has invalid {label}.kind: expected {expected_kind}, got {}",
            bundle_path.display(),
            artifact.kind.trim()
        ));
    }
    let artifact_path = Path::new(artifact.resolved_path.as_str());
    if !artifact_path.exists() {
        return Err(format!(
            "network tier release_candidate_bundle_ref {} {label} path missing: {}",
            bundle_path.display(),
            artifact_path.display()
        ));
    }
    if expected_kind == "directory" {
        for required in ["snapshot.json", "journal.json"] {
            if !artifact_path.join(required).is_file() {
                return Err(format!(
                    "network tier release_candidate_bundle_ref {} {label} missing {required}: {}",
                    bundle_path.display(),
                    artifact_path.display()
                ));
            }
        }
    }
    match expected_kind {
        "file" => {
            let expected_sha256 = artifact.sha256.as_deref().ok_or_else(|| {
                format!(
                    "network tier release_candidate_bundle_ref {} missing {label}.sha256",
                    bundle_path.display()
                )
            })?;
            if !is_sha256_hex(expected_sha256) {
                return Err(format!(
                    "network tier release_candidate_bundle_ref {} has invalid {label}.sha256",
                    bundle_path.display()
                ));
            }
            let actual_sha256 = sha256_file_hex(artifact_path).map_err(|err| {
                format!(
                    "hash network tier release_candidate_bundle_ref {} {label} {} failed: {err}",
                    bundle_path.display(),
                    artifact_path.display()
                )
            })?;
            if actual_sha256 != expected_sha256 {
                return Err(format!(
                    "network tier release_candidate_bundle_ref {} {label} drift detected: bundle={} current={}",
                    bundle_path.display(),
                    expected_sha256,
                    actual_sha256
                ));
            }
        }
        "directory" => {
            let expected_sha256_tree = artifact.sha256_tree.as_deref().ok_or_else(|| {
                format!(
                    "network tier release_candidate_bundle_ref {} missing {label}.sha256_tree",
                    bundle_path.display()
                )
            })?;
            if !is_sha256_hex(expected_sha256_tree) {
                return Err(format!(
                    "network tier release_candidate_bundle_ref {} has invalid {label}.sha256_tree",
                    bundle_path.display()
                ));
            }
            let actual_tree = sha256_dir_tree_hex(artifact_path).map_err(|err| {
                format!(
                    "hash network tier release_candidate_bundle_ref {} {label} {} failed: {err}",
                    bundle_path.display(),
                    artifact_path.display()
                )
            })?;
            if actual_tree.sha256_tree != expected_sha256_tree {
                return Err(format!(
                    "network tier release_candidate_bundle_ref {} {label} drift detected: bundle={} current={}",
                    bundle_path.display(),
                    expected_sha256_tree,
                    actual_tree.sha256_tree
                ));
            }
            if let Some(expected_file_count) = artifact.file_count
                && expected_file_count != actual_tree.file_count
            {
                return Err(format!(
                    "network tier release_candidate_bundle_ref {} {label} file_count drift: bundle={} current={}",
                    bundle_path.display(),
                    expected_file_count,
                    actual_tree.file_count
                ));
            }
            if let Some(expected_total_bytes) = artifact.total_bytes
                && expected_total_bytes != actual_tree.total_bytes
            {
                return Err(format!(
                    "network tier release_candidate_bundle_ref {} {label} total_bytes drift: bundle={} current={}",
                    bundle_path.display(),
                    expected_total_bytes,
                    actual_tree.total_bytes
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn resolve_network_tier_runtime_ref_path(manifest_path: &Path, raw_ref: &str) -> PathBuf {
    let candidate = PathBuf::from(raw_ref);
    if candidate.is_absolute() {
        return candidate;
    }
    manifest_path
        .parent()
        .map(|parent| parent.join(candidate.clone()))
        .unwrap_or(candidate)
}
