//! Driver-free execution world persistence, simulator mirror, paid bootstrap decode,
//! execution resource hash helpers, and world-service identity file loading.

use std::path::Path;

use oasis7_client_api::world_service::WorldIdentity;
use serde::{Deserialize, Serialize};

pub(crate) use crate::write_bytes_atomic;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionBridgeState {
    pub last_applied_committed_height: u64,
    pub last_execution_block_hash: Option<String>,
    pub last_execution_state_root: Option<String>,
    pub last_node_block_hash: Option<String>,
}

pub fn identity(world_dir: &Path, expected_world_id: &str) -> Result<WorldIdentity, String> {
    let bytes = std::fs::read(world_dir.join("world-service-identity.json"))
        .map_err(|_| "service identity configuration unavailable")?;
    let identity: WorldIdentity = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    identity.validate().map_err(|e| e.to_string())?;
    if identity.world_id != expected_world_id {
        return Err("service identity differs from runtime world".into());
    }
    Ok(identity)
}

pub mod driver_persistence;
pub mod execution_hash;
pub mod formal_execution_timing;
pub mod paid_bootstrap;
pub mod preflight_snapshot_cache;
pub mod simulator_mirror;

pub use driver_persistence::*;
pub use preflight_snapshot_cache::*;
pub use simulator_mirror::*;
