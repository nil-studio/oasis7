//! Immutable software/data compatibility evidence for a package operation.
//!
//! The prior and candidate executables produce the descriptors. This module
//! binds each descriptor to the executable bytes and the exact data cut read
//! while staging; it does not grant chain or package authority.

use super::super::local_io as io;
use super::{LOCAL_NATIVE_PROFILE, PackageUpgradeV1};
use oasis7_client_api::world_service_full_sync::FormalFullSyncCutV1;
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(test)]
use sha2::{Digest, Sha256};
#[cfg(not(test))]
use std::process::Command;
use std::{
    fs,
    path::{Path, PathBuf},
};

const PLAN_API: &str = "oasis7.package-runtime-compatibility-plan/v1";
const DESCRIPTOR_API: &str = "oasis7.node-runtime-compatibility/v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RuntimeCompatibilityPlanV1 {
    pub api_version: String,
    pub profile: String,
    pub operation_id: String,
    pub config_path: PathBuf,
    pub data_dir: PathBuf,
    pub prior_runtime_path: PathBuf,
    pub prior_runtime_sha256: String,
    pub prior_descriptor: Value,
    pub prior_descriptor_sha256: String,
    pub candidate_runtime_path: PathBuf,
    pub candidate_runtime_sha256: String,
    pub candidate_descriptor: Value,
    pub candidate_descriptor_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_full_sync_cut: Option<FormalFullSyncCutV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_full_sync_cut_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_full_sync_cut_bytes: Option<String>,
}

pub(crate) struct PersistedPlan {
    pub path: PathBuf,
    pub sha256: String,
}

struct RuntimePair {
    prior_runtime_path: PathBuf,
    prior_runtime_sha256: String,
    prior_descriptor: Value,
    candidate_runtime_path: PathBuf,
    candidate_runtime_sha256: String,
    candidate_descriptor: Value,
    minimum_full_sync_cut: Option<FormalFullSyncCutV1>,
    minimum_full_sync_cut_sha256: Option<String>,
    minimum_full_sync_cut_bytes: Option<String>,
}

struct MinimumCutFile {
    path: PathBuf,
    sha256: String,
    bytes: String,
}

impl Drop for MinimumCutFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Check a candidate binary against the currently selected executable and
/// exact persisted data without writing a package plan or changing node state.
pub(crate) fn preflight(
    config_path: &Path,
    data_dir: &Path,
    request: &PackageUpgradeV1,
) -> Result<(), String> {
    inspect_pair(config_path, data_dir, request).map(|_| ())
}

pub(crate) fn capture(
    config_path: &Path,
    data_dir: &Path,
    request: &PackageUpgradeV1,
    operation_id: &str,
) -> Result<PersistedPlan, String> {
    let pair = inspect_pair(config_path, data_dir, request)?;
    let config_path = io::regular(config_path)?;
    let data_dir = fs::canonicalize(data_dir).map_err(|error| error.to_string())?;

    let plan_path = plan_path(&data_dir, operation_id)?;
    if plan_path.exists() {
        let plan: RuntimeCompatibilityPlanV1 = io::read(&plan_path)?;
        validate_plan(&plan)?;
        if plan.operation_id != operation_id
            || plan.config_path != config_path
            || plan.data_dir != data_dir
            || plan.prior_runtime_path != pair.prior_runtime_path
            || plan.prior_runtime_sha256 != pair.prior_runtime_sha256
            || plan.candidate_runtime_path != pair.candidate_runtime_path
            || plan.candidate_runtime_sha256 != pair.candidate_runtime_sha256
            || plan.minimum_full_sync_cut != pair.minimum_full_sync_cut
            || plan.minimum_full_sync_cut_sha256 != pair.minimum_full_sync_cut_sha256
            || plan.minimum_full_sync_cut_bytes != pair.minimum_full_sync_cut_bytes
        {
            return Err(
                "persisted runtime compatibility plan differs from the exact package retry".into(),
            );
        }
        return Ok(PersistedPlan {
            sha256: io::sha256(&plan_path)?,
            path: plan_path,
        });
    }

    let plan = RuntimeCompatibilityPlanV1 {
        api_version: PLAN_API.into(),
        profile: request.profile.clone(),
        operation_id: operation_id.to_string(),
        config_path,
        data_dir: data_dir.clone(),
        prior_runtime_path: pair.prior_runtime_path,
        prior_runtime_sha256: pair.prior_runtime_sha256,
        prior_descriptor_sha256: io::digest(&pair.prior_descriptor)?,
        prior_descriptor: pair.prior_descriptor,
        candidate_runtime_path: pair.candidate_runtime_path,
        candidate_runtime_sha256: pair.candidate_runtime_sha256,
        candidate_descriptor_sha256: io::digest(&pair.candidate_descriptor)?,
        candidate_descriptor: pair.candidate_descriptor,
        minimum_full_sync_cut: pair.minimum_full_sync_cut,
        minimum_full_sync_cut_sha256: pair.minimum_full_sync_cut_sha256,
        minimum_full_sync_cut_bytes: pair.minimum_full_sync_cut_bytes,
    };
    persist(&data_dir, operation_id, &plan)
}

// A bounded pair of independent reads within one descriptor boundary.
// Join before propagating either result, retaining the original error order.
fn read_pair<A, B: Send>(
    first: impl FnOnce() -> Result<A, String>,
    second: impl FnOnce() -> Result<B, String> + Send,
) -> Result<(A, B), String> {
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .spawn_scoped(scope, second)
            .map_err(|error| error.to_string())?;
        let a = first();
        let b = worker.join();
        Ok((a?, b.map_err(|_| "package snapshot worker panicked")??))
    })
}

fn inspect_pair(
    config_path: &Path,
    data_dir: &Path,
    request: &PackageUpgradeV1,
) -> Result<RuntimePair, String> {
    if request.profile != LOCAL_NATIVE_PROFILE {
        return Err(
            "runtime compatibility staging requires the local-native package adapter".into(),
        );
    }
    let candidate = request
        .native_artifact
        .as_ref()
        .ok_or("local-native runtime compatibility plan is missing its candidate binary")?;
    let config_path = io::regular(config_path)?;
    let data_dir = fs::canonicalize(data_dir).map_err(|error| error.to_string())?;
    if !data_dir.is_absolute() {
        return Err("runtime compatibility data directory must be absolute".into());
    }
    use super::preimage::{file_snapshot, loaded_image_snapshot, with_current_runtime};
    let ((prior_snapshot, candidate_snapshot), selected_snapshot) =
        with_current_runtime(request, || {
            read_pair(loaded_image_snapshot, || {
                let snapshot = file_snapshot(&candidate.runtime_binary)?;
                if snapshot.sha256 != candidate.runtime_sha256 {
                    return Err(
                        "candidate runtime changed before compatibility descriptor capture".into(),
                    );
                }
                Ok(snapshot)
            })
        })?;
    if prior_snapshot != selected_snapshot {
        return Err(
            "compatibility stage executable is not the exact currently selected runtime".into(),
        );
    }
    let prior_runtime_path = prior_snapshot.path.clone();
    let prior_runtime_sha256 = prior_snapshot.sha256.clone();
    let candidate_runtime_path = candidate_snapshot.path.clone();
    let candidate_runtime_sha256 = candidate_snapshot.sha256.clone();
    let recheck_prior = |message: &str| {
        read_pair(
            || {
                (loaded_image_snapshot()? == prior_snapshot)
                    .then_some(())
                    .ok_or_else(|| message.to_owned())
            },
            || {
                (file_snapshot(&prior_runtime_path)? == prior_snapshot)
                    .then_some(())
                    .ok_or_else(|| message.to_owned())
            },
        )
        .map(|_| ())
    };
    let prior_descriptor = run_descriptor(
        "prior",
        &prior_runtime_path,
        &config_path,
        &data_dir,
        &prior_runtime_sha256,
        None,
    )?;
    let prior_changed = "selected prior runtime changed while compatibility was being probed";
    let (_, selected) = with_current_runtime(request, || recheck_prior(prior_changed))?;
    if selected != selected_snapshot {
        return Err(prior_changed.into());
    }
    let minimum_full_sync_cut = if prior_descriptor["runtime_profile"]
        == super::super::formal_full_sync::PROFILE
    {
        let cut: FormalFullSyncCutV1 =
            serde_json::from_value(prior_descriptor["stored_state_probe"]["current_cut"].clone())
                .map_err(|error| {
                format!("full-sync prior descriptor omitted its verified current cut: {error}")
            })?;
        cut.validate()?;
        Some(cut)
    } else {
        None
    };
    let minimum_cut_file = minimum_full_sync_cut
        .as_ref()
        .map(create_minimum_cut_file)
        .transpose()?;
    let candidate_descriptor = run_descriptor(
        "candidate",
        &candidate_runtime_path,
        &config_path,
        &data_dir,
        &candidate_runtime_sha256,
        minimum_cut_file.as_ref(),
    )?;
    let changed = "package runtime path changed while compatibility was being probed";
    let (_, selected) = with_current_runtime(request, || {
        read_pair(
            || {
                (file_snapshot(&candidate_runtime_path)? == candidate_snapshot)
                    .then_some(())
                    .ok_or_else(|| changed.to_owned())
            },
            || recheck_prior(changed),
        )
    })?;
    if selected != selected_snapshot {
        return Err(changed.into());
    }
    if let (Some(cut), Some(file)) = (&minimum_full_sync_cut, &minimum_cut_file)
        && (candidate_descriptor["minimum_full_sync_cut_sha256"] != file.sha256
            || candidate_descriptor["stored_state_probe"]["minimum_cut_verified"] != true
            || candidate_descriptor["stored_state_probe"]["current_cut"]
                != serde_json::to_value(cut).map_err(|error| error.to_string())?)
    {
        return Err("candidate executable did not verify the exact staged full-sync cut".into());
    }
    let prior_probe = normalized_stored_state_probe(&prior_descriptor);
    let candidate_probe = normalized_stored_state_probe(&candidate_descriptor);
    if prior_descriptor["runtime_profile"] != candidate_descriptor["runtime_profile"]
        || prior_descriptor["world_id"] != candidate_descriptor["world_id"]
        || prior_descriptor["chain_id"] != candidate_descriptor["chain_id"]
        || prior_descriptor["config_digest"] != candidate_descriptor["config_digest"]
        || prior_descriptor["config_sha256"] != candidate_descriptor["config_sha256"]
        || prior_probe != candidate_probe
    {
        return Err(
            "prior and candidate executables did not verify the same fixed config, World identity, and stored state".into(),
        );
    }
    require_descriptor_reads_its_probe(&prior_descriptor)?;
    require_descriptor_reads_its_probe(&candidate_descriptor)?;
    Ok(RuntimePair {
        prior_runtime_path,
        prior_runtime_sha256,
        prior_descriptor,
        candidate_runtime_path,
        candidate_runtime_sha256,
        candidate_descriptor,
        minimum_full_sync_cut,
        minimum_full_sync_cut_sha256: minimum_cut_file.as_ref().map(|file| file.sha256.clone()),
        minimum_full_sync_cut_bytes: minimum_cut_file.as_ref().map(|file| file.bytes.clone()),
    })
}

fn persist(
    data_dir: &Path,
    operation_id: &str,
    plan: &RuntimeCompatibilityPlanV1,
) -> Result<PersistedPlan, String> {
    let root = data_dir.join("package-runtime-compatibility");
    io::private_dir(&root)?;
    let path = root.join(format!("{}.json", safe_token(operation_id)?));
    if path.exists() {
        let existing: RuntimeCompatibilityPlanV1 = io::read(&path)?;
        if existing != *plan {
            return Err(
                "persisted runtime compatibility plan conflicts with this package request".into(),
            );
        }
    } else {
        io::write(&path, plan)?;
    }
    let sha256 = io::sha256(&path)?;
    Ok(PersistedPlan { path, sha256 })
}

pub(crate) fn load_exact(
    path: &Path,
    expected_sha256: &str,
) -> Result<RuntimeCompatibilityPlanV1, String> {
    let canonical = io::regular(path)?;
    if canonical != path {
        return Err("runtime compatibility plan path changed or contains a symlink".into());
    }
    let plan: RuntimeCompatibilityPlanV1 = io::read(path)?;
    validate_plan(&plan)?;
    if io::sha256(path)? != expected_sha256 {
        return Err("runtime compatibility plan digest differs from the immutable stage".into());
    }
    Ok(plan)
}

pub(crate) fn probe_prior_against_current_data(
    plan: &RuntimeCompatibilityPlanV1,
    config_path: &Path,
    data_dir: &Path,
) -> Result<Value, String> {
    validate_plan(plan)?;
    if io::sha256(&plan.prior_runtime_path)? != plan.prior_runtime_sha256 {
        return Err("prior executable bytes differ from the immutable compatibility plan".into());
    }
    let config_path = io::regular(config_path)?;
    let data_dir = fs::canonicalize(data_dir).map_err(|error| error.to_string())?;
    if config_path != plan.config_path || data_dir != plan.data_dir {
        return Err(
            "rollback compatibility probe uses a different config or data directory".into(),
        );
    }
    let minimum_cut_file = plan
        .minimum_full_sync_cut
        .as_ref()
        .zip(plan.minimum_full_sync_cut_sha256.as_deref())
        .zip(plan.minimum_full_sync_cut_bytes.as_deref())
        .map(|((cut, expected_sha), exact_bytes)| {
            create_minimum_cut_file_from_plan(cut, exact_bytes, expected_sha)
        })
        .transpose()?;
    let current = run_descriptor(
        "prior-recheck",
        &plan.prior_runtime_path,
        &config_path,
        &data_dir,
        &plan.prior_runtime_sha256,
        minimum_cut_file.as_ref(),
    )?;
    if let Some(minimum) = &plan.minimum_full_sync_cut {
        let minimum_json = serde_json::to_value(minimum).map_err(|error| error.to_string())?;
        if current["minimum_full_sync_cut_sha256"].as_str()
            != plan.minimum_full_sync_cut_sha256.as_deref()
            || current["stored_state_probe"]["minimum_cut_verified"] != true
            || current["stored_state_probe"]["minimum_cut"] != minimum_json
            || !cut_is_at_or_after(&minimum_json, &current["stored_state_probe"]["current_cut"])?
        {
            return Err("prior executable cannot prove the current full-sync data is at least the immutable staged cut".into());
        }
    }
    if current["runtime_profile"] != plan.prior_descriptor["runtime_profile"]
        || current["world_id"] != plan.prior_descriptor["world_id"]
        || current["chain_id"] != plan.prior_descriptor["chain_id"]
        || current["software_formats"] != plan.prior_descriptor["software_formats"]
    {
        return Err("prior executable compatibility descriptor differs from the staged executable/data identity".into());
    }
    require_descriptor_reads_its_probe(&current)?;
    Ok(current)
}

pub(crate) fn validate_stage_receipt(
    stage: &super::PackageStageReceiptV1,
    path: &Path,
    sha256: &str,
) -> Result<(), String> {
    if stage.runtime_compatibility_plan_path.as_deref() != Some(path)
        || stage.runtime_compatibility_plan_sha256.as_deref() != Some(sha256)
    {
        return Err(
            "package stage receipt differs from the immutable runtime compatibility plan".into(),
        );
    }
    let plan = load_exact(path, sha256)?;
    if stage.profile != LOCAL_NATIVE_PROFILE
        || plan.profile != stage.profile
        || plan.operation_id != stage.operation_id
    {
        return Err(
            "package stage compatibility plan has a different profile or operation identity".into(),
        );
    }
    Ok(())
}

fn run_descriptor(
    phase: &'static str,
    executable: &Path,
    config_path: &Path,
    data_dir: &Path,
    expected_sha256: &str,
    minimum_cut: Option<&MinimumCutFile>,
) -> Result<Value, String> {
    let config_file_sha256 = io::sha256(config_path)?;
    #[cfg(test)]
    let descriptor =
        test_support::run_descriptor_child(phase, executable, config_path, data_dir, minimum_cut)?;
    #[cfg(not(test))]
    let descriptor = {
        let _ = phase;
        let mut command = Command::new(executable);
        command
            .arg("node")
            .arg("runtime-compatibility")
            .arg("--config")
            .arg(config_path)
            .arg("--data-dir")
            .arg(data_dir);
        if let Some(minimum_cut) = minimum_cut {
            command
                .arg("--minimum-full-sync-cut")
                .arg(&minimum_cut.path)
                .arg("--minimum-full-sync-cut-sha256")
                .arg(&minimum_cut.sha256);
        }
        let output = command
            .output()
            .map_err(|error| format!("run executable compatibility descriptor: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "executable compatibility probe failed ({}): {}",
                output.status,
                descriptor_failure_diagnostic(&output.stderr, &output.stdout)
            ));
        }
        serde_json::from_slice(&output.stdout)
            .map_err(|error| format!("parse executable compatibility descriptor: {error}"))?
    };
    if io::sha256(config_path)? != config_file_sha256 {
        return Err(
            "node configuration changed while an executable compatibility probe was running".into(),
        );
    }
    let config = super::super::model::NodeConfig::load(config_path)?;
    let config_digest = io::digest(&config)?;
    if io::sha256(config_path)? != config_file_sha256 {
        return Err("node configuration changed while an executable compatibility descriptor was being validated".into());
    }
    validate_descriptor(
        &descriptor,
        expected_sha256,
        config_path,
        &config_digest,
        &config_file_sha256,
        data_dir,
        minimum_cut.map(|cut| cut.sha256.as_str()),
    )?;
    Ok(descriptor)
}

#[cfg(test)]
#[path = "package_compatibility_descriptor_child.rs"]
mod test_support;

#[path = "package_compatibility_validation.rs"]
mod validation;
use validation::*;

#[cfg(test)]
#[path = "package_compatibility_tests.rs"]
mod tests;
