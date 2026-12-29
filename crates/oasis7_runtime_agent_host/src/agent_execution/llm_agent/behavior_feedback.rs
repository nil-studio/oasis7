//! Action/event feedback state machine, active `execute_until` continuation short-circuit,
//! and continuous request-context binding for `LlmAgentBehavior`.

use oasis7_agent_api::ContinuousAgentRequestContextV1;

use super::behavior_budget::budget_diagnostics;
use super::*;

impl<C: LlmCompletionClient> LlmAgentBehavior<C> {
    pub(super) fn try_continue_active_execute_until(
        &mut self,
        observation: &Observation,
        trace_chat_start: usize,
    ) -> Option<AgentDecision> {
        let active_execute_until = self.active_execute_until.as_mut()?;
        match active_execute_until.evaluate_next_step(observation) {
            Ok(()) => {
                let decision = if active_execute_until.is_true_standby() {
                    AgentDecision::Wait
                } else {
                    AgentDecision::Act(active_execute_until.action().clone())
                };
                let output_summary = format!(
                    "execute_until continue: events={} remaining_ticks={}",
                    active_execute_until.until_events_summary(),
                    active_execute_until.remaining_ticks(),
                );
                self.replan_guard_state.record_decision(&decision);
                self.memory
                    .record_decision(observation.time, decision.clone());
                let trace_chat_messages = self.conversation_history[trace_chat_start..].to_vec();
                self.conversation_trace_cursor = self.conversation_history.len();
                self.pending_trace = Some(AgentDecisionTrace {
                    agent_id: self.agent_id.clone(),
                    time: observation.time,
                    decision: decision.clone(),
                    llm_input: None,
                    llm_output: Some(output_summary.clone()),
                    llm_error: None,
                    parse_error: None,
                    llm_diagnostics: Some(LlmDecisionDiagnostics {
                        model: Some(self.config.model.clone()),
                        latency_ms: Some(0),
                        prompt_tokens: None,
                        completion_tokens: None,
                        total_tokens: None,
                        retry_count: 0,
                        ..budget_diagnostics(self.continuous_context.snapshot())
                    }),
                    llm_effect_intents: vec![],
                    llm_effect_receipts: vec![],
                    llm_step_trace: vec![LlmStepTrace {
                        step_index: 0,
                        step_type: "execute_until_continue".to_string(),
                        input_summary: "skip_llm_with_active_execute_until".to_string(),
                        output_summary,
                        status: "ok".to_string(),
                    }],
                    llm_prompt_section_trace: vec![],
                    llm_chat_messages: trace_chat_messages,
                });
                Some(decision)
            }
            Err(stop_reason) => {
                self.memory.record_note(
                    observation.time,
                    format!("execute_until stop: {stop_reason}"),
                );
                self.active_execute_until = None;
                None
            }
        }
    }

    pub(super) fn handle_action_result(&mut self, result: &ActionResult) {
        let time = result.event.time;
        if result.success {
            let _ = self.consume_recipe_completion_feedback(&result.event);
        }
        self.depleted_mine_location_cooldowns
            .retain(|_, cooldown_until_time| *cooldown_until_time >= time);
        self.trim_mine_failure_streaks(time);
        self.last_action_summary = Some(Self::summarize_action_result_for_prompt(
            result,
            self.pending_decision_rewrite.take(),
        ));
        self.memory
            .record_action_result(time, result.action.clone(), result.success);
        match &result.action {
            Action::MoveAgent { to, .. } => {
                if result.success {
                    self.move_distance_exceeded_targets.remove(to.as_str());
                } else if matches!(
                    result.reject_reason(),
                    Some(RejectReason::MoveDistanceExceeded { .. })
                ) {
                    self.move_distance_exceeded_targets.insert(to.clone());
                }
            }
            Action::MineCompound { location_id, .. } => {
                if result.success {
                    self.known_compound_availability_by_location
                        .remove(location_id.as_str());
                    self.depleted_mine_location_cooldowns
                        .remove(location_id.as_str());
                    self.clear_mine_failure_streak(location_id.as_str());
                } else if let Some(RejectReason::InsufficientResource {
                    owner:
                        ResourceOwner::Location {
                            location_id: rejected_location_id,
                        },
                    kind: ResourceKind::Data,
                    available,
                    ..
                }) = result.reject_reason()
                {
                    let known_available = (*available).max(0);
                    if known_available <= 0 {
                        self.known_compound_availability_by_location
                            .remove(rejected_location_id.as_str());
                        let failure_streak =
                            self.record_mine_failure_streak(rejected_location_id.as_str(), time);
                        let cooldown_until_time =
                            time.saturating_add(DEFAULT_MINE_DEPLETED_LOCATION_COOLDOWN_TICKS);
                        self.depleted_mine_location_cooldowns
                            .insert(rejected_location_id.clone(), cooldown_until_time);
                        let cooldown_note = format!(
                            "mine_compound depletion cooldown armed: location_id={} cooldown_until_time={} duration_ticks={} failure_streak={}",
                            rejected_location_id,
                            cooldown_until_time,
                            DEFAULT_MINE_DEPLETED_LOCATION_COOLDOWN_TICKS,
                            failure_streak
                        );
                        self.memory.record_note(time, cooldown_note.clone());
                        let _ = self.append_conversation_message(
                            time,
                            LlmChatRole::System,
                            cooldown_note.as_str(),
                        );
                    } else {
                        self.known_compound_availability_by_location
                            .insert(rejected_location_id.clone(), known_available);
                        self.depleted_mine_location_cooldowns
                            .remove(rejected_location_id.as_str());
                        self.clear_mine_failure_streak(rejected_location_id.as_str());
                    }
                }
            }
            Action::BuildFactory {
                factory_id,
                location_id,
                factory_kind,
                ..
            } if result.success => {
                self.remember_factory_location_hint(
                    factory_id.as_str(),
                    location_id.as_str(),
                    Some(factory_kind.as_str()),
                );
            }
            Action::ScheduleRecipe { factory_id, .. } => {
                if let Some(RejectReason::AgentNotAtLocation { location_id, .. }) =
                    result.reject_reason()
                {
                    self.remember_factory_location_hint(
                        factory_id.as_str(),
                        location_id.as_str(),
                        None,
                    );
                }
            }
            _ => {}
        }
        match &result.event.kind {
            WorldEventKind::ModuleArtifactDeployed {
                publisher_agent_id,
                wasm_hash,
                bytes_len,
                module_id_hint,
                ..
            } => {
                self.known_module_artifacts.insert(
                    wasm_hash.clone(),
                    KnownModuleArtifactRecord {
                        wasm_hash: wasm_hash.clone(),
                        publisher_agent_id: publisher_agent_id.clone(),
                        bytes_len: *bytes_len,
                        module_id_hint: module_id_hint.clone(),
                    },
                );
            }
            WorldEventKind::ModuleInstalled {
                installer_agent_id,
                module_id,
                module_version,
                wasm_hash,
                install_target,
                active,
                ..
            } => {
                self.known_installed_modules.insert(
                    module_id.clone(),
                    KnownInstalledModuleRecord {
                        module_id: module_id.clone(),
                        module_version: module_version.clone(),
                        wasm_hash: wasm_hash.clone(),
                        installer_agent_id: installer_agent_id.clone(),
                        install_target: install_target.clone(),
                        active: *active,
                    },
                );
            }
            WorldEventKind::ModuleArtifactSaleCompleted {
                buyer_agent_id,
                wasm_hash,
                ..
            } => {
                if let Some(record) = self.known_module_artifacts.get_mut(wasm_hash) {
                    record.publisher_agent_id = buyer_agent_id.clone();
                }
            }
            WorldEventKind::ModuleArtifactDestroyed { wasm_hash, .. } => {
                self.known_module_artifacts.remove(wasm_hash);
                self.known_installed_modules
                    .retain(|_, record| record.wasm_hash != *wasm_hash);
            }
            _ => {}
        }
        if !result.success {
            self.memory.long_term.store_with_tags(
                format!(
                    "action_failed: action={:?}; event={:?}",
                    result.action, result.event.kind
                ),
                time,
                vec!["action_result".to_string(), "failed".to_string()],
            );
        }
        if let Some(active_execute_until) = self.active_execute_until.as_mut() {
            active_execute_until.update_from_action_result(result);
        }

        let feedback = if result.success {
            format!(
                "action_feedback: success=true action={:?} event={:?}",
                result.action, result.event.kind
            )
        } else {
            format!(
                "action_feedback: success=false action={:?} reject_reason={:?}",
                result.action,
                result.reject_reason(),
            )
        };
        let _ = self.append_conversation_message(time, LlmChatRole::System, feedback.as_str());

        self.memory.consolidate(time, 0.9);
    }

    pub(super) fn handle_world_event(&mut self, event: &WorldEvent) {
        let recipe_completion = self.consume_recipe_completion_feedback(event);
        if let WorldEventKind::FactoryBuilt {
            factory_id,
            location_id,
            factory_kind,
            ..
        } = &event.kind
        {
            self.remember_factory_location_hint(
                factory_id.as_str(),
                location_id.as_str(),
                Some(factory_kind.as_str()),
            );
        }
        if matches!(event.kind, WorldEventKind::FragmentsReplenished { .. }) {
            self.known_compound_availability_by_location.clear();
            self.depleted_mine_location_cooldowns.clear();
            self.mine_failure_streaks_by_location.clear();
        }
        // Replaying the same completion receipt should not add another
        // feedback entry; the first delivery remains the single coverage
        // transition and the generic event memory remains bounded in meaning.
        if recipe_completion != Some(false) {
            self.memory
                .record_event(event.time, format!("event: {:?}", event.kind));
        }
    }

    pub(super) fn bind_continuous_request_context(
        &mut self,
        context: Option<&ContinuousAgentRequestContextV1>,
    ) {
        self.continuous_context
            .budget_ledger
            .bind_request(context.map(|value| value.request_digest.as_str()));
        self.continuous_context.request_context = context.cloned();
    }
}
