//! Canonical Act submission, lease settlement, receipt-gated memory, and FeedbackAck closure.
use super::{
    HeadlessCanonicalProviderHost, PendingFeedbackAck, PendingProviderServiceIntent,
    ProviderTerminalState, RuntimeProviderActionContext,
};
use crate::cognition_policy::MemoryWriteStore;
use crate::decision_provider::DecisionResponseExplanation;
use crate::feedback::{CommittedFeedbackMemoryInput, with_committed_feedback_memory_transaction};
use crate::hosted_service_cognition_primitives::{
    provider_settings_from_env, simulator_move_action_to_runtime,
};
use crate::hosted_service_reconciliation::{
    ProviderServiceCognitionReceipt, VerifiedProviderServiceMemoryAuthority,
    build_provider_cognition_commit_inputs, decode_provider_service_receipt,
    original_act_requires_replay, validate_provider_service_receipt_payload,
};
use crate::provider_loopback_http::ProviderLoopbackHttpClient;
use oasis7_agent_api::h_v1;
use oasis7_client_api::world_service::{
    IntentOutcome, LookupIntentRequest, SubmitIntentRequest, SubmitObservation,
    WORLD_SERVICE_CONTRACT_VERSION,
};
use oasis7_runtime::RuntimeReceiptLineageV1;
use oasis7_simulator::Action as SimulatorAction;
use oasis7_world_service::{
    CognitionCausalProposalV1, CognitionIntentV1, FeedbackAckIntentV1, SchedulerOperationV1,
    WorldServicePayloadV1, authority, client::WorldServicePort, derive_correlation,
};
use serde_json::Value;

impl HeadlessCanonicalProviderHost {
    pub(super) fn begin_act_submission(
        &mut self,
        cognition: RuntimeProviderActionContext,
        simulator_action: SimulatorAction,
    ) -> Result<(), String> {
        let runtime_action = simulator_move_action_to_runtime(&simulator_action)
            .ok_or("canonical Agent action is unsupported by the registered codec")?;
        let client = self
            .client
            .as_ref()
            .ok_or("canonical provider service missing")?;
        let signer = self
            .config
            .world_service_agent_signer
            .as_ref()
            .ok_or("explicit Agent signer/delegation is required")?;
        let authority = self
            .verified_view
            .as_ref()
            .and_then(|view| view.projection().agent_context.as_ref())
            .ok_or("authorized canonical Agent view context missing")?;
        let (mut request, response_artifact) = build_provider_cognition_commit_inputs(
            &self.world,
            &cognition.request.request_context,
            &cognition.response,
        )?;
        if authority.agent_id != request.agent_id {
            return Err("canonical Agent view subject mismatch".into());
        }
        request.capability_snapshot_hash = authority.capability_snapshot_hash.clone();
        request.authority_context_hash = authority.authority_context_hash.clone();
        let explanation = cognition
            .response
            .base_decision_response
            .public_agency_explanation();
        let causal_proposal = CognitionCausalProposalV1 {
            expected_consequence: serde_json::json!({"status": explanation.status, "provenance": explanation.provenance, "prediction": explanation.expected_consequence}),
            stakes: serde_json::json!({"provenance": "agent_explanation_unverified", "summary": explanation.stakes}),
            alternative: serde_json::json!({"provenance": "agent_explanation_unverified", "alternatives": explanation.alternatives}),
            evidence_refs: vec![
                request.observation_digest.clone(),
                cognition
                    .request
                    .request_context
                    .memory_snapshot_digest
                    .to_string(),
            ],
            correction_refs: Vec::new(),
            reason: explanation.reason,
            dissent: explanation.dissent,
        };
        let intent = CognitionIntentV1 {
            request,
            action: runtime_action,
            response_artifact,
            delegation_generation: signer.delegation_generation,
            causal_proposal: Some(causal_proposal),
            task_fence: None,
        };
        let signed = authority::sign_read_request("cognition", intent, &signer.private_key_hex)?;
        let payload = WorldServicePayloadV1::Cognition(signed);
        let correlation = derive_correlation(client.config().expected_world.clone(), &payload)?;
        let agent_id = cognition.request.request_context.agent_subject.clone();
        let pending = PendingProviderServiceIntent {
            correlation,
            payload,
            cognition,
            action: simulator_action,
            dispatched: false,
            lease_settled: false,
            feedback_ack: None,
        };
        self.provider_service_pending.insert(agent_id, pending);
        self.persist_lineage()
    }

    pub(super) fn drive_pending_act(&mut self) -> Result<(), String> {
        let client = self
            .client
            .clone()
            .ok_or("canonical provider service missing")?;
        let agent_id = self
            .provider_service_pending
            .keys()
            .next()
            .cloned()
            .ok_or("pending service action missing")?;
        let mut pending = self.provider_service_pending[&agent_id].clone();
        let response = if pending.dispatched {
            let looked_up = client
                .lookup(
                    LookupIntentRequest {
                        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                        key: pending.correlation.key.clone(),
                    },
                    pending.payload.clone(),
                )
                .map_err(|error| error.to_string())?;
            if original_act_requires_replay(&looked_up, &pending.correlation)? {
                match client
                    .submit(SubmitIntentRequest {
                        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                        correlation: pending.correlation.clone(),
                        deadline_unix_ms: None,
                        signed_payload: pending.payload.clone(),
                    })
                    .map_err(|error| error.to_string())?
                {
                    SubmitObservation::Response(resp) => *resp,
                    SubmitObservation::OutcomeUnknown(_) => {
                        return Err("canonical cognition outcome unknown".into());
                    }
                }
            } else {
                looked_up
            }
        } else {
            pending.dispatched = true;
            self.provider_service_pending
                .insert(agent_id.clone(), pending.clone());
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
                SubmitObservation::Response(resp) => *resp,
                SubmitObservation::OutcomeUnknown(_) => {
                    return Err("canonical cognition outcome unknown".into());
                }
            }
        };
        response
            .validate(&pending.correlation)
            .map_err(|error| error.to_string())?;
        let (commit, raw_receipt) = match response.outcome {
            IntentOutcome::Committed { commit, receipt } => (*commit, receipt),
            state @ (IntentOutcome::Received { .. } | IntentOutcome::Pending) => {
                return Err(format!("canonical scheduler remains unresolved: {state:?}"));
            }
            other => return Err(format!("canonical cognition failed: {other:?}")),
        };
        let receipt = decode_provider_service_receipt(raw_receipt)?;
        validate_provider_service_receipt_payload(&pending.payload, &receipt)?;
        self.refresh_view(Some(commit))?;

        if !pending.lease_settled {
            let lease = pending
                .cognition
                .cognition_lease
                .as_ref()
                .ok_or("pending cognition lease missing")?;
            self.run_scheduler_operation(
                &pending.cognition.request.request_context,
                "settle",
                SchedulerOperationV1::SettleLease {
                    lease_id: lease.lease_id.clone(),
                    consumed_amount: lease.reserved_amount,
                },
                None,
            )?;
            self.provider_cognition_leases.remove(&agent_id);
            pending.lease_settled = true;
            self.provider_service_pending
                .insert(agent_id.clone(), pending.clone());
            self.persist_lineage()?;
        }

        self.finalize_act_feedback_and_ack(&agent_id, pending, &receipt)
    }

    fn finalize_act_feedback_and_ack(
        &mut self,
        agent_id: &str,
        mut pending: PendingProviderServiceIntent,
        service_receipt: &ProviderServiceCognitionReceipt,
    ) -> Result<(), String> {
        let client = self
            .client
            .clone()
            .ok_or("canonical provider service missing")?;
        if pending.feedback_ack.is_none() {
            self.refresh_view(None)?;
            let record = self
                .verified_view
                .as_ref()
                .and_then(|v| v.projection().feedback_history.as_ref())
                .ok_or("feedback consumption history missing")?
                .records
                .iter()
                .find(|rec| rec.feedback.feedback_id == service_receipt.feedback.feedback_id)
                .cloned()
                .ok_or("canonical original feedback missing")?;
            let signer = self
                .config
                .world_service_agent_signer
                .as_ref()
                .ok_or("feedback ACK signer missing")?
                .clone();
            let memory_authority =
                VerifiedProviderServiceMemoryAuthority::new(&pending.payload, service_receipt)?;
            let mut staged_memory = self.memory_store.clone();
            let runner = self
                .runner
                .as_mut()
                .ok_or("feedback consumption native runner missing")?;
            let mut built_ack = None;
            with_committed_feedback_memory_transaction(
                runner,
                CommittedFeedbackMemoryInput {
                    agent: agent_id,
                    feedback: service_receipt.feedback.clone(),
                    receipt: &service_receipt.lineage,
                },
                service_receipt,
                &memory_authority,
                &mut staged_memory,
                |committed_store| {
                    let acceptance = private_acceptance_digest(
                        &pending,
                        &service_receipt.raw_feedback,
                        &service_receipt.lineage,
                        committed_store,
                    )?;
                    let intent = FeedbackAckIntentV1 {
                        agent_id: agent_id.to_string(),
                        agent_session_id: service_receipt.feedback.agent_session_id.clone(),
                        agent_turn_id: service_receipt.feedback.agent_turn_id.clone(),
                        decision_request_id: service_receipt.feedback.decision_request_id.clone(),
                        request_digest: service_receipt.feedback.request_digest.to_string(),
                        feedback_id: service_receipt.feedback.feedback_id.clone(),
                        feedback_seq: service_receipt.feedback.feedback_seq,
                        original_envelope_digest: record.original_envelope_digest.clone(),
                        runtime_receipt_id: service_receipt.feedback.runtime_receipt_id.clone(),
                        delegation_generation: signer.delegation_generation,
                        private_acceptance_digest: acceptance,
                    };
                    let payload = WorldServicePayloadV1::FeedbackAck(authority::sign_read_request(
                        "feedback_ack",
                        intent,
                        &signer.private_key_hex,
                    )?);
                    let correlation =
                        derive_correlation(pending.correlation.key.world.clone(), &payload)?;
                    built_ack = Some(PendingFeedbackAck {
                        correlation,
                        payload,
                        original_feedback: service_receipt.raw_feedback.clone(),
                        receipt_lineage: service_receipt.lineage.clone(),
                        delivered: false,
                        issued: false,
                    });
                    Ok(())
                },
            )
            .map_err(|error| error.to_string())?;
            self.memory_store = staged_memory;
            pending.feedback_ack = built_ack;
            self.provider_service_pending
                .insert(agent_id.to_string(), pending.clone());
            self.persist_lineage()?;
        }

        let mut ack = pending
            .feedback_ack
            .clone()
            .expect("feedback_ack initialized");
        if !ack.delivered {
            if let Some(settings) = provider_settings_from_env()? {
                let http = ProviderLoopbackHttpClient::new_with_transport(
                    &settings.base_url,
                    settings.auth_token.as_deref(),
                    settings.decision_timeout_ms,
                    &settings.provider_transport,
                )
                .map_err(|error| error.to_string())?;
                let delivered = http
                    .submit_feedback_context_payload(&ack.original_feedback)
                    .map_err(|error| error.to_string())?;
                if !delivered.ok {
                    return Err("provider rejected canonical feedback".into());
                }
            }
            ack.delivered = true;
            pending.feedback_ack = Some(ack.clone());
            self.provider_service_pending
                .insert(agent_id.to_string(), pending.clone());
            self.persist_lineage()?;
        }

        let ack_response = if ack.issued {
            client
                .lookup(
                    LookupIntentRequest {
                        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                        key: ack.correlation.key.clone(),
                    },
                    ack.payload.clone(),
                )
                .map_err(|error| error.to_string())?
        } else {
            ack.issued = true;
            pending.feedback_ack = Some(ack.clone());
            self.provider_service_pending
                .insert(agent_id.to_string(), pending.clone());
            self.persist_lineage()?;
            match client
                .submit(SubmitIntentRequest {
                    contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                    correlation: ack.correlation.clone(),
                    deadline_unix_ms: None,
                    signed_payload: ack.payload.clone(),
                })
                .map_err(|error| error.to_string())?
            {
                SubmitObservation::Response(resp) => *resp,
                SubmitObservation::OutcomeUnknown(_) => {
                    return Err("canonical feedback_ack outcome unknown".into());
                }
            }
        };
        ack_response
            .validate(&ack.correlation)
            .map_err(|error| error.to_string())?;
        match ack_response.outcome {
            IntentOutcome::Committed { .. } => {
                let req = &pending.cognition.request.request_context;
                self.provider_terminal_states.insert(
                    agent_id.to_string(),
                    ProviderTerminalState {
                        agent_id: agent_id.to_string(),
                        agent_session_id: req.agent_session_id.clone(),
                        agent_turn_id: req.agent_turn_id.clone(),
                        decision_request_id: req.decision_request_id.clone(),
                        request_digest: req.request_digest.to_string(),
                        status: "committed".into(),
                        reject_reason: None,
                        feedback_id: Some(service_receipt.feedback.feedback_id.clone()),
                        feedback: Some(service_receipt.feedback.clone()),
                    },
                );
                self.provider_service_pending.remove(agent_id);
                self.persist_lineage()
            }
            state @ (IntentOutcome::Received { .. } | IntentOutcome::Pending) => {
                Err(format!("canonical scheduler remains unresolved: {state:?}"))
            }
            other => Err(format!("canonical feedback_ack failed: {other:?}")),
        }
    }
}

fn private_acceptance_digest(
    pending: &PendingProviderServiceIntent,
    raw: &Value,
    receipt: &RuntimeReceiptLineageV1,
    memory: &MemoryWriteStore,
) -> Result<String, String> {
    let state = serde_json::to_value(memory).map_err(|error| error.to_string())?;
    let mappings: serde_json::Map<String, Value> = state["committed_by_digest"]
        .as_object()
        .ok_or("private memory mappings missing")?
        .iter()
        .filter(|(_, value)| value.as_str() == Some(receipt.receipt_id.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let identities: Vec<Value> = memory
        .entries()
        .iter()
        .filter(|entry| entry["receipt_id"] == receipt.receipt_id)
        .cloned()
        .collect();
    Ok(h_v1(
        "oasis7.app.private-feedback-acceptance.v1",
        &serde_json::json!({
            "original_cognition": pending.payload,
            "original_feedback": raw,
            "receipt_lineage": receipt,
            "captured_intents": pending.cognition.memory_write_intents,
            "committed_by_digest": mappings,
            "receipt_memory_identity": identities,
        }),
    )
    .to_string())
}
