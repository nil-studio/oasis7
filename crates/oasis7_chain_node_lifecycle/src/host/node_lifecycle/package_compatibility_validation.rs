//! Descriptor, minimum-cut, and persisted plan validation for package runtime compatibility.

use super::{
    DESCRIPTOR_API, FormalFullSyncCutV1, LOCAL_NATIVE_PROFILE, MinimumCutFile, PLAN_API,
    RuntimeCompatibilityPlanV1, io,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

pub(super) fn normalized_stored_state_probe(descriptor: &Value) -> Value {
    let mut probe = descriptor["stored_state_probe"].clone();
    if let Some(object) = probe.as_object_mut() {
        object.remove("minimum_cut");
        object.remove("minimum_cut_verified");
        if let Some(history) = object.get_mut("history").and_then(Value::as_object_mut) {
            history.remove("minimum_cut");
            history.remove("minimum_cut_verified");
        }
    }
    probe
}

pub(super) fn validate_descriptor(
    descriptor: &Value,
    expected_sha256: &str,
    config_path: &Path,
    config_digest: &str,
    config_file_sha256: &str,
    data_dir: &Path,
    minimum_cut_sha256: Option<&str>,
) -> Result<(), String> {
    if descriptor["api_version"] != DESCRIPTOR_API
        || descriptor["executable_sha256"] != expected_sha256
        || descriptor["config_path"] != config_path.display().to_string()
        || descriptor["config_digest"] != config_digest
        || descriptor["config_sha256"] != config_file_sha256
        || descriptor["data_dir"] != data_dir.display().to_string()
        || descriptor["chain_authority_claim"] != false
        || descriptor["process_started"] != false
        || !matches!(
            descriptor["stored_state_probe"]["state"].as_str(),
            Some("verified" | "uninitialized")
        )
        || descriptor["minimum_full_sync_cut_sha256"]
            != minimum_cut_sha256.map(Value::from).unwrap_or(Value::Null)
    {
        return Err("executable compatibility descriptor is incomplete or not bound to the exact binary/data".into());
    }
    Ok(())
}

pub(super) fn create_minimum_cut_file(cut: &FormalFullSyncCutV1) -> Result<MinimumCutFile, String> {
    cut.validate()?;
    let bytes = serde_json::to_vec_pretty(cut).map_err(|error| error.to_string())?;
    create_minimum_cut_file_bytes(bytes)
}

pub(super) fn create_minimum_cut_file_from_plan(
    cut: &FormalFullSyncCutV1,
    exact_bytes: &str,
    expected_sha256: &str,
) -> Result<MinimumCutFile, String> {
    cut.validate()?;
    let decoded: FormalFullSyncCutV1 = serde_json::from_str(exact_bytes)
        .map_err(|error| format!("decode immutable full-sync minimum cut bytes: {error}"))?;
    let bytes = exact_bytes.as_bytes();
    if decoded != *cut
        || serde_json::to_vec_pretty(&decoded).map_err(|error| error.to_string())? != bytes
        || sha256_bytes(bytes) != expected_sha256
    {
        return Err(
            "immutable full-sync minimum cut bytes differ from the exact staged value or digest"
                .into(),
        );
    }
    create_minimum_cut_file_bytes(bytes.to_vec())
}

fn create_minimum_cut_file_bytes(bytes: Vec<u8>) -> Result<MinimumCutFile, String> {
    let directory = fs::canonicalize(std::env::temp_dir()).map_err(|error| error.to_string())?;
    let path = directory.join(format!(
        ".oasis7-full-sync-stage-cut-{}-{}.json",
        std::process::id(),
        io::random_id()?
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&path).map_err(|error| error.to_string())?;
    file.write_all(&bytes).map_err(|error| error.to_string())?;
    file.sync_all().map_err(|error| error.to_string())?;
    Ok(MinimumCutFile {
        path,
        sha256: hex::encode(Sha256::digest(bytes.as_slice())),
        bytes: String::from_utf8(bytes).map_err(|error| error.to_string())?,
    })
}

fn sha256_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(super) fn cut_is_at_or_after(previous: &Value, current: &Value) -> Result<bool, String> {
    let previous: FormalFullSyncCutV1 = serde_json::from_value(previous.clone())
        .map_err(|error| format!("decode previous full-sync cut: {error}"))?;
    let current: FormalFullSyncCutV1 = serde_json::from_value(current.clone())
        .map_err(|error| format!("decode current full-sync cut: {error}"))?;
    previous.validate()?;
    current.validate()?;
    Ok(previous.world == current.world
        && previous.chain_id == current.chain_id
        && (current.position > previous.position
            || (current.position == previous.position && current == previous)))
}

pub(super) fn require_descriptor_reads_its_probe(descriptor: &Value) -> Result<(), String> {
    let formats = descriptor
        .get("software_formats")
        .ok_or("compatibility descriptor omitted software format support")?;
    let probe = descriptor
        .get("stored_state_probe")
        .ok_or("compatibility descriptor omitted stored-state probe")?;
    match descriptor["runtime_profile"].as_str() {
        Some(profile) if profile == super::super::super::model::PROFILE => {
            if probe["state"] == "verified" {
                let version = probe["world_format_version"]
                    .as_u64()
                    .ok_or("verified runtime probe omitted the stored World format version")?;
                require_read_version(
                    &formats["world_persistence"]["read_versions"],
                    version,
                    "World persistence",
                )?;
                let history_verified = probe["execution_history_verified"]
                    .as_bool()
                    .ok_or("verified runtime probe omitted its execution-history result")?;
                if history_verified == probe["execution_head"].is_null() {
                    return Err("runtime probe execution-head presence differs from its verification result".into());
                }
            }
            if !probe["execution_head"].is_null() {
                let version = probe["execution_head"]["schema_version"]
                    .as_u64()
                    .ok_or("runtime probe omitted its stored execution record schema")?;
                require_read_version(
                    &formats["execution_bridge_record"]["read_versions"],
                    version,
                    "execution record",
                )?;
            }
        }
        Some(profile) if profile == super::super::super::formal_observer::PROFILE => {
            let api = formats["local_status"]["api_version"]
                .as_str()
                .ok_or("observer descriptor omitted its status format")?;
            if probe["status_loaded"] == true && api != "oasis7.formal-public-observer-status/v1" {
                return Err("observer binary does not support the persisted status API".into());
            }
        }
        Some(profile) if profile == super::super::super::formal_full_sync::PROFILE => {
            let api = formats["local_status"]["api_version"]
                .as_str()
                .ok_or("full-sync descriptor omitted its status format")?;
            if probe["status_loaded"] == true && api != "oasis7.formal-full-sync-status/v1" {
                return Err("full-sync binary does not support the persisted status API".into());
            }
            if probe["history_head_verified"] != true
                || !matches!(probe["state"].as_str(), Some("verified" | "uninitialized"))
            {
                return Err(
                    "full-sync descriptor did not replay the fixed-origin local history closure"
                        .into(),
                );
            }
            let history_head =
                formats["external_checkpoint_and_replay_history"]["history_head_schema"]
                    .as_u64()
                    .ok_or("full-sync descriptor omitted its history-head schema")?;
            if history_head != 1
                || formats["external_checkpoint_and_replay_history"]["history_manifest_schema"] != 1
                || formats["external_checkpoint_and_replay_history"]["page_api"]
                    != "oasis7.formal-world-read-history-page/v1"
            {
                return Err(
                    "full-sync binary does not declare the persisted proof-history formats".into(),
                );
            }
            let current: FormalFullSyncCutV1 = serde_json::from_value(probe["current_cut"].clone())
                .map_err(|error| {
                    format!("full-sync probe omitted its verified current cut: {error}")
                })?;
            current.validate()?;
            let origin: FormalFullSyncCutV1 = serde_json::from_value(probe["origin_cut"].clone())
                .map_err(|error| {
                format!("full-sync probe omitted its external C0 cut: {error}")
            })?;
            origin.validate()?;
            if !cut_is_at_or_after(
                &serde_json::to_value(&origin).map_err(|error| error.to_string())?,
                &serde_json::to_value(&current).map_err(|error| error.to_string())?,
            )? {
                return Err(
                    "full-sync current cut is not on or after the fixed external C0".into(),
                );
            }
            let minimum_verified = probe["minimum_cut_verified"]
                .as_bool()
                .ok_or("full-sync descriptor omitted minimum-cut verification state")?;
            if !probe["minimum_cut"].is_null() {
                let cut: FormalFullSyncCutV1 = serde_json::from_value(probe["minimum_cut"].clone())
                    .map_err(|error| format!("full-sync minimum cut is malformed: {error}"))?;
                cut.validate()?;
                if !minimum_verified
                    || !cut_is_at_or_after(
                        &serde_json::to_value(&cut).map_err(|error| error.to_string())?,
                        &serde_json::to_value(&current).map_err(|error| error.to_string())?,
                    )?
                {
                    return Err("full-sync descriptor did not verify the exact minimum cut in its current history".into());
                }
            } else if minimum_verified {
                return Err(
                    "full-sync descriptor claims minimum-cut verification without a cut".into(),
                );
            }
        }
        Some(_) => return Err("runtime descriptor contains an unsupported profile".into()),
        None => return Err("runtime descriptor omitted its profile".into()),
    }
    Ok(())
}

fn require_read_version(values: &Value, version: u64, description: &str) -> Result<(), String> {
    if !values
        .as_array()
        .is_some_and(|versions| versions.iter().any(|item| item.as_u64() == Some(version)))
    {
        return Err(format!(
            "runtime does not declare support for stored {description} schema {version}"
        ));
    }
    Ok(())
}

pub(super) fn validate_plan(plan: &RuntimeCompatibilityPlanV1) -> Result<(), String> {
    let prior_probe = normalized_stored_state_probe(&plan.prior_descriptor);
    let candidate_probe = normalized_stored_state_probe(&plan.candidate_descriptor);
    if plan.api_version != PLAN_API
        || plan.profile != LOCAL_NATIVE_PROFILE
        || safe_token(&plan.operation_id).is_err()
        || !plan.config_path.is_absolute()
        || !plan.data_dir.is_absolute()
        || !plan.prior_runtime_path.is_absolute()
        || !plan.candidate_runtime_path.is_absolute()
        || plan.prior_descriptor["api_version"] != DESCRIPTOR_API
        || plan.candidate_descriptor["api_version"] != DESCRIPTOR_API
        || io::digest(&plan.prior_descriptor)? != plan.prior_descriptor_sha256
        || io::digest(&plan.candidate_descriptor)? != plan.candidate_descriptor_sha256
        || plan.prior_descriptor["executable_sha256"] != plan.prior_runtime_sha256
        || plan.candidate_descriptor["executable_sha256"] != plan.candidate_runtime_sha256
        || plan.prior_descriptor["config_path"] != plan.config_path.display().to_string()
        || plan.candidate_descriptor["config_path"] != plan.config_path.display().to_string()
        || plan.prior_descriptor["config_digest"] != plan.candidate_descriptor["config_digest"]
        || plan.prior_descriptor["config_sha256"] != plan.candidate_descriptor["config_sha256"]
        || plan.prior_descriptor["data_dir"] != plan.data_dir.display().to_string()
        || plan.candidate_descriptor["data_dir"] != plan.data_dir.display().to_string()
        || plan.prior_descriptor["runtime_profile"] != plan.candidate_descriptor["runtime_profile"]
        || plan.prior_descriptor["world_id"] != plan.candidate_descriptor["world_id"]
        || plan.prior_descriptor["chain_id"] != plan.candidate_descriptor["chain_id"]
        || plan.prior_descriptor["config_digest"] != plan.candidate_descriptor["config_digest"]
        || plan.prior_descriptor["config_sha256"] != plan.candidate_descriptor["config_sha256"]
        || prior_probe != candidate_probe
    {
        return Err("runtime compatibility plan is malformed or lost an executable binding".into());
    }
    require_descriptor_reads_its_probe(&plan.prior_descriptor)?;
    require_descriptor_reads_its_probe(&plan.candidate_descriptor)?;
    match (
        plan.minimum_full_sync_cut.as_ref(),
        plan.minimum_full_sync_cut_sha256.as_deref(),
        plan.minimum_full_sync_cut_bytes.as_deref(),
    ) {
        (Some(cut), Some(sha256), Some(bytes)) => {
            cut.validate()?;
            let decoded: FormalFullSyncCutV1 = serde_json::from_str(bytes).map_err(|error| {
                format!("decode immutable full-sync minimum cut bytes: {error}")
            })?;
            if decoded != *cut
                || serde_json::to_vec_pretty(&decoded).map_err(|error| error.to_string())?
                    != bytes.as_bytes()
                || sha256_bytes(bytes.as_bytes()) != *sha256
                || plan.prior_descriptor["runtime_profile"]
                    != super::super::super::formal_full_sync::PROFILE
                || plan.prior_descriptor["stored_state_probe"]["current_cut"]
                    != serde_json::to_value(cut).map_err(|error| error.to_string())?
                || plan.candidate_descriptor["stored_state_probe"]["minimum_cut"]
                    != serde_json::to_value(cut).map_err(|error| error.to_string())?
                || plan.candidate_descriptor["stored_state_probe"]["minimum_cut_verified"] != true
                || plan.candidate_descriptor["minimum_full_sync_cut_sha256"] != sha256
            {
                return Err(
                    "full-sync compatibility plan lost its exact staged minimum cut binding".into(),
                );
            }
        }
        (None, None, None)
            if plan.prior_descriptor["runtime_profile"]
                != super::super::super::formal_full_sync::PROFILE => {}
        _ => return Err("full-sync compatibility plan is missing its bounded minimum cut".into()),
    }
    Ok(())
}

pub(super) fn plan_path(data_dir: &Path, operation_id: &str) -> Result<PathBuf, String> {
    let root = data_dir.join("package-runtime-compatibility");
    io::private_dir(&root)?;
    Ok(root.join(format!("{}.json", safe_token(operation_id)?)))
}

pub(super) fn safe_token(value: &str) -> Result<&str, String> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return Err("package version is not a safe compatibility-plan filename".into());
    }
    Ok(value)
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn descriptor_failure_diagnostic(stderr: &[u8], stdout: &[u8]) -> String {
    let stderr = String::from_utf8_lossy(stderr);
    let stdout = String::from_utf8_lossy(stdout);
    let combined = format!("{}\n{}", stderr.trim(), stdout.trim());
    let mut diagnostic = String::new();
    for character in combined.trim().chars() {
        if diagnostic.len() + character.len_utf8() > 1024 {
            break;
        }
        diagnostic.push(character);
    }
    diagnostic
}
