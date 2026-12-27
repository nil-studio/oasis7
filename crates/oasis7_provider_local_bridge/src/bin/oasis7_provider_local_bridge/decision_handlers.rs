use super::*;

impl ProviderState {
    pub(super) fn handle_agent_chat(
        &self,
        request: ProviderAgentChatRequest,
        route_label: Option<&str>,
        invoker: &dyn AgentInvoker,
    ) -> Result<ProviderAgentChatResponse, String> {
        let agent_id = request.agent_id.trim();
        if agent_id.is_empty() {
            return Err("agent_chat requires non-empty agent_id".to_string());
        }
        let player_id = request.player_id.trim();
        if player_id.is_empty() {
            return Err("agent_chat requires non-empty player_id".to_string());
        }
        let message = request.message.trim();
        if message.is_empty() {
            return Err("agent_chat requires non-empty message".to_string());
        }
        let chat_request_key = provider_agent_chat_log_key(&request);
        let started = Instant::now();
        info!(
            target: "oasis7_provider_local_bridge",
            chat_request_key = chat_request_key.as_str(),
            agent_id,
            player_id,
            world_time = request.world_time,
            route_label_present = route_label.is_some(),
            backend = ?self.options.provider_backend,
            "provider agent chat request started"
        );
        if self.options.mode == ProviderMode::Mock {
            info!(
                target: "oasis7_provider_local_bridge",
                chat_request_key = chat_request_key.as_str(),
                agent_id,
                player_id,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "provider agent chat request succeeded"
            );
            return Ok(ProviderAgentChatResponse {
                agent_id: agent_id.to_string(),
                message: format!("[local-mock-chat] {agent_id} 收到：{message}"),
                location_id: request.location_id,
            });
        }

        self.active_requests.fetch_add(1, Ordering::SeqCst);
        let prompt = build_agent_chat_prompt(&request);
        let session_key = format!(
            "agent:{}:subagent:world-simulator-chat:{}",
            self.options.provider_agent_id, agent_id
        );
        let invoke_result = invoker.invoke(AgentInvocation {
            provider_cli_bin: self.options.provider_cli_bin.clone(),
            agent_id: self.options.provider_agent_id.clone(),
            thinking: self.options.provider_thinking.clone(),
            session_key: session_key.clone(),
            timeout_seconds: timeout_seconds_from_budget(60_000),
            prompt,
            idempotency_key: agent_chat_idempotency_key(&session_key, &request),
            provider_invocation_key: None,
            agent_session_id: None,
            chat_request_key: Some(chat_request_key.clone()),
            route_label: route_label.map(ToOwned::to_owned),
        });
        self.active_requests.fetch_sub(1, Ordering::SeqCst);

        match invoke_result {
            Ok(output) => {
                self.set_last_error(None);
                info!(
                    target: "oasis7_provider_local_bridge",
                    chat_request_key = chat_request_key.as_str(),
                    agent_id,
                    player_id,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    provider_version = output.provider_version.as_deref().unwrap_or("unknown"),
                    "provider agent chat request succeeded"
                );
                Ok(ProviderAgentChatResponse {
                    agent_id: agent_id.to_string(),
                    message: summarize_text(output.text.as_str(), 700),
                    location_id: request.location_id,
                })
            }
            Err(err) => {
                let detail = format!("provider_agent_chat_unreachable: {err}");
                self.set_last_error(Some(detail.clone()));
                warn!(
                    target: "oasis7_provider_local_bridge",
                    chat_request_key = chat_request_key.as_str(),
                    agent_id,
                    player_id,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    error = detail.as_str(),
                    "provider agent chat request failed"
                );
                Err(detail)
            }
        }
    }

    pub(super) fn handle_decision(
        &self,
        request: DecisionRequest,
        route_label: Option<&str>,
        invoker: &dyn AgentInvoker,
    ) -> DecisionResponse {
        self.handle_decision_with_feedback(request, route_label, invoker, Vec::new(), None, false)
    }

    pub(super) fn handle_continuous_decision(
        &self,
        context: ContinuousAgentRequestContextV1,
        route_label: Option<&str>,
        invoker: &dyn AgentInvoker,
    ) -> Result<ContinuousAgentResponseContextV1, String> {
        context
            .validate_production_lane()
            .map_err(|error| error.to_string())?;
        context
            .base_decision_request
            .validate_contract()
            .map_err(|error| error.to_string())?;
        if context.base_decision_request.observation.agent_id != context.agent_subject {
            return Err("request_context_identity_mismatch".to_string());
        }
        let key = (
            context.agent_subject.clone(),
            context.agent_session_id.clone(),
        );
        let recent = self
            .recent_feedback
            .lock()
            .expect("recent_feedback lock")
            .get(&key)
            .map(|partition| partition.recent.iter().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        let provider_invocation_key = context.provider_invocation_key();
        let base = self.handle_decision_with_feedback(
            context.base_decision_request.clone(),
            route_label,
            invoker,
            recent,
            Some(ContinuousInvocationIdentity {
                provider_invocation_key: provider_invocation_key.as_str(),
                agent_subject: context.agent_subject.as_str(),
                agent_session_id: context.agent_session_id.as_str(),
            }),
            true,
        );
        let response_digest = cognition_response_digest(&base);
        let response = ContinuousAgentResponseContextV1 {
            base_decision_response: base,
            context_discriminator: context.context_discriminator.clone(),
            context_version: context.context_version,
            agent_session_id: context.agent_session_id.clone(),
            agent_turn_id: context.agent_turn_id.clone(),
            decision_request_id: context.decision_request_id.clone(),
            retry_seq: context.retry_seq,
            transport_attempt: context.transport_attempt,
            request_digest: context.request_digest.clone(),
            response_digest,
        };
        feedback_state::remember_accepted_response(self, &context, &response)?;
        Ok(response)
    }

    fn handle_decision_with_feedback(
        &self,
        request: DecisionRequest,
        route_label: Option<&str>,
        invoker: &dyn AgentInvoker,
        recent_feedback: Vec<String>,
        invocation_identity: Option<ContinuousInvocationIdentity<'_>>,
        strict_target: bool,
    ) -> DecisionResponse {
        if let Err(err) = request.validate_contract() {
            self.set_last_error(Some(err.to_string()));
            return self.provider_error_response(err.code, err.message, false, None, None, None);
        }
        if let Some(err) = validate_profile(request.agent_profile.as_deref()) {
            self.set_last_error(Some(err.clone()));
            return self.provider_error_response(
                "unsupported_agent_profile",
                err,
                false,
                None,
                None,
                None,
            );
        }
        if self.options.mode == ProviderMode::Mock {
            return self.handle_mock_decision(request);
        }

        self.active_requests.fetch_add(1, Ordering::SeqCst);
        let started_at = Instant::now();
        let prompt = build_decision_prompt(&request, recent_feedback.as_slice());
        let session_key = invocation_identity
            .as_ref()
            .map(|identity| {
                build_continuous_session_key(
                    self.options.provider_agent_id.as_str(),
                    identity.agent_subject,
                    identity.agent_session_id,
                )
            })
            .unwrap_or_else(|| {
                build_session_key(&request, self.options.provider_agent_id.as_str())
            });
        let provider_invocation_key = invocation_identity
            .as_ref()
            .map(|identity| identity.provider_invocation_key.to_string());
        let agent_session_id = invocation_identity
            .as_ref()
            .map(|identity| identity.agent_session_id.to_string());
        let timeout_seconds = timeout_seconds_from_budget(request.timeout_budget_ms);
        let invoke_result = invoker.invoke(AgentInvocation {
            provider_cli_bin: self.options.provider_cli_bin.clone(),
            agent_id: self.options.provider_agent_id.clone(),
            thinking: self.options.provider_thinking.clone(),
            session_key: session_key.clone(),
            timeout_seconds,
            prompt,
            // The production outer route supplies the validated Runtime key;
            // only the explicitly fenced legacy route derives an inner key.
            idempotency_key: provider_invocation_key
                .clone()
                .unwrap_or_else(|| legacy_provider_invocation_key(&request)),
            provider_invocation_key,
            agent_session_id,
            chat_request_key: None,
            route_label: route_label.map(ToOwned::to_owned),
        });
        self.active_requests.fetch_sub(1, Ordering::SeqCst);
        let latency_ms = started_at.elapsed().as_millis() as u64;

        match invoke_result {
            Ok(output) => match parse_provider_output(
                request.observation.agent_id.as_str(),
                &request,
                output.text.as_str(),
                strict_target,
            ) {
                Ok((decision, schema_repair_count)) => {
                    let (decision, module_command) = match decision {
                        ProviderDecision::ModuleCommand { module_command } => {
                            (ProviderDecision::Wait, Some(module_command))
                        }
                        ProviderDecision::ModuleCommandResponse { response } => {
                            (ProviderDecision::ModuleCommandResponse { response }, None)
                        }
                        decision => (decision, None),
                    };
                    let (decision, guardrail_note) = apply_profile_guardrails(&request, decision);
                    self.set_last_error(None);
                    let mut tool_trace = Vec::new();
                    if let Some(route_note) = output.route_note.clone() {
                        tool_trace.push(route_note);
                    }
                    if let Some(note) = guardrail_note.clone() {
                        tool_trace.push(note);
                    }
                    DecisionResponse {
                        decision,
                        module_command,
                        provider_error: None,
                        diagnostics: ProviderDiagnostics {
                            provider_id: Some(self.provider_id().to_string()),
                            provider_version: output.provider_version.clone(),
                            latency_ms: Some(latency_ms.max(output.duration_ms.unwrap_or(0))),
                            retry_count: 0,
                        },
                        trace_payload: ProviderTraceEnvelope {
                            provider_id: Some(self.provider_id().to_string()),
                            input_summary: Some(summarize_text(output.prompt.as_str(), 512)),
                            output_summary: Some(match (&output.route_note, &guardrail_note) {
                                (Some(route_note), Some(note)) => format!(
                                    "{}; {}; model_output={}",
                                    route_note,
                                    note,
                                    summarize_text(output.text.as_str(), 512)
                                ),
                                (Some(route_note), None) => format!(
                                    "{}; model_output={}",
                                    route_note,
                                    summarize_text(output.text.as_str(), 512)
                                ),
                                (None, Some(note)) => format!(
                                    "{}; model_output={}",
                                    note,
                                    summarize_text(output.text.as_str(), 512)
                                ),
                                (None, None) => summarize_text(output.text.as_str(), 512),
                            }),
                            latency_ms: Some(latency_ms.max(output.duration_ms.unwrap_or(0))),
                            transcript: vec![
                                ProviderTranscriptEntry {
                                    role: "user".to_string(),
                                    content: summarize_text(output.prompt.as_str(), 4000),
                                },
                                ProviderTranscriptEntry {
                                    role: "assistant".to_string(),
                                    content: summarize_text(output.text.as_str(), 4000),
                                },
                            ],
                            tool_trace,
                            token_usage: Some(ProviderTokenUsage {
                                prompt_tokens: output.prompt_tokens,
                                completion_tokens: output.completion_tokens,
                                total_tokens: output.total_tokens,
                            }),
                            cost_cents: None,
                            upstream_trace: output.upstream_trace.clone(),
                            schema_repair_count,
                        },
                        memory_write_intents: Vec::new(),
                    }
                }
                Err(err) => {
                    if strict_target {
                        let detail =
                            format!("invalid_action_schema: bridge_model_output_invalid: {err}");
                        self.set_last_error(Some(detail.clone()));
                        return strict_model_output_error_response(
                            self.provider_id(),
                            &output,
                            latency_ms,
                            detail,
                        );
                    }
                    let detail = format!("bridge_model_output_invalid: {err}");
                    self.set_last_error(Some(detail.clone()));
                    legacy_model_output_error_response(
                        self.provider_id(),
                        &request,
                        &output,
                        latency_ms,
                        detail,
                    )
                }
            },
            Err(err) => {
                let detail = format!("provider_gateway_unreachable: {err}");
                self.set_last_error(Some(detail.clone()));
                self.provider_error_response(
                    "provider_gateway_unreachable",
                    detail,
                    true,
                    Some(latency_ms),
                    Some("decision invocation failed".to_string()),
                    Some(provider_error_upstream_trace(err.as_str())),
                )
            }
        }
    }

    fn handle_mock_decision(&self, request: DecisionRequest) -> DecisionResponse {
        self.set_last_error(None);
        let decision = deterministic_mock_decision(&request);
        let action_label = provider_decision_label(&decision);
        DecisionResponse {
            decision,
            module_command: None,
            provider_error: None,
            diagnostics: ProviderDiagnostics {
                provider_id: Some(self.provider_id().to_string()),
                provider_version: Some(format!("{}-mock", env!("CARGO_PKG_VERSION"))),
                latency_ms: Some(0),
                retry_count: 0,
            },
            trace_payload: ProviderTraceEnvelope {
                provider_id: Some(self.provider_id().to_string()),
                input_summary: Some(format!(
                    "deterministic_mock request agent={} world_time={}",
                    request.observation.agent_id, request.observation.world_time
                )),
                output_summary: Some(format!(
                    "deterministic_mock decision={action_label}; no_provider_cli=true; no_billing=true; no_quota=true"
                )),
                latency_ms: Some(0),
                transcript: Vec::new(),
                tool_trace: vec![
                    "deterministic_mock=no_provider_cli".to_string(),
                    "no_billing=true".to_string(),
                    "no_quota=true".to_string(),
                ],
                token_usage: None,
                cost_cents: None,
                upstream_trace: None,
                schema_repair_count: 0,
            },
            memory_write_intents: Vec::new(),
        }
    }

    fn provider_error_response(
        &self,
        code: impl Into<String>,
        message: impl Into<String>,
        retryable: bool,
        latency_ms: Option<u64>,
        output_summary: Option<String>,
        upstream_trace: Option<Value>,
    ) -> DecisionResponse {
        DecisionResponse {
            decision: ProviderDecision::Wait,
            module_command: None,
            provider_error: Some(ProviderErrorEnvelope {
                code: code.into(),
                message: message.into(),
                retryable,
            }),
            diagnostics: ProviderDiagnostics {
                provider_id: Some(self.provider_id().to_string()),
                provider_version: Some(env!("CARGO_PKG_VERSION").to_string()),
                latency_ms,
                retry_count: 0,
            },
            trace_payload: ProviderTraceEnvelope {
                provider_id: Some(self.provider_id().to_string()),
                input_summary: None,
                output_summary,
                latency_ms,
                transcript: Vec::new(),
                tool_trace: Vec::new(),
                token_usage: None,
                cost_cents: None,
                upstream_trace,
                schema_repair_count: 0,
            },
            memory_write_intents: Vec::new(),
        }
    }
}
