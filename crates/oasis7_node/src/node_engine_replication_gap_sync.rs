use super::node_engine_replication_provider_route::{
    record_replication_gap_sync_fetch_blob_rate_limit,
    replication_gap_sync_provider_blob_route_blocked,
    replication_gap_sync_provider_blob_route_blocked_in_cooldown,
};
use super::*;
use crate::node_engine_gap_sync_outcome::GapSyncHeightOutcome;
use crate::replication_state_reconcile::ReplicationCommitPayload;

impl PosNodeEngine {
    #[expect(
        clippy::too_many_arguments,
        reason = "Gap-sync recovery seam keeps replication, execution, progress, and peer-head tracking channels explicit"
    )]
    pub(super) fn sync_missing_replication_commits_with_progress(
        &mut self,
        endpoint: &ReplicationNetworkEndpoint,
        node_id: &str,
        world_id: &str,
        mut replication: Option<&mut ReplicationRuntime>,
        mut execution_hook: Option<&mut dyn NodeExecutionHook>,
        mut progress_callback: Option<
            &mut dyn FnMut(NodeConsensusSnapshot) -> Result<(), NodeError>,
        >,
        record_peer_heads_from_gap_sync: bool,
    ) -> Result<(), NodeError> {
        let Some(replication_runtime) = replication.as_mut() else {
            return Ok(());
        };
        self.refresh_replication_persisted_height(replication_runtime, world_id)?;
        let starting_replication_persisted_height = self.replication_persisted_height;
        let advertised_world_head = endpoint.lookup_world_head(world_id)?;
        if advertised_world_head.is_none()
            && self.checkpoint_bootstrap_enabled
            && self.committed_height == 0
            && self.replication_persisted_height == 0
            && self.last_execution_height == 0
            && self.peer_heads.values().all(|head| head.height <= 1)
            && self.fresh_observer_checkpoint_preflight_unavailable
        {
            // Match ingest's fresh-observer deferral above. A missing peer
            // head is a preflight result, not evidence that it is safe to
            // execute the height-one tail before a checkpoint bootstrap.
            return Ok(());
        }
        let cached_high_checkpoint_height = if self.checkpoint_bootstrap_enabled
            && self.committed_height == 0
            && self.replication_persisted_height == 0
            && self.last_execution_height == 0
        {
            // A cached high peer head is a bounded discovery hint for a fresh
            // observer when the world-head route is temporarily unavailable.
            // `cached_high_checkpoint_head` only returns a complete,
            // authenticated peer binding; checkpoint payload and lineage
            // verification below remain authoritative before installation.
            self.cached_high_checkpoint_head(world_id)
                .map(|head| head.height)
                .unwrap_or(0)
        } else {
            0
        };
        let cached_head_without_world_head =
            advertised_world_head.is_none() && cached_high_checkpoint_height > 0;
        if self.should_defer_fresh_observer_checkpoint_retry() && !cached_head_without_world_head {
            return Ok(());
        }
        let advertised_network_height = self
            .network_committed_height
            .max(
                advertised_world_head
                    .as_ref()
                    .map(|head| head.height)
                    .unwrap_or(0),
            )
            .max(cached_high_checkpoint_height);
        let expected_checkpoint_head = advertised_world_head
            .as_ref()
            .filter(|head| head.height == advertised_network_height);
        if advertised_network_height <= self.replication_persisted_height {
            self.last_replication_gap_sync_blocked_height = None;
            self.last_replication_gap_sync_blocked_reason = None;
            self.last_replication_gap_sync_blocked_at_ms = None;
            return Ok(());
        }
        let network_lag =
            advertised_network_height.saturating_sub(self.replication_persisted_height);
        let next_height = checked_replication_successor(
            self.replication_persisted_height,
            "replication_persisted_height",
            "starting replication gap sync",
        )?;
        let now_ms = crate::runtime_util::now_unix_ms();
        if self.replication_gap_sync_fetch_blob_rate_limited_in_cooldown(next_height, now_ms) {
            return Ok(());
        }
        let mut missing_checkpoint_closure_reason = None;
        if network_lag >= REPLICATION_GAP_SYNC_MAX_HEIGHTS_PER_POLL {
            for checkpoint_candidate in Self::high_replication_checkpoint_candidates(
                advertised_network_height,
                self.replication_persisted_height,
            ) {
                let expected_candidate_head = expected_checkpoint_head;
                match self.try_sync_high_replication_checkpoint_boundary(
                    endpoint,
                    node_id,
                    world_id,
                    replication_runtime,
                    checkpoint_candidate,
                    self.replication_persisted_height,
                    expected_candidate_head,
                    &mut execution_hook,
                    &mut progress_callback,
                ) {
                    Ok(true) => {
                        if self.replication_persisted_height > starting_replication_persisted_height
                        {
                            self.network_committed_height =
                                self.network_committed_height.max(advertised_network_height);
                        }
                        return Ok(());
                    }
                    Ok(false) => {}
                    Err(err) if Self::high_replication_checkpoint_probe_can_continue(&err) => {
                        if let Some(reason) =
                            Self::high_replication_checkpoint_closure_missing_reason(&err)
                        {
                            missing_checkpoint_closure_reason = Some(reason);
                        }
                        if self.record_high_replication_checkpoint_probe_failure(
                            next_height,
                            checkpoint_candidate,
                            now_ms,
                            &err,
                        ) {
                            return Ok(());
                        }
                    }
                    Err(err) => return Err(err),
                }
            }
            // When this runs from the runtime tick, consensus has already
            // observed the high peer head. Hold at height zero after failed
            // checkpoint probes so the tick can publish that authority
            // snapshot and retry preflight on the next tick. Direct repair
            // callers retain the terminal mismatch when no closure exists.
            if self.hold_fresh_observer_for_high_peer_heads(advertised_network_height)
                && (!cached_head_without_world_head || progress_callback.is_some())
            {
                return Ok(());
            }
            if let Some(reason) = missing_checkpoint_closure_reason {
                return Err(NodeError::Replication { reason });
            }
            if self.checkpoint_bootstrap_enabled
                && self.committed_height == 0
                && self.replication_persisted_height == 0
                && self.last_execution_height == 0
                && self.fresh_observer_checkpoint_preflight_unavailable
            {
                return Ok(());
            }
        }
        if Self::replication_gap_sync_local_state_blocked(
            self.last_replication_gap_sync_blocked_height,
            self.last_replication_gap_sync_blocked_reason.as_deref(),
            next_height,
        ) {
            return Ok(());
        }
        let mut next_height = next_height;
        if replication_gap_sync_provider_blob_route_blocked_in_cooldown(
            self.last_replication_gap_sync_blocked_height,
            self.last_replication_gap_sync_blocked_reason.as_deref(),
            self.last_replication_gap_sync_blocked_at_ms,
            next_height,
            now_ms,
        ) {
            return Ok(());
        }
        let gap_sync_target_height = advertised_network_height.min(
            self.replication_persisted_height
                .saturating_add(REPLICATION_GAP_SYNC_MAX_HEIGHTS_PER_POLL),
        );
        while next_height <= gap_sync_target_height {
            let mut synced_commit: Option<(
                replication::GossipReplicationMessage,
                ReplicationCommitPayload,
            )> = None;
            let mut not_found = false;
            let mut provider_route_blocked = false;
            let mut last_error = None;
            for attempt in 1..=REPLICATION_GAP_SYNC_MAX_RETRIES_PER_HEIGHT {
                match self.sync_replication_height_once(
                    endpoint,
                    node_id,
                    world_id,
                    replication_runtime,
                    next_height,
                ) {
                    Ok(GapSyncHeightOutcome::Synced {
                        message,
                        payload,
                        repair_summary,
                        route_snapshot,
                    }) => {
                        self.record_replication_gap_sync_repair_attempt(
                            next_height,
                            repair_summary,
                            route_snapshot,
                        );
                        synced_commit = Some((message, payload));
                        break;
                    }
                    Ok(GapSyncHeightOutcome::NotFound {
                        repair_summary,
                        route_snapshot,
                    }) => {
                        not_found = true;
                        self.record_replication_gap_sync_repair_attempt(
                            next_height,
                            repair_summary,
                            route_snapshot,
                        );
                        break;
                    }
                    Err(err) if replication_request_waitable_connection_gap(&err) => {
                        if self.replication_persisted_height > starting_replication_persisted_height
                        {
                            self.network_committed_height =
                                self.network_committed_height.max(advertised_network_height);
                        }
                        return Ok(());
                    }
                    Err(err) if replication_gap_sync_provider_blob_route_blocked(&err) => {
                        provider_route_blocked = true;
                        let summary = crate::network_error_classification::persisted_network_reason(
                            format!(
                                "attempt {attempt}/{} failed: {err}",
                                REPLICATION_GAP_SYNC_MAX_RETRIES_PER_HEIGHT
                            ),
                            &err,
                        );
                        self.last_replication_gap_sync_repair_attempt_height = Some(next_height);
                        self.last_replication_gap_sync_repair_attempt_summary =
                            Some(summary.clone());
                        self.last_replication_gap_sync_repair_attempt_route_snapshot =
                            endpoint.take_last_gap_sync_fetch_commit_failure_route_snapshot();
                        last_error = Some(summary);
                        break;
                    }
                    Err(err)
                        if record_replication_gap_sync_fetch_blob_rate_limit(
                            self,
                            next_height,
                            now_ms,
                            attempt,
                            &err,
                        ) =>
                    {
                        return Ok(());
                    }
                    Err(err) => {
                        last_error = Some(format!(
                            "attempt {attempt}/{} failed: {}",
                            REPLICATION_GAP_SYNC_MAX_RETRIES_PER_HEIGHT, err
                        ));
                        self.last_replication_gap_sync_repair_attempt_height = Some(next_height);
                        self.last_replication_gap_sync_repair_attempt_summary = last_error.clone();
                        self.last_replication_gap_sync_repair_attempt_route_snapshot =
                            endpoint.take_last_gap_sync_fetch_commit_failure_route_snapshot();
                        if Self::replication_gap_sync_local_state_blocked_reason(
                            last_error.as_deref().unwrap_or(""),
                        ) {
                            break;
                        }
                    }
                }
            }
            if let Some((message, mut payload)) = synced_commit {
                let execution_result = with_execution_hook(&mut execution_hook, |hook| {
                    self.execute_synced_replication_commit(world_id, &mut payload, hook)
                });
                let (block_hash, committed_at_ms) = match execution_result {
                    Ok(result) => result,
                    Err(err) => {
                        if self.try_fresh_observer_checkpoint_fallback_after_execution_mismatch(
                            endpoint,
                            node_id,
                            world_id,
                            replication_runtime,
                            next_height,
                            &mut execution_hook,
                            &mut progress_callback,
                            &err,
                        )? {
                            return Ok(());
                        }
                        self.record_replication_gap_sync_local_state_block(
                            next_height,
                            advertised_network_height,
                            gap_sync_target_height,
                            err.to_string(),
                        );
                        return Err(err);
                    }
                };
                if let Err(err) = self.persist_synced_replication_message(
                    endpoint,
                    node_id,
                    world_id,
                    replication_runtime,
                    &message,
                    next_height,
                ) {
                    self.record_replication_gap_sync_local_state_block(
                        next_height,
                        advertised_network_height,
                        gap_sync_target_height,
                        err.to_string(),
                    );
                    return Err(err);
                }
                self.replication_persisted_height =
                    self.replication_persisted_height.max(next_height);
                if let Err(err) =
                    self.record_synced_replication_height(next_height, block_hash, committed_at_ms)
                {
                    self.record_replication_gap_sync_local_state_block(
                        next_height,
                        advertised_network_height,
                        gap_sync_target_height,
                        err.to_string(),
                    );
                    return Err(err);
                }
                if record_peer_heads_from_gap_sync {
                    self.observe_peer_committed_head(
                        payload.node_id.as_str(),
                        PeerCommittedHead {
                            height: payload.height,
                            block_hash: payload.block_hash.clone(),
                            committed_at_ms: payload.committed_at_ms,
                            observed_at_ms: crate::runtime_util::now_unix_ms(),
                            execution_block_hash: payload.execution_block_hash.clone(),
                            execution_state_root: payload.execution_state_root.clone(),
                            action_root: payload.action_root.clone(),
                            public_key_hex: None,
                            signature_hex: None,
                        },
                    );
                }
                if let Some(callback) = progress_callback.as_deref_mut() {
                    let decision = self.idle_pending_decision()?;
                    callback(self.snapshot_from_decision(&decision))?;
                }
                next_height = checked_replication_successor(
                    next_height,
                    "next_height",
                    "advancing replication gap sync cursor",
                )?;
                continue;
            }
            if provider_route_blocked {
                self.last_replication_gap_sync_blocked_height = Some(next_height);
                self.last_replication_gap_sync_blocked_at_ms = Some(now_ms);
                self.last_replication_gap_sync_blocked_reason = Some(format!(
                    "replication gap sync provider route blocked: missing commit height {next_height} while advertised_network_height={} network_committed_height={} gap_sync_target_height={} replication_persisted_height={} repair_attempt={}",
                    advertised_network_height,
                    self.network_committed_height,
                    gap_sync_target_height,
                    self.replication_persisted_height,
                    last_error
                        .as_deref()
                        .unwrap_or("provider route unavailable")
                ));
                break;
            }
            if not_found {
                for checkpoint_candidate in Self::high_replication_checkpoint_candidates(
                    advertised_network_height,
                    next_height,
                ) {
                    let expected_candidate_head = expected_checkpoint_head;
                    match self.try_sync_high_replication_checkpoint_boundary(
                        endpoint,
                        node_id,
                        world_id,
                        replication_runtime,
                        checkpoint_candidate,
                        next_height,
                        expected_candidate_head,
                        &mut execution_hook,
                        &mut progress_callback,
                    ) {
                        Ok(true) => break,
                        Ok(false) => {}
                        Err(err) if Self::high_replication_checkpoint_probe_can_continue(&err) => {
                            if self.record_high_replication_checkpoint_probe_failure(
                                next_height,
                                checkpoint_candidate,
                                now_ms,
                                &err,
                            ) {
                                return Ok(());
                            }
                        }
                        Err(err) => return Err(err),
                    }
                }
                if self.replication_persisted_height > next_height {
                    break;
                }
                self.last_replication_gap_sync_blocked_height = Some(next_height);
                self.last_replication_gap_sync_blocked_at_ms = None;
                self.last_replication_gap_sync_blocked_reason = Some(format!(
                    "replication gap sync blocked: missing commit height {next_height} while advertised_network_height={} network_committed_height={} gap_sync_target_height={} replication_persisted_height={} repair_attempt={}",
                    advertised_network_height,
                    self.network_committed_height,
                    gap_sync_target_height,
                    self.replication_persisted_height,
                    self.last_replication_gap_sync_repair_attempt_summary
                        .as_deref()
                        .unwrap_or("unavailable")
                ));
                break;
            }
            self.last_replication_gap_sync_blocked_height = Some(next_height);
            self.last_replication_gap_sync_blocked_at_ms = None;
            let last_error = last_error.unwrap_or_else(|| "unknown error".to_string());
            if Self::replication_gap_sync_local_state_blocked_reason(last_error.as_str()) {
                self.record_replication_gap_sync_local_state_block(
                    next_height,
                    advertised_network_height,
                    gap_sync_target_height,
                    last_error.clone(),
                );
            } else {
                self.last_replication_gap_sync_blocked_reason = Some(format!(
                    "replication gap sync failed at height {next_height}: {}",
                    last_error
                ));
            }
            return Err(NodeError::Replication {
                reason: format!(
                    "gap sync height {} failed after {} attempts: {}",
                    next_height, REPLICATION_GAP_SYNC_MAX_RETRIES_PER_HEIGHT, last_error
                ),
            });
        }
        if self.replication_persisted_height >= advertised_network_height {
            self.last_replication_gap_sync_blocked_height = None;
            self.last_replication_gap_sync_blocked_reason = None;
            self.last_replication_gap_sync_blocked_at_ms = None;
            self.last_replication_gap_sync_repair_attempt_height = None;
            self.last_replication_gap_sync_repair_attempt_summary = None;
            self.last_replication_gap_sync_repair_attempt_route_snapshot = None;
        } else {
            self.clear_replication_gap_sync_blocked_if_unblocked();
        }
        if self.replication_persisted_height > starting_replication_persisted_height {
            self.network_committed_height =
                self.network_committed_height.max(advertised_network_height);
        }
        Ok(())
    }

    pub(super) fn record_synced_replication_height(
        &mut self,
        height: u64,
        block_hash: String,
        committed_at_ms: i64,
    ) -> Result<(), NodeError> {
        if height <= self.committed_height {
            return Ok(());
        }
        let next_synced_height =
            checked_replication_successor(height, "height", "recording synced replication height")?;
        self.clear_pending_action_reservation()?;
        self.discard_replicated_execution_inputs_through_height(height)?;
        self.replication_persisted_height = self.replication_persisted_height.max(height);
        self.committed_height = height;
        self.network_committed_height = self.network_committed_height.max(height);
        self.last_committed_at_ms = Some(committed_at_ms);
        self.next_height = next_synced_height;
        self.last_committed_block_hash = Some(block_hash);
        self.pending = None;
        Ok(())
    }
}
