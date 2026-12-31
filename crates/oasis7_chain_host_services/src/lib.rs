//! Driver-free chain host lifecycle, storage/reward/WASM telemetry, execution policy,
//! atomic file publication, runtime submission encoding, and Stage S1 pre-CAS host services.

#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(not(target_arch = "wasm32"))]
pub const EXECUTION_BRIDGE_RETENTION_DEGRADED_MARKER: &str = "retention-degraded";
#[cfg(not(target_arch = "wasm32"))]
pub const EXECUTION_BRIDGE_RETENTION_IN_PROGRESS_MARKER: &str = "retention-in-progress";

#[cfg(target_os = "linux")]
pub(crate) use oasis7_chain_node_ops::local_server_error::LocalServerError;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_chain_node_ops::{
    node_points_observation, reward_runtime_settlement, stage_s1_intent_verification,
    stage_s1_snapshot_source,
};

#[cfg(not(target_arch = "wasm32"))]
pub fn release_security_policy_for_storage_profile(
    profile: oasis7_proto::storage_profile::StorageProfile,
) -> oasis7_runtime::ReleaseSecurityPolicy {
    if matches!(
        profile,
        oasis7_proto::storage_profile::StorageProfile::ReleaseDefault
    ) {
        oasis7_runtime::ReleaseSecurityPolicy::production_hardened()
    } else {
        oasis7_runtime::ReleaseSecurityPolicy::default()
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct RuntimePaths {
    pub runtime_root: PathBuf,
    pub execution_bridge_state_path: PathBuf,
    pub execution_world_dir: PathBuf,
    pub execution_records_dir: PathBuf,
    pub storage_root: PathBuf,
    pub replication_root: PathBuf,
    pub reward_runtime_state_path: PathBuf,
    pub reward_runtime_distfs_probe_state_path: PathBuf,
    pub reward_runtime_report_dir: PathBuf,
    pub reward_runtime_storage_metrics_path: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(not(target_arch = "wasm32"))]
#[path = "host/controlled_execution_policy.rs"]
pub mod controlled_execution_policy;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/distfs_probe_runtime.rs"]
pub mod distfs_probe_runtime;
#[cfg(not(target_arch = "wasm32"))]
pub mod execution_config;
#[cfg(all(not(target_arch = "wasm32"), unix))]
#[doc(hidden)]
#[path = "host/fork_test_isolation.rs"]
pub mod fork_test_isolation;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
#[path = "host/formal_live_test_control.rs"]
pub mod formal_live_test_control;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/reward_runtime_worker.rs"]
pub mod reward_runtime_worker;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/runtime_file_io.rs"]
pub mod runtime_file_io;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/runtime_submission.rs"]
pub mod runtime_submission;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/startup_reconcile.rs"]
pub mod startup_reconcile;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/storage_metrics.rs"]
pub mod storage_metrics;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/wasm_status.rs"]
pub mod wasm_status;
#[cfg(not(target_arch = "wasm32"))]
pub use runtime_file_io::write_bytes_atomic;

#[cfg(not(target_arch = "wasm32"))]
// dark: #8601 connects private pre-CAS classification to Runtime batch admission.
#[allow(dead_code)]
pub mod stage_s1_intent_classification;

#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub use {oasis7_node, oasis7_runtime, oasis7_world_service};

#[cfg(test)]
pub(crate) fn assert_nonempty_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    let Err(err) = result else {
        panic!("expected {context} to fail, got Ok");
    };
    assert!(
        !format!("{err:?}").trim().is_empty(),
        "{context} returned empty error"
    );
}
