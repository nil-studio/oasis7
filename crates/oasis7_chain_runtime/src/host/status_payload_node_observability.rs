#![expect(clippy::too_many_arguments)]
//! Node observability alert aggregation and readiness status evaluation.
use super::*;

#[cfg(test)]
pub(in super::super) fn build_chain_node_observability_status(
    snapshot: &NodeSnapshot,
    storage_metrics: &storage_metrics::StorageMetricsSnapshot,
    reward_runtime_metrics: &super::super::reward_runtime_worker::RewardRuntimeMetricsSnapshot,
    replication: &super::super::ChainReplicationDebugStatus,
    network_head: &ChainConsensusNetworkHeadStatus,
    p2p: &ChainP2pStatus,
    policy: &ChainReadinessPolicyStatus,
    runtime_perf: Option<&RuntimePerfSnapshot>,
    observed_at_unix_ms: i64,
) -> ChainNodeObservabilityStatus {
    build_chain_node_observability_status_with_transactions(
        snapshot,
        storage_metrics,
        reward_runtime_metrics,
        replication,
        network_head,
        p2p,
        policy,
        runtime_perf,
        None,
        None,
        None,
        observed_at_unix_ms,
    )
}

pub(super) fn build_chain_node_observability_status_with_transactions(
    snapshot: &NodeSnapshot,
    storage_metrics: &storage_metrics::StorageMetricsSnapshot,
    reward_runtime_metrics: &super::super::reward_runtime_worker::RewardRuntimeMetricsSnapshot,
    replication: &super::super::ChainReplicationDebugStatus,
    network_head: &ChainConsensusNetworkHeadStatus,
    p2p: &ChainP2pStatus,
    policy: &ChainReadinessPolicyStatus,
    runtime_perf: Option<&RuntimePerfSnapshot>,
    transactions: Option<&super::super::transfer_submit_api::ChainTransferMetricsStatus>,
    module_tick_routing: Option<&ChainModuleTickRoutingStatus>,
    wasm: Option<&ChainWasmStatus>,
    observed_at_unix_ms: i64,
) -> ChainNodeObservabilityStatus {
    let connected_peer_count = replication.connected_peers.len();
    let mut active_peer_count = 0usize;
    let mut candidate_peer_count = 0usize;
    let mut suspect_peer_count = 0usize;
    let mut blocked_peer_count = 0usize;
    for health in &replication.peer_healths {
        match health.status.as_str() {
            "active" => active_peer_count += 1,
            "candidate" => candidate_peer_count += 1,
            "suspect" => suspect_peer_count += 1,
            "blocked" => blocked_peer_count += 1,
            _ => {}
        }
    }
    let peer_with_issues_count = replication
        .peer_healths
        .iter()
        .filter(|health| !health.issues.is_empty())
        .count();
    let active_peer_available = active_peer_count > 0 || connected_peer_count > 0;
    let known_peer_heads = snapshot.consensus.known_peer_heads;
    let network_head_available = network_head.decision == "ready"
        && match network_head.source.as_str() {
            "peer_quorum" | "peer_single" => true,
            "self_only" => !snapshot.replication_enabled || active_peer_available,
            _ => false,
        };
    let network_height_lag = snapshot
        .consensus
        .network_committed_height
        .saturating_sub(snapshot.consensus.committed_height);
    let replication_state_gap = if snapshot.replication_enabled {
        snapshot
            .consensus
            .committed_height
            .saturating_sub(snapshot.consensus.replication_persisted_height)
    } else {
        0
    };
    let consensus_participation_hold_reason = consensus_participation_hold_reason(
        snapshot,
        network_height_lag,
        replication_state_gap,
        policy.max_network_height_lag,
    );
    let state_sync_fallback_reason = state_sync_fallback_reason(
        snapshot,
        replication_state_gap,
        network_height_lag,
        policy.max_network_height_lag,
    );
    let recent_replication_error_count = replication.recent_errors.len();
    let transport_stability = classify_transport_stability(replication);
    let blocking_replication_error_count = transport_stability.blocking_error_count;
    let reachability_policy_ok = reachability_policy_ok(snapshot, p2p, active_peer_count, policy);
    let path_observability = build_path_observability_status(p2p, observed_at_unix_ms);
    let storage_degraded = storage_metrics.degraded_reason.is_some()
        || matches!(storage_metrics.last_gc_result.as_str(), "failed");
    let storage_challenge_network_degraded = snapshot
        .consensus
        .storage_challenge_network_degraded_height
        .is_some();
    let reward_runtime_degraded = reward_runtime_metrics.enabled
        && (!reward_runtime_metrics.metrics_available
            || !reward_runtime_metrics.invariant_ok
            || reward_runtime_metrics.last_error.is_some());
    let slashable_stake_total = snapshot
        .consensus
        .misbehavior_evidence
        .iter()
        .map(|evidence| evidence.slashable_stake)
        .sum::<u64>();
    let mut alerts = Vec::new();
    if let Some(metrics) = module_tick_routing.and_then(|status| status.metrics.as_ref()) {
        let metric_u64 = |key: &str| {
            metrics
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
        };
        let last_missing_invocation_count = metric_u64("last_missing_invocation_count");
        let oldest_overdue_ticks = metric_u64("oldest_overdue_ticks");
        if last_missing_invocation_count > 0 || oldest_overdue_ticks > 0 {
            push_observability_alert(
                &mut alerts,
                "warn",
                "module_tick_routing_degraded",
                format!(
                    "module tick routing degraded: last_missing_invocation_count={last_missing_invocation_count} oldest_overdue_ticks={oldest_overdue_ticks}"
                ),
            );
        }
    }
    if let Some(metrics) = module_tick_routing.and_then(|status| status.live_metrics.as_ref()) {
        let metric_u64 = |key: &str| {
            metrics
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
        };
        let routing_count = metric_u64("routing_count");
        let slow_route_count = metrics
            .get("duration_buckets")
            .and_then(|buckets| buckets.get("ge_100ms"))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let slow_route_ratio_ppm = slow_route_count
            .saturating_mul(1_000_000)
            .checked_div(routing_count)
            .unwrap_or(0);
        if routing_count >= MODULE_TICK_SLOW_ROUTE_MIN_SAMPLES
            && slow_route_ratio_ppm >= MODULE_TICK_SLOW_ROUTE_RATIO_PPM
        {
            push_observability_alert(
                &mut alerts,
                "warn",
                "module_tick_routing_degraded",
                format!(
                    "module tick routing degraded: sustained_slow_routes={slow_route_count} routing_count={routing_count} slow_route_ratio_ppm={slow_route_ratio_ppm} slow_route_budget_ms=100"
                ),
            );
        }
    }
    if let Some(reason) = wasm.and_then(|status| {
        status
            .degraded_reason
            .as_deref()
            .or(status.build.degraded_reason.as_deref())
    }) {
        push_observability_alert(
            &mut alerts,
            "warn",
            "wasm_observability_degraded",
            format!("WASM observability degraded: {reason}"),
        );
    }
    let finality_latency = &snapshot.consensus.recent_finality_latency;
    if finality_latency.sample_count >= CONSENSUS_FINALITY_LATENCY_MIN_SAMPLES
        && finality_latency
            .p95_latency_ms
            .is_some_and(|p95_ms| p95_ms > CONSENSUS_FINALITY_LATENCY_BUDGET_MS)
    {
        push_observability_alert(
            &mut alerts,
            "warn",
            "consensus_finality_latency_degraded",
            format!(
                "consensus finality latency degraded: sample_count={} finality_p95_ms={} finality_budget_ms={}",
                finality_latency.sample_count,
                finality_latency.p95_latency_ms.unwrap_or_default(),
                CONSENSUS_FINALITY_LATENCY_BUDGET_MS
            ),
        );
    }
    if let Some(transactions) = transactions {
        let failure_count = transactions
            .failed_count
            .saturating_add(transactions.timeout_count);
        let failure_ratio_ppm = if transactions.tracked_records > 0 {
            failure_count
                .saturating_mul(1_000_000)
                .saturating_div(transactions.tracked_records) as u64
        } else {
            0
        };
        if transactions.tracked_records >= TRANSFER_LIFECYCLE_DEGRADED_MIN_SAMPLES
            && failure_ratio_ppm >= TRANSFER_LIFECYCLE_DEGRADED_RATIO_PPM
        {
            let dominant_error_code = if transactions.timeout_count >= transactions.failed_count {
                "transfer_timeout"
            } else {
                "transfer_failed"
            };
            push_observability_alert(
                &mut alerts,
                "warn",
                "transfer_lifecycle_degraded",
                format!(
                    "transfer lifecycle degraded: failure_ratio_ppm={failure_ratio_ppm} dominant_error_code={dominant_error_code}"
                ),
            );
        }
    }
    push_runtime_error_alerts(&mut alerts, snapshot);
    if network_height_lag > policy.max_network_height_lag {
        push_observability_alert(
            &mut alerts,
            "warn",
            "consensus_network_lag",
            format!(
                "network committed height is ahead by {network_height_lag}; allowed lag is {}",
                policy.max_network_height_lag
            ),
        );
    }
    push_publication_or_divergence_alert(
        &mut alerts,
        snapshot,
        network_head,
        policy,
        observed_at_unix_ms,
    );
    if network_height_lag > 0
        && snapshot
            .consensus
            .last_committed_at_ms
            .map(|last_ms| observed_at_unix_ms.saturating_sub(last_ms).max(0))
            .map(|age_ms| age_ms > policy.sync_stalled_after_ms)
            .unwrap_or(false)
    {
        push_observability_alert(
            &mut alerts,
            "critical",
            "consensus_sync_stalled",
            format!(
                "sync lag remains {} and last commit age exceeded {}ms",
                network_height_lag, policy.sync_stalled_after_ms
            ),
        );
    }
    if snapshot.replication_enabled
        && network_head.required_peer_count > 0
        && network_head.fresh_peer_count == 0
    {
        push_observability_alert(
            &mut alerts,
            "warn",
            "consensus_peer_head_unavailable",
            "network head is unknown because no peer committed heads are visible".to_string(),
        );
    }
    if network_head.stale_peer_count > 0 {
        push_observability_alert(
            &mut alerts,
            "warn",
            "consensus_peer_head_stale",
            format!(
                "{} peer committed head(s) exceeded freshness ttl {}ms",
                network_head.stale_peer_count, network_head.freshness_ttl_ms
            ),
        );
    }
    if snapshot.replication_enabled
        && policy.quorum_mode != "stake_weighted"
        && network_head.fresh_peer_count > 0
        && network_head.fresh_peer_count < network_head.required_peer_count
    {
        push_observability_alert(
            &mut alerts,
            "warn",
            "consensus_peer_head_quorum_missing",
            format!(
                "fresh peer head quorum missing: observed={} required={}",
                network_head.fresh_peer_count, network_head.required_peer_count
            ),
        );
    }
    if network_head.conflicting_peer_count > 0 {
        push_observability_alert(
            &mut alerts,
            "critical",
            "consensus_peer_head_conflict",
            format!(
                "{} fresh peer head(s) conflict at the same height",
                network_head.conflicting_peer_count
            ),
        );
    }
    if policy.quorum_mode == "stake_weighted" && !network_head.stake_quorum_met {
        push_observability_alert(
            &mut alerts,
            "critical",
            "consensus_stake_quorum_missing",
            format!(
                "stake-weighted head quorum missing: observed_stake={} required_stake={} total_stake={}",
                network_head.observed_stake, network_head.required_stake, network_head.total_stake
            ),
        );
    }
    if policy.quorum_mode == "count_fallback_stake_unavailable" {
        push_observability_alert(
            &mut alerts,
            "critical",
            "consensus_stake_quorum_unavailable",
            "mainnet validator readiness requires stake-weighted peer head quorum, but validator stake snapshot is unavailable".to_string(),
        );
    }
    if !snapshot.consensus.misbehavior_evidence.is_empty() {
        push_observability_alert(
            &mut alerts,
            "critical",
            "consensus_misbehavior_evidence_present",
            format!(
                "consensus misbehavior evidence present: count={} quarantined_validators={} slashable_stake_total={}",
                snapshot.consensus.misbehavior_evidence.len(),
                snapshot.consensus.quarantined_validators.len(),
                slashable_stake_total
            ),
        );
    }
    if !snapshot.consensus.quarantined_validators.is_empty() {
        push_observability_alert(
            &mut alerts,
            "critical",
            "consensus_validator_quarantined",
            format!(
                "{} validator(s) are quarantined from peer-head quorum",
                snapshot.consensus.quarantined_validators.len()
            ),
        );
    }
    let applied_slashing_receipts = applied_slashing_receipt_hashes(snapshot);
    let applied_slashing_receipt_count = applied_slashing_receipts.len();
    let pending_slashing_intent_count = pending_slashing_intent_count(snapshot);
    if pending_slashing_intent_count > 0 {
        push_observability_alert(
            &mut alerts,
            "critical",
            "consensus_slashing_intent_pending",
            format!(
                "{pending_slashing_intent_count} consensus slashing intent(s) are pending governance identity penalty submission"
            ),
        );
    }
    if let Some(height) = snapshot.consensus.replication_gap_sync_blocked_height {
        let reason = snapshot
            .consensus
            .replication_gap_sync_blocked_reason
            .clone()
            .unwrap_or_else(|| format!("replication gap sync blocked at height {height}"));
        push_observability_alert(
            &mut alerts,
            "critical",
            "replication_gap_sync_blocked",
            reason,
        );
    }
    if let Some(height) = snapshot.consensus.storage_challenge_network_degraded_height {
        let reason = snapshot
            .consensus
            .storage_challenge_network_degraded_reason
            .clone()
            .unwrap_or_else(|| {
                format!("storage challenge network degraded at committed height {height}")
            });
        push_observability_alert(
            &mut alerts,
            "warn",
            "storage_challenge_network_degraded",
            reason,
        );
    }
    if snapshot.replication_enabled && replication_state_gap > 0 {
        push_observability_alert(
            &mut alerts,
            "critical",
            "consensus_replication_state_gap",
            format!(
                "consensus committed height {} is ahead of contiguous replication persisted height {} by {}",
                snapshot.consensus.committed_height,
                snapshot.consensus.replication_persisted_height,
                replication_state_gap
            ),
        );
    }
    if let Some(reason) = consensus_participation_hold_reason.as_ref() {
        push_observability_alert(
            &mut alerts,
            "critical",
            "consensus_participation_held",
            format!("local consensus participation is held until verified sync recovers: {reason}"),
        );
    }
    if let Some(reason) = state_sync_fallback_reason.as_ref() {
        let severity = if storage_metrics.checkpoint_count > 0 {
            "warn"
        } else {
            "critical"
        };
        push_observability_alert(
            &mut alerts,
            severity,
            "state_sync_fallback_required",
            reason.clone(),
        );
    }
    if suspect_peer_count > 0 || blocked_peer_count > 0 || peer_with_issues_count > 0 {
        push_observability_alert(
            &mut alerts,
            "warn",
            "replication_peer_health_degraded",
            format!(
                "peer health degraded: suspect={suspect_peer_count}, blocked={blocked_peer_count}, peers_with_issues={peer_with_issues_count}"
            ),
        );
    }
    if snapshot.replication_enabled && !active_peer_available {
        push_observability_alert(
            &mut alerts,
            "warn",
            "replication_no_connected_peers",
            "replication has no active or connected peers".to_string(),
        );
    }
    if blocking_replication_error_count > 0 {
        push_observability_alert(
            &mut alerts,
            "warn",
            "replication_recent_errors",
            format!(
                "replication reported {blocking_replication_error_count} recent blocking transport/protocol errors"
            ),
        );
    }
    if !transport_stability.stable {
        push_observability_alert(
            &mut alerts,
            "warn",
            "replication_transport_unstable",
            format!(
                "replication transport stability score {} below threshold {}: connection_closed={}, insufficient_peers={}, timeout={}, protocol_errors={}",
                transport_stability.score,
                TRANSPORT_STABILITY_MIN_SCORE,
                transport_stability.connection_closed_count,
                transport_stability.insufficient_peers_count,
                transport_stability.timeout_count,
                transport_stability.protocol_error_count
            ),
        );
    }
    if !reachability_policy_ok {
        push_observability_alert(
            &mut alerts,
            "warn",
            "p2p_reachability_degraded",
            format!(
                "p2p reachability does not satisfy role policy: role={} detected={:?} autonat={} public_port={} relay_available={}",
                snapshot.role.as_str(),
                p2p.detected_reachability,
                p2p.autonat_status,
                p2p.public_port_reachability,
                p2p.relay_available
            ),
        );
    }
    if policy.tier == "mainnet" && policy.slashing_policy == "evidence_only_readiness_gate" {
        let evidence_count = snapshot.consensus.misbehavior_evidence.len();
        push_observability_alert(
            &mut alerts,
            "warn",
            "mainnet_slashing_evidence_only",
            format!(
                "mainnet slashing policy is evidence-only in readiness and does not execute protocol penalties; evidence_count={evidence_count}, slashable_stake_total={slashable_stake_total}"
            ),
        );
    }
    if storage_degraded {
        let reason = storage_metrics
            .degraded_reason
            .clone()
            .or_else(|| {
                (storage_metrics.last_gc_result == "failed")
                    .then(|| "latest GC result is failed".to_string())
            })
            .unwrap_or_else(|| "storage reported degraded state".to_string());
        push_observability_alert(
            &mut alerts,
            "warn",
            "storage_degraded",
            format!("storage degraded: {reason}"),
        );
    }
    if reward_runtime_degraded {
        let reason = reward_runtime_metrics
            .last_error
            .clone()
            .unwrap_or_else(|| {
                if !reward_runtime_metrics.metrics_available {
                    "reward runtime metrics unavailable".to_string()
                } else if !reward_runtime_metrics.invariant_ok {
                    "reward runtime invariant failed".to_string()
                } else {
                    "reward runtime degraded".to_string()
                }
            });
        push_observability_alert(
            &mut alerts,
            "warn",
            "reward_runtime_degraded",
            format!("reward runtime degraded: {reason}"),
        );
    }
    if network_head.source == "authority_activation_planned" {
        push_observability_alert(
            &mut alerts,
            "critical",
            "authority_activation_planned",
            "manifest policy is planned and unsupported; prototype readiness cannot activate it"
                .into(),
        );
    }
    let runtime_perf_observability =
        build_runtime_perf_observability_status(runtime_perf, &mut alerts);

    let status = observability_status_for_alerts(alerts.as_slice());
    let ready = status != "critical"
        && !storage_degraded
        && (!snapshot.replication_enabled || network_head_available)
        && !storage_challenge_network_degraded
        && network_head.decision == "ready"
        && transport_stability.stable
        && reachability_policy_ok
        && network_height_lag <= policy.max_network_height_lag
        && policy.quorum_mode != "count_fallback_stake_unavailable";
    ChainNodeObservabilityStatus {
        status,
        summary: observability_summary_for_alerts(alerts.as_slice()),
        ready,
        path_observability,
        connected_peer_count,
        active_peer_count,
        candidate_peer_count,
        suspect_peer_count,
        blocked_peer_count,
        peer_with_issues_count,
        known_peer_heads,
        network_head_available,
        network_height_lag,
        transport_stable: transport_stability.stable,
        transport_stability_score: transport_stability.score,
        reachability_policy_ok,
        misbehavior_evidence_count: snapshot.consensus.misbehavior_evidence.len(),
        slashing_intent_count: snapshot.consensus.slashing_intents.len(),
        pending_slashing_intent_count,
        slashing_receipt_count: snapshot.consensus.slashing_receipts.len(),
        applied_slashing_receipt_count,
        quarantined_validator_count: snapshot.consensus.quarantined_validators.len(),
        slashable_stake_total,
        replication_enabled: snapshot.replication_enabled,
        replication_persisted_height: snapshot.consensus.replication_persisted_height,
        replication_state_gap,
        replication_gap_sync_blocked_height: snapshot.consensus.replication_gap_sync_blocked_height,
        storage_challenge_network_degraded,
        recent_replication_error_count,
        storage_degraded,
        reward_runtime_degraded,
        runtime_perf_available: runtime_perf_observability.available,
        runtime_perf_health: runtime_perf_observability.health,
        runtime_perf_bottleneck: runtime_perf_observability.bottleneck,
        runtime_perf_degraded: runtime_perf_observability.degraded,
        alerts,
    }
}
