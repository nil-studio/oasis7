use super::authoritative::compute_runtime_snapshot_hash;
use super::chain_link::PublishedRecoveryProjection;
use super::recovery_receipt::recovery_error;
use super::session_policy::RuntimeRecoveryCursor;
use super::*;
use crate::world_service::verified_view::VerifiedWorldView;
use oasis7_simulator::WorldEventKind;

pub(super) struct RuntimeSessionMutationSnapshot {
    session_policy: RuntimeSessionPolicy,
    session_revoke_metadata: BTreeMap<(String, String), RuntimeSessionRevokeMetadata>,
    agent_player_bindings: BTreeMap<String, String>,
    player_agent_bindings: BTreeMap<String, String>,
    agent_public_key_bindings: BTreeMap<String, String>,
    player_auth_last_nonce: BTreeMap<String, u64>,
    player_chat_intent_acks:
        BTreeMap<(String, String, u64), super::control_plane::RuntimeChatIntentAckRecord>,
    binding_epoch_by_agent: BTreeMap<String, u64>,
    pending_virtual_events: VecDeque<WorldEvent>,
}

fn verified_view_recovery_cursor(view: &VerifiedWorldView) -> RuntimeRecoveryCursor {
    RuntimeRecoveryCursor {
        snapshot_hash: view.version().commit.state_root_ref.clone(),
        snapshot_height: view.version().commit.position,
        log_cursor: view.continuation().sequence,
        stable_batch_id: None,
    }
}

impl ViewerRuntimeLiveServer {
    pub(super) fn plan_player_session_agent_binding(
        &mut self,
        agent_id: &str,
        player_id: &str,
        public_key: Option<&str>,
        allow_player_rebind: bool,
    ) -> Result<RuntimePlayerBindingPlan, String> {
        if allow_player_rebind {
            if !self.world.state().agents.contains_key(agent_id) {
                return Err(format!("agent not found: {agent_id}"));
            }
        } else {
            control_plane::ensure_agent_player_binding_target_runtime(
                &self.world,
                &self.llm_sidecar,
                agent_id,
                player_id,
                public_key,
            )
            .map_err(|err| err.message)?;
        }
        self.llm_sidecar.plan_agent_player_binding(
            agent_id,
            player_id,
            public_key,
            allow_player_rebind,
        )
    }

    pub(super) fn restore_persisted_session_side_effects(
        llm_sidecar: &mut RuntimeLlmSidecar,
        persisted: &super::recovery_receipt::RuntimePersistedSessionSideEffects,
    ) {
        llm_sidecar.agent_player_bindings = persisted.agent_player_bindings.clone();
        llm_sidecar.player_agent_bindings = persisted.player_agent_bindings.clone();
        llm_sidecar.agent_public_key_bindings = persisted.agent_public_key_bindings.clone();
        llm_sidecar.player_auth_last_nonce = persisted.player_auth_last_nonce.clone();
        llm_sidecar.player_chat_intent_acks = persisted
            .player_chat_intent_acks
            .iter()
            .map(|entry| {
                (
                    (
                        entry.player_id.clone(),
                        entry.agent_id.clone(),
                        entry.intent_seq,
                    ),
                    entry.record.clone(),
                )
            })
            .collect();
    }

    pub(super) fn persisted_session_side_effects(
        &self,
    ) -> super::recovery_receipt::RuntimePersistedSessionSideEffects {
        super::recovery_receipt::RuntimePersistedSessionSideEffects {
            agent_player_bindings: self.llm_sidecar.agent_player_bindings.clone(),
            player_agent_bindings: self.llm_sidecar.player_agent_bindings.clone(),
            agent_public_key_bindings: self.llm_sidecar.agent_public_key_bindings.clone(),
            player_auth_last_nonce: self.llm_sidecar.player_auth_last_nonce.clone(),
            player_chat_intent_acks: self
                .llm_sidecar
                .player_chat_intent_acks
                .iter()
                .map(|((player_id, agent_id, intent_seq), record)| {
                    super::recovery_receipt::RuntimePersistedChatIntentAck {
                        player_id: player_id.clone(),
                        agent_id: agent_id.clone(),
                        intent_seq: *intent_seq,
                        record: record.clone(),
                    }
                })
                .collect(),
            pending_virtual_events: self.pending_virtual_events.clone(),
        }
    }

    pub(super) fn session_mutation_snapshot(&self) -> RuntimeSessionMutationSnapshot {
        RuntimeSessionMutationSnapshot {
            session_policy: self.session_policy.clone(),
            session_revoke_metadata: self.session_revoke_metadata.clone(),
            agent_player_bindings: self.llm_sidecar.agent_player_bindings.clone(),
            player_agent_bindings: self.llm_sidecar.player_agent_bindings.clone(),
            agent_public_key_bindings: self.llm_sidecar.agent_public_key_bindings.clone(),
            player_auth_last_nonce: self.llm_sidecar.player_auth_last_nonce.clone(),
            player_chat_intent_acks: self.llm_sidecar.player_chat_intent_acks.clone(),
            binding_epoch_by_agent: self.prompt_control_authority.binding_epoch_by_agent.clone(),
            pending_virtual_events: self.pending_virtual_events.clone(),
        }
    }

    pub(super) fn restore_session_mutation_snapshot(
        &mut self,
        snapshot: RuntimeSessionMutationSnapshot,
    ) {
        self.session_policy = snapshot.session_policy;
        self.session_revoke_metadata = snapshot.session_revoke_metadata;
        self.llm_sidecar.agent_player_bindings = snapshot.agent_player_bindings;
        self.llm_sidecar.player_agent_bindings = snapshot.player_agent_bindings;
        self.llm_sidecar.agent_public_key_bindings = snapshot.agent_public_key_bindings;
        self.llm_sidecar.player_auth_last_nonce = snapshot.player_auth_last_nonce;
        self.llm_sidecar.player_chat_intent_acks = snapshot.player_chat_intent_acks;
        self.prompt_control_authority.binding_epoch_by_agent = snapshot.binding_epoch_by_agent;
        self.pending_virtual_events = snapshot.pending_virtual_events;
    }

    pub(super) fn offline_recovery_cursor(
        &self,
    ) -> Result<RuntimeRecoveryCursor, ViewerRuntimeLiveServerError> {
        let snapshot_hash = compute_runtime_snapshot_hash(&self.world.snapshot())?;
        Ok(RuntimeRecoveryCursor {
            snapshot_hash,
            snapshot_height: self.world.state().time,
            log_cursor: latest_runtime_event_seq(&self.world),
            stable_batch_id: self
                .stable_checkpoints
                .back()
                .map(|entry| entry.batch_id.clone()),
        })
    }

    #[expect(
        clippy::result_large_err,
        reason = "Recovery protocol errors preserve the stable typed error envelope"
    )]
    pub(super) fn session_recovery_point(
        &self,
        player_id: &str,
        session_pubkey: Option<&str>,
    ) -> Result<(RuntimeRecoveryCursor, u64), AuthoritativeRecoveryError> {
        if self.config.uses_world_service() {
            let view = self.published_verified_service_view().ok_or_else(|| {
                recovery_error(
                    "canonical_owner_not_ready",
                    "published verified canonical binding source unavailable",
                    None,
                    Some(player_id.to_owned()),
                    session_pubkey.map(ToOwned::to_owned),
                )
            })?;
            return Ok((verified_view_recovery_cursor(view), view.logical_tick()));
        }
        self.offline_recovery_cursor()
            .map(|cursor| (cursor, self.world.state().time))
            .map_err(|error| {
                recovery_error(
                    "cursor_compute_failed",
                    format!("{error:?}"),
                    None,
                    Some(player_id.to_owned()),
                    session_pubkey.map(ToOwned::to_owned),
                )
            })
    }

    /// The still-published source can attest an anonymous snapshot even when
    /// a newer read is waiting to be published. It cannot authorize sessions.
    pub(super) fn displaced_snapshot_recovery_view(
        &self,
    ) -> Option<&crate::world_service::verified_view::VerifiedWorldView> {
        let working = self.configured_verified_service_view()?;
        let published = self.published_recovery_projection.as_ref()?;
        let view = &published.view;
        if !published.matches(view)
            || !self.service_view_matches_config(view)
            || view.version().commit.position != self.last_chain_committed_height
            || working.version().commit.position <= view.version().commit.position
        {
            return None;
        }
        let previous = view.continuation();
        let next = working.continuation();
        let continues = if view.formal_commit().is_some() || working.formal_commit().is_some() {
            next.stream_id == previous.stream_id
                && next.scope_id == previous.scope_id
                && next.era == previous.era
                && next.sequence >= previous.sequence
                && working.certifies_successor_of(view)
        } else {
            next.validate_continuation(previous).is_ok()
        };
        continues.then_some(view)
    }

    fn snapshot_publication(
        &self,
        allow_displaced: bool,
    ) -> Option<(&VerifiedWorldView, &PublishedRecoveryProjection)> {
        let published = self.published_recovery_projection.as_ref()?;
        let view = self.published_verified_service_view().or_else(|| {
            if allow_displaced {
                self.displaced_snapshot_recovery_view()
            } else {
                None
            }
        })?;
        Some((view, published))
    }

    /// Select state and recovery metadata as a unit. Normalize only the
    /// two node bindings hydrated locally by the mirror constructor.
    pub(super) fn published_snapshot_view(
        &self,
        snapshot: &mut RuntimeSnapshot,
        anonymous: bool,
    ) -> Option<&VerifiedWorldView> {
        let (view, publication) = self.snapshot_publication(anonymous)?;
        if !publication.accepts_runtime(snapshot) {
            return None;
        }
        let state = &view.projection().state;
        if state.time != view.logical_tick() || snapshot.state.time != view.logical_tick() {
            return None;
        }
        // The compatibility fallback must keep a single source even when a
        // non-spatial field diverges at the same logical tick.
        let mirror = &mut snapshot.state;
        let identities = std::mem::replace(
            &mut mirror.node_identity_bindings,
            state.node_identity_bindings.clone(),
        );
        let accounts = std::mem::replace(
            &mut mirror.node_main_token_account_bindings,
            state.node_main_token_account_bindings.clone(),
        );
        if mirror != state {
            mirror.node_identity_bindings = identities;
            mirror.node_main_token_account_bindings = accounts;
            return None;
        }
        Some(view)
    }

    /// Negotiated player frames carry no execution archive. Only the current
    /// authenticated publication can supply a player recovery cursor.
    pub(super) fn initial_player_recovery(
        &self,
        runtime: &RuntimeSnapshot,
    ) -> Result<Option<(RuntimeRecoveryCursor, u64)>, ViewerRuntimeLiveServerError> {
        let Some((view, publication)) = self.snapshot_publication(false) else {
            return Ok(None);
        };
        if runtime.state.time != view.logical_tick()
            || runtime.state != view.projection().state
            || !publication.accepts_runtime(runtime)
        {
            return Ok(None);
        }
        Ok(Some((
            verified_view_recovery_cursor(view),
            view.logical_tick(),
        )))
    }

    pub(super) fn initial_snapshot_recovery(
        &self,
        snapshot: Option<&WorldSnapshot>,
    ) -> Result<Option<(RuntimeRecoveryCursor, u64)>, ViewerRuntimeLiveServerError> {
        if !self.config.uses_world_service() {
            return Ok(Some((
                self.offline_recovery_cursor()?,
                self.world.state().time,
            )));
        }
        let Some((view, publication)) = self.snapshot_publication(snapshot.is_some()) else {
            return Ok(None);
        };
        // Check the final wire state independently of model construction.
        // No normalization here: even mismatched node bindings must fail.
        if let Some(snapshot) = snapshot {
            let Some(runtime) = snapshot.runtime_snapshot.as_ref() else {
                return Ok(None);
            };
            if snapshot.time != view.logical_tick()
                || snapshot.journal_len != runtime.journal_len
                || snapshot.next_event_id != runtime.last_event_id.saturating_add(1).max(1)
                || snapshot.next_action_id != runtime.next_action_id.max(1)
                || snapshot.chain_resource_manifest != runtime.chain_resource_manifest
                || match &runtime.latest_chain_resource_delta {
                    Some(delta) => delta != &snapshot.latest_chain_resource_delta,
                    None => snapshot.latest_chain_resource_delta != Default::default(),
                }
            {
                return Ok(None);
            }
            if self.published_verified_service_view().is_some() {
                return self.initial_player_recovery(runtime);
            }
            // Only anonymous legacy frames can use the displaced publication.
            if runtime.state.time != view.logical_tick()
                || runtime.state != view.projection().state
                || !publication.accepts_runtime(runtime)
            {
                return Ok(None);
            }
        }
        Ok(Some((
            verified_view_recovery_cursor(view),
            view.logical_tick(),
        )))
    }

    pub(super) fn clear_player_auth_runtime_state(&mut self, player_id: &str) {
        self.llm_sidecar
            .player_auth_last_nonce
            .remove(player_id.trim());
        self.llm_sidecar
            .clear_chat_intent_acks_for_player(player_id.trim());
    }

    pub(super) fn apply_session_revoke_binding(&mut self, player_id: &str, _revoked_pubkey: &str) {
        if let Some(event) = self.llm_sidecar.clear_player_binding(player_id) {
            if let WorldEventKind::AgentPlayerUnbound { agent_id, .. } = &event {
                self.prompt_control_authority
                    .advance_binding_epoch(agent_id.as_str());
            }
            self.enqueue_virtual_event(event);
        }
    }

    pub(super) fn apply_session_rotate_binding(
        &mut self,
        player_id: &str,
        old_pubkey: &str,
        new_pubkey: &str,
    ) {
        let affected_agents = self
            .llm_sidecar
            .agent_player_bindings
            .iter()
            .filter(|(_, bound_player)| *bound_player == player_id)
            .map(|(agent_id, _)| agent_id.clone())
            .collect::<Vec<_>>();
        for agent_id in affected_agents {
            let should_replace = self
                .llm_sidecar
                .agent_public_key_bindings
                .get(agent_id.as_str())
                .is_none_or(|bound| bound == old_pubkey);
            if should_replace {
                self.llm_sidecar
                    .agent_public_key_bindings
                    .insert(agent_id.clone(), new_pubkey.to_string());
                self.prompt_control_authority
                    .advance_binding_epoch(agent_id.as_str());
            }
        }
    }

    pub(super) fn record_session_revoke_metadata(
        &mut self,
        player_id: &str,
        session_pubkey: &str,
        metadata: RuntimeSessionRevokeMetadata,
    ) {
        self.session_revoke_metadata.insert(
            session_revoke_metadata_key(player_id, session_pubkey),
            metadata,
        );
    }

    #[cfg(test)]
    pub(super) fn bind_player_session_agent(
        &mut self,
        agent_id: &str,
        player_id: &str,
        public_key: Option<&str>,
        allow_player_rebind: bool,
    ) -> Result<(), String> {
        if allow_player_rebind {
            if !self.world.state().agents.contains_key(agent_id) {
                return Err(format!("agent not found: {agent_id}"));
            }
        } else {
            control_plane::ensure_agent_player_binding_target_runtime(
                &self.world,
                &self.llm_sidecar,
                agent_id,
                player_id,
                public_key,
            )
            .map_err(|err| err.message)?;
        }
        for event in self.llm_sidecar.bind_agent_player(
            agent_id,
            player_id,
            public_key,
            allow_player_rebind,
        )? {
            self.enqueue_virtual_event(event);
        }
        Ok(())
    }
}
