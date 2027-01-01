//! Bounded HTTP safety admission re-exports and host test server assembly.
#[cfg(any(test, feature = "test_tier_required"))]
use std::collections::BTreeMap;
#[cfg(any(test, feature = "test_tier_required"))]
use std::net::TcpListener;
#[cfg(any(test, feature = "test_tier_required"))]
use std::sync::{Arc, Mutex};
#[cfg(any(test, feature = "test_tier_required"))]
use std::time::Duration;

pub(super) use oasis7_chain_live_services::http_json::{
    Admission, IO_DEADLINE, overload, reject_ingress,
};

/// Assemble real production HTTP ingress around a supplied genuine NodeRuntime.
/// Disabled reward telemetry is configuration, not a replacement execution hook.
#[cfg(test)]
pub(crate) fn start_test_server(
    root: &std::path::Path,
    endpoint: &str,
    runtime: Arc<Mutex<oasis7_node::NodeRuntime>>,
    signer: super::feedback_submit_api::FeedbackSubmitSigner,
) -> Result<super::status_server_support::ChainStatusServer, String> {
    start_test_server_with_decoder(
        root,
        endpoint,
        runtime,
        signer,
        crate::task_read_adapter::DECODERS.ordinary,
    )
}

#[cfg(any(test, feature = "test_tier_required"))]
pub fn start_test_server_with_decoder(
    root: &std::path::Path,
    endpoint: &str,
    runtime: Arc<Mutex<oasis7_node::NodeRuntime>>,
    signer: super::feedback_submit_api::FeedbackSubmitSigner,
    ordinary_decoder: crate::task_read::OrdinaryDecoder,
) -> Result<super::status_server_support::ChainStatusServer, String> {
    let address: std::net::SocketAddr = endpoint
        .strip_prefix("http://")
        .unwrap_or(endpoint)
        .parse()
        .map_err(|error| format!("test status endpoint: {error}"))?;
    let host = address.ip().to_string();
    start_test_server_with_binding(
        root,
        host.as_str(),
        address.port(),
        None,
        runtime,
        signer,
        ordinary_decoder,
    )
}

#[cfg(test)]
pub(crate) fn start_test_server_with_listener(
    root: &std::path::Path,
    listener: TcpListener,
    runtime: Arc<Mutex<oasis7_node::NodeRuntime>>,
    signer: super::feedback_submit_api::FeedbackSubmitSigner,
) -> Result<super::status_server_support::ChainStatusServer, String> {
    let address = listener
        .local_addr()
        .map_err(|error| format!("test status listener address: {error}"))?;
    let host = address.ip().to_string();
    start_test_server_with_binding(
        root,
        host.as_str(),
        address.port(),
        Some(listener),
        runtime,
        signer,
        crate::task_read_adapter::DECODERS.ordinary,
    )
}

#[cfg(any(test, feature = "test_tier_required"))]
fn start_test_server_with_binding(
    root: &std::path::Path,
    host: &str,
    port: u16,
    prebound_listener: Option<TcpListener>,
    runtime: Arc<Mutex<oasis7_node::NodeRuntime>>,
    signer: super::feedback_submit_api::FeedbackSubmitSigner,
    ordinary_decoder: crate::task_read::OrdinaryDecoder,
) -> Result<super::status_server_support::ChainStatusServer, String> {
    let options = super::CliOptions::default();
    let reward_config = super::reward_runtime_worker::RewardRuntimeWorkerConfig {
        enabled: false,
        poll_interval: Duration::from_secs(1),
        world_id: "w1".into(),
        local_node_id: "node-a".into(),
        report_dir: root.join("reward-reports"),
        state_path: root.join("reward-state.json"),
        distfs_probe_state_path: root.join("reward-probe.json"),
        storage_root: root.join("store"),
        signer_node_id: "node-a".into(),
        signer_private_key_hex: signer.private_key_hex.clone(),
        reward_runtime_epoch_duration_secs: None,
        reward_runtime_auto_redeem: false,
        reward_asset_config: oasis7_runtime::RewardAssetConfig::default(),
        reward_initial_reserve_power_units: 0,
        reward_runtime_node_identity_bindings: BTreeMap::new(),
        reward_distfs_probe_config: super::distfs_probe_runtime::DistfsProbeRuntimeConfig::default(
        ),
    };
    let policy = super::build_node_network_policy(&options);
    let storage_metrics =
        super::storage_metrics::init_shared_storage_metrics(options.storage_profile);
    super::status_server_support::start_chain_status_server(
        host,
        port,
        prebound_listener,
        runtime,
        Some(Arc::new(oasis7_node::Libp2pReplicationNetwork::new(
            oasis7_node::Libp2pReplicationNetworkConfig::default(),
        ))),
        options,
        "node-a".into(),
        "w1".into(),
        root.join("world"),
        root.join("records"),
        root.join("store"),
        None,
        oasis7_runtime::ReleaseSecurityPolicy::default(),
        policy,
        super::reward_runtime_worker::init_shared_metrics(&reward_config),
        storage_metrics,
        signer,
        None,
        ordinary_decoder,
    )
}
