#[path = "chain_link_snapshot_prime.rs"]
mod snapshot_prime;
use super::authoritative::compute_runtime_snapshot_hash;
pub(super) use super::world_service_link::PreparedWorldServiceSubmission;
use super::*;
use crate::runtime::WorldEvent as RuntimeWorldEvent;
use crate::world_service::verified_view::{ReadEvidencePolicy, VerifiedWorldView};
use oasis7_game_client_formal::remote_world_service::ReadAuthorityId;

pub(super) struct PreparedChainLinkedRuntimeUpdate {
    // A hint from the read worker, never authorization to reuse an installation.
    pub(super) repeated_read: bool,
    pub(super) verified_view: VerifiedWorldView,
    pub(super) service_events: Vec<RuntimeWorldEvent>,
    pub(super) intent_results:
        Vec<oasis7_client_api::world_service::IntentResponse<serde_json::Value>>,
    pub(super) participant_admission_active: Option<bool>,
}

impl PreparedChainLinkedRuntimeUpdate {
    pub(super) fn service_read(
        reader: Option<ReadAuthorityId>,
        previous: Option<&VerifiedWorldView>,
        verified_view: VerifiedWorldView,
        service_events: Vec<RuntimeWorldEvent>,
        intent_results: Vec<oasis7_client_api::world_service::IntentResponse<serde_json::Value>>,
    ) -> Self {
        let repeated_read = service_events.is_empty()
            && intent_results.is_empty()
            && previous.zip(reader.as_ref()).is_some_and(|(old, reader)| {
                old.belongs_to(reader)
                    && verified_view.belongs_to(reader)
                    && PublishedRecoveryProjection::same_cut(old, &verified_view)
                    && PublishedRecoveryProjection::same_publication_inputs(old, &verified_view)
            });
        Self {
            repeated_read,
            verified_view,
            service_events,
            intent_results,
            participant_admission_active: None,
        }
    }

    pub(super) fn with_participant_admission_active(mut self, active: Option<bool>) -> Self {
        self.participant_admission_active = active;
        self
    }
}

#[derive(Default)]
pub(super) struct ChainLinkedRuntimeDispatch {
    pub(super) advanced: bool,
    pub(super) responses: Vec<ViewerResponse>,
    /// The presentation frame occupies the original slot after events and before metrics.
    pub(super) player_snapshot_at: Option<usize>,
}

// A read can race with a local mutation even when it repeats the published
// cursor. A drifted installation carries its root only for this synchronous
// refresh, never across another mutable access to the execution world.
enum ServiceRefresh {
    Unchanged,
    Drift(String),
    Other,
}

// The installation is still required by legacy execution consumers. Its
// compatibility counters may veto a wire snapshot, never supply its cursor.
struct RecoveryCandidate {
    wire_guard: blake3::Hash,
    state_root: String,
}

impl RecoveryCandidate {
    fn capture(world: &RuntimeWorld) -> Result<Self, ViewerRuntimeLiveServerError> {
        let snapshot = world.snapshot();
        Ok(Self {
            state_root: compute_runtime_snapshot_hash(&snapshot)?,
            wire_guard: wire_guard(&snapshot)
                .map_err(|e| ViewerRuntimeLiveServerError::Serde(e.to_string()))?,
        })
    }
}

// Do not retain a second manifest, delta and journal metadata record. Bind
// all compatibility fields including the two allocator eras. This is only a
// drift check, distinct from the service signature and the formal state root.
fn wire_guard(snapshot: &RuntimeSnapshot) -> Result<blake3::Hash, serde_json::Error> {
    let mut hasher = blake3::Hasher::new();
    serde_json::to_writer(
        &mut hasher,
        &(
            snapshot.journal_len,
            &snapshot.journal_commitment,
            snapshot.last_event_id,
            snapshot.event_id_era,
            snapshot.next_action_id,
            snapshot.action_id_era,
            &snapshot.chain_resource_manifest,
            &snapshot.latest_chain_resource_delta,
        ),
    )?;
    Ok(hasher.finalize())
}

pub(super) struct PublishedRecoveryProjection {
    reader: Option<ReadAuthorityId>,
    // A cheap shared reference to the actual authenticated response. A
    // provider readback must never replace this proof or its scoped history.
    pub(super) view: VerifiedWorldView,
    wire_guard: blake3::Hash,
    installed_snapshot_hash: String,
    working_is_batch_view: bool,
    // A publication has at most one agent audience. Never carry this
    // acknowledgement into another reader, stream, era or publication.
    pub(super) visible_owner_ack: Option<u64>,
}

impl PublishedRecoveryProjection {
    pub(super) fn accepts_runtime(&self, snapshot: &RuntimeSnapshot) -> bool {
        wire_guard(snapshot).is_ok_and(|guard| guard == self.wire_guard)
    }

    fn same_reader(&self, view: &VerifiedWorldView) -> bool {
        self.reader
            .as_ref()
            .is_some_and(|reader| view.belongs_to(reader))
    }

    pub(super) fn matches(&self, view: &VerifiedWorldView) -> bool {
        self.same_reader(view)
            && Self::same_cut(&self.view, view)
            && Self::same_publication_inputs(&self.view, view)
    }

    fn same_publication_inputs(old: &VerifiedWorldView, next: &VerifiedWorldView) -> bool {
        let old = old.projection();
        let next = next.projection();
        std::ptr::eq(old, next)
            || (old.canonical_agent_owner == next.canonical_agent_owner
                && old.canonical_agent_chat == next.canonical_agent_chat
                && old.game_task_control == next.game_task_control
                && old.world_rule_status == next.world_rule_status
                && old.formal_commit_header == next.formal_commit_header
                && old.runtime_binding == next.runtime_binding
                && old.events == next.events
                && old.state == next.state)
    }

    fn same_cut(old: &VerifiedWorldView, next: &VerifiedWorldView) -> bool {
        old.version() == next.version()
            && old.continuation() == next.continuation()
            && old.logical_tick() == next.logical_tick()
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
        let RecoveryCandidate {
            wire_guard,
            state_root,
        } = candidate;
        let reader = self
            .configured_service_reader()
            .filter(|reader| view.belongs_to(reader));
        self.published_recovery_projection = Some(PublishedRecoveryProjection {
            reader,
            wire_guard,
            view: view.clone(),
            installed_snapshot_hash: state_root.clone(),
            working_is_batch_view: false,
            visible_owner_ack: None,
        });
        self.verified_world_view = Some(view);
        state_root
    }

    /// Metrics are shared across sessions. Publish only aggregate counts
    /// from the exact authenticated service cut, never its scoped events.
    pub(super) fn published_metric_counts(&self) -> Option<(u64, usize)> {
        let view = self.published_verified_service_view()?;
        let state = &view.projection().state;
        if state.time != view.logical_tick() {
            return None;
        }
        // The disposable installation can veto drift but cannot supply data.
        let installed = self.world.state();
        if installed.time != view.logical_tick() || installed.agents.len() != state.agents.len() {
            return None;
        }
        Some((view.logical_tick(), state.agents.len()))
    }

    /// A provider observation is a working read, never an installed batch.
    pub(super) fn replace_working_service_view(&mut self, view: VerifiedWorldView) {
        if let Some(published) = &mut self.published_recovery_projection {
            published.working_is_batch_view = false;
        }
        self.verified_world_view = Some(view);
    }

    /// Only an authenticated service read may rebind an ordinary publication.
    /// This is not a new batch: never replay actions, events or dispositions.
    fn verified_rebound_reader(
        &self,
        published: &PublishedRecoveryProjection,
        next: &VerifiedWorldView,
    ) -> Result<Option<ReadAuthorityId>, ViewerRuntimeLiveServerError> {
        let previous = &published.view;
        if !published.matches(previous) {
            return Ok(None);
        }
        if previous.formal_commit().is_some()
            || next.formal_commit().is_some()
            || !self.service_view_matches_config(next)
            || previous.evidence_policy() != next.evidence_policy()
            || previous.execution_evidence_scope().is_some()
            || !PublishedRecoveryProjection::same_cut(previous, next)
            || next.version().commit.position != self.last_chain_committed_height
            || next.projection().state.time != next.logical_tick()
            || !PublishedRecoveryProjection::same_publication_inputs(previous, next)
        {
            return Ok(None);
        }
        // Rebinding cannot introduce an independently constructed candidate.
        // Both the signed inputs and the installed compatibility root must match.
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
    fn inspect_service_refresh(
        &self,
        prepared: &PreparedChainLinkedRuntimeUpdate,
    ) -> Result<ServiceRefresh, ViewerRuntimeLiveServerError> {
        if !prepared.repeated_read
            || self.hosted_local_mock_test_lane_active
            || !self.pending_world_service_gameplay.is_empty()
            || !prepared.intent_results.is_empty()
            || !prepared.service_events.is_empty()
        {
            return Ok(ServiceRefresh::Other);
        }
        let (Some(current), Some(published)) = (
            &self.verified_world_view,
            &self.published_recovery_projection,
        ) else {
            return Ok(ServiceRefresh::Other);
        };
        let next = &prepared.verified_view;
        if !published.working_is_batch_view
            || next.version().commit.position != self.last_chain_committed_height
            || !published.matches(current)
            || !published.matches(next)
            || !self.service_view_matches_config(next)
            || current.evidence_policy() != ReadEvidencePolicy::Ordinary
            || current.execution_evidence_scope().is_some()
            || (next.formal_commit().is_some() && !next.certifies_successor_of(current))
            || next.projection().state.time != next.logical_tick()
            || !PublishedRecoveryProjection::same_publication_inputs(current, next)
        {
            return Ok(ServiceRefresh::Other);
        }
        let root = compute_runtime_snapshot_hash(&self.world.snapshot())?;
        Ok(if root == published.installed_snapshot_hash {
            ServiceRefresh::Unchanged
        } else {
            ServiceRefresh::Drift(root)
        })
    }

    #[cfg(test)]
    pub(super) fn can_reuse_service_refresh(
        &self,
        prepared: &PreparedChainLinkedRuntimeUpdate,
    ) -> Result<bool, ViewerRuntimeLiveServerError> {
        Ok(matches!(
            self.inspect_service_refresh(prepared)?,
            ServiceRefresh::Unchanged
        ))
    }

    pub(super) fn apply_chain_linked_runtime_update(
        &mut self,
        prepared: PreparedChainLinkedRuntimeUpdate,
        session: &mut RuntimeLiveSession,
    ) -> Result<ChainLinkedRuntimeDispatch, ViewerRuntimeLiveServerError> {
        // A formal pin may rotate while a worker is reading. A stale result
        // must not enter the slow path or replace even the working cache.
        if (self.config.uses_world_service() || prepared.verified_view.formal_commit().is_some())
            && !self.service_view_matches_config(&prepared.verified_view)
        {
            return Ok(ChainLinkedRuntimeDispatch::default());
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
                return Ok(ChainLinkedRuntimeDispatch::default());
            }
        }
        let state = &prepared.verified_view.projection().state;
        let checked_root = match self.inspect_service_refresh(&prepared)? {
            ServiceRefresh::Unchanged => {
                if let Some(active) = prepared.participant_admission_active {
                    self.world_service_participant_admission_active = Some(active);
                    self.world_service_participant_policy_commit =
                        Some(prepared.verified_view.version().commit.clone());
                }
                self.llm_sidecar.clear_stale_local_test_bindings(state);
                self.verified_world_view = Some(prepared.verified_view);
                return Ok(ChainLinkedRuntimeDispatch::default());
            }
            ServiceRefresh::Drift(root) => Some(root),
            ServiceRefresh::Other => None,
        };
        let height = prepared.verified_view.version().commit.position;
        if self.hosted_local_mock_test_lane_active && state.agents.is_empty() {
            return Err(ViewerRuntimeLiveServerError::Init(
                "Hosted local-mock authoritative chain world requires a Runtime-seeded Agent"
                    .to_string(),
            ));
        }
        if height == self.last_chain_committed_height
            && let Some(published) = self.published_recovery_projection.as_ref()
            && !published.same_reader(&prepared.verified_view)
        {
            if let Some(reader) =
                self.verified_rebound_reader(published, &prepared.verified_view)?
                && let Some(published) = self.published_recovery_projection.as_mut()
            {
                published.visible_owner_ack = None;
                published.reader = Some(reader);
                published.view = prepared.verified_view.clone();
                published.working_is_batch_view = false;
                self.verified_world_view = Some(prepared.verified_view);
            }
            return Ok(ChainLinkedRuntimeDispatch::default());
        }
        // A cursor cannot name two different snapshots. Check this before
        // reconciling any pending actions or changing the working cache.
        if height < self.last_chain_committed_height
            || state.time != prepared.verified_view.logical_tick()
            || self
                .published_recovery_projection
                .as_ref()
                .is_some_and(|published| {
                    published.view.continuation() == prepared.verified_view.continuation()
                        && (!PublishedRecoveryProjection::same_cut(
                            &published.view,
                            &prepared.verified_view,
                        ) || !PublishedRecoveryProjection::same_publication_inputs(
                            &published.view,
                            &prepared.verified_view,
                        ))
                })
        {
            return Ok(ChainLinkedRuntimeDispatch::default());
        }
        if let Some(active) = prepared.participant_admission_active {
            self.world_service_participant_admission_active = Some(active);
            self.world_service_participant_policy_commit =
                Some(prepared.verified_view.version().commit.clone());
        }

        for result in &prepared.intent_results {
            use oasis7_client_api::world_service::{IntentOutcome, is_valid_intent_rejection_code};
            let disposition = match &result.outcome {
                IntentOutcome::Committed { .. } => Some((
                    "committed",
                    "original signed request has an authenticated canonical disposition",
                    None,
                    "inspect the committed view and receipt for actual effects",
                )),
                IntentOutcome::Rejected {
                    reason,
                    rejection_code,
                } => {
                    let public_reason = rejection_code
                        .as_deref()
                        .filter(|code| is_valid_intent_rejection_code(code))
                        .unwrap_or_else(|| {
                            super::world_service_link::world_service_error_kind_label(reason)
                        })
                        .to_owned();
                    let hint = match public_reason.as_str() {
                        "agent_already_exists" => {
                            "target agent already exists; refresh the world view or enter via canonical participant admission"
                        }
                        "stale_base" => "refresh the world view and retry with the latest state",
                        _ => {
                            "inspect the rejection code and refresh the world view before retrying"
                        }
                    };
                    Some((
                        "rejected",
                        "world service rejected the original signed request",
                        Some(public_reason),
                        hint,
                    ))
                }
                IntentOutcome::Expired => Some((
                    "expired",
                    "world service expired the original signed request before commit",
                    Some("world_service_intent_expired".to_owned()),
                    "refresh the world view and submit a fresh signed request if still needed",
                )),
                _ => None,
            };
            if let Some((stage, effect, reason, hint)) = disposition {
                let (action_id, target_agent_id) = self
                    .pending_world_service_gameplay
                    .iter()
                    .find(|(correlation, _)| correlation == &result.correlation)
                    .map(|(_, payload)| {
                        super::world_service_link::extract_gameplay_payload_context(payload)
                    })
                    .unwrap_or((None, None));
                self.pending_world_service_gameplay
                    .retain(|(correlation, _)| correlation != &result.correlation);
                self.complete_pending_gameplay_feedback(
                    &result.correlation,
                    Self::make_player_gameplay_feedback(
                        action_id.as_deref().unwrap_or("world_service_intent"),
                        stage,
                        effect,
                        None,
                        target_agent_id,
                        reason,
                        Some(hint.into()),
                        0,
                        0,
                    ),
                );
            }
        }
        // Reject stale or empty observations before allocating an execution
        // world. Never accept same-cursor equivocation as a repair.
        let playable =
            !state.agents.is_empty() || !state.resources.is_empty() || !state.factories.is_empty();
        let previous_root = if height == self.last_chain_committed_height {
            let published = self.published_recovery_projection.as_ref();
            let exact = published.filter(|p| p.matches(&prepared.verified_view));
            let repair_empty =
                prepared.repeated_read && exact.is_some_and(|p| p.working_is_batch_view);
            if !playable && !repair_empty {
                return Ok(ChainLinkedRuntimeDispatch::default());
            }
            let root = match checked_root {
                Some(root) => root,
                None => compute_runtime_snapshot_hash(&self.world.snapshot())?,
            };
            if exact.is_some_and(|p| p.installed_snapshot_hash == root) {
                self.llm_sidecar.clear_stale_local_test_bindings(state);
                self.replace_working_service_view(prepared.verified_view);
                return Ok(ChainLinkedRuntimeDispatch::default());
            }
            if height == 0 && !playable {
                return Ok(ChainLinkedRuntimeDispatch::default());
            }
            Some(root)
        } else {
            None
        };
        // A new commit can advance without changing state or logical time.
        // Retain the execution adapter only if its entire snapshot is intact.
        // The new publication still gets its own cursor and authoritative batch.
        let reusable = self
            .published_recovery_projection
            .as_ref()
            .filter(|published| {
                height > self.last_chain_committed_height
                    && published.same_reader(&prepared.verified_view)
                    && &published.view.projection().state == state
                    && !self.hosted_local_mock_test_lane_active
            });
        let candidate = if let Some(published) = reusable
            && compute_runtime_snapshot_hash(&self.world.snapshot())?
                == published.installed_snapshot_hash
        {
            RecoveryCandidate {
                wire_guard: published.wire_guard,
                state_root: published.installed_snapshot_hash.clone(),
            }
        } else {
            let world = crate::world::new_with_state(state.clone());
            let candidate = RecoveryCandidate::capture(&world)?;
            if previous_root.as_ref() == Some(&candidate.state_root) {
                return Ok(ChainLinkedRuntimeDispatch::default());
            }
            self.world = world;
            candidate
        };
        self.llm_sidecar.clear_stale_local_test_bindings(state);
        // Event delivery and batch identity must come from the same verified
        // read. A rehydrated execution archive cannot supply a service binding.
        let commit_tick = prepared.verified_view.logical_tick();
        let binding = prepared.verified_view.projection().runtime_binding.clone();
        let state_root = self.install_recovery_candidate(prepared.verified_view, candidate);
        let runtime_events = prepared.service_events;
        self.last_chain_committed_height = height;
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
                    .notify_action_result_if_needed(runtime_event);
            }
            if matches!(
                &runtime_event.body,
                RuntimeWorldEventBody::Domain(RuntimeDomainEvent::RecipeCompleted { .. })
            ) {
                self.llm_sidecar.notify_recipe_completion_with_binding(
                    runtime_event,
                    mapped_event.clone(),
                    binding.clone(),
                );
            }
        }
        let pending_batch = self.register_authoritative_batch_with_root(
            mapped_events.as_slice(),
            state_root,
            commit_tick,
        )?;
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
