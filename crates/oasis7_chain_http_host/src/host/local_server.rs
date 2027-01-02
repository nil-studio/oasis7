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
    let is_stage_s1_world = detect_stage_s1_world_root(
        &root,
        operator_public_key.is_some() || origin_root.is_some() || policy_file.is_some(),
    )?;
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

pub(crate) fn detect_stage_s1_world_root(
    root: &Path,
    has_devlocal_participant_options: bool,
) -> Result<bool, String> {
    use std::io::{ErrorKind, Read};
    const MAX_RECEIPT_BYTES: usize = 256 * 1024;
    let receipt_path = root.join("initialization-receipt.json");
    #[cfg(unix)]
    let open_res = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&receipt_path)
    };
    #[cfg(not(unix))]
    let open_res = std::fs::File::open(&receipt_path);
    let file = match open_res {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
        Err(_) => {
            return Err("initialization-receipt.json is unreadable or a symlink".into());
        }
    };
    if !file
        .metadata()
        .map_err(|_| "initialization-receipt.json metadata unavailable")?
        .is_file()
    {
        return Err("initialization-receipt.json must be a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_RECEIPT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "initialization-receipt.json read failed")?;
    if bytes.len() > MAX_RECEIPT_BYTES {
        return Err("initialization-receipt.json exceeds byte bound".into());
    }
    let receipt: serde_json::Value =
        oasis7_agent_api::game::parse_bounded_json(&bytes, MAX_RECEIPT_BYTES)
            .map_err(|_| "initialization-receipt.json is malformed")?;
    if receipt.get("schema").and_then(serde_json::Value::as_str)
        != Some(crate::stage_s1_world_init::STAGE_S1_WORLD_INIT_SCHEMA)
    {
        return Ok(false);
    }
    if receipt
        .get("storage_profile")
        .and_then(serde_json::Value::as_str)
        != Some(oasis7_proto::storage_profile::StorageProfile::ReleaseDefault.as_str())
        || receipt
            .get("release_security_policy")
            .and_then(serde_json::Value::as_str)
            != Some("production_hardened")
    {
        return Err(
            "Stage S1 receipt violates ReleaseDefault or production_hardened profile".into(),
        );
    }
    if has_devlocal_participant_options {
        return Err(
            "Stage S1 production-hardened world forbids DevLocal participant options".into(),
        );
    }
    Ok(true)
}
