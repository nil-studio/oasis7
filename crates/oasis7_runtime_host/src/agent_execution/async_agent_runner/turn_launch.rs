//! Turn admission/launch entrypoints, `TurnStartOptions` consolidation, and replay lifecycle helpers.

use super::super::continuous_agent_harness::h_v1;
use super::*;
use serde_json::json;

struct TurnStartOptions {
    observation: Observation,
    context: Option<ContinuousAgentTurnContextV1>,
    request_context: Option<ContinuousAgentRequestContextV1>,
    cognition_lease: Option<CognitionLeaseV1>,
}

fn validate_correlated_production_contexts(
    agent_id: &str,
    context: &ContinuousAgentTurnContextV1,
    request_context: &ContinuousAgentRequestContextV1,
) -> Result<(), AsyncAgentRunnerError> {
    context
        .validate_for_agent(agent_id)
        .map_err(|error| AsyncAgentRunnerError::Cognition(error.to_string()))?;
    request_context
        .validate_production_lane()
        .map_err(|error| AsyncAgentRunnerError::Cognition(error.to_string()))?;
    if request_context.agent_subject != agent_id
        || request_context.agent_session_id != context.agent_session_id
        || request_context.agent_turn_id != context.agent_turn_id
        || request_context.decision_request_id != context.decision_request_id
        || request_context.request_digest != context.request_digest
    {
        return Err(AsyncAgentRunnerError::Cognition(
            "outer and reduced cognition contexts do not correlate".to_string(),
        ));
    }
    Ok(())
}

impl AsyncAgentRunner {
    /// Legacy compatibility lane. Production cognition must use
    /// `start_turn_with_request_context`; this method intentionally has no
    /// Runtime binding or retry lineage.
    pub fn start_turn(&mut self, agent_id: &str) -> Result<AsyncTurnId, AsyncAgentRunnerError> {
        let observation = default_observation(agent_id, self.logical_tick);
        self.start_turn_with_options(
            agent_id,
            TurnStartOptions {
                observation,
                context: None,
                request_context: None,
                cognition_lease: None,
            },
        )
    }

    /// Reduced V1 compatibility lane. Production target callers must provide
    /// the complete outer context with `start_turn_with_request_context`.
    pub fn start_turn_with_context(
        &mut self,
        agent_id: &str,
        context: ContinuousAgentTurnContextV1,
    ) -> Result<AsyncTurnId, AsyncAgentRunnerError> {
        let observation = default_observation(agent_id, self.logical_tick);
        self.start_compatibility_turn_with_context_and_observation(agent_id, observation, context)
    }

    /// Start an explicitly reduced, non-production turn while preserving the
    /// caller's simulator observation.
    pub fn start_compatibility_turn_with_context_and_observation(
        &mut self,
        agent_id: &str,
        observation: Observation,
        context: ContinuousAgentTurnContextV1,
    ) -> Result<AsyncTurnId, AsyncAgentRunnerError> {
        context
            .validate_for_agent(agent_id)
            .map_err(|error| AsyncAgentRunnerError::Cognition(error.to_string()))?;
        self.start_turn_with_options(
            agent_id,
            TurnStartOptions {
                observation,
                context: Some(context),
                request_context: None,
                cognition_lease: None,
            },
        )
    }

    /// Start a production-target provider turn with the complete trusted outer request.
    pub fn start_turn_with_request_context(
        &mut self,
        agent_id: &str,
        context: ContinuousAgentTurnContextV1,
        request_context: ContinuousAgentRequestContextV1,
    ) -> Result<AsyncTurnId, AsyncAgentRunnerError> {
        let observation = default_observation(agent_id, self.logical_tick);
        self.start_turn_with_request_context_and_observation(
            agent_id,
            observation,
            context,
            request_context,
        )
    }

    /// Start a production provider turn only after Runtime has reserved a cognition lease.
    pub fn start_turn_with_request_context_and_lease(
        &mut self,
        agent_id: &str,
        context: ContinuousAgentTurnContextV1,
        request_context: ContinuousAgentRequestContextV1,
        cognition_lease: CognitionLeaseV1,
    ) -> Result<AsyncTurnId, AsyncAgentRunnerError> {
        let observation = default_observation(agent_id, self.logical_tick);
        self.start_turn_with_request_context_and_observation_and_lease(
            agent_id,
            observation,
            context,
            request_context,
            cognition_lease,
        )
    }

    /// Observation-preserving form of [`Self::start_turn_with_request_context_and_lease`].
    pub fn start_turn_with_request_context_and_observation_and_lease(
        &mut self,
        agent_id: &str,
        observation: Observation,
        context: ContinuousAgentTurnContextV1,
        request_context: ContinuousAgentRequestContextV1,
        cognition_lease: CognitionLeaseV1,
    ) -> Result<AsyncTurnId, AsyncAgentRunnerError> {
        validate_correlated_production_contexts(agent_id, &context, &request_context)?;
        validate_cognition_lease_for_request(
            agent_id,
            &request_context,
            &cognition_lease,
            self.logical_tick,
        )?;
        self.start_turn_with_options(
            agent_id,
            TurnStartOptions {
                observation,
                context: Some(context),
                request_context: Some(request_context),
                cognition_lease: Some(cognition_lease),
            },
        )
    }

    pub fn start_turn_with_request_context_and_observation(
        &mut self,
        agent_id: &str,
        observation: Observation,
        context: ContinuousAgentTurnContextV1,
        request_context: ContinuousAgentRequestContextV1,
    ) -> Result<AsyncTurnId, AsyncAgentRunnerError> {
        validate_correlated_production_contexts(agent_id, &context, &request_context)?;
        self.start_turn_with_options(
            agent_id,
            TurnStartOptions {
                observation,
                context: Some(context),
                request_context: Some(request_context),
                cognition_lease: None,
            },
        )
    }

    pub(super) fn start_turn_with_context_and_observation_and_request(
        &mut self,
        agent_id: &str,
        observation: Observation,
        context: Option<ContinuousAgentTurnContextV1>,
        request_context: Option<ContinuousAgentRequestContextV1>,
        cognition_lease: Option<CognitionLeaseV1>,
    ) -> Result<AsyncTurnId, AsyncAgentRunnerError> {
        self.start_turn_with_options(
            agent_id,
            TurnStartOptions {
                observation,
                context,
                request_context,
                cognition_lease,
            },
        )
    }

    fn start_turn_with_options(
        &mut self,
        agent_id: &str,
        options: TurnStartOptions,
    ) -> Result<AsyncTurnId, AsyncAgentRunnerError> {
        let TurnStartOptions {
            observation,
            context,
            request_context,
            cognition_lease,
        } = options;
        if self
            .continuations
            .get(agent_id)
            .is_some_and(|continuation| {
                continuation.active
                    && !context.as_ref().is_some_and(|context| {
                        context.continuation.as_ref().is_some_and(|next| {
                            next.continuation_proposal_id
                                == continuation.proposal.continuation_proposal_id
                                && next.proposal_digest == continuation.proposal.proposal_digest
                                && next.agent_session_id == continuation.proposal.agent_session_id
                                && next.agent_turn_id == continuation.proposal.agent_turn_id
                                && next.decision_request_id
                                    == continuation.proposal.decision_request_id
                        })
                    })
            })
        {
            return Err(AsyncAgentRunnerError::AgentBusy(agent_id.to_string()));
        }
        if self.awaiting_runtime.contains_key(agent_id) {
            return Err(AsyncAgentRunnerError::AgentBusy(agent_id.to_string()));
        }
        let actor = self
            .actors
            .get(agent_id)
            .ok_or_else(|| AsyncAgentRunnerError::AgentNotRegistered(agent_id.to_string()))?;
        if observation.agent_id != agent_id {
            return Err(AsyncAgentRunnerError::AgentIdentityMismatch {
                expected: agent_id.to_string(),
                observed: observation.agent_id,
            });
        }
        if self.harness.provider_is_still_in_flight(agent_id) {
            return Err(AsyncAgentRunnerError::AgentBusy(agent_id.to_string()));
        }
        let turn_id = AsyncTurnId(self.next_turn_id);
        self.next_turn_id = self.next_turn_id.saturating_add(1);
        let harness_turn_id = if let Some(request_context) = request_context.as_ref() {
            let key = production_key_from_context(request_context);
            actor
                .control
                .install_production_input(
                    key.clone(),
                    observation,
                    context.clone().ok_or_else(|| {
                        AsyncAgentRunnerError::Cognition(
                            "production turn context is missing".to_string(),
                        )
                    })?,
                    request_context.clone(),
                )
                .map_err(|error| AsyncAgentRunnerError::Cognition(error.to_string()))?;
            match self
                .harness
                .start_turn(crate::agent_api_compat::request_context_to_api(
                    request_context,
                )) {
                Ok(harness_turn_id) => harness_turn_id,
                Err(error) => {
                    actor.control.clear_production_input(&key);
                    return Err(map_harness_error(error).with_agent(agent_id));
                }
            }
        } else {
            self.harness
                .start_compatibility_turn(HarnessCompatibilityTurnRequest {
                    agent_subject: agent_id.to_string(),
                    turn_context: context.clone(),
                    input: observation,
                })
                .map_err(|error| map_harness_error(error).with_agent(agent_id))?
        };
        self.harness_turns.insert(turn_id, harness_turn_id);
        self.turn_metadata.insert(
            turn_id,
            TurnMetadata {
                context: context.clone(),
                request_context: request_context.clone(),
            },
        );
        if request_context.is_none() {
            self.compatibility_turns
                .insert(turn_id, CompatibilityTurnRecord { harness_turn_id });
        }
        if let Some(lease) = cognition_lease {
            self.cognition_leases.insert(turn_id, lease);
        }
        self.active_turns = self.active_turns.saturating_add(1);
        Ok(turn_id)
    }

    pub(super) fn remember_runtime_feedback_replay(
        &mut self,
        feedback: &FeedbackEnvelopeV1,
        receipt_lineage: Option<RuntimeReceiptLineageV1>,
    ) {
        let partition = (
            feedback.agent_subject.clone(),
            feedback.agent_session_id.clone(),
        );
        let replay_key = (
            partition.0.clone(),
            partition.1.clone(),
            feedback.feedback_id.clone(),
        );
        let order = self
            .runtime_feedback_replay_order
            .entry(partition.clone())
            .or_default();
        if !order
            .iter()
            .any(|feedback_id| feedback_id == &feedback.feedback_id)
        {
            order.push_back(feedback.feedback_id.clone());
        }
        self.runtime_feedback_replays.insert(
            replay_key,
            RuntimeFeedbackReplayMetadata { receipt_lineage },
        );
        while order.len() > MAX_RUNTIME_FEEDBACK_REPLAY_ENTRIES {
            let Some(expired_id) = order.pop_front() else {
                break;
            };
            self.runtime_feedback_replays.remove(&(
                partition.0.clone(),
                partition.1.clone(),
                expired_id,
            ));
        }
    }

    pub(super) fn find_feedback_outcome(
        &self,
        agent_id: &str,
        feedback: &FeedbackEnvelopeV1,
    ) -> Option<AsyncAgentTurnOutcome> {
        let matches = |outcome: &&AsyncAgentTurnOutcome| {
            outcome.agent_id == agent_id
                && outcome.prepared_context.as_ref().is_some_and(|context| {
                    context.agent_session_id == feedback.agent_session_id
                        && context.agent_turn_id == feedback.agent_turn_id
                        && context.decision_request_id == feedback.decision_request_id
                })
        };
        self.awaiting_outcomes
            .values()
            .find(matches)
            .cloned()
            .or_else(|| self.completed.iter().rev().find(matches).cloned())
    }

    pub(super) fn release_runtime_turn(&mut self, agent_id: &str, turn_id: AsyncTurnId) {
        self.turn_metadata.remove(&turn_id);
        if let Some(record) = self.compatibility_turns.remove(&turn_id) {
            let _ = self
                .harness
                .release_compatibility_turn(record.harness_turn_id);
            self.harness_turns.remove(&turn_id);
        } else if let Some(harness_turn) = self.harness_turns.get(&turn_id).copied() {
            self.harness.release_turn(harness_turn);
        }
        self.awaiting_runtime.remove(agent_id);
        self.awaiting_outcomes.remove(&turn_id);
    }

    pub(super) fn invalidate_continuation_for_turn(
        &mut self,
        agent_id: &str,
        session_id: &str,
        turn_id: &str,
        request_id: &str,
        reason: ContinuationInvalidationReason,
    ) {
        let matches = self.continuations.get(agent_id).is_some_and(|handle| {
            handle.proposal.agent_session_id == session_id
                && handle.proposal.agent_turn_id == turn_id
                && handle.proposal.decision_request_id == request_id
        });
        if !matches {
            return;
        }
        if let Some(handle) = self.continuations.remove(agent_id) {
            let _ = self.continuation_harness.invalidate(handle, reason);
        }
    }

    /// Test helper: a provider that cooperatively waits until its actor is dropped.
    pub fn blocking_provider_fixture(agent_id: &str) -> Self {
        let mut runner = Self::with_default_capacity();
        let shutdown = Arc::new(AtomicBool::new(false));
        let behavior = BlockingProviderBehavior::new(agent_id.to_string(), Arc::clone(&shutdown));
        runner
            .register_boxed_with_shutdown(Box::new(behavior), Some(shutdown))
            .expect("fixture agent registration");
        runner
    }

    /// Test helper representing a built-in behavior.
    pub fn builtin_fixture(agent_id: &str) -> Self {
        let mut runner = Self::with_default_capacity();
        runner
            .register(BuiltinWaitBehavior::new(agent_id.to_string()))
            .expect("fixture agent registration");
        runner
    }

    /// Test helper using the real ProviderBackedAgentBehavior adapter and a deterministic mock response.
    pub fn provider_backed_fixture(agent_id: &str) -> Self {
        let mut runner = Self::with_default_capacity();
        let behavior = ProviderBackedAgentBehavior::new_legacy_compatibility(
            agent_id.to_string(),
            MockDecisionProvider::new("async-fixture-provider"),
            vec![ActionCatalogEntry::new("wait", "wait")],
        );
        runner
            .register(behavior)
            .expect("fixture agent registration");
        runner
    }
}

impl AsyncAgentTurnOutcome {
    pub fn feedback_for_runtime_status(
        &self,
        status: &str,
        runtime_receipt_id: Option<&str>,
    ) -> Result<FeedbackEnvelopeV1, AsyncAgentRunnerError> {
        let context = self.prepared_context.as_ref().ok_or_else(|| {
            AsyncAgentRunnerError::Cognition("runtime feedback requires a host context".to_string())
        })?;
        if !matches!(status, "pending" | "committed" | "rejected" | "failed") {
            return Err(AsyncAgentRunnerError::Cognition(
                "unknown Runtime feedback status".to_string(),
            ));
        }
        if status == "committed" && runtime_receipt_id.is_none() {
            return Err(AsyncAgentRunnerError::Cognition(
                "committed feedback requires a Runtime receipt".to_string(),
            ));
        }
        let runtime_receipt_id = runtime_receipt_id
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string);
        let feedback_id = h_v1(
            "oasis7.cognition.feedback.v1",
            &json!({
                "agent_id": context.agent_id,
                "agent_session_id": context.agent_session_id,
                "agent_turn_id": context.agent_turn_id,
                "decision_request_id": context.decision_request_id,
                "request_digest": context.request_digest,
                "status": status,
                "runtime_receipt_id": runtime_receipt_id,
            }),
        )
        .to_string();
        Ok(FeedbackEnvelopeV1 {
            feedback_id,
            feedback_seq: 1,
            agent_subject: context.agent_id.clone(),
            agent_session_id: context.agent_session_id.clone(),
            agent_turn_id: context.agent_turn_id.clone(),
            decision_request_id: context.decision_request_id.clone(),
            candidate_action_id: None,
            runtime_receipt_id,
            status: status.to_string(),
            request_digest: context.request_digest.clone(),
            reject_reason: (status != "committed").then(|| status.to_string()),
            // This helper is caller-side fixture plumbing.  A real Runtime
            // feedback projection must be supplied to
            // `consume_runtime_feedback_with_lineage`; never self-label this
            // envelope as authoritative.
            provenance: "harness_unverified".to_string(),
        })
    }
}
