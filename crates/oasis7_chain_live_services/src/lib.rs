//! Driver-free live chain HTTP ingress admission, execution world persistence,
//! runtime action/token/transfer/gameplay/claim/feedback/attestation submit APIs,
//! explorer P0/P1 query handlers, governance & runtime authority bindings,
//! formal live configuration loaders, validator membership CLI, and native
//! execution environment capture.

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_chain_host_services::{
    now_unix_ms, oasis7_node, oasis7_runtime, oasis7_world_service, write_bytes_atomic,
};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_chain_node_ops::{
    controlled_history_cli, controlled_live_config, formal_effect_transport, node_keypair_config,
};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_executable_image as executable_image;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod execution_bridge {
    pub(crate) use crate::execution_persistence::{
        load_cached_execution_world_for_preflight, load_execution_world,
        load_execution_world_with_context,
    };
    pub(crate) mod world_service_read {
        pub(crate) use crate::execution_persistence::identity;
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub mod execution_persistence;
#[cfg(not(target_arch = "wasm32"))]
pub mod http_json;

#[cfg(not(target_arch = "wasm32"))]
#[path = "host/agent_claim_api.rs"]
pub mod agent_claim_api;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/balances_api.rs"]
pub mod balances_api;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/explorer_p0_api.rs"]
pub mod explorer_p0_api;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/feedback_submit_api.rs"]
pub mod feedback_submit_api;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/formal_live_config.rs"]
pub mod formal_live_config;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/gameplay_submit_api.rs"]
pub mod gameplay_submit_api;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/governance_registry.rs"]
pub mod governance_registry;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/main_token_submit_api.rs"]
pub mod main_token_submit_api;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/membership_cli.rs"]
pub mod membership_cli;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/module_release_attestation_submit_api.rs"]
pub mod module_release_attestation_submit_api;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/native_environment_capture.rs"]
pub mod native_environment_capture;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/runtime_authority.rs"]
pub mod runtime_authority;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/runtime_submission.rs"]
pub mod runtime_submission;
#[cfg(all(not(target_arch = "wasm32"), test))]
#[path = "host/submit_api_test_support.rs"]
pub(crate) mod submit_api_test_support;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/transfer_submit_api.rs"]
pub mod transfer_submit_api;
#[cfg(not(target_arch = "wasm32"))]
#[path = "host/tx_receipt_store.rs"]
pub mod tx_receipt_store;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use http_json::{DEFAULT_RECENT_MINT_RECORD_LIMIT, write_json_response};
