//! Snapshot priming keeps authenticated reads outside the shared Viewer lock.
use super::super::world_service_link::{
    WorldServiceCoherenceTraceContext, prepare_world_service_update,
    prepare_world_service_update_for_shared_request,
};
use super::*;

impl ViewerRuntimeLiveServer {
    pub(in super::super) fn prime_chain_linked_runtime_for_snapshot(
        &mut self,
    ) -> Result<bool, ViewerRuntimeLiveServerError> {
        if let Some(config) = &self.config.world_service {
            let prepared = prepare_world_service_update(
                config.clone(),
                self.verified_world_view.clone(),
                self.pending_world_service_gameplay.clone(),
                self.world_service_query_state.clone(),
            )?;
            let mut silent_session = RuntimeLiveSession::new_with_playing(false);
            return Ok(self
                .apply_chain_linked_runtime_update(prepared, &mut silent_session)?
                .advanced);
        }
        Ok(false)
    }

    /// Negotiated frames borrow the authenticated batch directly. Only a
    /// consumer of the execution archive needs its local drift check.
    pub(in super::super) fn can_reuse_published_snapshot(
        &self,
        session: &RuntimeLiveSession,
    ) -> Result<bool, ViewerRuntimeLiveServerError> {
        let Some(expected) = self
            .published_recovery_projection
            .as_ref()
            .filter(|published| published.working_is_batch_view)
            .map(|published| published.installed_snapshot_hash.as_str())
        else {
            return Ok(false);
        };
        if !self.pending_world_service_gameplay.is_empty()
            || self.hosted_local_mock_test_lane_active
            || self.published_verified_service_view().is_none()
        {
            return Ok(false);
        }
        if self.player_snapshot_selected(session) && session.wants_initial_snapshot() {
            return Ok(true);
        }
        Ok(compute_runtime_snapshot_hash(&self.world.snapshot())? == expected)
    }

    /// Prime the first chain-linked projection without holding the shared
    /// Viewer mutex across the authenticated World Service read. HelloV2 and the initial
    /// snapshot request are served by separate client threads; keeping the
    /// network read outside the mutex prevents a slow World Service response
    /// from starving the launcher presence probe's HelloAck. The prepared
    /// world is still applied under the mutex and passes the same authority
    /// checks before it can become visible.
    pub(in super::super) fn prime_chain_linked_runtime_for_snapshot_minimized_lock(
        shared: &Arc<Mutex<Self>>,
        request_kind: &'static str,
        session: &RuntimeLiveSession,
    ) -> Result<bool, ViewerRuntimeLiveServerError> {
        // Snapshots report an authenticated version already known by this
        // shared server. New observers need not refresh that immutable version
        // synchronously. Controls, recovery and periodic Changes still refresh.
        if request_kind == "request_snapshot" {
            let mut server = lock_shared_server(shared)?;
            if server.can_reuse_published_snapshot(session)? {
                // No new event, cursor or intent disposition. Preserve the usual
                // stale binding cleanup without cloning and hydrating a world.
                let server = &mut *server;
                // The compatibility archive may have drifted on a negotiated
                // player connection. Only the published roster can remove bindings.
                if let Some(published) = &server.published_recovery_projection {
                    server
                        .llm_sidecar
                        .clear_stale_local_test_bindings(&published.view.projection().state);
                }
                return Ok(false);
            }
            if let (Some(config), Some(view)) =
                (&server.config.world_service, &server.verified_world_view)
                // A cached observation cannot publish a new reader identity.
                && server.published_recovery_projection.as_ref()
                    .is_none_or(|published| published.same_reader(view))
                && config.formal_read_trust.is_none()
                && server.pending_world_service_gameplay.is_empty()
                && view.version().commit.world == config.expected_world
                && view.version().visibility_scope == config.scope_id
                && view.belongs_to(
                    &config
                        .read_authority()
                        .map_err(ViewerRuntimeLiveServerError::Init)?,
                )
            {
                let view = view.clone();
                let prepared = PreparedChainLinkedRuntimeUpdate {
                    repeated_read: false,
                    verified_view: view,
                    // No new cursor, event or intent disposition is observed.
                    service_events: Vec::new(),
                    intent_results: Vec::new(),
                    participant_admission_active: None,
                };
                let mut silent_session = RuntimeLiveSession::new_with_playing(false);
                return Ok(server
                    .apply_chain_linked_runtime_update(prepared, &mut silent_session)?
                    .advanced);
            }
        }
        let remote = {
            let server = lock_shared_server(shared)?;
            let retry_policy_on_unchanged = server.needs_world_service_participant_policy_refresh();
            server.config.world_service.clone().map(|config| {
                (
                    config,
                    server.verified_world_view.clone(),
                    server.pending_world_service_gameplay.clone(),
                    server.world_service_query_state.clone(),
                    retry_policy_on_unchanged,
                )
            })
        };
        if let Some((config, previous, pending, query_state, retry_policy_on_unchanged)) = remote {
            #[cfg(any(test, feature = "test_tier_required"))]
            let prime_started = std::time::Instant::now();
            #[cfg(any(test, feature = "test_tier_required"))]
            if std::env::var("PRE2_WORLD_COHERENCE_TRACE").is_ok_and(|value| value == "1") {
                eprintln!(
                    "PRE2_SNAPSHOT_PRIME request_kind={request_kind} phase=authenticated_read_started"
                );
            }
            let prepared = prepare_world_service_update_for_shared_request(
                config,
                previous,
                pending,
                query_state,
                retry_policy_on_unchanged,
                WorldServiceCoherenceTraceContext {
                    caller_phase: "shared_request_prime",
                    request_kind,
                    session_fence: "not_applicable_sync_prime",
                },
            )?;
            #[cfg(any(test, feature = "test_tier_required"))]
            if std::env::var("PRE2_WORLD_COHERENCE_TRACE").is_ok_and(|value| value == "1") {
                eprintln!(
                    "PRE2_SNAPSHOT_PRIME request_kind={request_kind} phase=authenticated_read_complete elapsed_us={}",
                    prime_started.elapsed().as_micros()
                );
            }
            let mut server = lock_shared_server(shared)?;
            let mut silent_session = RuntimeLiveSession::new_with_playing(false);
            let advanced = server
                .apply_chain_linked_runtime_update(prepared, &mut silent_session)?
                .advanced;
            #[cfg(any(test, feature = "test_tier_required"))]
            if std::env::var("PRE2_WORLD_COHERENCE_TRACE").is_ok_and(|value| value == "1") {
                eprintln!(
                    "PRE2_SNAPSHOT_PRIME request_kind={request_kind} phase=projection_applied elapsed_us={}",
                    prime_started.elapsed().as_micros()
                );
            }
            return Ok(advanced);
        }
        Ok(false)
    }
}
