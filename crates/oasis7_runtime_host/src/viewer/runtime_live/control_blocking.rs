use super::*;
use crate::runtime::{AgentIntentV2, WorldEventBody as RuntimeWorldEventBody, WorldState};
use crate::simulator::{ChunkRuntimeConfig, PlayerGameplaySnapshot};
use crate::world_service::verified_view::VerifiedWorldView;

pub(super) struct SnapshotAudience<'a> {
    pub player: Option<&'a str>,
    pub feedback: Option<PlayerGameplayRecentFeedback>,
    pub owner_view: Option<&'a VerifiedWorldView>,
    pub verified: bool,
}

pub(super) struct PreparedCompatSnapshot {
    runtime: RuntimeSnapshot,
    pub gameplay: PlayerGameplaySnapshot,
    pub published: bool,
}

pub(super) struct PlayerPresentation {
    pub gameplay: PlayerGameplaySnapshot,
    pub owner: Option<(String, String)>,
}

fn canonical_player_intent_status(status: &str) -> Option<&'static str> {
    match status.trim() {
        "proposed" => Some("proposed"),
        "submitted" => Some("submitted"),
        "accepted" => Some("accepted"),
        "blocked" => Some("blocked"),
        "completed" => Some("completed"),
        "rejected" => Some("rejected"),
        "expired" => Some("expired"),
        "cancelled" => Some("cancelled"),
        "superseded" => Some("superseded"),
        _ => None,
    }
}

/// Project a runtime receipt only when the runtime has committed the exact
/// receipt event referenced by a completed AgentIntentV2. The player-facing
/// contract never exposes the runtime's opaque string as proof.
fn committed_receipt_tuple(
    intent: &AgentIntentV2,
    journal: &crate::runtime::Journal,
) -> Option<serde_json::Value> {
    if intent.status != "completed" {
        return None;
    }
    let effect_intent_id = intent
        .effect_intent_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let raw_receipt_ref = intent.receipt_ref.as_deref()?.trim();
    let receipt_event_id = raw_receipt_ref
        .strip_prefix("world-event:")
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|event_id| *event_id > 0)?;
    let world_id = intent
        .world_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let reorg_epoch = intent.reorg_epoch?;
    let receipt_event = journal
        .events
        .iter()
        .find(|event| event.id == receipt_event_id && event.id < intent.event_seq)?;
    let RuntimeWorldEventBody::ReceiptAppended(receipt) = &receipt_event.body else {
        return None;
    };
    if receipt.identity_key() != effect_intent_id || receipt.status.trim().is_empty() {
        return None;
    }
    Some(serde_json::json!({
        "intent_id": intent.intent_id,
        "world_id": world_id,
        "reorg_epoch": reorg_epoch,
        "logical_time": intent.logical_time,
        "event_seq": intent.event_seq.to_string(),
        "receipt_id": raw_receipt_ref,
    }))
}

impl ViewerRuntimeLiveServer {
    #[expect(
        clippy::too_many_arguments,
        reason = "Player-facing blocked feedback keeps its stable protocol fields explicit"
    )]
    pub(super) fn tolerate_background_play_gameplay_block(
        &mut self,
        session: &mut RuntimeLiveSession,
        writer: &mut dyn Write,
        action: &str,
        play_step_interval: Duration,
        effect: &str,
        reason: String,
        delta_logical_time: u64,
        delta_event_seq: u64,
    ) -> Result<bool, ViewerRuntimeLiveServerError> {
        let confirmed_runtime_progress = self.world.state().time > self.initial_world_time;
        let is_background_play = action == "play" && session.playing;
        if !is_background_play || !confirmed_runtime_progress {
            return Ok(false);
        }
        session.transient_play_failures = session.transient_play_failures.saturating_add(1);
        if session.transient_play_failures >= BACKGROUND_PLAY_TRANSIENT_FAILURE_BUDGET {
            return Ok(false);
        }
        self.defer_next_auto_play_step_after_completion(
            play_step_interval.max(BACKGROUND_PLAY_TRANSIENT_FAILURE_RETRY_DELAY),
        );
        let hint = Self::llm_gameplay_hint_for_reason(&reason);
        self.set_latest_player_gameplay_feedback(Self::make_player_gameplay_feedback(
            action,
            "blocked",
            effect,
            Some("continue advancing the live world".to_string()),
            None,
            Some(reason),
            Some(hint),
            delta_logical_time,
            delta_event_seq,
        ));
        if session.explicitly_subscribed_to(ViewerStream::Snapshot) {
            self.send_session_snapshot(session, writer, None)?;
        }
        Ok(true)
    }

    pub(super) fn take_virtual_events_for_session(
        &mut self,
        session: &RuntimeLiveSession,
    ) -> Vec<WorldEvent> {
        let pending = std::mem::take(&mut self.pending_virtual_events);
        let mut events = Vec::new();
        for event in pending {
            if matches!(
                event.kind,
                oasis7_simulator::WorldEventKind::AgentSpoke { .. }
            ) {
                let current = self
                    .private_chat_event_owners
                    .get(&event.id)
                    .is_some_and(|owner| self.private_chat_owner_is_current(owner));
                if !current {
                    self.private_chat_event_owners.remove(&event.id);
                    continue;
                }
                if !session.explicitly_subscribed_to(ViewerStream::Events)
                    || !self.private_chat_event_allowed(session, &event)
                {
                    self.pending_virtual_events.push_back(event);
                    continue;
                }
            }
            events.push(event);
        }
        events
    }

    pub(super) fn send_session_event(
        &mut self,
        session: &RuntimeLiveSession,
        writer: &mut dyn Write,
        event: &WorldEvent,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        if matches!(
            event.kind,
            oasis7_simulator::WorldEventKind::AgentSpoke { .. }
        ) {
            if !self.private_chat_event_allowed(session, event) {
                return Ok(());
            }
            // This private DTO is reachable only with immutable signed-request
            // provenance and the current session/owner/binding fences above.
            let event_id = event.id;
            let mut event = event.clone();
            event.runtime_event = None;
            crate::native_viewer_codec::write_response_json(
                writer,
                &ViewerResponse::Event { event },
            )
            .map_err(|error| ViewerRuntimeLiveServerError::Serde(error.to_string()))?;
            writer.write_all(b"\n")?;
            writer.flush()?;
            self.private_chat_event_owners.remove(&event_id);
            Ok(())
        } else {
            send_response(
                writer,
                &ViewerResponse::Event {
                    event: event.clone(),
                },
            )
        }
    }

    pub(super) fn flush_pending_virtual_events(
        &mut self,
        session: &mut RuntimeLiveSession,
        writer: &mut dyn Write,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        if self.pending_virtual_events.is_empty() {
            return Ok(());
        }
        let mapped_events = self.take_virtual_events_for_session(session);
        if mapped_events.is_empty() {
            return Ok(());
        }
        let pending_batch = self.register_authoritative_batch(mapped_events.as_slice())?;
        let batch_finality_updates =
            self.advance_authoritative_batch_finality(self.world.state().time)?;

        if session.explicitly_subscribed_to(ViewerStream::Events) {
            for event in &mapped_events {
                if session.event_allowed(event) {
                    self.send_session_event(session, writer, event)?;
                }
            }
            send_response(
                writer,
                &ViewerResponse::AuthoritativeBatch {
                    batch: pending_batch,
                },
            )?;
            for batch in batch_finality_updates {
                send_response(writer, &ViewerResponse::AuthoritativeBatch { batch })?;
            }
        }

        if session.explicitly_subscribed_to(ViewerStream::Snapshot) {
            self.send_session_snapshot(session, writer, None)?;
        }

        if let Some(response) = runtime_metrics(self, session) {
            send_response(writer, &response)?;
        }

        Ok(())
    }

    pub(super) fn compat_snapshot(&mut self, current_player_id: Option<&str>) -> WorldSnapshot {
        let prepared = self.prepare_snapshot_for_player(current_player_id);
        self.complete_snapshot(prepared)
    }

    pub(super) fn prepare_snapshot_for_player(
        &mut self,
        current_player_id: Option<&str>,
    ) -> PreparedCompatSnapshot {
        self.prune_scoped_gameplay_feedback();
        let feedback = self.scoped_feedback_for_player(current_player_id);
        self.prepare_compat_snapshot(SnapshotAudience {
            player: current_player_id,
            feedback,
            owner_view: None,
            verified: true,
        })
    }

    #[cfg(test)]
    pub(super) fn compat_snapshot_with_feedback(
        &mut self,
        current_player_id: Option<&str>,
        request_feedback: Option<&PlayerGameplayRecentFeedback>,
    ) -> WorldSnapshot {
        let prepared = self.prepare_compat_snapshot(SnapshotAudience {
            player: current_player_id,
            feedback: request_feedback.cloned(),
            owner_view: None,
            verified: true,
        });
        self.complete_snapshot(prepared)
    }

    pub(super) fn prepare_compat_snapshot(
        &mut self,
        audience: SnapshotAudience<'_>,
    ) -> PreparedCompatSnapshot {
        let mut runtime_snapshot = self.world.snapshot();
        super::snapshot_privacy::omit_private_canonical_chat(&mut runtime_snapshot);
        // The shared Agent service executor refreshes provider metadata outside
        // the Viewer mutex. Snapshots only project its cached check state.
        if self.config.world_service.is_none() {
            self.llm_sidecar.refresh_provider_check_snapshot();
        }
        // Only the compatibility wire format carries an execution archive.
        let publication = self.published_snapshot_view(
            &mut runtime_snapshot,
            audience.player.is_none_or(|id| id.trim().is_empty()) && audience.owner_view.is_none(),
        );
        let runtime_state = publication
            .map(|view| &view.projection().state)
            .unwrap_or(&runtime_snapshot.state);
        let PlayerPresentation { gameplay, owner } =
            self.project_player_gameplay(runtime_state, publication, audience);
        if let Some(config) = &self.config.world_service {
            // Never expose a second copy of a private intent via the archive.
            let visible_agent = gameplay
                .primary_intent
                .as_ref()
                .and_then(|intent| intent.agent_id.as_deref())
                .filter(|agent| {
                    owner.as_ref().is_some_and(|(_, id)| id == *agent)
                        && config.scope_id.strip_prefix("agent:") == Some(*agent)
                });
            for (agent, cell) in &mut runtime_snapshot.state.agents {
                if visible_agent != Some(agent.as_str()) {
                    cell.intent = None;
                }
            }
        }
        PreparedCompatSnapshot {
            runtime: runtime_snapshot,
            gameplay,
            published: publication.is_some() && self.published_verified_service_view().is_some(),
        }
    }

    pub(super) fn needs_world_service_participant_policy_refresh(&self) -> bool {
        self.verified_world_view.as_ref().is_none_or(|view| {
            self.world_service_participant_policy_commit.as_ref() != Some(&view.version().commit)
        })
    }

    pub(super) fn canonical_participant_admission_active(&self) -> bool {
        if self.config.uses_world_service() {
            self.world_service_participant_admission_active
                .unwrap_or(false)
        } else {
            self.world
                .local_world()
                .and_then(|world| {
                    world
                        .capability_revocation_state()
                        .participants
                        .policy
                        .as_ref()
                })
                .is_some_and(|policy| policy.enabled && policy.registry_complete)
        }
    }

    pub(super) fn world_service_first_agent_claim_block_reason(
        &self,
        runtime_state: &WorldState,
        target_agent_id: &str,
    ) -> Option<(&'static str, &'static str)> {
        if self.canonical_participant_admission_active() {
            return Some((
                "participant_entry_required",
                "canonical participant admission is active; enter via participant registration instead of legacy claim_first_agent",
            ));
        }
        if runtime_state.agents.contains_key(target_agent_id)
            || runtime_state
                .resolved_agent_owner(target_agent_id)
                .is_some()
        {
            return Some((
                "agent_already_exists",
                "first agent claim target already exists or is already bound in this world",
            ));
        }
        None
    }

    pub(super) fn project_player_gameplay(
        &self,
        runtime_state: &WorldState,
        publication: Option<&VerifiedWorldView>,
        audience: SnapshotAudience<'_>,
    ) -> PlayerPresentation {
        let SnapshotAudience {
            player: current_player_id,
            feedback,
            owner_view,
            verified: verified_reader,
        } = audience;
        let request_feedback = feedback.as_ref();
        let gameplay_gate = if self.llm_sidecar.is_llm_mode() {
            None
        } else {
            Some("gameplay requires runtime live server running with --llm".to_string())
        };
        let snapshot_player_id = current_player_id
            .map(str::trim)
            .filter(|player_id| !player_id.is_empty());
        let canonical_chat = owner_view
            .and_then(|view| view.projection().canonical_agent_chat.as_ref())
            .or_else(|| {
                self.verified_world_view
                    .as_ref()
                    .and_then(|view| view.projection().canonical_agent_chat.as_ref())
            })
            .filter(|chat| {
                snapshot_player_id == Some(chat.player_id.as_str())
                    && self
                        .session_policy
                        .validate_known_session_key(&chat.player_id, &chat.public_key)
                        .is_ok()
            });
        let canonical_binding = if self.config.world_service.is_some() {
            snapshot_player_id.and_then(|player| {
                let key = self.session_policy.active_session_public_key(player)?;
                self.session_policy
                    .validate_known_session_key(player, key)
                    .ok()?;
                self.canonical_session_agent(player, key)
            })
        } else {
            None
        };
        let snapshot_bound_agent_id = if self.chain_link_enabled() {
            canonical_chat
                .map(|chat| chat.agent_id.as_str())
                .or(canonical_binding.as_deref())
        } else {
            snapshot_player_id
                .and_then(|player_id| self.llm_sidecar.bound_agent_for_player(player_id))
        };
        let epoch_length_ticks = self
            .world
            .local_world()
            .map(|world| world.governance_execution_policy().epoch_length_ticks)
            .unwrap_or_else(|| {
                crate::runtime::GovernanceExecutionPolicy::default().epoch_length_ticks
            });
        let primary_agent_claim = snapshot_bound_agent_id.and_then(|agent_id| {
            build_player_agent_claim_snapshot(runtime_state, agent_id, epoch_length_ticks)
        });
        let first_agent_claim_target_bound = if self.config.world_service.is_some() {
            // Claim availability is a public ownership and existence fact,
            // independent of the optional local sidecar and private owner-control
            // readiness. When canonical participant admission is active or the
            // legacy starter target already exists, RegisterAgent would fail.
            self.world_service_first_agent_claim_block_reason(
                runtime_state,
                crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID,
            )
            .is_some()
        } else {
            runtime_state
                .agents
                .contains_key(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
                && self
                    .llm_sidecar
                    .agent_player_bindings
                    .contains_key(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
        };
        // A local session binding is only a sync hint. It must never grant canonical
        // ownership, command authority, or completion progress.
        let owner_sync_pending = self.chain_link_enabled()
            && snapshot_bound_agent_id.is_none()
            && snapshot_player_id
                .and_then(|player| self.llm_sidecar.bound_agent_for_player(player))
                .is_some();
        let first_agent_claim_target_available = snapshot_player_id.is_some()
            && snapshot_bound_agent_id.is_none()
            && !owner_sync_pending
            && !first_agent_claim_target_bound;
        let offline = !self.chain_link_enabled();
        let primary_intent = snapshot_bound_agent_id.and_then(|agent_id| {
            // A fallback mirror may still render geometry, but cannot attest
            // a player's intent. A private chat from another cut cannot grant
            // access to an Agent in this publication either.
            let (intent_state, epoch) = if offline {
                (runtime_state, self.reorg_epoch)
            } else {
                let view = publication?;
                let scope = &view.version().visibility_scope;
                if scope.strip_prefix("agent:") != Some(agent_id)
                    || canonical_binding.as_deref() != Some(agent_id)
                {
                    return None;
                }
                (
                    &view.projection().state,
                    view.version().commit.binding.reorg_generation,
                )
            };
            let Some(runtime_agent) = intent_state.agents.get(agent_id) else {
                return Some(
                    crate::simulator_archive::persist::PlayerGameplayPrimaryIntent {
                        status: "unavailable".to_string(),
                        message: None,
                        resume_required: true,
                        schema_version: Some(2),
                        intent_id: None,
                        request_digest: None,
                        agent_id: Some(agent_id.to_string()),
                        kind: None,
                        source: None,
                        target_id: None,
                        world_id: None,
                        reorg_epoch: None,
                        logical_time: None,
                        updated_at: None,
                        source_class: Some("runtime_projection".to_string()),
                        freshness: Some("stale".to_string()),
                        control_state: Some("control_lost".to_string()),
                        event_seq: None,
                        reason_code: None,
                        reason_summary: None,
                        receipt_ref: None,
                        next_step: None,
                        agency_read_model: None,
                    },
                );
            };
            if let Some(intent) = runtime_agent.intent.as_ref() {
                Some({
                    let status =
                        canonical_player_intent_status(&intent.status).unwrap_or("unavailable");
                    let has_authority_position = intent.world_id.as_deref()
                        == Some(self.config.world_id.as_str())
                        && intent.reorg_epoch == Some(epoch);
                    if !offline && (!has_authority_position || intent.agent_id != agent_id) {
                        return None;
                    }
                    crate::simulator_archive::persist::PlayerGameplayPrimaryIntent {
                        status: status.to_string(),
                        message: Some(intent.summary.clone()),
                        resume_required: intent.status == "blocked",
                        schema_version: Some(intent.schema_version),
                        intent_id: Some(intent.intent_id.clone()),
                        request_digest: None,
                        agent_id: Some(intent.agent_id.clone()),
                        kind: Some(intent.kind.clone()),
                        source: Some(intent.source.clone()),
                        target_id: intent.target_id.clone(),
                        world_id: intent.world_id.clone(),
                        reorg_epoch: intent.reorg_epoch,
                        logical_time: Some(intent.logical_time),
                        updated_at: Some(intent.updated_at),
                        source_class: Some("runtime_projection".to_string()),
                        freshness: Some(
                            if has_authority_position {
                                "current"
                            } else {
                                "unknown"
                            }
                            .to_string(),
                        ),
                        control_state: Some(
                            if has_authority_position {
                                "controllable"
                            } else {
                                "unavailable"
                            }
                            .to_string(),
                        ),
                        event_seq: Some(intent.event_seq.to_string()),
                        reason_code: intent.reason_code.clone(),
                        reason_summary: intent.reason_summary.clone(),
                        // Service event windows omit ReceiptAppended. Never
                        // complete a signed observation with a mirror event.
                        receipt_ref: if offline {
                            self.world
                                .local_world()
                                .and_then(|world| committed_receipt_tuple(intent, world.journal()))
                        } else {
                            None
                        },
                        next_step: (intent.status == "blocked")
                            .then(|| "Recheck runtime state before resuming.".to_string()),
                        agency_read_model: None,
                    }
                })
            } else {
                let (message, resume_required) =
                    self.offline_prompt_goal(agent_id, snapshot_player_id?)?;
                // Local Prompt guidance has no Runtime position or receipt.
                Some(
                    crate::simulator_archive::persist::PlayerGameplayPrimaryIntent {
                        status: if resume_required {
                            "blocked"
                        } else {
                            "accepted"
                        }
                        .into(),
                        message: Some(message.into()),
                        resume_required,
                        schema_version: None,
                        intent_id: None,
                        request_digest: None,
                        agent_id: Some(agent_id.to_string()),
                        kind: None,
                        source: None,
                        target_id: None,
                        world_id: None,
                        reorg_epoch: None,
                        logical_time: None,
                        updated_at: None,
                        source_class: Some("prompt_control_compatibility".to_string()),
                        freshness: Some("unknown".to_string()),
                        control_state: Some("unknown".to_string()),
                        event_seq: None,
                        reason_code: None,
                        reason_summary: None,
                        receipt_ref: None,
                        next_step: None,
                        agency_read_model: None,
                    },
                )
            }
        });
        // A shared runtime/provider fault remains visible even when this
        // connection also has a rejected private request. Successful world
        // progress is the fallback when there is no scoped request feedback.
        let world_feedback = self.latest_player_gameplay_feedback.as_ref();
        let world_blocked = world_feedback.is_some_and(|feedback| feedback.stage == "blocked");
        let recent_feedback = if world_blocked {
            world_feedback
        } else {
            request_feedback.or(world_feedback)
        };
        let causality = if !world_blocked && request_feedback.is_some() {
            None
        } else {
            self.latest_player_gameplay_causality.as_ref()
        };
        let mut player_gameplay = build_player_gameplay_snapshot(
            runtime_state,
            snapshot_bound_agent_id,
            self.confirmed_player_gameplay_progress_time.is_some(),
            recent_feedback,
            primary_intent,
            causality,
            gameplay_gate.is_none(),
            gameplay_gate.as_deref(),
            self.llm_sidecar.is_llm_mode() && self.supports_agent_chat(),
            first_agent_claim_target_available,
            primary_agent_claim,
            snapshot_player_id.is_some(),
        );
        player_gameplay.canonical_agent_chat = canonical_chat.cloned();
        // Capability attribution requires a current verified source and resolved
        // owner binding, independently from the narrower private chat authority.
        if self.chain_link_enabled() {
            let current = self.canonical_binding_source();
            let source = if owner_view.is_some() {
                owner_view.filter(|view| {
                    current.is_some_and(|current| {
                        view.version().commit == current.version().commit
                            && view.logical_tick() == current.logical_tick()
                    }) && canonical_chat.is_some_and(|chat| {
                        view.version().visibility_scope == format!("agent:{}", chat.agent_id)
                            && view.projection().canonical_agent_chat.as_ref() == Some(chat)
                    })
                })
            } else {
                current
            };
            player_gameplay.gameplay_capability = snapshot_bound_agent_id.and_then(|agent| {
                source
                    .and_then(|view| view.projection().world_rule_status.as_ref())
                    .and_then(|status| status.get("gameplay_capability"))
                    .filter(|query| {
                        query["subject"]["kind"].as_str() == Some("personal")
                            && query["subject"]["owner_agent_id"].as_str() == Some(agent)
                            && query["source_tick"].as_u64() == Some(runtime_state.time)
                    })
                    .cloned()
            });
            if snapshot_bound_agent_id.is_none() {
                use oasis7_world_state::gameplay_capability::GameplaySubject;
                player_gameplay.gameplay_capability =
                    serde_json::to_value(runtime_state.gameplay_capability_query(
                        GameplaySubject::resolve(None, snapshot_player_id.is_some()),
                        "current_industrial_capability",
                    ))
                    .ok();
            }
        } else {
            use oasis7_world_state::gameplay_capability::GameplaySubject;
            let subject =
                GameplaySubject::resolve(snapshot_bound_agent_id, snapshot_player_id.is_some());
            let execution_actor = snapshot_bound_agent_id.filter(|agent| {
                snapshot_player_id.is_some_and(|player| {
                    self.session_policy
                        .active_session_public_key(player)
                        .is_some_and(|key| {
                            self.session_policy
                                .validate_known_session_key(player, key)
                                .is_ok()
                                && self
                                    .world
                                    .state()
                                    .starter_oc_claims
                                    .get(*agent)
                                    .is_some_and(|claim| {
                                        claim.player_id == player
                                            && claim.public_key.as_deref() == Some(key)
                                    })
                        })
                })
            });
            player_gameplay.gameplay_capability = self.world.local_world().and_then(|world| {
                serde_json::to_value(world.gameplay_capability_query(
                    subject,
                    "current_industrial_capability",
                    execution_actor,
                ))
                .ok()
            });
        }

        if owner_sync_pending {
            player_gameplay.stage_status = crate::simulator::PlayerGameplayStageStatus::Blocked;
            player_gameplay.blocker_kind = Some("agent_owner_sync_pending".into());
            player_gameplay.blocker_detail = Some("The bound Agent is waiting for an authenticated ownership read; do not claim another Agent.".into());
            player_gameplay.next_step_hint = "Wait for Agent sync, or refresh the gameplay snapshot to verify current ownership.".into();
        }

        // Chain-backed reads use the verified private projection; local snapshots
        // use the authenticated player's current economic ownership source.
        if self.chain_link_enabled() {
            if let Some(chat) = canonical_chat {
                player_gameplay.recipe_substitution = self
                    .verified_world_view
                    .as_ref()
                    .and_then(|view| view.projection().world_rule_status.as_ref())
                    .and_then(|status| status.get("recipe_substitution"))
                    .filter(|value| {
                        value
                            .get("reader_agent_id")
                            .and_then(serde_json::Value::as_str)
                            == Some(chat.agent_id.as_str())
                    })
                    .cloned();
            }
        } else if let (Some(player_id), Some(agent_id)) =
            (snapshot_player_id, snapshot_bound_agent_id)
            && self
                .llm_sidecar
                .agent_player_bindings
                .get(agent_id)
                .map(String::as_str)
                == Some(player_id)
            && self
                .world
                .state()
                .starter_oc_claims
                .get(agent_id)
                .is_some_and(|claim| claim.player_id == player_id)
        {
            player_gameplay.recipe_substitution = self
                .world
                .local_world()
                .and_then(|world| world.world_rule_status(Some(agent_id)))
                .and_then(|status| status.get("recipe_substitution").cloned())
                .filter(|value| !value.is_null());
        }

        // This read model also consults host receipts and private memory.
        if offline
            && let (Some(player_id), Some(agent_id)) = (snapshot_player_id, snapshot_bound_agent_id)
            && self
                .llm_sidecar
                .agent_player_bindings
                .get(agent_id)
                .map(String::as_str)
                == Some(player_id)
            && runtime_state
                .starter_oc_claims
                .get(agent_id)
                .is_some_and(|claim| claim.player_id == player_id)
            && let Some(primary_intent) = player_gameplay.primary_intent.as_mut()
            && primary_intent.source_class.as_deref() == Some("runtime_projection")
            && primary_intent.freshness.as_deref() == Some("current")
        {
            primary_intent.agency_read_model = self.world.local_world().map(|world| {
                super::player_agency_projection::project_player_agency_read_model(
                    world,
                    &self.llm_sidecar,
                    agent_id,
                    primary_intent.intent_id.as_deref(),
                )
            });
        }
        player_gameplay.micro_depot_facilities = self
            .seed_model
            .as_deref()
            .map(WorldModel::micro_depot_player_facility_snapshots)
            .unwrap_or_default();
        if self.config.uses_world_service() {
            player_gameplay.available_actions.retain(|a| {
                !super::player_gameplay::is_capability_backpressure_action_id(&a.action_id)
                    && !super::player_gameplay::is_spatial_beacon_action_id(&a.action_id)
            });
        }
        if snapshot_player_id.is_some() && snapshot_bound_agent_id.is_none() {
            player_gameplay.available_actions.retain(|action| {
                action.target_agent_id.is_none()
                    || action.action_id == crate::viewer::ACTION_CLAIM_FIRST_AGENT
            });
            if first_agent_claim_target_available
                && !player_gameplay
                    .available_actions
                    .iter()
                    .any(|action| action.action_id == crate::viewer::ACTION_CLAIM_FIRST_AGENT)
            {
                player_gameplay
                    .available_actions
                    .push(crate::simulator::PlayerGameplayAction {
                        action_id: crate::viewer::ACTION_CLAIM_FIRST_AGENT.to_string(),
                        label: "Claim first Agent".to_string(),
                        protocol_action: "gameplay_action.submit".to_string(),
                        target_agent_id: Some(
                            crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID.to_string(),
                        ),
                        disabled_reason: None,
                    });
            }
        }
        apply_runtime_snapshot_empty_entities_blocker(
            &mut player_gameplay,
            runtime_state.agents.is_empty(),
            runtime_state.agents.is_empty()
                && self
                    .seed_model
                    .as_ref()
                    .is_none_or(|seed| seed.locations.is_empty()),
        );
        self.attach_snapshot_flywheel_projection(
            runtime_state,
            snapshot_player_id.filter(|_| verified_reader),
            snapshot_bound_agent_id.filter(|_| verified_reader),
            &mut player_gameplay,
        );
        PlayerPresentation {
            gameplay: player_gameplay,
            owner: snapshot_player_id
                .zip(snapshot_bound_agent_id)
                .filter(|(_, agent)| {
                    verified_reader && canonical_binding.as_deref() == Some(*agent)
                })
                .map(|(player, agent)| (player.to_owned(), agent.to_owned())),
        }
    }

    pub(super) fn complete_snapshot(&self, prepared: PreparedCompatSnapshot) -> WorldSnapshot {
        let runtime_snapshot = prepared.runtime;
        let runtime_state = &runtime_snapshot.state;
        let snapshot_time = runtime_state.time;
        let player_gameplay = prepared.gameplay;
        let mut model = runtime_state_to_simulator_model(
            runtime_state,
            &self.llm_sidecar,
            self.seed_model.as_deref(),
        );
        if self.config.world_service.is_some() {
            for profile in model.agent_prompt_profiles.values_mut() {
                profile.short_term_goal_override = None;
            }
        }

        WorldSnapshot {
            version: SNAPSHOT_VERSION,
            chunk_generation_schema_version: CHUNK_GENERATION_SCHEMA_VERSION,
            time: snapshot_time,
            config: self.snapshot_config.clone(),
            model,
            player_gameplay: Some(player_gameplay),
            // Publication selection already checked the embedded snapshot.
            // Copy only the fields also required by the outer wire format.
            chain_resource_manifest: runtime_snapshot.chain_resource_manifest.clone(),
            latest_chain_resource_delta: runtime_snapshot
                .latest_chain_resource_delta
                .clone()
                .unwrap_or_default(),
            chunk_runtime: ChunkRuntimeConfig::default(),
            intel_ttl_ticks: 0,
            next_event_id: runtime_snapshot.last_event_id.saturating_add(1).max(1),
            next_action_id: runtime_snapshot.next_action_id.max(1),
            pending_actions: Vec::new(),
            journal_len: runtime_snapshot.journal_len,
            runtime_snapshot: Some(runtime_snapshot),
        }
    }

    pub(super) fn ensure_gameplay_ready_for_control(
        &mut self,
        mode: &LiveControl,
    ) -> Result<(), String> {
        match mode {
            LiveControl::Pause => Ok(()),
            LiveControl::Play | LiveControl::Step { .. } => {
                self.configure_service_provider();
                self.llm_sidecar
                    .ensure_gameplay_ready(self.world.read_world(), &self.snapshot_config)
            }
        }
    }

    pub(super) fn ensure_gameplay_ready_for_action(
        &mut self,
        _action: &str,
        action_id: Option<&str>,
        target_agent_id: Option<&str>,
    ) -> Result<(), (String, String)> {
        self.configure_service_provider();
        self.llm_sidecar
            .ensure_gameplay_ready(self.world.read_world(), &self.snapshot_config)
            .map_err(|message| {
                let code = if self.llm_sidecar.is_llm_mode() {
                    "llm_init_failed"
                } else {
                    "llm_mode_required"
                };
                let detail = match (action_id, target_agent_id) {
                    (Some(action_id), Some(target_agent_id)) => format!(
                        "{message} (action_id={action_id}, target_agent_id={target_agent_id})"
                    ),
                    _ => message,
                };
                (code.to_string(), detail)
            })
    }

    pub(super) fn control_completion_delta(
        &self,
        baseline_logical_time: u64,
        baseline_event_seq: u64,
    ) -> (u64, u64) {
        (
            self.world
                .state()
                .time
                .saturating_sub(baseline_logical_time),
            self.world
                .local_world()
                .map(latest_runtime_event_seq)
                .unwrap_or(0)
                .saturating_sub(baseline_event_seq),
        )
    }

    pub(super) fn gameplay_control_error(&self, reason: String) -> (String, String) {
        let code = if self.llm_sidecar.is_llm_mode() {
            "llm_init_failed"
        } else {
            "llm_mode_required"
        };
        (code.to_string(), reason)
    }

    pub(super) fn llm_gameplay_hint_for_reason(reason: &str) -> String {
        let normalized = reason.to_ascii_lowercase();
        if normalized.contains("provider_gateway_unreachable")
            || normalized.contains("provider_http_502")
            || normalized.contains("provider_http_503")
            || normalized.contains("provider_http_504")
            || normalized.contains("provider bridge returned http 502")
            || normalized.contains("provider bridge returned http 503")
            || normalized.contains("provider bridge returned http 504")
            || normalized.contains("read operation timed out")
            || normalized.contains("operation timed out")
            || normalized.contains("timed out")
        {
            LLM_PROVIDER_GATEWAY_TIMEOUT_HINT.to_string()
        } else {
            LLM_GAMEPLAY_REQUIRED_HINT.to_string()
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Player-facing gameplay completion ack preserves the stable control seam"
    )]
    pub(super) fn block_gameplay_control(
        &mut self,
        session: &mut RuntimeLiveSession,
        writer: &mut dyn Write,
        action: &str,
        effect: &str,
        reason: String,
        request_id: Option<u64>,
        delta_logical_time: u64,
        delta_event_seq: u64,
        emit_snapshot: bool,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        let (error_code, error_message) = self.gameplay_control_error(reason.clone());
        self.pause_auto_play(session)?;
        session.next_play_step_at = None;
        let hint = Self::llm_gameplay_hint_for_reason(&reason);
        self.set_latest_player_gameplay_feedback(Self::make_player_gameplay_feedback(
            action,
            "blocked",
            effect,
            Some("advance the live world".to_string()),
            None,
            Some(reason),
            Some(hint),
            delta_logical_time,
            delta_event_seq,
        ));
        if let Some(request_id) = request_id {
            let ack = ControlCompletionAck {
                request_id,
                status: ControlCompletionStatus::Blocked,
                delta_logical_time,
                delta_event_seq,
                error_code: Some(error_code),
                error_message: Some(error_message),
            };
            send_response(writer, &ViewerResponse::ControlCompletionAck { ack })?;
        }
        if emit_snapshot && session.explicitly_subscribed_to(ViewerStream::Snapshot) {
            self.send_session_snapshot(session, writer, None)?;
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Player-facing runtime completion ack preserves the stable control seam"
    )]
    pub(super) fn block_runtime_control(
        &mut self,
        session: &mut RuntimeLiveSession,
        writer: &mut dyn Write,
        action: &str,
        effect: &str,
        error: ViewerRuntimeLiveServerError,
        request_id: Option<u64>,
        delta_logical_time: u64,
        delta_event_seq: u64,
        emit_snapshot: bool,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        let (error_code, error_message, hint) = runtime_control_error_details(&error);
        emit_stderr_or_event(
            Level::WARN,
            format!("viewer runtime live: control {action} failed: {error_message} ({error:?})")
                .as_str(),
            "viewer runtime live control failed",
        );
        self.pause_auto_play(session)?;
        session.next_play_step_at = None;
        self.set_latest_player_gameplay_feedback(Self::make_player_gameplay_feedback(
            action,
            "blocked",
            effect,
            Some("advance the live world".to_string()),
            None,
            Some(error_message.clone()),
            Some(hint),
            delta_logical_time,
            delta_event_seq,
        ));
        if let Some(request_id) = request_id {
            let ack = ControlCompletionAck {
                request_id,
                status: ControlCompletionStatus::Blocked,
                delta_logical_time,
                delta_event_seq,
                error_code: Some(error_code),
                error_message: Some(error_message),
            };
            send_response(writer, &ViewerResponse::ControlCompletionAck { ack })?;
        }
        if emit_snapshot && session.explicitly_subscribed_to(ViewerStream::Snapshot) {
            self.send_session_snapshot(session, writer, None)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{EffectReceipt, WorldEvent};

    fn completed_intent(receipt_ref: Option<&str>) -> AgentIntentV2 {
        AgentIntentV2 {
            schema_version: 2,
            agent_id: "agent-0".to_string(),
            intent_id: "agent-intent-v2:test".to_string(),
            kind: "agent_chat".to_string(),
            summary: "Stabilize power".to_string(),
            target_id: None,
            effect_intent_id: Some("effect-intent-v2:test".to_string()),
            intent_tick: Some(7),
            world_id: Some("live-runtime-test".to_string()),
            reorg_epoch: Some(2),
            authority_scope: Some("player_agent_chat".to_string()),
            status: "completed".to_string(),
            source: "player".to_string(),
            logical_time: 8,
            event_seq: 4,
            updated_at: 8,
            receipt_ref: receipt_ref.map(ToOwned::to_owned),
            reason_code: None,
            reason_summary: None,
            replaced_by: None,
            actor_id: "player-0".to_string(),
            request_digest: "digest".to_string(),
        }
    }

    #[test]
    fn completed_projection_requires_matching_committed_receipt_event() {
        let intent = completed_intent(Some("world-event:3"));
        let journal = crate::runtime::Journal {
            events: vec![WorldEvent {
                id: 3,
                time: 8,
                caused_by: None,
                body: RuntimeWorldEventBody::ReceiptAppended(EffectReceipt {
                    birth_era: None,
                    world: None,
                    intent_payload_digest: None,
                    intent_id: "effect-intent-v2:test".to_string(),
                    status: "ok".to_string(),
                    payload: serde_json::json!({"ok": true}),
                    cost_cents: None,
                    signature: None,
                }),
            }],
        };
        assert_eq!(
            committed_receipt_tuple(&intent, &journal),
            Some(serde_json::json!({
                "intent_id": "agent-intent-v2:test",
                "world_id": "live-runtime-test",
                "reorg_epoch": 2,
                "logical_time": 8,
                "event_seq": "4",
                "receipt_id": "world-event:3",
            }))
        );

        let mut mismatched = journal.clone();
        mismatched.events[0].id = 9;
        assert!(committed_receipt_tuple(&intent, &mismatched).is_none());
        assert!(committed_receipt_tuple(&completed_intent(None), &journal).is_none());
    }

    #[test]
    fn player_status_projection_has_no_legacy_acceptance_aliases() {
        assert_eq!(canonical_player_intent_status("accepted"), Some("accepted"));
        assert_eq!(canonical_player_intent_status("blocked"), Some("blocked"));
        for obsolete in [
            "accepted_new",
            "reprioritized",
            "unchanged",
            "resume_required",
        ] {
            assert_eq!(canonical_player_intent_status(obsolete), None);
        }
    }
}
