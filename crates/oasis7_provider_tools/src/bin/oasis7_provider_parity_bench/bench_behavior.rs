use super::*;

#[expect(
    clippy::large_enum_variant,
    reason = "Benchmark behavior variants preserve direct ownership to keep provider parity setup explicit."
)]
pub(super) enum BenchBehavior {
    Builtin(BuiltinParityBehavior),
    ProviderBacked(ProviderBackedLoopbackBehavior),
}

pub(super) struct BuiltinParityBehavior {
    inner: LlmAgentBehavior<OpenAiChatCompletionClient>,
    scenario_id: String,
    pending_trace: Option<AgentDecisionTrace>,
}

pub(super) struct ProviderBackedLoopbackBehavior {
    inner: ProviderBackedAgentBehavior<ProviderLoopbackAdapter>,
    request_builder: ProviderBackedAgentBehavior<MockDecisionProvider>,
    request_builder_state: Arc<Mutex<MockDecisionProviderState>>,
    fixture_id: String,
    session_id: String,
    next_turn: u64,
    retry_seq: u64,
    current_recovery_lineage: Option<RecoveryLineage>,
    recovery_chain_id: String,
    recovery_origin: Option<RecoveryLineage>,
}

impl AgentBehavior for BenchBehavior {
    fn agent_id(&self) -> &str {
        match self {
            Self::Builtin(inner) => inner.agent_id(),
            Self::ProviderBacked(inner) => inner.agent_id(),
        }
    }

    fn decide(&mut self, observation: &Observation) -> AgentDecision {
        match self {
            Self::Builtin(inner) => inner.decide(observation),
            Self::ProviderBacked(inner) => inner.decide(observation),
        }
    }

    fn on_action_result(&mut self, result: &ActionResult) {
        match self {
            Self::Builtin(inner) => inner.on_action_result(result),
            Self::ProviderBacked(inner) => inner.on_action_result(result),
        }
    }

    fn on_event(&mut self, event: &WorldEvent) {
        match self {
            Self::Builtin(inner) => inner.on_event(event),
            Self::ProviderBacked(inner) => inner.on_event(event),
        }
    }

    fn take_decision_trace(&mut self) -> Option<AgentDecisionTrace> {
        match self {
            Self::Builtin(inner) => inner.take_decision_trace(),
            Self::ProviderBacked(inner) => inner.take_decision_trace(),
        }
    }
}

impl BenchBehavior {
    pub(super) fn current_recovery_lineage(&self) -> Option<RecoveryLineage> {
        match self {
            Self::Builtin(_) => None,
            Self::ProviderBacked(inner) => inner.current_recovery_lineage(),
        }
    }

    pub(super) fn note_recoverable_error(&mut self, lineage: RecoveryLineage) {
        if let Self::ProviderBacked(inner) = self {
            inner.note_recoverable_error(lineage);
        }
    }
}

impl AgentBehavior for BuiltinParityBehavior {
    fn agent_id(&self) -> &str {
        self.inner.agent_id()
    }

    fn decide(&mut self, observation: &Observation) -> AgentDecision {
        let original_decision = self.inner.decide(observation);
        let mut trace = self.inner.take_decision_trace();
        let (decision, guardrail_note) = apply_builtin_parity_guardrail(
            self.scenario_id.as_str(),
            self.inner.agent_id(),
            observation,
            original_decision.clone(),
        );
        if let Some(note) = guardrail_note
            && let Some(trace) = trace.as_mut()
        {
            trace.decision = decision.clone();
            trace.llm_step_trace.push(oasis7_simulator::LlmStepTrace {
                step_index: trace.llm_step_trace.len(),
                step_type: "builtin_parity_guardrail".to_string(),
                input_summary: decision_label(&original_decision),
                output_summary: decision_label(&decision),
                status: note,
            });
        }
        self.pending_trace = trace;
        decision
    }

    fn on_action_result(&mut self, result: &ActionResult) {
        self.inner.on_action_result(result);
    }

    fn on_event(&mut self, event: &WorldEvent) {
        self.inner.on_event(event);
    }

    fn take_decision_trace(&mut self) -> Option<AgentDecisionTrace> {
        self.pending_trace.take()
    }
}

impl AgentBehavior for ProviderBackedLoopbackBehavior {
    fn agent_id(&self) -> &str {
        self.inner.agent_id()
    }

    fn decide(&mut self, observation: &Observation) -> AgentDecision {
        let (turn_context, request_context) = self.target_context(observation);
        self.current_recovery_lineage = Some(target_context::recovery_lineage(
            &request_context,
            &self.recovery_chain_id,
        ));
        self.inner.set_continuous_turn_context(Some(&turn_context));
        self.inner
            .set_continuous_request_context(Some(&request_context));
        let decision = self.inner.decide(observation);
        let _ = self.inner.take_continuous_response_context();
        decision
    }

    fn on_action_result(&mut self, result: &ActionResult) {
        self.request_builder.on_action_result(result);
        if result.success {
            // This executable owns only the simulator smoke loop. A successful
            // simulator action cannot manufacture Runtime receipt evidence;
            // the pending recovery remains unresolved until a unified Runtime
            // executor is wired into the runner.
            self.recovery_origin = None;
            self.retry_seq = 1;
        }
    }

    fn on_event(&mut self, event: &WorldEvent) {
        self.request_builder.on_event(event);
        self.inner.on_event(event);
    }

    fn take_decision_trace(&mut self) -> Option<AgentDecisionTrace> {
        self.inner.take_decision_trace()
    }
}

impl ProviderBackedLoopbackBehavior {
    fn current_recovery_lineage(&self) -> Option<RecoveryLineage> {
        self.current_recovery_lineage.clone()
    }

    fn note_recoverable_error(&mut self, lineage: RecoveryLineage) {
        // Multiple unresolved errors cannot be safely assigned to the next
        // action without an authority-backed receipt. Clear the candidate
        // rather than falling back to FIFO or another inferred association.
        match self.recovery_origin.as_ref() {
            None => self.recovery_origin = Some(lineage),
            Some(existing) if existing == &lineage => {}
            Some(_) => self.recovery_origin = None,
        }
    }
}

impl ProviderBackedLoopbackBehavior {
    fn target_context(
        &mut self,
        observation: &Observation,
    ) -> (
        ContinuousAgentTurnContextV1,
        ContinuousAgentRequestContextV1,
    ) {
        // The compatibility-only helper is used solely to reuse the canonical
        // provider request projection. The request is immediately wrapped in
        // the target outer V1 context before it reaches the real adapter.
        let _ = self.request_builder.decide(observation);
        let _ = self.request_builder.take_decision_trace();
        let request = self
            .request_builder_state
            .lock()
            .expect("parity request builder state lock")
            .recorded_requests
            .last()
            .cloned()
            .expect("request builder must record a provider request");
        let turn = self.next_turn;
        self.next_turn = self.next_turn.saturating_add(1);

        if let Some(origin) = self.recovery_origin.clone() {
            self.retry_seq = self.retry_seq.saturating_add(1).max(2);
            target_context::build_target_context_for_retry(
                request,
                observation,
                &self.fixture_id,
                &self.session_id,
                turn,
                self.retry_seq,
                &origin,
            )
        } else {
            self.retry_seq = 1;
            build_target_context(
                request,
                observation,
                &self.fixture_id,
                &self.session_id,
                turn,
            )
        }
    }
}

pub(super) fn prepare_provider_info(options: &CliOptions) -> Result<ProviderRunInfo, String> {
    match options.provider {
        BenchProviderKind::Builtin => Ok(ProviderRunInfo {
            provider_kind: options.provider.as_str().to_string(),
            provider_version: "builtin_llm_env".to_string(),
            adapter_version: options.adapter_version.clone(),
            protocol_version: options.protocol_version.clone(),
            compatibility_status: ProviderCompatibilityStatus::Ready.as_str().to_string(),
            fallback_reason: None,
            capabilities: provider_phase1_required_capabilities()
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            supported_action_sets: provider_phase1_required_actions()
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            provider_status: None,
            provider_last_error: None,
            provider_queue_depth: None,
            agent_profile: None,
            cognition_lane: "builtin_host_runner".to_string(),
            decision_route: "builtin".to_string(),
            feedback_route: "builtin".to_string(),
        }),
        BenchProviderKind::ProviderLoopbackHttp => {
            let base_url = options.provider_base_url.as_deref().ok_or_else(|| {
                "--agent-provider-url is required for provider_loopback_http".to_string()
            })?;
            let client = ProviderLoopbackHttpClient::new(
                base_url,
                options.provider_auth_token.as_deref(),
                options.agent_provider_connect_timeout_ms,
            )
            .map_err(|err| err.to_string())?;
            let info = client.provider_info().map_err(|err| err.to_string())?;
            let health = client.provider_health().map_err(|err| err.to_string())?;
            let compatibility = evaluate_provider_compatibility(&info, Some(&health));
            Ok(ProviderRunInfo {
                provider_kind: options.provider.as_str().to_string(),
                provider_version: info.version.unwrap_or_else(|| "unknown".to_string()),
                adapter_version: options.adapter_version.clone(),
                protocol_version: info
                    .protocol_version
                    .unwrap_or_else(|| options.protocol_version.clone()),
                compatibility_status: compatibility.status.as_str().to_string(),
                fallback_reason: compatibility.fallback_reason,
                capabilities: info.capabilities,
                supported_action_sets: info.supported_action_sets,
                provider_status: health.status,
                provider_last_error: health.last_error,
                provider_queue_depth: health.queue_depth,
                agent_profile: Some(options.agent_provider_profile.clone()),
                cognition_lane: "target_outer_context_v1".to_string(),
                decision_route: "/v1/world-simulator/decision-context".to_string(),
                feedback_route: "/v1/world-simulator/feedback-context".to_string(),
            })
        }
    }
}

pub(super) fn build_behavior(
    agent_id: &str,
    options: &CliOptions,
    fixture_id: &str,
    provider: &ProviderRunInfo,
) -> Result<BenchBehavior, String> {
    match options.provider {
        BenchProviderKind::Builtin => {
            if options.execution_mode != ProviderExecutionMode::HeadlessAgent {
                return Err(
                    "--execution-mode=player_parity is only supported with --provider provider_loopback_http"
                        .to_string(),
                );
            }
            let mut behavior =
                LlmAgentBehavior::from_env(agent_id.to_string()).map_err(|err| err.to_string())?;
            if let Some(goal) = builtin_parity_short_term_goal(options.scenario_id.as_str()) {
                behavior.apply_prompt_overrides(None, Some(goal), None);
            }
            Ok(BenchBehavior::Builtin(BuiltinParityBehavior {
                inner: behavior,
                scenario_id: options.scenario_id.clone(),
                pending_trace: None,
            }))
        }
        BenchProviderKind::ProviderLoopbackHttp => {
            let base_url = options.provider_base_url.as_deref().ok_or_else(|| {
                "--agent-provider-url is required for provider_loopback_http".to_string()
            })?;
            let adapter = ProviderLoopbackAdapter::new(
                base_url,
                options.provider_auth_token.as_deref(),
                options.agent_provider_connect_timeout_ms,
            )
            .map_err(|err| err.to_string())?;
            let mut behavior = ProviderBackedAgentBehavior::new(
                agent_id.to_string(),
                adapter,
                phase1_action_catalog(),
            )
            .require_continuous_request_context()
            .with_provider_config_ref(format!(
                "provider://loopback-http/parity/{}/{}",
                options.benchmark_run_id, agent_id
            ))
            .with_agent_profile(options.agent_provider_profile.clone())
            .with_execution_mode(options.execution_mode)
            .with_environment_class(execution_environment_class(options.execution_mode))
            .with_fixture_id(fixture_id)
            .with_replay_id(format!("{}:{}", options.benchmark_run_id, fixture_id));
            if let Some(fallback_reason) = provider.fallback_reason.as_deref() {
                behavior = behavior.with_fallback_reason(fallback_reason);
            }
            if let Some(memory_summary) = parity_memory_summary(options.scenario_id.as_str()) {
                behavior = behavior.with_memory_summary(memory_summary);
            }
            let request_builder_provider = MockDecisionProvider::new("parity-request-builder");
            let request_builder_state = request_builder_provider.shared_state();
            let mut request_builder =
                oasis7_provider_decision::decision_provider::ProviderBackedAgentBehavior::new_legacy_compatibility(
                    agent_id.to_string(),
                    request_builder_provider,
                    phase1_action_catalog(),
                )
                .with_provider_config_ref(format!(
                    "provider://loopback-http/parity/{}/{}",
                    options.benchmark_run_id, agent_id
                ))
                .with_agent_profile(options.agent_provider_profile.clone())
                .with_execution_mode(options.execution_mode)
                .with_environment_class(execution_environment_class(options.execution_mode))
                .with_fixture_id(fixture_id)
                .with_replay_id(format!("{}:{}", options.benchmark_run_id, fixture_id));
            if let Some(fallback_reason) = provider.fallback_reason.as_deref() {
                request_builder = request_builder.with_fallback_reason(fallback_reason);
            }
            if let Some(memory_summary) = parity_memory_summary(options.scenario_id.as_str()) {
                request_builder = request_builder.with_memory_summary(memory_summary);
            }
            let session_id = format!("parity-session-{}-{}", options.benchmark_run_id, fixture_id);
            Ok(BenchBehavior::ProviderBacked(
                ProviderBackedLoopbackBehavior {
                    inner: behavior,
                    request_builder,
                    request_builder_state,
                    fixture_id: fixture_id.to_string(),
                    session_id: session_id.clone(),
                    next_turn: 0,
                    retry_seq: 1,
                    current_recovery_lineage: None,
                    recovery_chain_id: target_context::recovery_chain_id(
                        fixture_id,
                        &session_id,
                        agent_id,
                    ),
                    recovery_origin: None,
                },
            ))
        }
    }
}
