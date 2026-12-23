//! Local node start/stop process dispatchers over oasis7_chain_node_ops::node_lifecycle::actions.
use super::{
    LocalActionRecord, LocalInstance, LocalRuntimeArtifactV1, local_io as io,
    model::{CONFIG_FILE, NodeConfig},
    process,
};
pub(crate) use oasis7_chain_node_ops::node_lifecycle::actions::*;
use std::path::Path;

/// CAS admission for a new local generation. Retrying the same action returns
/// its original receipt before any new receiver or current-artifact validation.
pub(crate) fn start(
    config_path: &Path,
    action_id: &str,
    expected_generation: u64,
    expected_config_digest: &str,
) -> Result<LocalActionRecord, String> {
    start_with_runtime_artifact(
        config_path,
        action_id,
        expected_generation,
        expected_config_digest,
        None,
    )
}

pub(crate) fn start_package(
    config_path: &Path,
    action_id: &str,
    expected_generation: u64,
    expected_config_digest: &str,
    artifact: &LocalRuntimeArtifactV1,
) -> Result<LocalActionRecord, String> {
    validate_runtime_artifact(artifact)?;
    start_with_runtime_artifact(
        config_path,
        action_id,
        expected_generation,
        expected_config_digest,
        Some(artifact),
    )
}

fn start_with_runtime_artifact(
    config_path: &Path,
    action_id: &str,
    expected_generation: u64,
    expected_config_digest: &str,
    runtime_artifact: Option<&LocalRuntimeArtifactV1>,
) -> Result<LocalActionRecord, String> {
    let config = NodeConfig::load(config_path)?;
    config.require_active_worker_profile()?;
    if let Some(original) = query(&config.identity.data_dir, action_id)? {
        if original.kind != "start"
            || original.expected_generation != expected_generation
            || original.target.config_digest != expected_config_digest
            || original.runtime_artifact.as_ref() != runtime_artifact
        {
            return Err("start action identity reused with a different request".into());
        }
        if original.target.state == "unknown" {
            let stored: LocalActionRecord =
                io::read(&process::action_path(&config.identity.data_dir, action_id)?)?;
            if stored.target.state == "queued" {
                process::start_with_action_using_runtime(
                    config_path,
                    Some(action_id),
                    Some(expected_generation),
                    runtime_artifact,
                )?;
                return query(&config.identity.data_dir, action_id)?
                    .ok_or("original queued action disappeared".into());
            }
        }
        return Ok(original);
    }
    let digest = io::digest(&config)?;
    if digest != expected_config_digest {
        return Err("local config changed before start action".into());
    }
    let current = process::read_instance(&config.identity.data_dir)?;
    if current.as_ref().map_or(0, |i| i.generation) != expected_generation {
        return Err("start expected local generation changed".into());
    }
    if current
        .as_ref()
        .is_some_and(|i| !matches!(i.state.as_str(), "stopped" | "failed"))
        && config.identity.chain.budgeted_formal_full_sync().is_none()
    {
        return Err("new start action requires an observed terminal generation; reuse the live instance or reconcile its original action".into());
    }
    process::start_with_action_using_runtime(
        config_path,
        Some(action_id),
        Some(expected_generation),
        runtime_artifact,
    )?;
    query(&config.identity.data_dir, action_id)?
        .ok_or("start receiver action not durably admitted".into())
}

/// An explicit stop step fixes an exact original instance and action identity.
/// A late retry returns its original result or stays unknown; it never kills a
/// process selected only by an operating-domain label or PID.
pub(crate) fn stop(
    data: &Path,
    action_id: &str,
    expected: &LocalInstance,
    timeout_ms: u64,
) -> Result<LocalActionRecord, String> {
    if !(1..=60_000).contains(&timeout_ms) {
        return Err("unsupported stop wait bound".into());
    }
    let config = NodeConfig::load(&data.join(CONFIG_FILE))?;
    if let Some(original) = query(&config.identity.data_dir, action_id)? {
        if original.kind != "stop"
            || original.target.incarnation != expected.incarnation
            || original.target.generation != expected.generation
            || original.target.config_digest != expected.config_digest
        {
            return Err("stop action identity reused with a different target".into());
        }
        if matches!(original.target.state.as_str(), "stopped" | "failed") {
            return Ok(original);
        }
    }
    let current =
        process::read_instance(&config.identity.data_dir)?.ok_or("stop target instance missing")?;
    if current.incarnation != expected.incarnation
        || current.generation != expected.generation
        || current.config_digest != expected.config_digest
    {
        return Err("stale stop target; later incarnation is untouched".into());
    }
    if matches!(current.state.as_str(), "stopped" | "failed") {
        let _admission = process::admission_lock(&config.identity.data_dir)?;
        // Recheck after taking the admission fence; a concurrent replacement
        // must not acquire a terminal receipt for another incarnation.
        let locked =
            process::read_instance(&config.identity.data_dir)?.ok_or("stop target missing")?;
        if locked.incarnation != current.incarnation || locked.generation != current.generation {
            return Err("stop target changed before locked admission".into());
        }

        let action = LocalActionRecord {
            api_version: "oasis7.local-node-action/v1".into(),
            action_id: action_id.into(),
            kind: "stop".into(),
            payload_digest: io::digest(&(
                "stop",
                current.incarnation.clone(),
                current.generation,
                current.config_digest.clone(),
            ))?,
            expected_generation: current.generation,
            target: current,
            runtime_artifact: None,
        };
        process::save_action(&config.identity.data_dir, &action)?;
    } else {
        process::stop_with_action(&config, expected, timeout_ms, Some(action_id))?;
    }
    query(&config.identity.data_dir, action_id)?
        .ok_or("stop receiver action not durably admitted".into())
}
/// Replay only a provably queued, never-running original admission. A queued
/// intent retains its exact incarnation/generation; arbitrary unknown outcomes
/// never become a fresh action or an authenticated stop request.
pub(crate) fn reconcile_queued_start(
    config_path: &Path,
    action_id: &str,
) -> Result<Option<LocalActionRecord>, String> {
    let config = NodeConfig::load(config_path)?;
    let observed = query(&config.identity.data_dir, action_id)?;
    let Some(original) = observed else {
        return Ok(None);
    };
    if original.kind != "start" || original.target.state != "unknown" {
        return Ok(Some(original));
    }
    let stored: LocalActionRecord =
        io::read(&process::action_path(&config.identity.data_dir, action_id)?)?;
    if stored.target.state != "queued" {
        return Ok(Some(original));
    }
    start(
        config_path,
        action_id,
        stored.expected_generation,
        &stored.target.config_digest,
    )
    .map(Some)
}
