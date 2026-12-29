//! Runtime-local presentation ownership, separate from canonical result storage.
use super::*;
use crate::viewer::VerifiedPlayerAuth;
use oasis7_client_api::world_service::{RequestCorrelation, WorldIdentity};
use std::sync::Weak;

#[path = "gameplay_feedback_runtime.rs"]
mod runtime;

const MAX_SCOPED_GAMEPLAY_FEEDBACK_PLAYERS: usize = 256;
const MAX_PENDING_FEEDBACK_RECIPIENTS: usize = 64;

#[derive(Debug, Default)]
pub(super) struct SessionGameplayFeedback {
    generation: u64,
    owner: Option<GameplayFeedbackOwner>,
    presented_player_id: Option<String>,
    pub(super) feedback: Option<PlayerGameplayRecentFeedback>,
}

#[derive(Debug, Clone)]
struct SessionGameplayFeedbackTarget {
    state: Weak<Mutex<SessionGameplayFeedback>>,
    generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GameplayFeedbackOwner {
    player_id: String,
    public_key: String,
    session_epoch: u64,
    world_id: String,
    service_world: Option<WorldIdentity>,
    branch_id: Option<String>,
    reorg_epoch: u64,
    agent_binding: Option<(String, u64)>,
}

#[derive(Debug, Clone)]
pub(super) struct GameplayFeedbackOrigin {
    request_auth_nonce: u64,
    owner: GameplayFeedbackOwner,
    order: u64,
    runtime_action_id: Option<u64>,
    local_target: Option<SessionGameplayFeedbackTarget>,
    player_scope_authorized: bool,
}

#[derive(Clone)]
pub(super) struct ScopedGameplayFeedback {
    origin: GameplayFeedbackOrigin,
    feedback: PlayerGameplayRecentFeedback,
}

pub(super) struct PendingGameplayFeedback {
    original: GameplayFeedbackOrigin,
    recipients: Vec<SessionGameplayFeedbackTarget>,
}

impl ViewerRuntimeLiveServer {
    fn gameplay_feedback_owner(
        &self,
        player_id: &str,
        public_key: &str,
    ) -> Option<GameplayFeedbackOwner> {
        let session_epoch = self
            .session_policy
            .validate_known_session_key(player_id, public_key)
            .ok()?;
        let commit = self
            .verified_world_view
            .as_ref()
            .map(|view| &view.version().commit);
        let bound_agent = if let Some(config) = &self.config.world_service {
            self.verified_world_view
                .as_ref()
                .filter(|view| view.version().commit.world == config.expected_world)
                .and_then(|view| {
                    crate::world_service::gameplay::resolve_collect_data_collector(
                        &view.projection().state,
                        player_id,
                        public_key,
                    )
                    .ok()
                })
        } else {
            self.llm_sidecar.bound_agent_for_player(player_id)
        };
        Some(GameplayFeedbackOwner {
            player_id: player_id.to_owned(),
            public_key: public_key.to_owned(),
            session_epoch,
            world_id: self.config.world_id.clone(),
            service_world: self
                .config
                .world_service
                .as_ref()
                .map(|config| config.expected_world.clone()),
            branch_id: commit.map(|commit| commit.binding.branch_id.clone()),
            reorg_epoch: commit.map_or(self.reorg_epoch, |commit| commit.binding.reorg_generation),
            agent_binding: bound_agent.map(|agent| {
                (
                    agent.to_owned(),
                    self.prompt_control_authority.binding_epoch(agent),
                )
            }),
        })
    }

    fn gameplay_feedback_owner_is_current(&self, owner: &GameplayFeedbackOwner) -> bool {
        self.gameplay_feedback_owner(&owner.player_id, &owner.public_key)
            .as_ref()
            == Some(owner)
    }

    fn current_local_feedback_owner(
        &self,
        owner: &GameplayFeedbackOwner,
    ) -> Option<GameplayFeedbackOwner> {
        let current = self.gameplay_feedback_owner(&owner.player_id, &owner.public_key)?;
        let mut pinned = owner.clone();
        // A first service request can precede its first committed projection
        // or create its first claim. Pin only previously unknown optional
        // context; known binding/branch, key, epoch and world never migrate.
        if pinned.branch_id.is_none() {
            pinned.branch_id = current.branch_id.clone();
        }
        if pinned.agent_binding.is_none() {
            pinned.agent_binding = current.agent_binding.clone();
        }
        (pinned == current).then_some(current)
    }

    pub(super) fn new_gameplay_feedback_origin(
        &mut self,
        verified: &VerifiedPlayerAuth,
    ) -> Option<GameplayFeedbackOrigin> {
        let owner = self.gameplay_feedback_owner(&verified.player_id, &verified.public_key)?;
        self.next_gameplay_feedback_order = self.next_gameplay_feedback_order.saturating_add(1);
        Some(GameplayFeedbackOrigin {
            request_auth_nonce: verified.nonce,
            owner,
            order: self.next_gameplay_feedback_order,
            runtime_action_id: None,
            local_target: None,
            player_scope_authorized: false,
        })
    }

    pub(super) fn gameplay_request_feedback_origin(
        &mut self,
        request: &ViewerRequest,
    ) -> Option<GameplayFeedbackOrigin> {
        let verified = match request {
            ViewerRequest::GameplayAction { request } => request.auth.as_ref().and_then(|auth| {
                crate::viewer::verify_gameplay_action_auth_proof(request, auth).ok()
            }),
            ViewerRequest::CollectData { command } => {
                let (crate::viewer::CollectDataCommand::Preflight { request }
                | crate::viewer::CollectDataCommand::Submit { request }) = command;
                request.auth.as_ref().and_then(|auth| {
                    crate::viewer::verify_collect_data_auth_proof(command, auth).ok()
                })
            }
            ViewerRequest::AgentChat { request } => request
                .auth
                .as_ref()
                .and_then(|auth| crate::viewer::verify_agent_chat_auth_proof(request, auth).ok()),
            ViewerRequest::PromptControl { command } => match command.as_ref() {
                crate::viewer::PromptControlCommand::Apply { request } => {
                    request.auth.as_ref().and_then(|auth| {
                        crate::viewer::verify_prompt_control_apply_auth_proof(
                            crate::viewer::PromptControlAuthIntent::Apply,
                            request,
                            auth,
                        )
                        .ok()
                    })
                }
                crate::viewer::PromptControlCommand::Rollback { request } => {
                    request.auth.as_ref().and_then(|auth| {
                        crate::viewer::verify_prompt_control_rollback_auth_proof(request, auth).ok()
                    })
                }
                _ => None,
            },
            _ => None,
        }?;
        // A prepared HTTP submission may finish after another connection has
        // changed this player's key/binding. Keep its original admission fence.
        if let Some(prepared) = &self.prepared_world_service_submission
            && let Some(origin) = &prepared.feedback_origin
        {
            return Some(origin.clone());
        }
        self.new_gameplay_feedback_origin(&verified)
    }

    pub(super) fn begin_gameplay_feedback_request(
        &self,
        session: &mut RuntimeLiveSession,
        mut origin: Option<GameplayFeedbackOrigin>,
    ) -> Option<GameplayFeedbackOrigin> {
        if let Ok(mut local) = session.local_gameplay_feedback.lock() {
            local.generation = local.generation.saturating_add(1);
            local.owner = origin.as_ref().map(|origin| origin.owner.clone());
            local.presented_player_id = session.current_player_id.clone();
            local.feedback = None;
            if let Some(origin) = &mut origin {
                origin.local_target = Some(SessionGameplayFeedbackTarget {
                    state: Arc::downgrade(&session.local_gameplay_feedback),
                    generation: local.generation,
                });
            }
        }
        origin
    }

    pub(super) fn current_private_chat_request_owner(&self) -> Option<GameplayFeedbackOwner> {
        self.active_gameplay_feedback_origin
            .as_ref()
            .filter(|origin| {
                self.active_private_chat_authorized
                    && self.gameplay_feedback_owner_is_current(&origin.owner)
            })
            .map(|origin| origin.owner.clone())
    }

    pub(super) fn pin_private_chat_event_owner(
        &mut self,
        event_id: u64,
        owner: GameplayFeedbackOwner,
    ) {
        // An absent owner subscriber must not make the shared private outbox
        // unbounded. Eviction never republishes the private event elsewhere.
        if self.private_chat_event_owners.len() >= MAX_SCOPED_GAMEPLAY_FEEDBACK_PLAYERS
            && let Some((evicted, _)) = self.private_chat_event_owners.pop_first()
        {
            self.pending_virtual_events
                .retain(|event| event.id != evicted);
        }
        self.private_chat_event_owners.insert(event_id, owner);
    }

    pub(super) fn private_chat_owner_is_current(&self, owner: &GameplayFeedbackOwner) -> bool {
        self.config.world_service.is_none() && self.gameplay_feedback_owner_is_current(owner)
    }

    pub(super) fn private_chat_event_allowed(
        &self,
        session: &RuntimeLiveSession,
        event: &WorldEvent,
    ) -> bool {
        let Some(owner) = self.private_chat_event_owners.get(&event.id) else {
            return false;
        };
        let oasis7_simulator::WorldEventKind::AgentSpoke {
            agent_id,
            target_agent_id: None,
            ..
        } = &event.kind
        else {
            return false;
        };
        session.private_chat_owner.as_ref() == Some(owner)
            && session.current_player_id.as_deref() == Some(owner.player_id.as_str())
            && self.private_chat_owner_is_current(owner)
            && control_plane::ensure_agent_player_access_runtime(
                self.world.read_world(),
                &self.llm_sidecar,
                agent_id,
                &owner.player_id,
                Some(&owner.public_key),
            )
            .is_ok()
    }

    pub(super) fn finish_private_chat_request(&mut self, session: &mut RuntimeLiveSession) {
        let owner = self.current_private_chat_request_owner();
        self.active_private_chat_authorized = false;
        if let Some(owner) = owner {
            self.set_gameplay_feedback_session_player(session, owner.player_id.clone());
            session.private_chat_owner = Some(owner);
        }
    }

    /// Only a successfully verified signed registration establishes this
    /// socket's private result-read identity; asserted reconnect IDs do not.
    pub(super) fn bind_verified_gameplay_session(
        &self,
        session: &mut RuntimeLiveSession,
        verified: &VerifiedPlayerAuth,
    ) {
        if let Some(owner) = self.gameplay_feedback_owner(&verified.player_id, &verified.public_key)
        {
            self.set_gameplay_feedback_session_player(session, verified.player_id.clone());
            session.snapshot_owner = Some(owner.clone());
            session.gameplay_feedback_owner = Some(owner);
        }
    }

    pub(super) fn gameplay_feedback_session_matches(
        &self,
        session: &RuntimeLiveSession,
        origin: Option<&GameplayFeedbackOrigin>,
    ) -> bool {
        origin.is_some_and(|origin| {
            session.gameplay_feedback_owner.as_ref() == Some(&origin.owner)
                && session.current_player_id.as_deref() == Some(origin.owner.player_id.as_str())
                && self.gameplay_feedback_owner_is_current(&origin.owner)
        })
    }

    pub(super) fn clear_session_gameplay_feedback(&self, session: &mut RuntimeLiveSession) {
        session.snapshot_owner = None;
        session.owner_read_view = None;
        session.owner_read_context = None;
        session.private_chat_owner = None;
        session.gameplay_feedback_owner = None;
        if let Ok(mut local) = session.local_gameplay_feedback.lock() {
            local.generation = local.generation.saturating_add(1);
            local.owner = None;
            local.presented_player_id = session.current_player_id.clone();
            local.feedback = None;
        }
    }

    pub(super) fn set_gameplay_feedback_session_player(
        &self,
        session: &mut RuntimeLiveSession,
        player_id: String,
    ) {
        if session
            .gameplay_feedback_owner
            .as_ref()
            .is_some_and(|owner| owner.player_id != player_id)
        {
            session.gameplay_feedback_owner = None;
        }
        if session.current_player_id.as_deref() != Some(player_id.as_str()) {
            session.snapshot_owner = None;
            session.owner_read_view = None;
            session.owner_read_context = None;
        }
        session.current_player_id = Some(player_id);
        if let Ok(mut local) = session.local_gameplay_feedback.lock() {
            local.presented_player_id = session.current_player_id.clone();
        }
    }

    // Call only after the request's existing authentication nonce has been
    // consumed. Signature/known-key checks alone do not authorize private reads.
    pub(super) fn authorize_active_gameplay_feedback(&mut self) {
        self.active_gameplay_feedback_authorized = true;
    }

    pub(super) fn finish_gameplay_feedback_request(
        &mut self,
        session: &mut RuntimeLiveSession,
    ) -> Option<GameplayFeedbackOrigin> {
        let mut origin = self.active_gameplay_feedback_origin.take();
        let authorized = std::mem::take(&mut self.active_gameplay_feedback_authorized);
        if let Some(origin) = &mut origin {
            origin.player_scope_authorized =
                authorized && self.gameplay_feedback_owner_is_current(&origin.owner);
        }
        if authorized
            && let Some(origin) = origin
                .as_ref()
                .filter(|origin| self.gameplay_feedback_owner_is_current(&origin.owner))
        {
            self.set_gameplay_feedback_session_player(session, origin.owner.player_id.clone());
            session.gameplay_feedback_owner = Some(origin.owner.clone());
            if let Ok(mut local) = session.local_gameplay_feedback.lock() {
                local.feedback = None;
            }
        }
        origin
    }

    pub(super) fn set_verified_player_gameplay_feedback(
        &mut self,
        verified: &VerifiedPlayerAuth,
        feedback: PlayerGameplayRecentFeedback,
    ) {
        self.set_verified_player_gameplay_feedback_for_action(verified, None, feedback);
    }

    pub(super) fn set_verified_player_gameplay_feedback_for_action(
        &mut self,
        verified: &VerifiedPlayerAuth,
        runtime_action_id: Option<u64>,
        feedback: PlayerGameplayRecentFeedback,
    ) {
        let previous = self.active_gameplay_feedback_origin.clone();
        let origin = previous
            .clone()
            .filter(|origin| {
                origin.owner.player_id == verified.player_id
                    && origin.owner.public_key == verified.public_key
                    && self.gameplay_feedback_owner_is_current(&origin.owner)
            })
            .or_else(|| self.new_gameplay_feedback_origin(verified));
        if let Some(mut origin) = origin {
            origin.runtime_action_id = runtime_action_id;
            if let Some(previous) = previous {
                origin.local_target = previous.local_target;
            }
            if self.active_gameplay_feedback_origin.is_some() {
                self.active_gameplay_feedback_origin = Some(origin.clone());
            }
            self.set_request_gameplay_feedback(origin, feedback);
        }
    }

    pub(super) fn set_request_gameplay_feedback(
        &mut self,
        origin: GameplayFeedbackOrigin,
        feedback: PlayerGameplayRecentFeedback,
    ) {
        if self.config.world_service.is_none() || self.active_gameplay_feedback_authorized {
            self.set_scoped_gameplay_feedback(origin.clone(), feedback.clone());
            // Fresh legacy Prompt/Chat successes emit here after their nonce
            // checks. Their replay paths do not emit or grant historical reads.
            self.set_local_request_gameplay_feedback(&origin, feedback);
        } else {
            // WorldService submit is replayable by original correlation. It
            // cannot upgrade an unauthenticated connection to a private reader.
            self.set_local_request_gameplay_feedback(&origin, feedback);
        }
    }

    fn set_local_request_gameplay_feedback(
        &self,
        origin: &GameplayFeedbackOrigin,
        mut feedback: PlayerGameplayRecentFeedback,
    ) {
        feedback.request_auth_nonce = Some(origin.request_auth_nonce);
        if self.current_local_feedback_owner(&origin.owner).is_none() {
            return;
        }
        if let Some(target) = &origin.local_target
            && let Some(state) = target.state.upgrade()
            && let Ok(mut local) = state.lock()
            && local.generation == target.generation
            && let Some(owner) = local
                .owner
                .as_ref()
                .and_then(|owner| self.current_local_feedback_owner(owner))
        {
            local.owner = Some(owner);
            local.feedback = Some(feedback);
        }
    }

    pub(super) fn set_scoped_gameplay_feedback(
        &mut self,
        origin: GameplayFeedbackOrigin,
        mut feedback: PlayerGameplayRecentFeedback,
    ) {
        feedback.request_auth_nonce = Some(origin.request_auth_nonce);
        if !self.gameplay_feedback_owner_is_current(&origin.owner) {
            return;
        }
        if self
            .scoped_gameplay_feedback
            .get(&origin.owner.player_id)
            .is_some_and(|current| {
                current.origin.owner == origin.owner && current.origin.order > origin.order
            })
        {
            return;
        }
        self.scoped_gameplay_feedback.insert(
            origin.owner.player_id.clone(),
            ScopedGameplayFeedback { origin, feedback },
        );
        self.prune_scoped_gameplay_feedback();
    }

    pub(super) fn prune_scoped_gameplay_feedback(&mut self) {
        let stale: Vec<_> = self
            .scoped_gameplay_feedback
            .iter()
            .filter(|(_, record)| !self.gameplay_feedback_owner_is_current(&record.origin.owner))
            .map(|(player, _)| player.clone())
            .collect();
        for player in stale {
            self.scoped_gameplay_feedback.remove(&player);
        }
        while self.scoped_gameplay_feedback.len() > MAX_SCOPED_GAMEPLAY_FEEDBACK_PLAYERS {
            let oldest = self
                .scoped_gameplay_feedback
                .iter()
                .min_by_key(|(_, record)| record.origin.order)
                .map(|(player, _)| player.clone());
            if let Some(player) = oldest {
                self.scoped_gameplay_feedback.remove(&player);
            }
        }
    }

    pub(super) fn record_session_gameplay_rejection(
        &mut self,
        session: &mut RuntimeLiveSession,
        error: &GameplayActionError,
        origin: Option<GameplayFeedbackOrigin>,
    ) {
        let feedback = Self::gameplay_action_rejection_feedback(error);
        if let Some(origin) = origin {
            if origin.player_scope_authorized {
                self.set_scoped_gameplay_feedback(origin, feedback);
            } else {
                self.set_local_request_gameplay_feedback(&origin, feedback);
            }
            return;
        }
        // This connection may show its own authentication error without
        // writing any player's feedback or replacing a world-wide fault.
        if let Ok(mut local) = session.local_gameplay_feedback.lock() {
            local.feedback = Some(feedback);
        }
    }

    pub(super) fn pending_gameplay_feedback_origin(
        &mut self,
        correlation: &RequestCorrelation,
        origin: Option<GameplayFeedbackOrigin>,
    ) {
        if let Some(mut origin) = origin
            && let Ok(key) = oasis7_world_service::correlation::key_digest(&correlation.key)
        {
            // A retry retains the first correlation fence. A fresh reader may
            // have acquired newer optional context since that first request;
            // in that case only this request's local sink can receive its result.
            origin.player_scope_authorized = self.active_gameplay_feedback_authorized
                && self.gameplay_feedback_owner_is_current(&origin.owner)
                && self
                    .scoped_gameplay_feedback
                    .get(&origin.owner.player_id)
                    .is_some_and(|current| {
                        current.origin.owner == origin.owner && current.origin.order == origin.order
                    });
            let target = origin.local_target.take();
            let record = self
                .pending_gameplay_feedback
                .entry((key, correlation.payload_digest.clone()))
                .or_insert_with(|| PendingGameplayFeedback {
                    original: origin.clone(),
                    recipients: Vec::new(),
                });
            record.original.player_scope_authorized |= origin.player_scope_authorized;
            record.recipients.retain(|existing| {
                let Some(state) = existing.state.upgrade() else {
                    return false;
                };
                let current = state
                    .lock()
                    .ok()
                    .is_some_and(|local| local.generation == existing.generation);
                current
                    && target
                        .as_ref()
                        .is_none_or(|target| !Weak::ptr_eq(&target.state, &existing.state))
            });
            if !origin.player_scope_authorized
                && let Some(target) = target
            {
                if record.recipients.len() == MAX_PENDING_FEEDBACK_RECIPIENTS {
                    record.recipients.remove(0);
                }
                record.recipients.push(target);
            }
        }
    }

    pub(super) fn remember_pending_world_service_gameplay(
        &mut self,
        correlation: RequestCorrelation,
        payload: crate::world_service::WorldServicePayloadV1,
    ) {
        if !self
            .pending_world_service_gameplay
            .iter()
            .any(|(current, _)| current == &correlation)
        {
            self.pending_world_service_gameplay
                .push((correlation, payload));
        }
    }

    pub(super) fn reuse_pending_gameplay_feedback_origin(
        &self,
        correlation: &RequestCorrelation,
        mut candidate: Option<GameplayFeedbackOrigin>,
    ) -> Option<GameplayFeedbackOrigin> {
        if let Ok(key) = oasis7_world_service::correlation::key_digest(&correlation.key)
            && let Some(record) = self
                .pending_gameplay_feedback
                .get(&(key, correlation.payload_digest.clone()))
            && let Some(candidate) = &mut candidate
        {
            // Retrying the same signed request keeps its first ordering and
            // authority fence, while each live connection retains its own sink.
            candidate.owner = record.original.owner.clone();
            candidate.order = record.original.order;
        }
        candidate
    }

    pub(super) fn complete_pending_gameplay_feedback(
        &mut self,
        correlation: &RequestCorrelation,
        feedback: PlayerGameplayRecentFeedback,
    ) {
        let Ok(key) = oasis7_world_service::correlation::key_digest(&correlation.key) else {
            return;
        };
        if let Some(record) = self
            .pending_gameplay_feedback
            .remove(&(key, correlation.payload_digest.clone()))
        {
            if record.original.player_scope_authorized
                && self
                    .scoped_gameplay_feedback
                    .get(&record.original.owner.player_id)
                    .is_some_and(|current| {
                        current.origin.owner == record.original.owner
                            && current.origin.order == record.original.order
                    })
            {
                self.set_scoped_gameplay_feedback(record.original.clone(), feedback.clone());
            }
            for target in record.recipients {
                let mut origin = record.original.clone();
                origin.local_target = Some(target);
                self.set_local_request_gameplay_feedback(&origin, feedback.clone());
            }
        }
        // A missing original owner is not a public/world notification. The
        // canonical result remains available through the existing signed lookup.
    }

    pub(super) fn scoped_feedback_for_player(
        &self,
        player_id: Option<&str>,
    ) -> Option<PlayerGameplayRecentFeedback> {
        let record = self.scoped_gameplay_feedback.get(player_id?)?;
        self.gameplay_feedback_owner_is_current(&record.origin.owner)
            .then(|| record.feedback.clone())
    }

    pub(super) fn compat_snapshot_for_session(
        &mut self,
        session: &mut RuntimeLiveSession,
    ) -> WorldSnapshot {
        let audience = self.snapshot_audience(session);
        let prepared = self.prepare_compat_snapshot(audience);
        self.complete_snapshot(prepared)
    }

    pub(super) fn snapshot_audience<'a>(
        &mut self,
        session: &'a mut RuntimeLiveSession,
    ) -> super::control_blocking::SnapshotAudience<'a> {
        self.prune_scoped_gameplay_feedback();
        if session
            .gameplay_feedback_owner
            .as_ref()
            .is_some_and(|owner| {
                session.current_player_id.as_deref() != Some(owner.player_id.as_str())
                    || !self.gameplay_feedback_owner_is_current(owner)
            })
        {
            session.gameplay_feedback_owner = None;
        }
        let private = session
            .gameplay_feedback_owner
            .as_ref()
            .and_then(|owner| {
                self.scoped_gameplay_feedback
                    .get(&owner.player_id)
                    .filter(|record| record.origin.owner == *owner)
            })
            .map(|record| record.feedback.clone());
        let local = session
            .local_gameplay_feedback
            .lock()
            .ok()
            .and_then(|mut local| {
                let owner = local
                    .owner
                    .as_ref()
                    .and_then(|owner| self.current_local_feedback_owner(owner));
                if local.presented_player_id != session.current_player_id
                    || (local.owner.is_some() && owner.is_none())
                {
                    local.generation = local.generation.saturating_add(1);
                    local.owner = None;
                    local.presented_player_id = session.current_player_id.clone();
                    local.feedback = None;
                } else {
                    local.owner = owner;
                }
                local.feedback.clone()
            });
        let feedback = local.or(private);
        session.last_world_service_snapshot_source = self
            .configured_service_reader()
            .map(|reader| reader.cache_partition_key().to_owned());
        session.last_world_service_snapshot = self
            .verified_world_view
            .as_ref()
            .map(|view| (view.version().clone(), view.continuation().clone()));
        let verified = self.refresh_snapshot_owner(session);
        let local = self.config.world_service.is_none();
        let player = session.current_player_id.as_deref();
        super::control_blocking::SnapshotAudience {
            player: player.filter(|_| local || verified),
            feedback,
            owner_view: session.owner_read_view.as_ref().filter(|_| verified),
            verified,
        }
    }

    fn refresh_snapshot_owner(&self, session: &mut RuntimeLiveSession) -> bool {
        self.invalidate_owner_read_session(session);
        // A signed command may establish request feedback without granting
        // lasting read access. Recheck registration independently at render.
        let player = session.current_player_id.as_deref();
        session.snapshot_owner = session
            .snapshot_owner
            .as_ref()
            .filter(|owner| player == Some(owner.player_id.as_str()))
            .and_then(|owner| self.current_local_feedback_owner(owner));
        (session.snapshot_owner.is_some() || session.owner_read_view.is_some())
            && (self.config.world_service.is_none() || self.canonical_binding_source().is_some())
    }

    // Event-only subscriptions have no player frame to check the audience.
    pub(super) fn can_acknowledge_scope(&self, session: &mut RuntimeLiveSession) -> bool {
        let Some(agent) = self
            .config
            .world_service
            .as_ref()
            .and_then(|config| config.scope_id.strip_prefix("agent:"))
        else {
            return true;
        };
        self.refresh_snapshot_owner(session)
            && session.current_player_id.as_deref().is_some_and(|player| {
                self.session_policy
                    .active_session_public_key(player)
                    .and_then(|key| self.published_canonical_session_agent(player, key))
                    .as_deref()
                    == Some(agent)
            })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "gameplay_feedback_scope_tests.rs"]
mod tests;
