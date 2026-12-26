use crate::oasis7_runtime::blake3_hex;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ExecutionHashPayload<'a> {
    pub world_id: &'a str,
    pub height: u64,
    pub prev_execution_block_hash: &'a str,
    pub execution_state_root: &'a str,
    pub journal_len: usize,
}

pub fn execution_resource_created_at_height(height: u64) -> u64 {
    if height == 0 { 0 } else { 1 }
}

pub fn execution_resource_context_hash(world_id: &str) -> String {
    format!("execution_bridge_runtime_context_v1:{world_id}")
}

pub fn execution_resource_commit_hash(world_id: &str, height: u64) -> String {
    blake3_hex(format!("execution_bridge_resource_commit_v1:{world_id}:{height}").as_bytes())
}
