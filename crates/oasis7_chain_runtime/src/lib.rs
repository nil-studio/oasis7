//! Chain host configuration, Formal live runtime, and QA conformance assembly.

#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_chain_http_host::{
    LocalServerError, execution_config, incremental_cognition_history_store,
};

#[cfg(target_os = "linux")]
pub use oasis7_chain_http_host::{
    GatewayError, LocalWorker, StageS1Local, run_stage_s1_local, stage_s1_local_identity,
};

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub use oasis7_chain_http_host::{RuntimeConfig, RuntimePaths};

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_http_host::world_initialization;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_http_host::{
    agent_claim_api, cli, feedback_submit_api, status_server_support, task_read,
    transfer_submit_api, world_service_api, world_service_task_scope,
};
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_node_ops::signer_derivation::derive_node_libp2p_identity_keypair_config;

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_http_host::status_server_support::write_json_response;

// tier_full(network): test HTTP admission adapter only backs loopback QA conformance fixtures.
#[cfg(all(
    not(target_arch = "wasm32"),
    feature = "node-libp2p",
    test,
    feature = "test_tier_full"
))]
mod status_admission {
    use std::sync::{Arc, Mutex};

    pub(crate) fn start_test_server(
        root: &std::path::Path,
        endpoint: &str,
        runtime: Arc<Mutex<oasis7_node::NodeRuntime>>,
        signer: crate::feedback_submit_api::FeedbackSubmitSigner,
    ) -> Result<crate::status_server_support::ChainStatusServer, String> {
        oasis7_chain_http_host::status_admission::start_test_server_with_decoder(
            root,
            endpoint,
            runtime,
            signer,
            crate::task_read_adapter::DECODERS.ordinary,
        )
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/formal_live_test_artifact_identity.rs"]
pub(crate) mod formal_live_test_artifact_identity;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/submit_api_test_support.rs"]
mod submit_api_test_support;

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", not(test)))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_execution_bridge::execution_bridge;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_execution_bridge::{controlled_history_cli, controlled_live_config};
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
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/formal_durable_set_cli.rs"]
mod formal_durable_set_cli;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test, unix))]
#[path = "host/formal_live_governance_test_fixture.rs"]
pub(crate) mod formal_live_governance_test_fixture;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_node_ops::{
    formal_effect_delivery_store, formal_effect_outbox, formal_effect_transport,
    node_keypair_config, world_writer_lock,
};
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/formal_live_config.rs"]
mod formal_live_config;
#[cfg(all(
    not(target_arch = "wasm32"),
    feature = "node-libp2p",
    test,
    feature = "test_tier_required",
    unix
))]
#[path = "host/formal_live_crash_endpoint.rs"]
mod formal_live_crash_endpoint;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_live_effect_delivery.rs"]
mod formal_live_effect_delivery;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[path = "host/formal_live_history.rs"]
mod formal_live_history;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
pub(crate) use oasis7_chain_node_ops::{
    formal_live_original_pending_producer, formal_live_reconcile,
};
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
#[path = "host/node_lifecycle_shim.rs"]
mod node_lifecycle;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/node_operations_hooks.rs"]
mod node_operations;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
pub(crate) use oasis7_client_gateway::task_read as task_read_adapter;

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
fn hook_run_formal_live(
    config_path: &std::path::Path,
    reads: crate::task_read::Decoders,
) -> Result<(), String> {
    #[cfg(unix)]
    {
        formal_live_runtime::run(config_path, reads.formal)
    }
    #[cfg(not(unix))]
    {
        let _ = (config_path, reads);
        Err("formal live runtime currently requires Unix native storage".into())
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
fn hook_run_durable_set_cli(args: &[&str]) -> Result<(), String> {
    formal_durable_set_cli::run(args.iter().copied())
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
fn hook_run_node_operations(
    args: &[&str],
    reads: crate::task_read::Decoders,
) -> Result<(), String> {
    node_operations::run_with_reads(args.iter().copied(), reads)
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
static FORMAL_HOST_DISPATCH_HOOKS:
    oasis7_chain_http_host::formal_host_hooks::FormalHostDispatchHooks =
    oasis7_chain_http_host::formal_host_hooks::FormalHostDispatchHooks {
        run_formal_live: hook_run_formal_live,
        run_durable_set_cli: hook_run_durable_set_cli,
        run_node_operations: hook_run_node_operations,
    };

/// Run a parsed host configuration, returning failures to the caller.
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub fn run(config: RuntimeConfig, reads: crate::task_read::Decoders) -> Result<(), String> {
    oasis7_chain_http_host::formal_host_hooks::with_formal_host_hooks(
        &FORMAL_HOST_DISPATCH_HOOKS,
        || oasis7_chain_http_host::run(config, reads),
    )
}

/// Dispatch arguments without terminating the calling process.
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub fn run_cli_with_reads(
    raw_args: Vec<String>,
    reads: crate::task_read::Decoders,
) -> Result<(), String> {
    oasis7_chain_http_host::formal_host_hooks::with_formal_host_hooks(
        &FORMAL_HOST_DISPATCH_HOOKS,
        || oasis7_chain_http_host::run_cli_with_reads(raw_args, reads),
    )
}

/// Run an isolated, launcher-owned local world service.
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[expect(
    clippy::too_many_arguments,
    reason = "Keep trusted startup bindings separate from node configuration"
)]
pub fn run_local_server(
    reads: crate::task_read::Decoders,
    world_dir: &std::path::Path,
    world_id: &str,
    node_id: &str,
    node_config: &std::path::Path,
    operator_public_key: Option<String>,
    origin_root: Option<std::path::PathBuf>,
    policy_file: Option<std::path::PathBuf>,
) -> Result<(), LocalServerError> {
    oasis7_chain_http_host::formal_host_hooks::with_formal_host_hooks(
        &FORMAL_HOST_DISPATCH_HOOKS,
        || {
            oasis7_chain_http_host::run_local_server(
                reads,
                world_dir,
                world_id,
                node_id,
                node_config,
                operator_public_key,
                origin_root,
                policy_file,
            )
        },
    )
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[doc(hidden)]
pub mod __host_test_support {
    pub use oasis7_chain_http_host::__host_test_support::{
        CliOptions, DEFAULT_NODE_ID, DEFAULT_REPLICATION_NETWORK_LISTEN, DEFAULT_STATUS_BIND,
        DEFAULT_WORLD_ID, StartupReconcileBindGuard, apply_network_tier_manifest_defaults,
        apply_traffic_profile_to_node_config, build_chain_balances_payload_from_world,
        build_default_peer_record, build_default_replication_network_config,
        build_live_node_network_policy_recommendation, build_node_replication_config,
        build_replication_fetch_requester_allowlist, build_replication_remote_writer_allowlist,
        build_validator_signer_public_keys, cli, create_default_replication_network,
        derive_node_consensus_signer_keypair, derive_node_libp2p_identity_keypair_config,
        development_runtime, execution_bridge, feedback_p2p_config_for_role, feedback_submit_api,
        identity_receipt, initialize_default_peer_record_publication,
        initialize_default_peer_record_receiver, network_tier_allows_open_observer_fetch,
        node_keypair_config, node_points_observation, node_role_materializes_execution_state,
        node_role_requires_execution_commit, parse_options, parse_validator_spec, rebuild_status,
        replication_network, reserve_startup_reconcile_bind_guard, resolve_runtime_paths,
        status_server_support, traffic_status,
    };

    pub fn run_cli_with_reads(
        raw_args: Vec<String>,
        reads: crate::task_read::Decoders,
    ) -> Result<(), String> {
        crate::run_cli_with_reads(raw_args, reads)
    }

    pub fn run_configured(
        options: CliOptions,
        reads: crate::task_read::Decoders,
    ) -> Result<(), String> {
        oasis7_chain_http_host::formal_host_hooks::with_formal_host_hooks(
            &crate::FORMAL_HOST_DISPATCH_HOOKS,
            || oasis7_chain_http_host::__host_test_support::run_configured(options, reads),
        )
    }
}
