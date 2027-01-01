//! Deterministic consensus-to-world execution bridge, formal BFT read engines,
//! durable checkpointing, and Stage S1 frozen worker handoffs.

#[cfg(all(test, not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_host_services::{
    EXECUTION_BRIDGE_RETENTION_DEGRADED_MARKER, write_bytes_atomic,
};
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_host_services::{RuntimePaths, execution_config};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_chain_host_services::{controlled_execution_policy, runtime_file_io};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_chain_live_services::{formal_live_config, native_environment_capture};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_chain_node_ops::{cognition_authority_diagnostic, node_keypair_config};
#[cfg(all(not(target_arch = "wasm32"), unix))]
pub(crate) use oasis7_chain_node_ops::{
    formal_bft_prefix_transport, formal_live_original_pending_producer,
};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod stage_s1_intent_classification {
    #[allow(unused_imports)]
    pub(crate) use oasis7_chain_host_services::stage_s1_intent_classification::*;
    pub(crate) mod factory_runtime {
        #[cfg(all(target_os = "linux", feature = "node-libp2p"))]
        #[allow(unused_imports)]
        pub(crate) use crate::stage_s1_factory_frozen_handoff as frozen_handoff;
        #[allow(unused_imports)]
        pub(crate) use oasis7_chain_host_services::stage_s1_intent_classification::factory_runtime::*;
    }
}

#[cfg(all(target_os = "linux", feature = "node-libp2p"))]
pub mod stage_s1_factory_frozen_handoff;

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/controlled_bootstrap_cli.rs"]
pub mod controlled_bootstrap_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/controlled_history_cli.rs"]
pub mod controlled_history_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/controlled_live_config.rs"]
pub mod controlled_live_config;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/execution_bridge/mod.rs"]
pub mod execution_bridge;

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_bft_fixed_read_http.rs"]
pub mod formal_bft_fixed_read_http;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_bft_header_cli.rs"]
pub mod formal_bft_header_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_bft_header_http.rs"]
pub mod formal_bft_header_http;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_bft_prefix_cli.rs"]
pub mod formal_bft_prefix_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_bft_prefix_http.rs"]
pub mod formal_bft_prefix_http;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_bft_read_cli.rs"]
pub mod formal_bft_read_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_bft_read_http.rs"]
pub mod formal_bft_read_http;

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host"]
pub mod formal_live_service {
    pub use oasis7_world_service::formal_read_error::{FormalReadError, FormalReadResult};
    #[path = "formal_live_full_sync_read_gate.rs"]
    pub mod full_sync_read_gate;
    pub(crate) use oasis7_chain_live_services::http_json::formal_http_wire::parse_strict;
    pub(crate) mod http {
        pub(crate) use oasis7_chain_live_services::http_json::formal_http_wire::{
            read_http_request, write_http_reply,
        };
    }
    #[cfg(any(test, feature = "test_tier_required"))]
    #[doc(hidden)]
    pub use oasis7_chain_host_services::formal_live_test_control as test_control;
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
pub use formal_live_service::full_sync_read_gate;

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/test_support/formal_live_test_artifact_identity.rs"]
pub(crate) mod formal_live_test_artifact_identity;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/test_support/formal_read_fixtures.rs"]
pub(crate) mod formal_read_fixtures;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/test_support/identity_receipt.rs"]
pub(crate) mod identity_receipt;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test, unix))]
#[path = "host/test_support/node_lifecycle.rs"]
pub(crate) mod node_lifecycle;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/test_support/submit_api_test_support.rs"]
pub(crate) mod submit_api_test_support;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_node_ops::formal_live_survivor_participant_policy;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
pub(crate) use oasis7_chain_node_ops::world_writer_lock;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test, unix))]
pub(crate) mod node_operations {
    pub(crate) mod admission_tests {
        #[allow(unused_imports)]
        pub(crate) use oasis7_chain_host_services::fork_test_isolation::{
            InheritedDescriptors, isolate_fork_test,
        };
    }
}
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test, unix))]
pub(crate) use formal_bft_read_cli::{
    run_until_shutdown as run_formal_bft_read_cli_until_shutdown, tests::install_handoff_for_test,
};
