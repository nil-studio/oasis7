//! Release-security and P2P effective-policy status payload coverage.

use super::*;
use crate::status_payload::ChainStatusResponse;

fn build_effective_policy_status_payload_for_test(
    role: NodeRole,
    storage_profile_name: &str,
    storage_profile: StorageProfile,
    applied_effective_user_mode: Option<&str>,
    applied_network_policy: NodeNetworkPolicy,
    release_security_policy: ReleaseSecurityPolicy,
) -> ChainStatusResponse {
    let snapshot = NodeSnapshot {
        node_id: "node-a".to_string(),
        player_id: "player-a".to_string(),
        world_id: "live-a".to_string(),
        role,
        replication_enabled: false,
        running: true,
        tick_count: 1,
        last_tick_unix_ms: Some(1_700_000_000_000),
        consensus: NodeConsensusSnapshot::default(),
        consensus_progress_observer_error: None,
        last_error: None,
    };
    let reward_runtime = super::super::reward_runtime_worker::RewardRuntimeMetricsSnapshot {
        enabled: true,
        metrics_available: true,
        report_dir: "/tmp/reports".to_string(),
        report_count: 0,
        latest_epoch_index: 0,
        latest_report_observed_at_unix_ms: 0,
        latest_total_distributed_points: 0,
        latest_minted_record_count: 0,
        cumulative_minted_record_count: 0,
        distfs_total_checks: 0,
        distfs_failed_checks: 0,
        distfs_failure_ratio: 0.0,
        settlement_apply_attempts_total: 0,
        settlement_apply_failures_total: 0,
        settlement_apply_failure_ratio: 0.0,
        invariant_ok: true,
        last_error: None,
    };
    let storage = super::super::storage_metrics::StorageMetricsSnapshot {
        storage_profile: storage_profile_name.to_string(),
        effective_budget: StorageProfileConfig::from(storage_profile),
        bytes_by_dir: BTreeMap::new(),
        blob_counts: BTreeMap::new(),
        ref_count: 0,
        pin_count: 0,
        retained_heights: Vec::new(),
        checkpoint_count: 0,
        replay_summary: super::super::storage_metrics::StorageReplaySummary::default(),
        orphan_blob_count: 0,
        last_gc_at_ms: None,
        last_gc_result: "not_available".to_string(),
        last_gc_error: None,
        degraded_reason: None,
    };
    let recommendation = NodeNetworkPolicy::recommend_for_user_mode(
        role,
        NodeUserMode::PrivateSafe,
        NodeReachabilityAutoDetection::default(),
        false,
    )
    .expect("recommendation");

    build_chain_status_payload(
        snapshot,
        Path::new("/tmp/execution-world"),
        None,
        None,
        &recommendation,
        applied_effective_user_mode.map(str::to_string),
        applied_network_policy,
        &Libp2pReachabilitySnapshot::default(),
        NodeReachabilityAutoDetection::default(),
        release_security_policy,
        reward_runtime,
        storage,
        super::super::wasm_status::ChainWasmStatus {
            metrics_available: false,
            observed_since_unix_ms: None,
            degraded_reason: Some("build metrics path not configured".to_string()),
            build: super::super::wasm_status::ChainWasmBuildStatus {
                metrics_available: false,
                observed_since_unix_ms: None,
                degraded_reason: Some("build metrics path not configured".to_string()),
                total_build_wall_ms: None,
                cargo_build_ms: None,
                canonicalize_ms: None,
                hash_ms: None,
                receipt_write_ms: None,
                metadata_write_ms: None,
                wasm_size_bytes: None,
            },
            executor: oasis7_wasm_executor::WasmExecutorMetricsSnapshot::empty(),
            router: oasis7_wasm_router::WasmRouterMetricsSnapshot::empty(),
        },
        None,
        super::super::traffic_status::ChainTrafficStatus {
            udp_gossip: None,
            libp2p_replication: oasis7_node::Libp2pTrafficMetricsSnapshot::default(),
        },
        super::super::transfer_submit_api::ChainTransferMetricsStatus {
            tracked_records: 0,
            accepted_count: 0,
            pending_count: 0,
            confirmed_count: 0,
            failed_count: 0,
            timeout_count: 0,
            inflight_count: 0,
            oldest_inflight_age_ms: None,
            recent_confirmation_latency:
                super::super::transfer_submit_api::ChainTransferLatencySummaryStatus {
                    sample_count: 0,
                    avg_latency_ms: None,
                    max_latency_ms: None,
                    p50_latency_ms: None,
                    p95_latency_ms: None,
                },
        },
        super::super::status_server_support::ChainReplicationDebugStatus::default(),
    )
}

#[test]
fn status_payload_reports_release_security_and_raw_override_effective_policies() {
    let prod_payload = build_effective_policy_status_payload_for_test(
        NodeRole::Sequencer,
        "release_default",
        StorageProfile::ReleaseDefault,
        Some("private_safe"),
        NodeNetworkPolicy {
            deployment_mode: PeerDeploymentMode::Private,
            node_role_claim: PeerNodeRole::ValidatorCore,
        },
        release_security_policy_for_storage_profile(StorageProfile::ReleaseDefault),
    );
    assert_eq!(
        prod_payload.release_security_policy,
        ReleaseSecurityPolicy::production_hardened()
    );
    assert!(
        prod_payload
            .release_security_policy
            .is_production_hardened()
    );
    assert_eq!(prod_payload.p2p.effective_user_mode, "private_safe");
    assert_eq!(
        prod_payload.p2p.applied_effective_user_mode.as_deref(),
        Some("private_safe")
    );

    let override_payload = build_effective_policy_status_payload_for_test(
        NodeRole::Observer,
        "dev_local",
        StorageProfile::DevLocal,
        None,
        NodeNetworkPolicy {
            deployment_mode: PeerDeploymentMode::Public,
            node_role_claim: PeerNodeRole::Relay,
        },
        ReleaseSecurityPolicy::default(),
    );
    assert_eq!(override_payload.p2p.requested_user_mode, "private_safe");
    assert_eq!(override_payload.p2p.effective_user_mode, "private_safe");
    assert_eq!(override_payload.p2p.applied_effective_user_mode, None);
    assert_eq!(override_payload.p2p.deployment_mode, "public");
    assert_eq!(override_payload.p2p.node_role_claim, "relay");
}
