#[path = "chain_link_snapshot_prime.rs"]
mod snapshot_prime;
use super::authoritative::compute_runtime_snapshot_hash;
pub(super) use super::world_service_link::PreparedWorldServiceSubmission;
use super::*;
use crate::runtime::WorldEvent as RuntimeWorldEvent;
use crate::world_service::verified_view::{ReadEvidencePolicy, VerifiedWorldView};
use oasis7_agent_api::world_resource::{ChainResourceDelta, ChainResourceManifest};
use oasis7_client_api::world_service::EventCursor;
use oasis7_game_client::remote_world_service::ReadAuthorityId;

pub(super) struct PreparedChainLinkedRuntimeUpdate {
    pub(super) committed_height: u64,
    // Only an exact authenticated repeat can defer construction. Recheck
    // its publication under the server lock before using the installed world.
    pub(super) world: Option<RuntimeWorld>,
    pub(super) verified_view: VerifiedWorldView,
    pub(super) service_events: Vec<RuntimeWorldEvent>,
    pub(super) intent_results:
        Vec<oasis7_client_api::world_service::IntentResponse<serde_json::Value>>,
}

fn materialize(view: &VerifiedWorldView) -> RuntimeWorld {
    oasis7_runtime_host::world::new_with_state(view.projection().state.clone())
}

impl PreparedChainLinkedRuntimeUpdate {
    pub(super) fn service_read(
        reader: Option<ReadAuthorityId>,
        previous: Option<&VerifiedWorldView>,
        verified_view: VerifiedWorldView,
        service_events: Vec<RuntimeWorldEvent>,
        intent_results: Vec<oasis7_client_api::world_service::IntentResponse<serde_json::Value>>,
    ) -> Self {
        let world = if service_events.is_empty()
            && intent_results.is_empty()
            && let (Some(old), Some(reader)) = (previous, reader)
            && old.belongs_to(&reader)
            && verified_view.belongs_to(&reader)
            && old.version() == verified_view.version()
            && old.continuation() == verified_view.continuation()
            && old.logical_tick() == verified_view.logical_tick()
            && PublishedRecoveryProjection::same_publication_inputs(old, &verified_view)
        {
            None
        } else {
            // Keep initial, changed and reconciliation work on the read worker.
            Some(materialize(&verified_view))
        };
        Self {
            committed_height: verified_view.version().commit.position,
            world,
            verified_view,
            service_events,
            intent_results,
        }
    }
}

pub(super) struct ChainLinkedRuntimeDispatch {
    pub(super) advanced: bool,
    pub(super) responses: Vec<ViewerResponse>,
    /// The presentation frame occupies the original slot after events and before metrics.
    pub(super) player_snapshot_at: Option<usize>,
}

/// One synchronous update hashes the candidate once. Move out the recovery
/// fields and release the rest before taking a separate live-world snapshot.
struct RecoveryCandidate {
    local: Box<LocalRecoveryMetadata>,
    state_root: String,
}

impl RecoveryCandidate {
    fn capture(world: &RuntimeWorld) -> Result<Self, ViewerRuntimeLiveServerError> {
        let snapshot = world.snapshot();
        Ok(Self {
            state_root: compute_runtime_snapshot_hash(&snapshot)?,
            local: Box::new(LocalRecoveryMetadata::from_snapshot(snapshot)),
        })
    }
}

/// Local materialization of one verified projection. Its journal and resource
/// counters are not service facts and need not agree with the service cursor.
pub(super) struct LocalRecoveryMetadata {
    journal_len: usize,
    journal_commitment: String,
    last_event_id: u64,
    event_id_era: u64,
    next_action_id: u64,
    action_id_era: u64,
    manifest: ChainResourceManifest,
    delta: Option<ChainResourceDelta>,
}

impl LocalRecoveryMetadata {
    fn from_snapshot(snapshot: RuntimeSnapshot) -> Self {
        Self {
            journal_len: snapshot.journal_len,
            journal_commitment: snapshot.journal_commitment,
            last_event_id: snapshot.last_event_id,
            event_id_era: snapshot.event_id_era,
            next_action_id: snapshot.next_action_id,
            action_id_era: snapshot.action_id_era,
            manifest: snapshot.chain_resource_manifest,
            delta: snapshot.latest_chain_resource_delta,
        }
    }

    fn next_event_id(&self) -> u64 {
        self.last_event_id.saturating_add(1).max(1)
    }

    fn next_action_id(&self) -> u64 {
        self.next_action_id.max(1)
    }

    pub(super) fn matches_runtime(&self, snapshot: &RuntimeSnapshot) -> bool {
        self.journal_len == snapshot.journal_len
            && self.journal_commitment == snapshot.journal_commitment
            && self.last_event_id == snapshot.last_event_id
            && self.event_id_era == snapshot.event_id_era
            && self.next_action_id == snapshot.next_action_id
            && self.action_id_era == snapshot.action_id_era
            && self.manifest == snapshot.chain_resource_manifest
            && self.delta == snapshot.latest_chain_resource_delta
    }

    pub(super) fn matches_wire(&self, snapshot: &WorldSnapshot) -> bool {
        self.journal_len == snapshot.journal_len
            && self.next_event_id() == snapshot.next_event_id
            && self.next_action_id() == snapshot.next_action_id
            && self.manifest == snapshot.chain_resource_manifest
            && match &self.delta {
                Some(delta) => delta == &snapshot.latest_chain_resource_delta,
                None => snapshot.latest_chain_resource_delta == ChainResourceDelta::default(),
            }
    }
}

pub(super) struct PublishedRecoveryProjection {
    reader: Option<ReadAuthorityId>,
    pub(super) local: Box<LocalRecoveryMetadata>,
    // The verified cursor already carries the commit and visibility scope.
    projection_revision: String,
    continuation: EventCursor,
    logical_tick: u64,
    agent_count: usize,
    // Local equality check only. Never substitute this for a signed service root.
    installed_snapshot_hash: String,
    working_is_batch_view: bool,
    pub(super) displaced: Option<VerifiedWorldView>,
}

impl PublishedRecoveryProjection {
    fn same_reader(&self, view: &VerifiedWorldView) -> bool {
        self.reader
            .as_ref()
            .is_some_and(|reader| view.belongs_to(reader))
    }

    pub(super) fn matches(&self, view: &VerifiedWorldView) -> bool {
        self.same_reader(view) && self.same_cut(view)
    }

    // Ordinary assertions can reuse the entire cursor. Compare the inputs to
    // snapshot recovery, session ownership and history across all audiences.
    fn same_publication_inputs(old: &VerifiedWorldView, next: &VerifiedWorldView) -> bool {
        let old = old.projection();
        let next = next.projection();
        old.canonical_agent_owner == next.canonical_agent_owner
            && old.events == next.events
            && old.state == next.state
    }

    fn same_cut(&self, view: &VerifiedWorldView) -> bool {
        let version = view.version();
        self.projection_revision == version.projection_revision
            && self.continuation.commit == version.commit
            && self.continuation.scope_id == version.visibility_scope
            && &self.continuation == view.continuation()
            && self.logical_tick == view.logical_tick()
    }
}

impl ViewerRuntimeLiveServer {
    /// The configured transport identity omits the formal trust pin.
    /// Ask the existing validated client for its complete identity in that lane.
    pub(super) fn configured_service_reader(&self) -> Option<ReadAuthorityId> {
        let config = self.config.world_service.as_ref()?;
        if config.formal_read_trust.is_some() {
            self.world_service_clients.reader(config)
        } else {
            config.read_authority().ok()
        }
    }

    #[cfg(test)]
    pub(super) fn install_test_recovery_view(&mut self, view: VerifiedWorldView) {
        let candidate = RecoveryCandidate::capture(&self.world).unwrap();
        self.install_recovery_candidate(view, candidate);
    }

    /// Install the cursor identity only when publishing the corresponding
    /// Runtime projection. Provider readbacks update the working cache alone.
    fn install_recovery_candidate(
        &mut self,
        view: VerifiedWorldView,
        candidate: RecoveryCandidate,
    ) -> String {
        let RecoveryCandidate { local, state_root } = candidate;
        let reader = self
            .configured_service_reader()
            .filter(|reader| view.belongs_to(reader));
        self.published_recovery_projection = Some(PublishedRecoveryProjection {
            reader,
            local,
            projection_revision: view.version().projection_revision.clone(),
            continuation: view.continuation().clone(),
            logical_tick: view.logical_tick(),
            agent_count: view.projection().state.agents.len(),
            displaced: None,
            installed_snapshot_hash: state_root.clone(),
            working_is_batch_view: false,
        });
        self.verified_world_view = Some(view);
        state_root
    }

    /// Metrics are shared across sessions. Publish only aggregate counts
    /// from the exact authenticated service cut, never its scoped events.
    pub(super) fn published_metric_counts(&self) -> Option<(u64, usize)> {
        let published = self.published_recovery_projection.as_ref()?;
        let view = self.published_verified_service_view()?;
        let state = &view.projection().state;
        if state.time != view.logical_tick() || state.agents.len() != published.agent_count {
            return None;
        }
        // The disposable installation can veto drift but cannot supply data.
        let installed = self.world.state();
        if installed.time != view.logical_tick() || installed.agents.len() != published.agent_count
        {
            return None;
        }
        Some((view.logical_tick(), published.agent_count))
    }

    /// Put a Provider observation in the working cache. Move the previously
    /// published evidence aside only if this observation displaces it.
    pub(super) fn replace_working_service_view(&mut self, view: VerifiedWorldView) {
        if let Some(published) = &mut self.published_recovery_projection {
            // A provider readback can share the cursor but have different content.
            // Only publication binds a specific view to a materialized snapshot.
            published.working_is_batch_view = false;
            let original = published
                .displaced
                .as_ref()
                .or(self.verified_world_view.as_ref());
            if published.matches(&view)
                && original.is_some_and(|old| {
                    PublishedRecoveryProjection::same_publication_inputs(old, &view)
                })
            {
                published.displaced = None;
            } else if published.displaced.is_none()
                && self
                    .verified_world_view
                    .as_ref()
                    .is_some_and(|old| published.matches(old))
            {
                published.displaced = self.verified_world_view.take();
            }
        }
        self.verified_world_view = Some(view);
    }

    /// Only an authenticated service read may rebind an ordinary publication.
    /// This is not a new batch: never replay actions, events or dispositions.
    fn verified_rebound_reader(
        &self,
        published: &PublishedRecoveryProjection,
        next: &VerifiedWorldView,
        height: u64,
        world: &RuntimeWorld,
    ) -> Result<Option<ReadAuthorityId>, ViewerRuntimeLiveServerError> {
        let previous = published
            .displaced
            .as_ref()
            .or(self.verified_world_view.as_ref());
        let Some(previous) = previous.filter(|old| published.matches(old)) else {
            return Ok(None);
        };
        if previous.formal_commit().is_some()
            || next.formal_commit().is_some()
            || !self.service_view_matches_config(next)
            || previous.evidence_policy() != next.evidence_policy()
            || previous.execution_evidence_scope().is_some()
            || !published.same_cut(next)
            || next.version().commit.position != height
            || next.projection().state.time != next.logical_tick()
            || !PublishedRecoveryProjection::same_publication_inputs(previous, next)
        {
            return Ok(None);
        }
        // Even empty worlds must match the complete local installation.
        {
            let snapshot = world.snapshot();
            if !published.local.matches_runtime(&snapshot)
                || compute_runtime_snapshot_hash(&snapshot)? != published.installed_snapshot_hash
            {
                return Ok(None);
            }
        }
        if compute_runtime_snapshot_hash(&self.world.snapshot())?
            != published.installed_snapshot_hash
        {
            return Ok(None);
        }
        Ok(self
            .config
            .world_service
            .as_ref()
            .and_then(|config| config.read_authority().ok()))
    }

    /// Recheck against the actual installed batch, since a worker's baseline
    /// may have been displaced while the service read was in flight.
    pub(super) fn can_reuse_service_refresh(
        &self,
        prepared: &PreparedChainLinkedRuntimeUpdate,
    ) -> Result<bool, ViewerRuntimeLiveServerError> {
        if prepared.world.is_some()
            || self.hosted_local_mock_test_lane_active
            || !self.pending_world_service_gameplay.is_empty()
            || !prepared.intent_results.is_empty()
            || !prepared.service_events.is_empty()
        {
            return Ok(false);
        }
        let (Some(current), Some(published)) = (
            &self.verified_world_view,
            &self.published_recovery_projection,
        ) else {
            return Ok(false);
        };
        let next = &prepared.verified_view;
        if !published.working_is_batch_view
            || prepared.committed_height != self.last_chain_committed_height
            || next.version().commit.position != prepared.committed_height
            || !published.matches(current)
            || !published.matches(next)
            || !self.service_view_matches_config(next)
            || current.evidence_policy() != ReadEvidencePolicy::Ordinary
            || current.execution_evidence_scope().is_some()
            || (next.formal_commit().is_some() && !next.certifies_successor_of(current))
            || next.projection().state.time != next.logical_tick()
            || !PublishedRecoveryProjection::same_publication_inputs(current, next)
        {
            return Ok(false);
        }
        Ok(compute_runtime_snapshot_hash(&self.world.snapshot())?
            == published.installed_snapshot_hash)
    }

    pub(super) fn apply_chain_linked_runtime_update(
        &mut self,
        prepared: PreparedChainLinkedRuntimeUpdate,
        session: &mut RuntimeLiveSession,
    ) -> Result<ChainLinkedRuntimeDispatch, ViewerRuntimeLiveServerError> {
        // A formal pin may rotate while a worker is reading. A stale result
        // must not enter the slow path or replace even the working cache.
        let formal = self
            .config
            .world_service
            .as_ref()
            .is_some_and(|config| config.formal_read_trust.is_some());
        if (formal || prepared.verified_view.formal_commit().is_some())
            && !self.service_view_matches_config(&prepared.verified_view)
        {
            return Ok(ChainLinkedRuntimeDispatch {
                advanced: false,
                responses: Vec::new(),
                player_snapshot_at: None,
            });
        }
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
                    player_snapshot_at: None,
                });
            }
        }
        if self.can_reuse_service_refresh(&prepared)? {
            self.llm_sidecar
                .clear_stale_local_test_bindings_for_world(&self.world);
            self.verified_world_view = Some(prepared.verified_view);
            return Ok(ChainLinkedRuntimeDispatch {
                advanced: false,
                responses: Vec::new(),
                player_snapshot_at: None,
            });
        }
        let deferred = prepared.world.is_none();
        let world = prepared
            .world
            .unwrap_or_else(|| materialize(&prepared.verified_view));
        if self.hosted_local_mock_test_lane_active && world.state().agents.is_empty() {
            return Err(ViewerRuntimeLiveServerError::Init(
                "Hosted local-mock authoritative chain world requires a Runtime-seeded Agent"
                    .to_string(),
            ));
        }
        if prepared.committed_height == self.last_chain_committed_height
            && let Some(published) = self.published_recovery_projection.as_ref()
            && !published.same_reader(&prepared.verified_view)
        {
            if let Some(reader) = self.verified_rebound_reader(
                published,
                &prepared.verified_view,
                prepared.committed_height,
                &world,
            )? && let Some(published) = self.published_recovery_projection.as_mut()
            {
                published.reader = Some(reader);
                published.displaced = None;
                published.working_is_batch_view = false;
                self.verified_world_view = Some(prepared.verified_view);
            }
            return Ok(ChainLinkedRuntimeDispatch {
                advanced: false,
                responses: Vec::new(),
                player_snapshot_at: None,
            });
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
                player_snapshot_at: None,
            });
        }

        let candidate = RecoveryCandidate::capture(&world)?;
        let unchanged = if prepared.committed_height == self.last_chain_committed_height {
            // An empty observation cannot replace a playable installation.
            // A proved repeat of the installed empty world can repair drift.
            let restores_batch = deferred
                && self
                    .published_recovery_projection
                    .as_ref()
                    .is_some_and(|published| {
                        published.working_is_batch_view
                            && published.matches(&prepared.verified_view)
                            && published.installed_snapshot_hash == candidate.state_root
                    });
            (!chain_linked_runtime_has_playable_state(&world) && !restores_batch)
                || candidate.state_root == compute_runtime_snapshot_hash(&self.world.snapshot())?
        } else {
            false
        };
        self.llm_sidecar
            .clear_stale_local_test_bindings_for_world(&world);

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
                player_snapshot_at: None,
            });
        }

        if prepared.committed_height == 0 && !chain_linked_runtime_has_playable_state(&world) {
            return Ok(ChainLinkedRuntimeDispatch {
                advanced: false,
                responses: Vec::new(),
                player_snapshot_at: None,
            });
        }

        let state_root = self.install_recovery_candidate(prepared.verified_view, candidate);
        let runtime_events = prepared.service_events;
        self.world = world;
        self.last_chain_committed_height = prepared.committed_height;
        // Observing a committed world is not a player-attributable action.
        self.update_gameplay_feedback_from_runtime_events(&runtime_events);

        let mapped_events: Vec<_> = runtime_events
            .iter()
            .map(|runtime_event| {
                map_runtime_event(
                    runtime_event,
                    &self.snapshot_config,
                    self.seed_model.as_deref(),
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
        let pending_batch =
            self.register_authoritative_batch_with_root(mapped_events.as_slice(), state_root)?;
        if let Some(published) = &mut self.published_recovery_projection {
            published.working_is_batch_view = true;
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

        let mut player_snapshot_at = None;
        if session.explicitly_subscribed_to(ViewerStream::Snapshot) {
            if self.player_snapshot_selected(session) {
                player_snapshot_at = Some(responses.len());
            } else {
                let snapshot = self.compat_snapshot_for_session(session);
                responses.push(ViewerResponse::Snapshot { snapshot });
            }
        }

        if let Some(response) = runtime_metrics(self, session) {
            responses.push(response);
        }

        Ok(ChainLinkedRuntimeDispatch {
            advanced: true,
            responses,
            player_snapshot_at,
        })
    }
}

fn chain_linked_runtime_has_playable_state(world: &RuntimeWorld) -> bool {
    let state = world.state();
    !state.agents.is_empty() || !state.resources.is_empty() || !state.factories.is_empty()
}
