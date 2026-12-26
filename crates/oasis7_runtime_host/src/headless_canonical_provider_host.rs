//! Headless canonical service-agent cognition host for cross-crate QA conformance suites.
use crate::agent::AgentDecision;
use crate::agent_execution::async_agent_runner::{AsyncAgentRunner, AsyncTurnLifecycle};
use crate::agent_execution::continuous_agent_harness::{
    ContinuousAgentRequestContextV1, ContinuousAgentResponseContextV1,
    ContinuousAgentTurnContextV1, FeedbackEnvelopeV1,
};
use crate::cognition_policy::{ContinuationCurrentContextV1, MemoryWriteStore};
use crate::decision_provider::{
    DecisionResponse, MemoryWriteIntent, MockDecisionProvider, ProviderBackedAgentBehavior,
};
use crate::feedback::restore_preverified;
use crate::harness_authority::RuntimeWorldAuthority;
use crate::hosted_service_cognition_primitives::{
    build_service_provider_context, builtin_cognition_settings, observe_service_projection_agent,
    provider_cognition_lease_request_for_service, provider_phase1_action_catalog,
    provider_settings_from_env, validate_service_release_receipt_fields,
};
use crate::hosted_service_reconciliation::runtime_provider_context_digest;
use crate::runner::RuntimeRunnerHostExt;
use oasis7_agent_api::{
    CONTINUOUS_AGENT_CONTEXT_DISCRIMINATOR, CONTINUOUS_AGENT_CONTEXT_VERSION,
    ContinuationProposalV1 as SimulatorContinuationProposalV1, ProviderDecision,
    cognition_response_digest,
};
use oasis7_client_api::world_service::{
    CommitRef, IntentOutcome, LookupIntentRequest, ReadWorldViewRequest, RequestCorrelation,
    SubmitIntentRequest, SubmitObservation, WORLD_SERVICE_CONTRACT_VERSION,
};
use oasis7_runtime::{
    AgentContinuation, CognitionContinuationProposalV1, CognitionLeaseV1,
    RuntimeCognitionBaseBindingV1, RuntimeReceiptLineageV1, World as RuntimeWorld,
};
use oasis7_simulator::Action as SimulatorAction;
use oasis7_world_service::{
    SchedulerIntentV1, SchedulerOperationV1, WorldServicePayloadV1, authority,
    client::{
        RemoteWorldServiceClient, WorldServiceAgentSignerConfig, WorldServiceClientConfig,
        WorldServicePort,
    },
    derive_correlation,
    verified_view::VerifiedWorldView,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

#[path = "headless_canonical_provider_host_act.rs"]
mod act_support;
#[path = "headless_canonical_provider_host_wake.rs"]
mod wake_support;

#[derive(Clone, Debug, Default)]
pub struct HeadlessCanonicalProviderHostConfig {
    pub world_service: Option<WorldServiceClientConfig>,
    pub world_service_agent_signer: Option<WorldServiceAgentSignerConfig>,
    pub provider_lineage_store: Option<PathBuf>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub(super) struct ProviderContextState {
    pub(super) turn_context: ContinuousAgentTurnContextV1,
    pub(super) request_context: ContinuousAgentRequestContextV1,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub(super) struct RuntimeProviderActionContext {
    pub(super) request: ProviderContextState,
    pub(super) response: ContinuousAgentResponseContextV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) cognition_lease: Option<CognitionLeaseV1>,
    #[serde(default)]
    pub(super) memory_write_intents: Vec<MemoryWriteIntent>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub(super) struct PendingProviderSchedulerIntent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) resume_context: Option<ProviderContextState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) resume_current_context: Option<ContinuationCurrentContextV1>,
    pub(super) correlation: RequestCorrelation,
    pub(super) payload: WorldServicePayloadV1,
    #[serde(default)]
    pub(super) dispatched: bool,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub(super) struct PendingFeedbackAck {
    pub(super) correlation: RequestCorrelation,
    pub(super) payload: WorldServicePayloadV1,
    pub(super) original_feedback: Value,
    pub(super) receipt_lineage: RuntimeReceiptLineageV1,
    pub(super) delivered: bool,
    pub(super) issued: bool,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub(super) struct PendingProviderServiceIntent {
    pub(super) correlation: RequestCorrelation,
    pub(super) payload: WorldServicePayloadV1,
    pub(super) cognition: RuntimeProviderActionContext,
    pub(super) action: SimulatorAction,
    #[serde(default)]
    pub(super) dispatched: bool,
    #[serde(default)]
    pub(super) lease_settled: bool,
    #[serde(default)]
    pub(super) feedback_ack: Option<PendingFeedbackAck>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ProviderTerminalState {
    pub(super) agent_id: String,
    pub(super) agent_session_id: String,
    pub(super) agent_turn_id: String,
    pub(super) decision_request_id: String,
    pub(super) request_digest: String,
    pub(super) status: String,
    pub(super) reject_reason: Option<String>,
    pub(super) feedback_id: Option<String>,
    pub(super) feedback: Option<FeedbackEnvelopeV1>,
}

pub(super) struct PendingWaitTurn {
    pub(super) cognition: RuntimeProviderActionContext,
    pub(super) current_context: ContinuationCurrentContextV1,
    pub(super) runtime_proposal: CognitionContinuationProposalV1,
    pub(super) admitted: Option<AgentContinuation>,
}

pub(super) struct PreparedResumeCandidate {
    pub(super) context: ProviderContextState,
    pub(super) current_context: ContinuationCurrentContextV1,
    pub(super) simulator_proposal: SimulatorContinuationProposalV1,
    pub(super) runtime_proposal: CognitionContinuationProposalV1,
    pub(super) predecessor_proposal_id: String,
}

pub struct HeadlessCanonicalProviderHost {
    pub(super) config: HeadlessCanonicalProviderHostConfig,
    pub(super) client: Option<RemoteWorldServiceClient>,
    pub(super) world: RuntimeWorld,
    pub(super) verified_view: Option<VerifiedWorldView>,
    pub(super) runner: Option<AsyncAgentRunner>,
    pub(super) memory_store: MemoryWriteStore,
    pub(super) provider_cognition_leases: BTreeMap<String, CognitionLeaseV1>,
    pub(super) provider_scheduler_pending: BTreeMap<String, PendingProviderSchedulerIntent>,
    pub(super) provider_service_pending: BTreeMap<String, PendingProviderServiceIntent>,
    pub(super) provider_continuation_proposals: BTreeMap<String, SimulatorContinuationProposalV1>,
    pub(super) provider_terminal_states: BTreeMap<String, ProviderTerminalState>,
    prefix_committed_digests: BTreeSet<String>,
    active_turn: Option<RuntimeProviderActionContext>,
    pub(super) pending_wait: Option<PendingWaitTurn>,
    pub(super) pending_resumes: BTreeMap<String, PreparedResumeCandidate>,
    pending_release_agents: BTreeSet<String>,
}

impl HeadlessCanonicalProviderHost {
    pub fn new(config: HeadlessCanonicalProviderHostConfig) -> Result<Self, String> {
        if config.world_service.is_none() && config.world_service_agent_signer.is_some() {
            return Err("Agent signer requires a world service connection".into());
        }
        let client = config
            .world_service
            .as_ref()
            .cloned()
            .map(RemoteWorldServiceClient::new)
            .transpose()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            config,
            client,
            world: crate::world::new_production_hardened(),
            verified_view: None,
            runner: None,
            memory_store: MemoryWriteStore::default(),
            provider_cognition_leases: BTreeMap::new(),
            provider_scheduler_pending: BTreeMap::new(),
            provider_service_pending: BTreeMap::new(),
            provider_continuation_proposals: BTreeMap::new(),
            provider_terminal_states: BTreeMap::new(),
            prefix_committed_digests: BTreeSet::new(),
            active_turn: None,
            pending_wait: None,
            pending_resumes: BTreeMap::new(),
            pending_release_agents: BTreeSet::new(),
        })
    }

    pub(super) fn ensure_lineage_store(&self) -> Result<(), String> {
        if self.config.provider_lineage_store.is_none() {
            return Err(
                "fresh service Agent admission requires an explicit App-private provider lineage store (--provider-lineage-store)"
                    .into(),
            );
        }
        Ok(())
    }

    pub(super) fn persist_lineage(&self) -> Result<(), String> {
        let Some(path) = self.config.provider_lineage_store.as_ref() else {
            return Ok(());
        };
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let payload = serde_json::json!({
            "schema_version": 3,
            "provider_scheduler_pending": self.provider_scheduler_pending,
            "provider_service_pending": self.provider_service_pending,
            "provider_cognition_leases": self.provider_cognition_leases,
            "provider_continuation_proposals": self.provider_continuation_proposals,
            "provider_terminal_states": self.provider_terminal_states,
            "memory_store": self.memory_store,
        });
        let bytes = serde_json::to_vec_pretty(&payload).map_err(|error| error.to_string())?;
        std::fs::write(path, bytes).map_err(|error| error.to_string())
    }

    pub(super) fn refresh_view(&mut self, min_commit: Option<CommitRef>) -> Result<(), String> {
        let client = self
            .client
            .as_ref()
            .ok_or("test requires actual service client")?;
        let view = client
            .read_view(ReadWorldViewRequest {
                observation_nonce: None,
                formal_anchor: None,
                contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                world: client.config().expected_world.clone(),
                scope_id: client.config().scope_id.clone(),
                min_commit,
                fixed_commit: None,
                deadline_unix_ms: None,
            })
            .map_err(|error| error.to_string())?;
        self.verified_view = Some(view);
        Ok(())
    }

    pub fn summary(&self) -> Value {
        serde_json::json!({
            "pending_intent_count": self.provider_service_pending.len(),
            "native_runner_present": self.runner.is_some(),
            "pending_action_count": 0,
            "terminal_states": self.provider_terminal_states,
            "memory_store": self.memory_store,
            "pending_wake_ids": Vec::<String>::new(),
            "mirrored_lease_count": self.provider_cognition_leases.len(),
            "mirrored_lease_identities": self.provider_cognition_leases.iter().take(16)
                .map(|(agent_id, lease)| serde_json::json!({
                    "agent_id": agent_id,
                    "lease_id": lease.lease_id,
                    "request_digest": lease.request_digest,
                    "matches_terminal_request": self.provider_terminal_states.get(agent_id)
                        .is_some_and(|terminal| terminal.request_digest == lease.request_digest),
                })).collect::<Vec<_>>(),
        })
    }

    pub fn prepare_canonical_provider_response(
        &mut self,
        agent_id: &str,
        action: SimulatorAction,
    ) -> Result<Value, String> {
        self.ensure_lineage_store()?;
        self.refresh_view(None)?;
        let projection = self
            .verified_view
            .as_ref()
            .ok_or("test requires signed canonical view")?
            .projection();
        let authority = projection
            .agent_context
            .as_ref()
            .filter(|context| context.agent_id == agent_id)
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
        let observation = observe_service_projection_agent(projection, agent_id)?;
        let settings = match provider_settings_from_env()? {
            Some(settings) => settings,
            None => builtin_cognition_settings(agent_id)?,
        };
        let goal_override = projection
            .canonical_agent_chat
            .as_ref()
            .filter(|chat| chat.agent_id == agent_id)
            .and_then(|chat| chat.goal.as_ref())
            .filter(|goal| matches!(goal.status.as_str(), "accepted" | "blocked"))
            .map(|goal| goal.message.clone());
        let (turn_context, request_context) = build_service_provider_context(
            &session,
            1,
            agent_id,
            observation,
            &settings,
            binding,
            authority.capability_catalog.clone(),
            authority.capability_invocation_context.clone(),
            None,
            &self.memory_store,
            goal_override,
        )?;
        if !matches!(&action, SimulatorAction::MoveAgent { .. }) {
            return Err("deterministic canonical provider fixture requires MoveAgent".into());
        }
        let mut response = DecisionResponse::wait("canonical-test-provider");
        response.decision = ProviderDecision::Act {
            action_ref: "move_agent".into(),
            action,
        };
        let response_context = ContinuousAgentResponseContextV1 {
            response_digest: cognition_response_digest(&response),
            base_decision_response: response,
            context_discriminator: CONTINUOUS_AGENT_CONTEXT_DISCRIMINATOR.into(),
            context_version: CONTINUOUS_AGENT_CONTEXT_VERSION,
            agent_session_id: request_context.agent_session_id.clone(),
            agent_turn_id: request_context.agent_turn_id.clone(),
            decision_request_id: request_context.decision_request_id.clone(),
            retry_seq: request_context.retry_seq,
            transport_attempt: request_context.transport_attempt,
            request_digest: request_context.request_digest.clone(),
        };
        serde_json::to_value(RuntimeProviderActionContext {
            request: ProviderContextState {
                turn_context,
                request_context,
            },
            response: response_context,
            cognition_lease: None,
            memory_write_intents: Vec::new(),
        })
        .map_err(|error| error.to_string())
    }

    pub fn prepare_canonical_provider_response_with_memory(
        &mut self,
        agent_id: &str,
        action: SimulatorAction,
        intents: Vec<MemoryWriteIntent>,
    ) -> Result<Value, String> {
        self.ensure_lineage_store()?;
        let value = self.prepare_canonical_provider_response(agent_id, action)?;
        let mut context: RuntimeProviderActionContext =
            serde_json::from_value(value).map_err(|error| error.to_string())?;
        context.response.base_decision_response.memory_write_intents = intents.clone();
        context.response.response_digest =
            cognition_response_digest(&context.response.base_decision_response);
        context.memory_write_intents = intents;
        serde_json::to_value(context).map_err(|error| error.to_string())
    }

    pub(super) fn run_scheduler_operation(
        &mut self,
        request: &ContinuousAgentRequestContextV1,
        phase: &str,
        operation: SchedulerOperationV1,
        prepared: Option<(ProviderContextState, ContinuationCurrentContextV1)>,
    ) -> Result<Value, String> {
        let client = self
            .client
            .clone()
            .ok_or("canonical provider service missing")?;
        let signer = self
            .config
            .world_service_agent_signer
            .as_ref()
            .ok_or("explicit canonical Agent signer missing")?;
        let id = format!("{}:{phase}", request.provider_invocation_key());
        let (mut pending, existed) = if let Some(existing) =
            self.provider_scheduler_pending.get(&id).cloned()
        {
            (existing, true)
        } else {
            if phase == "reserve" || phase.starts_with("prefix:") || phase.starts_with("resume:") {
                self.ensure_lineage_store()?;
            }
            let b = if phase == "reserve" {
                &request.runtime_binding
            } else {
                self.verified_view
                    .as_ref()
                    .and_then(|view| view.projection().runtime_binding.as_ref())
                    .ok_or("canonical scheduler settlement requires verified current binding")?
            };
            let signed = authority::sign_read_request(
                "scheduler",
                SchedulerIntentV1 {
                    task_prefix_binding_revision: 0,
                    agent_id: request.agent_subject.clone(),
                    request_id: id.clone(),
                    delegation_generation: signer.delegation_generation,
                    captured_base_binding: RuntimeCognitionBaseBindingV1 {
                        world_id: b.world_id.clone(),
                        branch_id: b.branch_id.clone(),
                        finality_epoch: b.finality_epoch,
                        finality_block_hash: b
                            .finality_block_hash
                            .as_ref()
                            .map(ToString::to_string),
                        finality_status: b.finality_status.clone(),
                        base_tick: b.base_tick,
                        base_world_hash: b.base_world_hash.to_string(),
                        reorg_epoch: b.reorg_epoch,
                        runtime_manifest_hash: b.runtime_manifest_hash.to_string(),
                    },
                    operation,
                },
                &signer.private_key_hex,
            )?;
            let payload = WorldServicePayloadV1::Scheduler(signed);
            let correlation = derive_correlation(client.config().expected_world.clone(), &payload)?;
            let created = PendingProviderSchedulerIntent {
                resume_context: prepared.as_ref().map(|(ctx, _)| ctx.clone()),
                resume_current_context: prepared.map(|(_, cur)| cur),
                correlation,
                payload,
                dispatched: false,
            };
            self.provider_scheduler_pending
                .insert(id.clone(), created.clone());
            if let Err(error) = self.persist_lineage() {
                self.provider_scheduler_pending.remove(&id);
                return Err(error);
            }
            (created, false)
        };

        let lookup = if existed && pending.dispatched {
            let response = client
                .lookup(
                    LookupIntentRequest {
                        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                        key: pending.correlation.key.clone(),
                    },
                    pending.payload.clone(),
                )
                .map_err(|error| error.to_string())?;
            response
                .validate(&pending.correlation)
                .map_err(|error| error.to_string())?;
            Some(response)
        } else {
            None
        };
        let response = match lookup {
            Some(response) if !matches!(&response.outcome, IntentOutcome::Unknown) => response,
            _ => {
                pending.dispatched = true;
                self.provider_scheduler_pending
                    .insert(id.clone(), pending.clone());
                self.persist_lineage()?;
                match client
                    .submit(SubmitIntentRequest {
                        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                        correlation: pending.correlation.clone(),
                        deadline_unix_ms: None,
                        signed_payload: pending.payload.clone(),
                    })
                    .map_err(|error| error.to_string())?
                {
                    SubmitObservation::Response(response) => *response,
                    SubmitObservation::OutcomeUnknown(_) => {
                        return Err(
                            "canonical scheduler outcome unknown; original request retained".into(),
                        );
                    }
                }
            }
        };
        response
            .validate(&pending.correlation)
            .map_err(|error| error.to_string())?;
        match response.outcome {
            IntentOutcome::Committed { receipt, .. } => {
                self.provider_scheduler_pending.remove(&id);
                self.persist_lineage()?;
                Ok(receipt)
            }
            state @ (IntentOutcome::Received { .. } | IntentOutcome::Pending) => {
                Err(format!("canonical scheduler remains unresolved: {state:?}"))
            }
            IntentOutcome::Rejected { reason, .. } => {
                Err(format!("canonical scheduler rejected: {reason:?}"))
            }
            other => Err(format!(
                "canonical scheduler cannot complete original request: {other:?}"
            )),
        }
    }

    pub fn reserve_canonical_provider_context(&mut self, value: Value) -> Result<Value, String> {
        self.ensure_lineage_store()?;
        if self.verified_view.is_none() {
            self.refresh_view(None)?;
        }
        let mut cognition: RuntimeProviderActionContext =
            serde_json::from_value(value).map_err(|error| error.to_string())?;
        let lease_req =
            provider_cognition_lease_request_for_service(&cognition.request.request_context)?;
        let receipt = self.run_scheduler_operation(
            &cognition.request.request_context,
            "reserve",
            SchedulerOperationV1::ReserveLease(lease_req),
            None,
        )?;
        let lease: CognitionLeaseV1 = serde_json::from_value(receipt)
            .map_err(|error| format!("canonical cognition lease receipt invalid: {error}"))?;
        self.provider_cognition_leases.insert(
            cognition.request.request_context.agent_subject.clone(),
            lease.clone(),
        );
        cognition.cognition_lease = Some(lease);
        self.persist_lineage()?;
        serde_json::to_value(cognition).map_err(|error| error.to_string())
    }

    pub fn release_canonical_provider_context(&mut self, value: Value) -> Result<(), String> {
        self.ensure_lineage_store()?;
        self.refresh_view(None)?;
        let cognition: RuntimeProviderActionContext =
            serde_json::from_value(value).map_err(|error| error.to_string())?;
        let request = &cognition.request.request_context;
        let lease = cognition
            .cognition_lease
            .as_ref()
            .ok_or("test requires actually reserved canonical lease")?;
        let agent_id = request.agent_subject.clone();
        match self.run_scheduler_operation(
            request,
            "release",
            SchedulerOperationV1::ReleaseLease {
                lease_id: lease.lease_id.clone(),
            },
            None,
        ) {
            Ok(receipt) => {
                validate_service_release_receipt_fields(request, lease, receipt)?;
                self.provider_cognition_leases.remove(&agent_id);
                self.pending_release_agents.remove(&agent_id);
                self.persist_lineage()?;
                Ok(())
            }
            Err(error) => {
                self.pending_release_agents.insert(agent_id);
                Err(format!(
                    "cognition lease release before provider I/O failed for {}: {error}",
                    lease.lease_id
                ))
            }
        }
    }

    pub fn queue_canonical_provider_response(
        &mut self,
        cognition: Value,
        _action: SimulatorAction,
    ) -> Result<(), String> {
        self.ensure_lineage_store()?;
        self.refresh_view(None)?;
        let mut cognition: RuntimeProviderActionContext =
            serde_json::from_value(cognition).map_err(|error| error.to_string())?;
        let agent_id = cognition.request.request_context.agent_subject.clone();
        let digest = cognition.request.request_context.request_digest.to_string();
        let lease = match self
            .provider_cognition_leases
            .get(&agent_id)
            .filter(|lease| lease.request_digest == digest)
            .cloned()
        {
            Some(existing) => existing,
            None => {
                let req = provider_cognition_lease_request_for_service(
                    &cognition.request.request_context,
                )?;
                let receipt = self.run_scheduler_operation(
                    &cognition.request.request_context,
                    "reserve",
                    SchedulerOperationV1::ReserveLease(req),
                    None,
                )?;
                let lease: CognitionLeaseV1 = serde_json::from_value(receipt).map_err(|error| {
                    format!("canonical cognition lease receipt invalid: {error}")
                })?;
                self.provider_cognition_leases
                    .insert(agent_id.clone(), lease.clone());
                self.persist_lineage()?;
                lease
            }
        };
        if !self.prefix_committed_digests.contains(&digest) {
            let phase = format!(
                "prefix:{}",
                cognition.request.request_context.transport_attempt
            );
            let op = SchedulerOperationV1::ProviderPrefix {
                request: crate::feedback::request_context_to_api(
                    &cognition.request.request_context,
                ),
                context_digest: runtime_provider_context_digest(&cognition.request.request_context),
            };
            self.run_scheduler_operation(&cognition.request.request_context, &phase, op, None)?;
            self.prefix_committed_digests.insert(digest);
        }

        let projection = self
            .verified_view
            .as_ref()
            .ok_or("test requires signed canonical view")?
            .projection();
        let observation = observe_service_projection_agent(projection, &agent_id)?;
        let provider = MockDecisionProvider::with_scripted_responses(
            "canonical-test-provider",
            vec![Ok(cognition.response.base_decision_response.clone())],
        );
        let behavior = ProviderBackedAgentBehavior::new(
            agent_id.clone(),
            provider,
            provider_phase1_action_catalog(),
        )
        .require_continuous_request_context();
        let mut runner = AsyncAgentRunner::with_default_capacity();
        if let Some(history) = projection.feedback_history.as_ref() {
            restore_preverified(history, &agent_id, &mut runner)?;
        } else {
            let authority = RuntimeWorldAuthority::new(&self.world);
            runner
                .host_restore_feedback_history(&authority)
                .map_err(|error| error.to_string())?;
        }
        runner
            .register(behavior)
            .map_err(|error| format!("{error:?}"))?;
        runner.sync_logical_tick(cognition.request.request_context.runtime_binding.base_tick);
        runner
            .start_turn_with_request_context_and_observation_and_lease(
                &agent_id,
                observation,
                cognition.request.turn_context.clone(),
                cognition.request.request_context.clone(),
                lease.clone(),
            )
            .map_err(|error| format!("{error:?}"))?;
        cognition.cognition_lease = Some(lease);
        self.runner = Some(runner);
        self.active_turn = Some(cognition);
        self.persist_lineage()
    }

    pub fn poll_canonical_provider_response(&mut self) -> Result<(), String> {
        self.refresh_view(None)?;
        if self.recover_pending_releases()? {
            return Ok(());
        }
        if self.pending_wait.is_some() {
            return self.drive_pending_wait();
        }
        if !self.provider_service_pending.is_empty() {
            return self.drive_pending_act();
        }
        let Some(cognition) = self.active_turn.clone() else {
            return Ok(());
        };
        let outcomes = self
            .runner
            .as_mut()
            .ok_or("provider runner not initialized")?
            .poll_completed()
            .map_err(|error| format!("{error:?}"))?;
        let Some(outcome) = outcomes.into_iter().next() else {
            return Err("provider turn pending".into());
        };
        if outcome.lifecycle != AsyncTurnLifecycle::Completed {
            return Err(format!("provider turn failed: {:?}", outcome.feedback));
        }
        match outcome.decision {
            Some(AgentDecision::Act(action)) => {
                self.active_turn = None;
                self.begin_act_submission(cognition, action)?;
                self.drive_pending_act()
            }
            Some(AgentDecision::Wait) | Some(AgentDecision::WaitTicks(_)) => {
                self.active_turn = None;
                self.begin_wait_admission(cognition)?;
                self.drive_pending_wait()
            }
            other => Err(format!("unsupported test provider decision: {other:?}")),
        }
    }

    fn recover_pending_releases(&mut self) -> Result<bool, String> {
        let agents = self
            .pending_release_agents
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        if agents.is_empty() {
            return Ok(false);
        }
        let client = self
            .client
            .clone()
            .ok_or("canonical provider service missing")?;
        for agent_id in agents {
            let lease = self
                .provider_cognition_leases
                .get(&agent_id)
                .cloned()
                .ok_or("canonical release recovery original mirror missing")?;
            let id = format!("{}:release", lease.idempotency_key);
            let pending = self
                .provider_scheduler_pending
                .get(&id)
                .cloned()
                .ok_or("canonical release checkpoint missing")?;
            let response = client
                .lookup(
                    LookupIntentRequest {
                        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                        key: pending.correlation.key.clone(),
                    },
                    pending.payload.clone(),
                )
                .map_err(|error| error.to_string())?;
            response
                .validate(&pending.correlation)
                .map_err(|error| error.to_string())?;
            match response.outcome {
                IntentOutcome::Committed { receipt, .. } => {
                    let receipt_obj: oasis7_runtime::CognitionReceiptV1 =
                        serde_json::from_value(receipt)
                            .map_err(|error| format!("release receipt decode failed: {error}"))?;
                    receipt_obj
                        .validate()
                        .map_err(|error| format!("release receipt invalid: {error}"))?;
                    if receipt_obj.operation != "release"
                        || receipt_obj.status != oasis7_runtime::CognitionLeaseStatusV1::Released
                        || receipt_obj.lease_id != lease.lease_id
                        || receipt_obj.released_amount != lease.reserved_amount
                    {
                        return Err("canonical release receipt identity mismatch".into());
                    }
                    self.provider_cognition_leases.remove(&agent_id);
                    self.provider_scheduler_pending.remove(&id);
                    self.pending_release_agents.remove(&agent_id);
                    self.persist_lineage()?;
                }
                state => {
                    return Err(format!("canonical scheduler remains unresolved: {state:?}"));
                }
            }
        }
        Ok(true)
    }
}
