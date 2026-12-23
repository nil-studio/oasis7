//! Native local action adapter reusable by one operating domain's OperationStore.
//! Stable action identity and payload bind local instance effects, not world truth.
use super::{
    LocalActionRecord, LocalInstance, LocalRuntimeArtifactV1, local_io as io,
    model::{CONFIG_FILE, NodeConfig},
    process,
};
use std::path::Path;

pub fn validate(action: &LocalActionRecord) -> Result<(), String> {
    if action.api_version != "oasis7.local-node-action/v1" || action.action_id.trim().is_empty() {
        return Err("invalid local action schema/identity".into());
    }
    let expected = match action.kind.as_str() {
        "start" => {
            if action.expected_generation.checked_add(1) != Some(action.target.generation) {
                return Err("start generation binding mismatch".into());
            }
            if let Some(artifact) = &action.runtime_artifact {
                validate_runtime_artifact(artifact)?;
                io::digest(&(
                    "start_package",
                    action.target.config_digest.clone(),
                    action.expected_generation,
                    artifact,
                ))?
            } else {
                io::digest(&(
                    "start",
                    action.target.config_digest.clone(),
                    action.expected_generation,
                ))?
            }
        }
        "stop" => {
            if action.expected_generation != action.target.generation
                || action.runtime_artifact.is_some()
            {
                return Err("stop generation binding mismatch".into());
            }
            io::digest(&(
                "stop",
                action.target.incarnation.clone(),
                action.target.generation,
                action.target.config_digest.clone(),
            ))?
        }
        _ => return Err("unsupported local action kind".into()),
    };
    if expected != action.payload_digest {
        return Err("local action payload digest mismatch".into());
    }
    Ok(())
}
/// Query exactly the original receipt. Never substitutes a later incarnation.
/// Unknown is not absence and must not be turned into another action identity.
pub fn query(data: &Path, action_id: &str) -> Result<Option<LocalActionRecord>, String> {
    let config = NodeConfig::load(&data.join(CONFIG_FILE))?;
    let path = process::action_path(&config.identity.data_dir, action_id)?;
    if !path.exists() {
        io::reject_symlinks(&path)?;
        return Ok(None);
    }
    let mut original: LocalActionRecord = io::read(&path)?;
    validate(&original)?;
    if original.action_id != action_id {
        return Err("local action file identity mismatch".into());
    }
    let current = process::read_instance(&config.identity.data_dir)?;
    let matching = current.filter(|i| {
        i.incarnation == original.target.incarnation
            && i.generation == original.target.generation
            && i.config_digest == original.target.config_digest
    });
    if let Some(current) = matching {
        if matches!(current.state.as_str(), "stopped" | "failed") {
            original.target = current;
        } else {
            let live = process::status(&config.identity.data_dir)?;
            if live["blocker"].is_null() {
                original.target =
                    serde_json::from_value(live["instance"].clone()).map_err(|e| e.to_string())?;
            } else {
                original.target.state = "unknown".into();
            }
        }
    } else if !matches!(original.target.state.as_str(), "stopped" | "failed") {
        // Stop and start share the original receiver's terminal record, retained
        // under its start action identity even after instance.json advances.
        let receipt = process::action_path(&config.identity.data_dir, &original.target.action_id)?;
        if receipt.exists() {
            let started: LocalActionRecord = io::read(&receipt)?;
            validate(&started)?;
            if started.kind == "start"
                && started.target.incarnation == original.target.incarnation
                && started.target.generation == original.target.generation
                && started.target.config_digest == original.target.config_digest
                && matches!(started.target.state.as_str(), "stopped" | "failed")
            {
                original.target = started.target;
            } else {
                original.target.state = "unknown".into();
            }
        } else {
            original.target.state = "unknown".into();
        }
    }
    Ok(Some(original))
}
pub fn validate_runtime_artifact(artifact: &LocalRuntimeArtifactV1) -> Result<(), String> {
    if artifact.api_version != "oasis7.local-package-runtime-artifact/v1"
        || !super::package::supports_profile(&artifact.profile)
        || artifact.operation_id.is_empty()
        || !is_sha256(&artifact.operation_request_digest)
        || artifact.package_version.is_empty()
        || artifact.commit.is_empty()
        || !artifact.runtime_path.is_absolute()
        || !is_sha256(&artifact.runtime_sha256)
        || !is_sha256(&artifact.buildinfo_sha256)
    {
        return Err("invalid verified package runtime binding".into());
    }
    if io::sha256(&artifact.runtime_path)? != artifact.runtime_sha256 {
        return Err("verified package runtime changed before start admission".into());
    }
    Ok(())
}

pub fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
#[doc(hidden)]
pub fn inspect(data: &Path) -> Result<serde_json::Value, String> {
    process::status(data)
}
pub fn status(data: &Path) -> Result<serde_json::Value, String> {
    let mut status = process::status(data)?;
    if status["chain"]["formal_full_sync"]["api_version"]
        == super::formal_full_sync::FULL_SYNC_CONFIG_V2
    {
        let config = NodeConfig::load(&data.join(CONFIG_FILE))?;
        if status["config_digest"] != io::digest(&config)? {
            return Err("node configuration changed between status observations".into());
        }
        if status["formal_full_state_sync"].is_null() {
            status["formal_full_state_sync"] =
                super::formal_full_sync::observe_operation_status(&config)
                    .ok_or("operation status requires its exact V4/V2 node binding")?;
        }
    }
    Ok(status)
}
#[doc(hidden)]
pub fn config_digest(config_path: &Path) -> Result<String, String> {
    io::digest(&NodeConfig::load(config_path)?)
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct LocalBinding {
    pub world_id: String,
    pub chain_id: String,
    pub config_digest: String,
    pub data_dir: std::path::PathBuf,
    pub current: Option<LocalInstance>,
}
pub fn binding(config_path: &Path) -> Result<LocalBinding, String> {
    let config = NodeConfig::load(config_path)?;
    Ok(LocalBinding {
        world_id: config.identity.chain.world_id().to_string(),
        chain_id: config.identity.chain.chain_id().to_string(),
        config_digest: io::digest(&config)?,
        current: process::read_instance(&config.identity.data_dir)?,
        data_dir: config.identity.data_dir,
    })
}

/// Native effects require a durable action receipt before spawn/signal. A queued
/// start pointer also counts as admission and must be reconciled, never erased.
/// Used only with the operating-domain writer lock held, after original query.
pub fn admission_absent(config_path: &Path, action_id: &str) -> Result<bool, String> {
    let config = NodeConfig::load(config_path)?;
    if query(&config.identity.data_dir, action_id)?.is_some() {
        return Ok(false);
    }
    let pointer = config.identity.data_dir.join("start-action.json");
    if pointer.exists() {
        let intent: LocalActionRecord = io::read(&pointer)?;
        validate(&intent)?;
        if intent.action_id == action_id {
            return Ok(false);
        }
    }
    Ok(true)
}

#[doc(hidden)]
pub fn test_admission_lock(data: &Path) -> Result<process::AdmissionLock, String> {
    process::admission_lock(data)
}
