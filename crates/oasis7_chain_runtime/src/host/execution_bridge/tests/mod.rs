//! HTTP host, participant, and QA conformance tests over `oasis7_chain_execution_bridge`.
#![allow(dead_code, unused_imports)]
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use super::checkpoint::{
    execution_bridge_record_path, execution_checkpoint_latest_path,
    execution_checkpoint_manifest_path, load_execution_bridge_record,
    load_execution_checkpoint_manifest, load_latest_execution_checkpoint_manifest,
    persist_execution_bridge_record, persist_execution_bridge_record_only,
    persist_execution_checkpoint_manifest, run_execution_bridge_retention_maintenance,
};
use super::driver::{
    NodeRuntimeExecutionDriver, load_execution_bridge_state, persist_execution_bridge_state,
    persist_execution_world,
};
use super::external_effect::{
    build_execution_external_effect_materialization_with_pre_step_root,
    execution_committed_actions_hash, execution_module_anchor_hash, execution_world_snapshot_root,
    persist_execution_external_effect_materialization,
    validate_execution_external_effect_for_context,
};
use super::product_validation_intent::{
    ProductValidationIntentMarkerV1, load_product_validation_intent,
    persist_product_validation_intent, world_is_staged_for_product_validation_intent,
};
use super::*;
use ed25519_dalek::SigningKey;
use oasis7_node::{
    NodeConsensusSnapshot, NodeExecutionCommitContext, NodeRole, NodeSnapshot,
    compute_consensus_action_root,
};
use oasis7_runtime::{BlobStore, LocalCasStore, World as RuntimeWorld};
use oasis7_wasm_abi::ModuleOutput;
use oasis7_wasm_executor::FixedSandbox;
use sha2::{Digest, Sha256};

mod controlled_live_http_server;
// tier_full(io): retained commit restart spawns full execution driver storage recovery fixtures.
#[cfg(feature = "test_tier_full")]
mod node_retained_commit_restart;
// tier_full(network): loopback HTTP QA conformance harness exercises live TCP endpoints and viewer processes.
#[cfg(feature = "test_tier_full")]
mod qa_conformance;
#[path = "qa_conformance/scenario_resource.rs"]
mod scenario_resource;
pub(super) mod world_service;

use crate::formal_live_test_artifact_identity::{
    TEST_MODULE_ARTIFACT_SIGNER_NODE_ID, sha256_hex, signed_test_artifact_identity,
    test_module_artifact_signing_key,
};

fn temp_dir(prefix: &str) -> std::path::PathBuf {
    static NEXT_PATH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = NEXT_PATH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("duration")
        .as_nanos();
    let base = std::env::var_os("RUNNER_TEMP")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|dir| dir.is_dir())
        // keep(raw_temp_dir): fallback when RUNNER_TEMP is unset in standalone local cargo test runs.
        .unwrap_or_else(std::env::temp_dir);
    base.join(format!(
        "oasis7-execution-host-{prefix}-{}-{unique}-{sequence}",
        std::process::id()
    ))
}

const _: () = {
    let _ = crate::status_admission::start_test_server;
};
