//! Chain host configuration and native runtime implementation.
//!
//! `execution_config` remains available without the network host feature.
//! The native host is compiled into this library so entry-point-only changes can
//! reuse its compiled implementation.

#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_chain_host_services::execution_config;

#[cfg(not(target_arch = "wasm32"))]
pub use local_server_error::LocalServerError;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_chain_node_ops::local_server_error;

#[cfg(target_os = "linux")]
pub use stage_s1_intent_classification::factory_runtime::local_runtime::{
    GatewayError, LocalWorker, StageS1Local, run_stage_s1_local, stage_s1_local_identity,
};

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/agent_claim_api.rs"]
mod agent_claim_api;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/balances_api.rs"]
mod balances_api;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/cli.rs"]
mod cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/formal_live_test_artifact_identity.rs"]
pub(crate) mod formal_live_test_artifact_identity;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/submit_api_test_support.rs"]
mod submit_api_test_support;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_execution_bridge::controlled_bootstrap_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_execution_bridge::controlled_history_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_execution_bridge::controlled_live_config;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_host_services::controlled_execution_policy;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_node_ops::cognition_authority_diagnostic;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/controlled_live_runtime.rs"]
mod controlled_live_runtime;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/dev_cli.rs"]
mod dev_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/development_runtime.rs"]
mod development_runtime;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/devlocal_participant_cli.rs"]
mod devlocal_participant_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", not(test)))]
pub(crate) use oasis7_chain_execution_bridge::execution_bridge;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_host_services::distfs_probe_runtime;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/execution_bridge_test_stub.rs"]
mod execution_bridge;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host"]
mod execution_bridge_host_tests {
    #[allow(unused_imports)]
    pub(crate) use oasis7_chain_execution_bridge::execution_bridge::*;
    #[path = "execution_bridge/tests/mod.rs"]
    mod tests;
}
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test, unix))]
#[path = "host/formal_live_governance_test_fixture.rs"]
pub(crate) mod formal_live_governance_test_fixture;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_node_ops::execution_role;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/explorer_p0_api.rs"]
mod explorer_p0_api;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/feedback_submit_api.rs"]
mod feedback_submit_api;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_execution_bridge::formal_bft_fixed_read_http;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_execution_bridge::formal_bft_header_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_execution_bridge::formal_bft_header_http;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_execution_bridge::formal_bft_prefix_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_execution_bridge::formal_bft_prefix_http;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_execution_bridge::formal_bft_read_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_execution_bridge::formal_bft_read_http;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
pub(crate) use oasis7_chain_node_ops::formal_bft_prefix_transport;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/formal_durable_set_cli.rs"]
mod formal_durable_set_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_node_ops::formal_effect_delivery_store;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_node_ops::formal_effect_outbox;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_node_ops::formal_effect_transport;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/formal_live_config.rs"]
mod formal_live_config;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test, unix))]
#[path = "host/formal_live_crash_endpoint.rs"]
mod formal_live_crash_endpoint;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_live_effect_delivery.rs"]
mod formal_live_effect_delivery;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_live_history.rs"]
mod formal_live_history;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
pub(crate) use oasis7_chain_node_ops::formal_live_original_pending_producer;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
pub(crate) use oasis7_chain_node_ops::formal_live_reconcile;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_live_recovery_original_adapter.rs"]
mod formal_live_recovery_original_adapter;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/formal_live_recovery_test_support.rs"]
mod formal_live_recovery_test_support;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_live_runtime.rs"]
mod formal_live_runtime;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_live_service.rs"]
mod formal_live_service;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_live_status_observation.rs"]
mod formal_live_status_observation;
#[cfg(all(
    not(target_arch = "wasm32"),
    feature = "node-libp2p",
    test,
    any(unix, feature = "test_tier_full")
))]
pub(crate) use oasis7_chain_node_ops::formal_live_survivor_participant_policy;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/formal_read_fixtures_test_support.rs"]
pub(crate) mod formal_read_fixtures;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/gameplay_submit_api.rs"]
mod gameplay_submit_api;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/governance_registry.rs"]
mod governance_registry;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
mod host;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_node_ops::identity_provision;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/identity_receipt.rs"]
mod identity_receipt;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/inspect_cli.rs"]
mod inspect_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/local_provider_setup.rs"]
mod local_provider_setup;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/local_server.rs"]
mod local_server;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/main_token_submit_api.rs"]
mod main_token_submit_api;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/membership_cli.rs"]
mod membership_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/module_release_attestation_submit_api.rs"]
mod module_release_attestation_submit_api;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/native_environment_capture.rs"]
mod native_environment_capture;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/oasis7_chain_runtime_network_tier_tests.rs"]
mod network_tier_tests;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_node_ops::node_keypair_config;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/node_lifecycle.rs"]
mod node_lifecycle;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/node_operations.rs"]
mod node_operations;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/oasis7_chain_runtime_observability_readiness_tests.rs"]
mod observability_readiness_tests;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/oasis7_chain_runtime_observability_replication_tests.rs"]
mod observability_replication_tests;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/oasis7_chain_runtime_observability_slashing_tests.rs"]
mod observability_slashing_tests;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/oasis7_chain_runtime_observability_state_sync_tests.rs"]
mod observability_state_sync_tests;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/oasis7_chain_runtime_observability_storage_challenge_tests.rs"]
mod observability_storage_challenge_tests;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/oasis7_chain_runtime_observability_tests.rs"]
mod observability_tests;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/oasis7_chain_runtime_observability_transport_tests.rs"]
mod observability_transport_tests;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/p2p_status.rs"]
mod p2p_status;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/peer_record_cli.rs"]
mod peer_record_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/preview_world_history.rs"]
mod preview_world_history;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/preview_world_init.rs"]
mod preview_world_init;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/publication_lifecycle.rs"]
mod publication_lifecycle;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/publication_proof.rs"]
mod publication_proof;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/rebuild_status.rs"]
mod rebuild_status;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/replication_network.rs"]
mod replication_network;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_host_services::reward_runtime_worker;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/runtime_authority.rs"]
mod runtime_authority;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_host_services::runtime_file_io;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/runtime_status_util.rs"]
mod runtime_status_util;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/runtime_submission.rs"]
mod runtime_submission;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_node_ops::signer_derivation;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/startup_execution.rs"]
mod startup_execution;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_host_services::startup_reconcile;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/status_admission.rs"]
mod status_admission;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/status_listener_handoff_tests.rs"]
mod status_listener_handoff_tests;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/status_payload.rs"]
mod status_payload;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/oasis7_chain_runtime_status_payload_chain_proof_tests.rs"]
mod status_payload_chain_proof_tests;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/oasis7_chain_runtime_status_payload_observer_tests.rs"]
mod status_payload_observer_tests;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/oasis7_chain_runtime_status_payload_tests.rs"]
mod status_payload_tests;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/status_server_support.rs"]
mod status_server_support;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_host_services::storage_metrics;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/traffic_profile.rs"]
mod traffic_profile;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_node_ops::traffic_status;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/transfer_submit_api.rs"]
mod transfer_submit_api;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_host_services::wasm_status;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/task_read.rs"]
mod task_read;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
pub(crate) use oasis7_client_gateway::task_read as task_read_adapter;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/world_initialization.rs"]
mod world_initialization;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/world_service_api.rs"]
mod world_service_api;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/world_service_task_scope.rs"]
mod world_service_task_scope;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use host::*;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub use host::{RuntimeConfig, RuntimePaths, run, run_cli_with_reads};
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub use local_server::run_local_server;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_node_ops::world_writer_lock;

#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_chain_node_ops::bft_read4_successor_cut_adapter;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_chain_node_ops::bft_successor_rotation_adapter;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_chain_node_ops::incremental_cognition_history_store;

#[cfg(unix)]
pub use oasis7_chain_node_ops::issuer_evidence_server;

#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_chain_node_ops::stage_s1_snapshot_source;

#[cfg(all(target_os = "linux", feature = "node-libp2p"))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_execution_bridge::stage_s1_factory_frozen_handoff;

mod stage_s1_intent_classification {
    pub use oasis7_chain_host_services::stage_s1_intent_classification::*;
    pub(crate) mod factory_runtime {
        #[cfg(all(target_os = "linux", feature = "node-libp2p"))]
        #[allow(unused_imports)]
        pub(crate) use crate::stage_s1_factory_frozen_handoff as frozen_handoff;
        pub use oasis7_chain_host_services::stage_s1_intent_classification::factory_runtime::*;
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[doc(hidden)]
pub mod __host_test_support {
    pub mod cli {
        pub use crate::cli::{
            CliOptions, DEFAULT_NODE_ID, DEFAULT_REPLICATION_NETWORK_LISTEN, DEFAULT_STATUS_BIND,
            DEFAULT_WORLD_ID, TrafficProfile, cli_contract, cli_help, parse_options,
            parse_validator_signer_public_key_spec, parse_validator_spec,
            validate_effective_options,
        };
    }
    pub mod development_runtime {
        pub use crate::development_runtime::{from_options, into_options, read_config};
    }
    pub mod execution_bridge {
        pub use crate::execution_bridge::ExecutionCheckpointStatusEvidence;
    }
    pub mod feedback_submit_api {
        pub use oasis7_chain_node_ops::FeedbackSubmitSigner;
    }
    pub mod identity_receipt {
        pub use crate::identity_receipt::{IdentityReceipt, build_identity_receipt};
    }
    pub use oasis7_chain_node_ops::{node_keypair_config, node_points_observation, traffic_status};
    pub mod rebuild_status {
        pub use crate::rebuild_status::{
            RebuildCheckpoint, RebuildHeights, RebuildLiveness, RebuildNetworkHead,
            RebuildProofEnvelope, RebuildProofVerificationReceipt, RebuildReadiness,
            RebuildStatusResponse, build_rebuild_status_with_signer, verify_rebuild_proof,
            verify_rebuild_proof_file,
        };
    }
    pub mod replication_network {
        pub use crate::replication_network::{
            build_default_peer_record, build_default_replication_network_config,
            create_default_replication_network, initialize_default_peer_record_publication,
            initialize_default_peer_record_receiver,
        };
    }
    pub mod status_server_support {
        pub use crate::status_server_support::status_http_request_is_complete;
    }
    pub use crate::cli::{
        CliOptions, DEFAULT_NODE_ID, DEFAULT_REPLICATION_NETWORK_LISTEN, DEFAULT_STATUS_BIND,
        DEFAULT_WORLD_ID, parse_options, parse_validator_spec,
    };
    pub use crate::host::{
        StartupReconcileBindGuard, apply_network_tier_manifest_defaults,
        build_node_replication_config, build_replication_fetch_requester_allowlist,
        build_replication_remote_writer_allowlist, network_tier_allows_open_observer_fetch,
        reserve_startup_reconcile_bind_guard, resolve_runtime_paths, run_cli_with_reads,
        run_configured,
    };
    pub use crate::p2p_status::build_live_node_network_policy_recommendation;
    pub use crate::replication_network::{
        build_default_peer_record, build_default_replication_network_config,
        create_default_replication_network, initialize_default_peer_record_publication,
        initialize_default_peer_record_receiver,
    };
    pub use crate::traffic_profile::{
        apply_traffic_profile_to_node_config, feedback_p2p_config_for_role,
    };
    pub use oasis7_chain_live_services::balances_api::build_chain_balances_payload_from_world;
    pub use oasis7_chain_node_ops::execution_role::{
        node_role_materializes_execution_state, node_role_requires_execution_commit,
    };
    pub use oasis7_chain_node_ops::signer_derivation::{
        build_validator_signer_public_keys, derive_node_consensus_signer_keypair,
        derive_node_libp2p_identity_keypair_config,
    };
}
