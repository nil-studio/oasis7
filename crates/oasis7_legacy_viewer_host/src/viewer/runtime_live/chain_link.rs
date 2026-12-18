#[path = "chain_link_snapshot_prime.rs"]
mod snapshot_prime;
use super::authoritative::compute_runtime_snapshot_hash;
pub(super) use super::world_service_link::PreparedWorldServiceSubmission;
use super::*;
use crate::runtime::WorldEvent as RuntimeWorldEvent;
use crate::world_service::verified_view::VerifiedWorldView;
use oasis7_client_api::world_service::{EventCursor, ProjectionVersion};

pub(super) struct PreparedChainLinkedRuntimeUpdate {
    pub(super) committed_height: u64,
    pub(super) world: RuntimeWorld,
    pub(super) verified_view: VerifiedWorldView,
    pub(super) service_events: Vec<RuntimeWorldEvent>,
    pub(super) intent_results:
        Vec<oasis7_client_api::world_service::IntentResponse<serde_json::Value>>,
}

pub(super) struct ChainLinkedRuntimeDispatch {
    pub(super) advanced: bool,
    pub(super) responses: Vec<ViewerResponse>,
}

pub(super) struct PublishedRecoveryProjection {
    version: ProjectionVersion,
    continuation: EventCursor,
    logical_tick: u64,
    // Local equality check only. Never substitute this for a signed service root.
    installed_snapshot_hash: Option<String>,
    pub(super) displaced: Option<VerifiedWorldView>,
}

impl PublishedRecoveryProjection {
    pub(super) fn matches(&self, view: &VerifiedWorldView) -> bool {
        &self.version == view.version()
            && &self.continuation == view.continuation()
            && self.logical_tick == view.logical_tick()
    }
}

impl ViewerRuntimeLiveServer {
    /// Install the cursor identity only when publishing the corresponding
    /// Runtime projection. Provider readbacks update the working cache alone.
    pub(super) fn install_published_recovery_view(&mut self, view: VerifiedWorldView) {
        self.published_recovery_projection = Some(PublishedRecoveryProjection {
            version: view.version().clone(),
            continuation: view.continuation().clone(),
            logical_tick: view.logical_tick(),
            displaced: None,
            installed_snapshot_hash: None,
        });
        self.verified_world_view = Some(view);
    }

    /// Put a Provider observation in the working cache. Move the previously
    /// published evidence aside only if this observation displaces it.
    pub(super) fn replace_working_service_view(&mut self, view: VerifiedWorldView) {
        if let Some(published) = &mut self.published_recovery_projection {
            // A provider readback can share the cursor but have different content.
            // Only publication binds a specific view to a materialized snapshot.
            published.installed_snapshot_hash = None;
            if published.matches(&view) {
                published.displaced = None;
            } else if self
                .verified_world_view
                .as_ref()
                .is_some_and(|old| published.matches(old))
            {
                published.displaced = self.verified_world_view.take();
            }
        }
        self.verified_world_view = Some(view);
    }

    pub(super) fn apply_chain_linked_runtime_update(
        &mut self,
        prepared: PreparedChainLinkedRuntimeUpdate,
        session: &mut RuntimeLiveSession,
    ) -> Result<ChainLinkedRuntimeDispatch, ViewerRuntimeLiveServerError> {
        if let Some(current) = &self.verified_world_view {
            let next = &prepared.verified_view;
            let caught_up = if next.formal_commit().is_some() || current.formal_commit().is_some() {
                next.certifies_successor_of(current)
            } else {
                next.version()
                    .commit
                    .satisfies_minimum(&current.version().commit)
                    .map_err(|e| ViewerRuntimeLiveServerError::Init(e.to_string()))?
            };
            if !caught_up {
                return Ok(ChainLinkedRuntimeDispatch {
                    advanced: false,
                    responses: Vec::new(),
                });
            }
        }
        if self.hosted_local_mock_test_lane_active && prepared.world.state().agents.is_empty() {
            return Err(ViewerRuntimeLiveServerError::Init(
                "Hosted local-mock authoritative chain world requires a Runtime-seeded Agent"
                    .to_string(),
            ));
        }
        for result in &prepared.intent_results {
            use oasis7_client_api::world_service::IntentOutcome;
            let stage = match &result.outcome {
                IntentOutcome::Committed { .. } => Some("committed"),
                IntentOutcome::Rejected { .. } => Some("rejected"),
                IntentOutcome::Expired => Some("expired"),
                _ => None,
            };
            if let Some(stage) = stage {
                self.pending_world_service_gameplay
                    .retain(|(correlation, _)| correlation != &result.correlation);
                self.complete_pending_gameplay_feedback(
                    &result.correlation,
                    Self::make_player_gameplay_feedback(
                        "world_service_intent",
                        stage,
                        "original signed request has an authenticated canonical disposition",
                        None,
                        None,
                        None,
                        Some("inspect the committed view and receipt for actual effects".into()),
                        0,
                        0,
                    ),
                );
            }
        }
        if prepared.committed_height < self.last_chain_committed_height {
            return Ok(ChainLinkedRuntimeDispatch {
                advanced: false,
                responses: Vec::new(),
            });
        }

        let unchanged = prepared.committed_height == self.last_chain_committed_height
            && (!chain_linked_runtime_has_playable_state(&prepared.world)
                || compute_runtime_snapshot_hash(&prepared.world.snapshot())?
                    == compute_runtime_snapshot_hash(&self.world.snapshot())?);
        self.llm_sidecar
            .clear_stale_local_test_bindings_for_world(&prepared.world);

        if unchanged {
            // A provider readback may have displaced the published source in
            // the working cache. A reread of the exact published identity
            // restores it without publishing the mirror or replaying events.
            if self
                .published_recovery_projection
                .as_ref()
                .is_some_and(|published| published.matches(&prepared.verified_view))
            {
                self.replace_working_service_view(prepared.verified_view);
            }
            return Ok(ChainLinkedRuntimeDispatch {
                advanced: false,
                responses: Vec::new(),
            });
        }

        if prepared.committed_height == 0
            && !chain_linked_runtime_has_playable_state(&prepared.world)
        {
            return Ok(ChainLinkedRuntimeDispatch {
                advanced: false,
                responses: Vec::new(),
            });
        }

        let runtime_events = prepared.service_events;
        self.world = prepared.world;
        self.last_chain_committed_height = prepared.committed_height;
        self.install_published_recovery_view(prepared.verified_view);
        // Observing a committed world is not a player-attributable action.
        self.update_gameplay_feedback_from_runtime_events(&runtime_events);

        let mapped_events: Vec<_> = runtime_events
            .iter()
            .map(|runtime_event| {
                map_runtime_event(
                    runtime_event,
                    &self.snapshot_config,
                    self.seed_model.as_ref(),
                )
            })
            .collect();
        for (runtime_event, mapped_event) in runtime_events.iter().zip(mapped_events.iter()) {
            if matches!(runtime_event.body, RuntimeWorldEventBody::Domain(_)) {
                self.llm_sidecar
                    .notify_action_result_if_needed(runtime_event, mapped_event.clone());
            }
            self.llm_sidecar.notify_recipe_completion_with_binding(
                runtime_event,
                mapped_event.clone(),
                self.world.current_cognition_runtime_binding().ok(),
            );
        }
        let pending_batch = self.register_authoritative_batch(mapped_events.as_slice())?;
        if let Some(published) = &mut self.published_recovery_projection {
            published.installed_snapshot_hash = Some(pending_batch.state_root.clone());
        }
        let mut responses = Vec::new();
        if session.explicitly_subscribed_to(ViewerStream::Events) {
            for event in &mapped_events {
                if session.event_allowed(event) {
                    responses.push(ViewerResponse::Event {
                        event: event.clone(),
                    });
                }
            }
            responses.push(ViewerResponse::AuthoritativeBatch {
                batch: pending_batch,
            });
        }

        if session.explicitly_subscribed_to(ViewerStream::Snapshot) {
            let snapshot = self.compat_snapshot_for_session(session);
            responses.push(ViewerResponse::Snapshot { snapshot });
        }

        session.metrics = runtime_metrics(&self.world);
        if session.explicitly_subscribed_to(ViewerStream::Metrics) {
            responses.push(ViewerResponse::Metrics {
                time: Some(self.world.state().time),
                metrics: session.metrics.clone(),
            });
        }

        Ok(ChainLinkedRuntimeDispatch {
            advanced: true,
            responses,
        })
    }
}

fn chain_linked_runtime_has_playable_state(world: &RuntimeWorld) -> bool {
    let state = world.state();
    !state.agents.is_empty() || !state.resources.is_empty() || !state.factories.is_empty()
}
