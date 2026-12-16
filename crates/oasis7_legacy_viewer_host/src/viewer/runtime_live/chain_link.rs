#[path = "chain_link_snapshot_prime.rs"]
mod snapshot_prime;
use super::authoritative::compute_runtime_snapshot_hash;
pub(super) use super::world_service_link::PreparedWorldServiceSubmission;
use super::world_service_link::prepare_world_service_update;
use super::*;
use crate::runtime::WorldEvent as RuntimeWorldEvent;
use crate::world_service::verified_view::VerifiedWorldView;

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

impl ViewerRuntimeLiveServer {
    pub(super) fn sync_chain_linked_runtime(
        &mut self,
        session: &mut RuntimeLiveSession,
        writer: &mut dyn Write,
    ) -> Result<bool, ViewerRuntimeLiveServerError> {
        if let Some(config) = &self.config.world_service {
            let prepared = prepare_world_service_update(
                config.clone(),
                self.verified_world_view.clone(),
                self.pending_world_service_gameplay.clone(),
                self.world_service_query_state.clone(),
            )?;
            let dispatch = self.apply_chain_linked_runtime_update(prepared, session)?;
            for response in dispatch.responses {
                send_response(writer, &response)?;
            }
            return Ok(dispatch.advanced);
        }
        Ok(false)
    }

    pub(super) fn sync_chain_linked_runtime_minimized_lock(
        shared: &Arc<Mutex<Self>>,
        session: &mut RuntimeLiveSession,
        writer: &mut dyn Write,
    ) -> Result<bool, ViewerRuntimeLiveServerError> {
        let remote = {
            let server = lock_shared_server(shared)?;
            server.config.world_service.clone().map(|config| {
                (
                    config,
                    server.verified_world_view.clone(),
                    server.pending_world_service_gameplay.clone(),
                    server.world_service_query_state.clone(),
                )
            })
        };
        if let Some((config, previous, pending, query_state)) = remote {
            let prepared = prepare_world_service_update(config, previous, pending, query_state)?;
            let dispatch =
                lock_shared_server(shared)?.apply_chain_linked_runtime_update(prepared, session)?;
            for response in dispatch.responses {
                send_response(writer, &response)?;
            }
            return Ok(dispatch.advanced);
        }
        Ok(false)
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
        self.verified_world_view = Some(prepared.verified_view);
        self.world = prepared.world;
        self.last_chain_committed_height = prepared.committed_height;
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
