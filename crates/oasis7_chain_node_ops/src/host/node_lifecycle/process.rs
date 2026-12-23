//! Exact local incarnation control. PID is diagnostic only; commands authenticate
//! the private Unix socket against the persisted incarnation/generation/digest.
pub use super::types::{LocalActionRecord as ActionRecord, LocalInstance as Instance};
use super::{
    local_io as io,
    model::{CONFIG_FILE, NodeConfig},
};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::{
    fs::{FileTypeExt, PermissionsExt},
    net::{UnixListener, UnixStream},
};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

#[path = "process_ownership.rs"]
pub mod ownership;
pub use ownership::{ProcessOwnership, lock};

#[path = "formal_full_sync_runtime.rs"]
pub mod formal_full_sync_runtime;

pub const INSTANCE_FILE: &str = "instance.json";
pub const START_INTENT: &str = "start-action.json";
pub const MAX_CONTROL: usize = 8192;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlRequest {
    pub operation: String,
    pub incarnation: String,
    pub generation: u64,
    pub config_digest: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlResponse {
    pub instance: Instance,
}

/// Serialize observer status writes with stop so an in-flight poll cannot
/// publish stale status after its incarnation has entered the stop transition.
pub struct ObserverWorkerStop {
    pub flag: Arc<AtomicBool>,
    pub status_gate: Arc<Mutex<()>>,
}
impl ObserverWorkerStop {
    pub fn stop(&self) {
        let _guard = self
            .status_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.flag.store(true, Ordering::SeqCst);
    }
}
impl Drop for ObserverWorkerStop {
    fn drop(&mut self) {
        self.stop();
    }
}

// Transient admission fence shared with immutable management bindings. The
// lifetime process lock is separate: a running receiver must still admit stop.
pub struct AdmissionLock(File);
impl Drop for AdmissionLock {
    fn drop(&mut self) {
        // close alone leaves flock held by a concurrently forked child until
        // exec. This fence belongs only to the writer's critical section, so
        // release its shared lock description before closing our descriptor.
        // The lifetime ownership lock below intentionally has no such unlock.
        let _ = self.0.unlock();
    }
}
pub fn admission_lock(data: &Path) -> Result<AdmissionLock, String> {
    let file = io::private_file(&data.join("action-admission.lock"))?;
    file.try_lock()
        .map_err(|_| "native action admission writer busy".to_string())?;
    Ok(AdmissionLock(file))
}
pub fn read_instance(data: &Path) -> Result<Option<Instance>, String> {
    let path = data.join(INSTANCE_FILE);
    if !path.exists() {
        io::reject_symlinks(&path)?;
        return Ok(None);
    }
    let record: Instance = io::read_atomic(&path)?;
    if record.api_version != "oasis7.local-node-instance/v1"
        || record.generation == 0
        || record.incarnation.len() != 32
        || !record.incarnation.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("invalid local instance identity".into());
    }
    Ok(Some(record))
}
pub fn control_dir(data: &Path) -> Result<PathBuf, String> {
    let tmp = fs::canonicalize("/tmp").map_err(|e| e.to_string())?;
    let uid = unsafe { libc::geteuid() };
    let hash = io::digest(&data.to_string_lossy())?;
    Ok(tmp.join(format!("oasis7-node-{uid}-{}", &hash[..32])))
}
pub fn control_path(data: &Path) -> Result<PathBuf, String> {
    Ok(control_dir(data)?.join("control.sock"))
}
pub fn control(data: &Path, instance: &Instance, operation: &str) -> Result<Instance, String> {
    let mut socket = UnixStream::connect(control_path(data)?)
        .map_err(|e| format!("exact instance control unavailable: {e}"))?;
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    socket
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    let request = ControlRequest {
        operation: operation.into(),
        incarnation: instance.incarnation.clone(),
        generation: instance.generation,
        config_digest: instance.config_digest.clone(),
    };
    write_line(&mut socket, &request)
        .map_err(|error| format!("control {operation} request failed: {error}"))?;
    let response: ControlResponse = read_line(&mut socket)
        .map_err(|error| format!("control {operation} response failed: {error}"))?;
    if response.instance.incarnation != instance.incarnation
        || response.instance.generation != instance.generation
        || response.instance.config_digest != instance.config_digest
        || response.instance.action_id != instance.action_id
    {
        return Err("control reply belongs to a different local instance".into());
    }
    Ok(response.instance)
}
pub fn write_line<T: Serialize>(stream: &mut UnixStream, value: &T) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_CONTROL {
        return Err("control message limit".into());
    }
    bytes.push(b'\n');
    stream.write_all(&bytes).map_err(|error| {
        format!(
            "control write: kind={:?} os_code={:?}",
            error.kind(),
            error.raw_os_error()
        )
    })
}
pub fn read_line<T: serde::de::DeserializeOwned>(stream: &mut UnixStream) -> Result<T, String> {
    let mut bytes = Vec::new();
    std::io::Read::take(BufReader::new(stream), (MAX_CONTROL + 1) as u64)
        .read_until(b'\n', &mut bytes)
        .map_err(|error| {
            format!(
                "control read: kind={:?} os_code={:?}",
                error.kind(),
                error.raw_os_error()
            )
        })?;
    if bytes.len() > MAX_CONTROL || bytes.last() != Some(&b'\n') {
        return Err("incomplete or oversized control message".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}
pub fn write_instance(data: &Path, instance: &Instance) -> Result<(), String> {
    io::write(&data.join(INSTANCE_FILE), instance)
}
pub fn action_path(data: &Path, id: &str) -> Result<PathBuf, String> {
    if id.trim().is_empty() || id.len() > 256 {
        return Err("invalid local action identity".into());
    }
    Ok(data
        .join("actions")
        .join(format!("{}.json", io::digest(&id)?)))
}
pub fn save_action(data: &Path, action: &ActionRecord) -> Result<(), String> {
    io::private_dir(&data.join("actions"))?;
    let path = action_path(data, &action.action_id)?;
    if path.exists() {
        let previous: ActionRecord = io::read(&path)?;
        if previous.action_id != action.action_id
            || previous.payload_digest != action.payload_digest
            || previous.kind != action.kind
            || previous.expected_generation != action.expected_generation
            || previous.target.config_digest != action.target.config_digest
            || previous.target.action_id != action.target.action_id
            || previous.target.incarnation != action.target.incarnation
            || previous.target.generation != action.target.generation
        {
            return Err("local action identity payload/instance conflict".into());
        }
    }
    io::write(&path, action)
}
pub fn config(data: &Path) -> Result<NodeConfig, String> {
    NodeConfig::load(&data.join(CONFIG_FILE))
}
pub fn status_value(
    config: &NodeConfig,
    instance: Option<Instance>,
    blocker: Option<String>,
) -> Result<serde_json::Value, String> {
    let changed = instance
        .as_ref()
        .is_some_and(|i| io::digest(config).ok().as_ref() != Some(&i.config_digest));
    let observer_status = if config.identity.chain.formal_observer().is_some() {
        instance.as_ref().and_then(|instance| {
            io::read::<super::formal_observer::FormalObserverStatusV1>(
                &config
                    .identity
                    .data_dir
                    .join(super::formal_observer::STATUS_FILE),
            )
            .ok()
            .filter(|status| {
                status.incarnation == instance.incarnation
                    && status.generation == instance.generation
                    && status.config_digest == instance.config_digest
            })
        })
    } else {
        None
    };
    let full_sync_status = if config.identity.chain.formal_full_sync().is_some()
        || config.identity.chain.budgeted_formal_full_sync().is_some()
    {
        instance.as_ref().and_then(|instance| {
            let path = config
                .identity
                .data_dir
                .join(super::formal_full_sync::STATUS_FILE);
            let value = if config.identity.chain.budgeted_formal_full_sync().is_some() {
                io::read_bounded_json::<serde_json::Value>(&path, 2 * 1024 * 1024)
                    .ok()
                    .filter(|value| value["api_version"] == "oasis7.formal-full-sync-status/v2")
            } else {
                io::read::<super::formal_full_sync::FormalFullSyncStatusV1>(&path)
                    .ok()
                    .and_then(|status| serde_json::to_value(status).ok())
            };
            value.filter(|status| {
                status["incarnation"] == instance.incarnation
                    && status["generation"] == instance.generation
                    && status["config_digest"] == instance.config_digest
            })
        })
    } else {
        None
    };
    let active_instance = instance.as_ref().is_some_and(|i| i.state == "running");
    let full_sync_ready = blocker.is_none()
        && active_instance
        && full_sync_status.as_ref().is_some_and(|status| {
            status["ready"] == true
                && status["state_root_verified"] == true
                && status["world_loaded"] == true
        });
    let formal_readiness = blocker.is_none()
        && active_instance
        && (observer_status
            .as_ref()
            .is_some_and(|status| status.read_ready)
            || full_sync_ready);
    let full_state_sync_readiness = full_sync_status.as_ref().map(|status| {
        if full_sync_ready {
            "ready".to_owned()
        } else {
            status["state"].as_str().unwrap_or("blocked").to_owned()
        }
    });
    let full_sync_status = full_sync_status.map(|mut status| {
        if !full_sync_ready {
            status["ready"] = false.into();
            status["can_propose"] = false.into();
            status["world_loaded"] = false.into();
            if (!active_instance || blocker.is_some())
                && let Some(operation) = status
                    .get_mut("operation")
                    .filter(|value| value.is_object())
            {
                operation["elapsed_ms"] = serde_json::Value::Null;
                operation["remaining_ms"] = serde_json::Value::Null;
                operation["attempt_state"] = "interrupted".into();
            }
        }
        status
    });
    let configured_role = config.identity.chain.local_role();
    Ok(
        serde_json::json!({"api_version":"oasis7.local-node-status/v1","node_id":config.identity.node_id,"peer_id":config.identity.peer_id,"chain":config.identity.chain,
        "config_digest":io::digest(config)?,"local_generation":instance.as_ref().map_or(0,|i|i.generation),"instance":instance,"blocker":blocker,"configuration_changed":changed,"configured_role":configured_role,"runtime_profile":config.identity.chain.runtime_profile(),
        "verified_sync_readiness":full_state_sync_readiness,"formal_readiness":formal_readiness,"formal_public_observer":observer_status,"formal_full_state_sync":full_sync_status,"can_propose":false,"governance_membership":null,"applied_consensus_membership":null,"paths":config.paths(),"control_socket":control_path(&config.identity.data_dir)?}),
    )
}
pub fn status(data: &Path) -> Result<serde_json::Value, String> {
    let config = config(data)?;
    let current = read_instance(&config.identity.data_dir)?;
    if let Ok(_lock) = lock(&config.identity.data_dir) {
        let blocker = current.as_ref().filter(|i| !matches!(i.state.as_str(), "stopped" | "failed")).map(|_| "supervisor ownership ended without a durable terminal result; original instance outcome is unknown".into());
        if current.is_none() && config.identity.data_dir.join(START_INTENT).exists() {
            let intent: ActionRecord = io::read(&config.identity.data_dir.join(START_INTENT))?;
            return status_value(
                &config,
                Some(intent.target),
                Some(
                    "start intent exists without an admitted receiver; original outcome is unknown"
                        .into(),
                ),
            );
        }
        return status_value(&config, current, blocker);
    }
    let Some(current) = current else {
        return status_value(
            &config,
            None,
            Some("ownership lock held before instance admission; outcome unknown".into()),
        );
    };
    match control(&config.identity.data_dir, &current, "query") {
        Ok(current) => status_value(&config, Some(current), None),
        Err(error) => status_value(&config, Some(current), Some(error)),
    }
}
