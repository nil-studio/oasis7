//! Explicit local service configuration; execution remains in the shared host.
use super::{CliOptions, LocalServerError, run_chain_runtime_mode};
use std::path::{Path, PathBuf};

/// Run an isolated, launcher-owned local world service. The caller must keep
/// stdin open for the lifetime of its child process.
#[expect(
    clippy::too_many_arguments,
    reason = "Keep trusted startup bindings separate from node configuration"
)]
pub fn run_local_server(
    reads: crate::task_read::Decoders,
    world_dir: &Path,
    world_id: &str,
    node_id: &str,
    node_config: &Path,
    operator_public_key: Option<String>,
    origin_root: Option<PathBuf>,
    policy_file: Option<PathBuf>,
) -> Result<(), LocalServerError> {
    if world_id.trim().is_empty() {
        return Err("world id is required".into());
    }
    if !node_config.is_file() {
        return Err("existing private node config is required".into());
    }
    std::fs::create_dir_all(world_dir).map_err(|e| e.to_string())?;
    let root = std::fs::canonicalize(world_dir).map_err(|e| e.to_string())?;
    let is_stage_s1_world = operator_public_key.is_none()
        && origin_root.is_none()
        && policy_file.is_none()
        && std::fs::read(root.join("initialization-receipt.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .and_then(|v| {
                v.get("schema")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
            .as_deref()
            == Some(crate::stage_s1_world_init::STAGE_S1_WORLD_INIT_SCHEMA);
    let options = CliOptions {
        development_runtime: !is_stage_s1_world,
        storage_profile: if is_stage_s1_world {
            oasis7_proto::storage_profile::StorageProfile::ReleaseDefault
        } else {
            oasis7_proto::storage_profile::StorageProfile::DevLocal
        },
        devlocal_participant_operator_public_key: operator_public_key,
        devlocal_participant_origin_root: origin_root,
        devlocal_participant_policy_file: policy_file,
        world_id: world_id.to_owned(),
        node_id: node_id.to_owned(),
        runtime_root: Some(root.join("node")),
        execution_records_dir: Some(root.join("records")),
        execution_bridge_state_path: Some(root.join("state.json")),
        storage_root: Some(root.join("store")),
        execution_world_dir: Some(root.join("world")),
        config_path: node_config.to_string_lossy().into_owned(),
        status_bind: "127.0.0.1:0".into(),
        reward_runtime_enabled: false,
        ..CliOptions::default()
    };
    run_chain_runtime_mode(options, true, reads)
}
