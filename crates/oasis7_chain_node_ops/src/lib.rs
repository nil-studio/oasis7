//! Bottom-closed L3 node lifecycle, formal full-sync, node keypair provisioning,
//! formal effect delivery/outbox/transport, and incremental cognition history plane (#10646).
//! Completely free of `oasis7_runtime_host`, `oasis7_agent_harness`, `oasis7_model_provider`,
//! and `async-openai`.

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackSubmitSigner {
    pub private_key_hex: String,
    pub public_key_hex: String,
}

#[cfg(not(target_arch = "wasm32"))]
pub use local_server_error::LocalServerError;
#[cfg(not(target_arch = "wasm32"))]
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_executable_image as executable_image;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_node_types::{
    NodeConfig, NodeConsensusSlashingReceiptSnapshot, NodeNetworkPolicy, NodePosConfig,
    NodeReplicationConfig, NodeRole, PosConsensusStatus, PosValidator,
};
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_proto::storage_profile::{StorageProfile, StorageProfileConfig};
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_runtime::{
    NodeAssetBalance, NodeRewardMintRecord, ReleaseSecurityPolicy, RewardAssetConfig,
};
#[cfg(not(target_arch = "wasm32"))]
pub use serde::Serialize;
#[cfg(not(target_arch = "wasm32"))]
pub use signer_derivation::{
    build_feedback_submit_signer, build_validator_signer_public_keys,
    derive_node_consensus_signer_keypair, derive_node_libp2p_identity_keypair_config,
};
#[cfg(not(target_arch = "wasm32"))]
pub use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
pub use std::io::{Read, Write};
#[cfg(not(target_arch = "wasm32"))]
pub use std::net::{TcpListener, TcpStream, UdpSocket};
#[cfg(not(target_arch = "wasm32"))]
pub use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
pub use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
#[cfg(not(target_arch = "wasm32"))]
pub use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
pub use std::thread;
#[cfg(not(target_arch = "wasm32"))]
pub use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
#[cfg(not(target_arch = "wasm32"))]
pub use tracing::{Level, error, info};

#[cfg(not(target_arch = "wasm32"))]
pub mod bft_read4_successor_cut_adapter;
#[cfg(not(target_arch = "wasm32"))]
pub mod bft_successor_rotation_adapter;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/cognition_authority_diagnostic.rs"]
pub mod cognition_authority_diagnostic;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/controlled_history_cli.rs"]
pub mod controlled_history_cli;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/controlled_live_config.rs"]
pub mod controlled_live_config;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/execution_role.rs"]
pub mod execution_role;
#[cfg(all(not(target_arch = "wasm32"), unix))]
#[path = "host/formal_bft_prefix_transport.rs"]
pub mod formal_bft_prefix_transport;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/formal_effect_delivery_store.rs"]
pub mod formal_effect_delivery_store;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/formal_effect_outbox.rs"]
pub mod formal_effect_outbox;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/formal_effect_transport.rs"]
pub mod formal_effect_transport;
#[cfg(all(not(target_arch = "wasm32"), unix))]
#[path = "host/formal_live_original_pending_producer.rs"]
pub mod formal_live_original_pending_producer;
#[cfg(all(not(target_arch = "wasm32"), unix))]
#[path = "host/formal_live_reconcile.rs"]
pub mod formal_live_reconcile;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/formal_live_survivor_participant_policy.rs"]
pub mod formal_live_survivor_participant_policy;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/governance_registry.rs"]
pub mod governance_registry;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/identity_provision.rs"]
pub mod identity_provision;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_history_store;
#[cfg(all(not(target_arch = "wasm32"), unix))]
pub mod issuer_evidence_server;
#[cfg(not(target_arch = "wasm32"))]
pub mod local_server_error;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/node_keypair_config.rs"]
pub mod node_keypair_config;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/node_lifecycle.rs"]
pub mod node_lifecycle;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/node_points_observation.rs"]
pub mod node_points_observation;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/reward_runtime_settlement.rs"]
pub mod reward_runtime_settlement;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/runtime_authority.rs"]
pub mod runtime_authority;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/signer_derivation.rs"]
pub mod signer_derivation;
#[cfg(not(target_arch = "wasm32"))]
pub mod stage_s1_intent_verification;
#[cfg(not(target_arch = "wasm32"))]
pub mod stage_s1_snapshot_source;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/traffic_status.rs"]
pub mod traffic_status;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/world_writer_lock.rs"]
pub mod world_writer_lock;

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
