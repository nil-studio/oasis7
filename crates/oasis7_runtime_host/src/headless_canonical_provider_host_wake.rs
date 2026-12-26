//! Wait admission and canonical wake resume support for `HeadlessCanonicalProviderHost`.
use super::{
    HeadlessCanonicalProviderHost, PendingWaitTurn, PreparedResumeCandidate, ProviderContextState,
    RuntimeProviderActionContext,
};
use crate::cognition_policy::{ContinuationAuthorityContextV1, ContinuationCurrentContextV1};
use crate::hosted_service_cognition_primitives::{
    build_hosted_wait_proposal_parts, build_service_provider_context, builtin_cognition_settings,
    observe_service_projection_agent, provider_policy_context_digest, provider_settings_from_env,
    provider_wait_precondition_digest, runtime_continuation_for_projected_wake,
};
use crate::hosted_service_reconciliation::runtime_provider_context_digest;
use oasis7_agent_api::{
    ContinuationProposalV1 as SimulatorContinuationProposalV1, ProviderDecision,
    cognition_response_digest,
};
use oasis7_runtime::{
    AgentContinuation, CognitionContextDigestsV1, CognitionContinuationResumeRequestV1,
    CognitionWakeHandoffResultV1,
};
use oasis7_simulator::Action as SimulatorAction;
use oasis7_world_service::SchedulerOperationV1;
use serde_json::Value;

impl HeadlessCanonicalProviderHost {
    pub fn prepare_canonical_wait_provider_response(
        &mut self,
        agent_id: &str,
        observation_action: SimulatorAction,
        ticks: u64,
    ) -> Result<Value, String> {
        if ticks == 0 {
            return Err("canonical Wait fixture requires positive ticks".into());
        }
        let value = self.prepare_canonical_provider_response(agent_id, observation_action)?;
        let mut cognition: RuntimeProviderActionContext =
            serde_json::from_value(value).map_err(|error| error.to_string())?;
        cognition.response.base_decision_response.decision = ProviderDecision::WaitTicks { ticks };
        cognition.response.response_digest =
            cognition_response_digest(&cognition.response.base_decision_response);
        serde_json::to_value(cognition).map_err(|error| error.to_string())
    }

    pub fn canonical_provider_wait_proposal(
        &self,
        agent_id: &str,
    ) -> Result<SimulatorContinuationProposalV1, String> {
        let mut proposals = self
            .provider_continuation_proposals
            .values()
            .filter(|proposal| proposal.agent_id == agent_id && proposal.source == "provider_wait");
        let proposal = proposals
            .next()
            .cloned()
            .ok_or("real provider Wait has not produced an original proposal")?;
        if proposals.next().is_some() {
            return Err("multiple provider Wait proposals require explicit selection".into());
        }
        proposal.validate().map_err(|error| error.to_string())?;
        Ok(proposal)
    }

    pub(super) fn begin_wait_admission(
        &mut self,
        cognition: RuntimeProviderActionContext,
    ) -> Result<(), String> {
        let agent_id = cognition.request.request_context.agent_subject.clone();
        let projection = self
            .verified_view
            .as_ref()
            .ok_or("test requires signed canonical view")?
            .projection();
        let observation = observe_service_projection_agent(projection, &agent_id)?;
        let (simulator, runtime, current) = build_hosted_wait_proposal_parts(
            &cognition.request.turn_context,
            &cognition.request.request_context,
            &cognition.response.base_decision_response.decision,
            observation,
        )?;
        let runner = self
            .runner
            .as_mut()
            .ok_or("provider Wait runner is unavailable")?;
        runner
            .submit_continuation_proposal_with_current_context(
                &agent_id,
                simulator.clone(),
                &current,
            )
            .map_err(|error| format!("provider Wait Harness admission failed: {error}"))?;
        self.provider_continuation_proposals
            .insert(simulator.continuation_proposal_id.clone(), simulator);
        self.persist_lineage()?;
        self.pending_wait = Some(PendingWaitTurn {
            cognition,
            current_context: current,
            runtime_proposal: runtime,
            admitted: None,
        });
        Ok(())
    }

    pub(super) fn drive_pending_wait(&mut self) -> Result<(), String> {
        let pending = self
            .pending_wait
            .as_ref()
            .ok_or("pending Wait admission missing")?;
        let request = pending.cognition.request.request_context.clone();
        let agent_id = request.agent_subject.clone();

        if pending.admitted.is_none() {
            let proposal = pending.runtime_proposal.clone();
            let current = pending.current_context.clone();
            let receipt = self.run_scheduler_operation(
                &request,
                "admit_wait",
                SchedulerOperationV1::AdmitContinuation(proposal),
                None,
            )?;
            let admitted: AgentContinuation = serde_json::from_value(receipt)
                .map_err(|error| format!("canonical provider Wait receipt invalid: {error}"))?;
            self.runner
                .as_mut()
                .ok_or("provider Wait runner missing")?
                .apply_runtime_continuation_projection_with_current_context(
                    &agent_id,
                    admitted.clone(),
                    &current,
                )
                .map_err(|error| {
                    format!("provider Wait Runtime projection failed after admission: {error}")
                })?;
            if let Some(wait) = self.pending_wait.as_mut() {
                wait.admitted = Some(admitted);
            }
        }

        let lease = self
            .pending_wait
            .as_ref()
            .and_then(|w| w.cognition.cognition_lease.clone())
            .ok_or("canonical Wait cognition lease missing")?;
        self.run_scheduler_operation(
            &request,
            "settle",
            SchedulerOperationV1::SettleLease {
                lease_id: lease.lease_id.clone(),
                consumed_amount: lease.reserved_amount,
            },
            None,
        )?;
        self.refresh_view(None)?;
        let projection = self
            .verified_view
            .as_ref()
            .ok_or("canonical Wait verified projection missing")?
            .projection();
        let proposal = self.canonical_provider_wait_proposal(&agent_id)?;
        let runtime = projection
            .continuations
            .iter()
            .find(|entry| {
                entry.continuation_proposal_id == proposal.continuation_proposal_id
                    && entry.agent_id == agent_id
                    && entry.agent_session_id == request.agent_session_id
                    && entry.agent_turn_id == request.agent_turn_id
                    && entry.decision_request_id == request.decision_request_id
                    && entry.origin_turn_id == request.agent_turn_id
                    && entry.origin_request_digest == request.request_digest.to_string()
            })
            .ok_or("canonical Wait admitted projection identity mismatch")?;
        let context = projection
            .continuation_contexts
            .get(&runtime.continuation_id)
            .ok_or("canonical Wait verified continuation authority missing")?;
        let authority = ContinuationAuthorityContextV1 {
            baseline_observation_digest: context.baseline_observation_digest.clone(),
            goal_digest: context.goal_digest.clone(),
            policy_digest: context.policy_digest.clone(),
            precondition_digest: context.precondition_digest.clone(),
        };
        self.runner
            .as_ref()
            .ok_or("canonical Wait Harness runner missing")?
            .validate_active_continuation_with_authority(&agent_id, &authority, runtime)
            .map_err(|error| {
                format!("canonical Wait Harness admission validation failed: {error}")
            })?;
        self.provider_cognition_leases.remove(&agent_id);
        self.pending_wait = None;
        self.persist_lineage()
    }

    pub fn prepare_canonical_wake_provider_response(
        &mut self,
        agent_id: &str,
        action: SimulatorAction,
        original_proposal: SimulatorContinuationProposalV1,
    ) -> Result<Value, String> {
        if self.pending_wait.is_some() {
            return Err("canonical Wait closure remains pending before wake preparation".into());
        }
        original_proposal
            .validate()
            .map_err(|error| error.to_string())?;
        let base_value = self.prepare_canonical_provider_response(agent_id, action)?;
        let mut cognition: RuntimeProviderActionContext =
            serde_json::from_value(base_value).map_err(|error| error.to_string())?;
        self.provider_continuation_proposals.insert(
            original_proposal.continuation_proposal_id.clone(),
            original_proposal.clone(),
        );
        let projection = self
            .verified_view
            .as_ref()
            .ok_or("canonical wake projection missing")?
            .projection()
            .clone();
        let existing_wake_id = self
            .pending_resumes
            .iter()
            .find(|(_, candidate)| candidate.context.request_context.agent_subject == agent_id)
            .map(|(wake_id, _)| wake_id.clone());
        let wake_id = if let Some(existing_id) = existing_wake_id {
            existing_id
        } else {
            let wake = projection
                .scheduler_wakes
                .iter()
                .find(|w| w.agent_id == agent_id)
                .cloned()
                .ok_or("test requires a real canonical selected wake")?;
            let authority = projection
                .agent_context
                .as_ref()
                .filter(|ctx| ctx.agent_id == agent_id)
                .ok_or("test requires authorized Agent capability context")?;
            let binding = projection
                .runtime_binding
                .clone()
                .ok_or("test requires canonical binding")?;
            let session = authority
                .capability_invocation_context
                .presenter
                .session_id
                .clone()
                .ok_or("canonical provider session missing")?;
            let observation = observe_service_projection_agent(&projection, agent_id)?;
            let settings = match provider_settings_from_env()? {
                Some(settings) => settings,
                None => builtin_cognition_settings(agent_id)?,
            };
            let (simulator_proposal, runtime_proposal) =
                runtime_continuation_for_projected_wake(&projection, &wake, &session, 2)?;
            let goal_override = projection
                .canonical_agent_chat
                .as_ref()
                .filter(|chat| chat.agent_id == agent_id)
                .and_then(|chat| chat.goal.as_ref())
                .filter(|goal| matches!(goal.status.as_str(), "accepted" | "blocked"))
                .map(|goal| goal.message.clone());
            let (turn_context, request_context) = build_service_provider_context(
                &session,
                2,
                agent_id,
                observation.clone(),
                &settings,
                binding,
                authority.capability_catalog.clone(),
                authority.capability_invocation_context.clone(),
                Some(&simulator_proposal),
                &self.memory_store,
                goal_override,
            )?;
            let current_context = ContinuationCurrentContextV1::from_observation(
                observation.clone(),
                &turn_context.goal_snapshot,
                provider_policy_context_digest(&request_context),
                provider_wait_precondition_digest(&observation),
            );
            let predecessor_proposal_id = projection
                .continuations
                .iter()
                .find(|entry| entry.continuation_id == wake.continuation_id)
                .map(|entry| entry.continuation_proposal_id.clone())
                .unwrap_or_else(|| original_proposal.continuation_proposal_id.clone());
            self.provider_continuation_proposals.insert(
                simulator_proposal.continuation_proposal_id.clone(),
                simulator_proposal.clone(),
            );
            self.persist_lineage()?;
            let selected_wake_id = wake.wake_id.clone();
            self.pending_resumes.insert(
                selected_wake_id.clone(),
                PreparedResumeCandidate {
                    context: ProviderContextState {
                        turn_context,
                        request_context,
                    },
                    current_context,
                    simulator_proposal,
                    runtime_proposal,
                    predecessor_proposal_id,
                },
            );
            selected_wake_id
        };

        let candidate = &self.pending_resumes[&wake_id];
        let request_context = candidate.context.request_context.clone();
        let turn_context = candidate.context.turn_context.clone();
        let current_context = candidate.current_context.clone();
        let simulator_proposal = candidate.simulator_proposal.clone();
        let runtime_proposal = candidate.runtime_proposal.clone();
        let predecessor_proposal_id = candidate.predecessor_proposal_id.clone();

        let operation = SchedulerOperationV1::ResumeWake {
            wake_id: wake_id.clone(),
            proposal: runtime_proposal,
            budget_spent: 1,
            resume: CognitionContinuationResumeRequestV1 {
                agent_session_id: request_context.agent_session_id.clone(),
                agent_turn_id: request_context.agent_turn_id.clone(),
                decision_request_id: request_context.decision_request_id.clone(),
                request_digest: request_context.request_digest.to_string(),
                context_digest: runtime_provider_context_digest(&request_context),
            },
            current_context: CognitionContextDigestsV1 {
                baseline_observation_digest: current_context
                    .authority
                    .baseline_observation_digest
                    .clone(),
                goal_digest: current_context.authority.goal_digest.clone(),
                policy_digest: current_context.authority.policy_digest.clone(),
                precondition_digest: current_context.authority.precondition_digest.clone(),
            },
        };
        let receipt = self.run_scheduler_operation(
            &request_context,
            &format!("resume:{wake_id}"),
            operation,
            Some((
                ProviderContextState {
                    turn_context: turn_context.clone(),
                    request_context: request_context.clone(),
                },
                current_context.clone(),
            )),
        )?;
        let resumed: CognitionWakeHandoffResultV1 = serde_json::from_value(receipt)
            .map_err(|error| format!("canonical wake resume receipt invalid: {error}"))?;
        if let Some(runner) = self.runner.as_mut() {
            runner
                .reconcile_runtime_wake_with_current_context(
                    agent_id,
                    &current_context,
                    &resumed.continuation,
                    resumed
                        .replanned_continuation
                        .as_ref()
                        .map(|_| simulator_proposal),
                )
                .map_err(|error| {
                    format!("Harness wake reconciliation failed {}: {error}", wake_id)
                })?;
        }
        self.provider_continuation_proposals
            .remove(&predecessor_proposal_id);
        self.pending_resumes.remove(&wake_id);
        self.persist_lineage()?;

        cognition.request = ProviderContextState {
            turn_context,
            request_context: request_context.clone(),
        };
        cognition.response.agent_session_id = request_context.agent_session_id.clone();
        cognition.response.agent_turn_id = request_context.agent_turn_id.clone();
        cognition.response.decision_request_id = request_context.decision_request_id.clone();
        cognition.response.retry_seq = request_context.retry_seq;
        cognition.response.transport_attempt = request_context.transport_attempt;
        cognition.response.request_digest = request_context.request_digest;
        serde_json::to_value(cognition).map_err(|error| error.to_string())
    }
}
