//! Headless hosted-service replay and receipt-memory validation probes.
#![allow(
    dead_code,
    reason = "Headless required-tier test probes are consumed by cross-crate conformance suites"
)]
use crate::agent_execution::continuous_agent_harness::{
    ContinuousAgentRequestContextV1, ContinuousAgentResponseContextV1,
    ContinuousAgentTurnContextV1, Digest32, FeedbackEnvelopeV1,
};
use crate::cognition_policy::MemoryWriteStore;
use crate::decision_provider::MemoryWriteIntent;
use crate::feedback::project_receipt_memory;
use crate::provider_material_capture::ProviderOriginalMaterialRefsV1;
use oasis7_agent_api::h_v1;
use oasis7_agent_harness::{
    ContinuationHostProjection, MemoryWritePolicyContextV1, RuntimeAuthority,
};
use oasis7_client_api::world_service::{
    IntentOutcome, IntentResponse, LookupIntentRequest, RequestCorrelation, SubmitIntentRequest,
    SubmitObservation, WORLD_SERVICE_CONTRACT_VERSION,
};
use oasis7_runtime::{
    CognitionLeaseV1, RuntimeCognitionBaseBindingV1, RuntimeCognitionCommitRequestV1,
    RuntimeCognitionResponseArtifactV1, RuntimeReceiptLineageV1, World as RuntimeWorld,
    WorldCommitRecordV1,
};
use oasis7_world_service::{
    WorldServicePayloadV1, authority,
    client::{RemoteWorldServiceClient, WorldServicePort},
    derive_correlation,
    wire::SchedulerOperationV1,
};
use serde::{Deserialize, Serialize};

enum ProbeIoOperation {
    Submit(SubmitIntentRequest<WorldServicePayloadV1>),
    Lookup,
}

fn original_intent_io(
    correlation: &RequestCorrelation,
    payload: &WorldServicePayloadV1,
    submit: bool,
) -> ProbeIoOperation {
    if submit {
        ProbeIoOperation::Submit(SubmitIntentRequest {
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            correlation: correlation.clone(),
            deadline_unix_ms: None,
            signed_payload: payload.clone(),
        })
    } else {
        ProbeIoOperation::Lookup
    }
}

fn original_settlement_io(
    correlation: &RequestCorrelation,
    payload: &WorldServicePayloadV1,
    submit: bool,
    existed: bool,
    replay_authorized: bool,
) -> ProbeIoOperation {
    original_intent_io(
        correlation,
        payload,
        submit && (!existed || replay_authorized),
    )
}

fn original_requires_replay(
    response: &IntentResponse<serde_json::Value>,
    original: &RequestCorrelation,
) -> Result<bool, String> {
    response
        .validate(original)
        .map_err(|error| error.to_string())?;
    Ok(matches!(response.outcome, IntentOutcome::Unknown))
}

/// Required-tier headless drive of the production Act reconciliation decision
/// and original operation builder with genuine signed service responses.
pub fn replay_original_hosted_act(
    client: RemoteWorldServiceClient,
    original: SubmitIntentRequest<WorldServicePayloadV1>,
) -> Result<SubmitObservation<serde_json::Value>, String> {
    original.validate().map_err(|error| error.to_string())?;
    let response = client
        .lookup(
            LookupIntentRequest {
                contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                key: original.correlation.key.clone(),
            },
            original.signed_payload.clone(),
        )
        .map_err(|error| error.to_string())?;
    if !original_requires_replay(&response, &original.correlation)? {
        return Err("test drive requires genuine unpublished original outcome".into());
    }
    let ProbeIoOperation::Submit(replay) =
        original_intent_io(&original.correlation, &original.signed_payload, true)
    else {
        unreachable!()
    };
    assert_eq!(replay.correlation, original.correlation);
    assert_eq!(replay.signed_payload, original.signed_payload);
    client.submit(replay).map_err(|error| error.to_string())
}

/// Required-tier headless drive of unpublished Lease settlement reconciliation.
pub fn replay_original_hosted_settlement(
    client: RemoteWorldServiceClient,
    original: SubmitIntentRequest<WorldServicePayloadV1>,
) -> Result<SubmitObservation<serde_json::Value>, String> {
    original.validate().map_err(|error| error.to_string())?;
    if !matches!(
        &original.signed_payload,
        WorldServicePayloadV1::Scheduler(s)
            if matches!(s.request.operation, SchedulerOperationV1::SettleLease { .. })
    ) {
        return Err("settlement operation required".into());
    }
    assert!(
        matches!(
            original_settlement_io(
                &original.correlation,
                &original.signed_payload,
                true,
                true,
                false
            ),
            ProbeIoOperation::Lookup
        ),
        "existing settlement first reconciles by Lookup"
    );
    assert!(
        matches!(
            original_settlement_io(
                &original.correlation,
                &original.signed_payload,
                true,
                false,
                false
            ),
            ProbeIoOperation::Submit(_)
        ),
        "new settlement may first Submit"
    );
    assert!(
        matches!(
            original_settlement_io(
                &original.correlation,
                &original.signed_payload,
                false,
                true,
                true
            ),
            ProbeIoOperation::Lookup
        ),
        "dispatch consumes an authorized Submit"
    );
    let response = client
        .lookup(
            LookupIntentRequest {
                contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                key: original.correlation.key.clone(),
            },
            original.signed_payload.clone(),
        )
        .map_err(|error| error.to_string())?;
    if !original_requires_replay(&response, &original.correlation)? {
        return Err("unpublished settlement required".into());
    }
    let ProbeIoOperation::Submit(replay) = original_settlement_io(
        &original.correlation,
        &original.signed_payload,
        true,
        true,
        true,
    ) else {
        return Err("retained settlement was not submitted".into());
    };
    assert_eq!(replay.correlation, original.correlation);
    assert_eq!(replay.signed_payload, original.signed_payload);
    client.submit(replay).map_err(|error| error.to_string())
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct ProviderContextState {
    turn_context: ContinuousAgentTurnContextV1,
    request_context: ContinuousAgentRequestContextV1,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct RuntimeProviderActionContext {
    request: ProviderContextState,
    response: ContinuousAgentResponseContextV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cognition_lease: Option<CognitionLeaseV1>,
    #[serde(default)]
    memory_write_intents: Vec<MemoryWriteIntent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider_original_material_refs: Option<ProviderOriginalMaterialRefsV1>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct PendingFeedbackAck {
    correlation: RequestCorrelation,
    payload: WorldServicePayloadV1,
    original_feedback: serde_json::Value,
    receipt_lineage: RuntimeReceiptLineageV1,
    delivered: bool,
    issued: bool,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct PendingProviderServiceIntent {
    correlation: RequestCorrelation,
    payload: WorldServicePayloadV1,
    cognition: RuntimeProviderActionContext,
    action: oasis7_simulator::Action,
    #[serde(default)]
    feedback_ack: Option<PendingFeedbackAck>,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
struct ProviderServiceCognitionReceipt {
    commit_record: WorldCommitRecordV1,
    lineage: RuntimeReceiptLineageV1,
    feedback: FeedbackEnvelopeV1,
    #[serde(default)]
    raw_feedback: serde_json::Value,
}

fn runtime_provider_context_digest(request: &ContinuousAgentRequestContextV1) -> String {
    let mut logical_request = request.clone();
    logical_request.transport_attempt = 1;
    h_v1("oasis7.cognition.context.v1", &logical_request).to_string()
}

fn provider_cognition_commit_inputs(
    world: &RuntimeWorld,
    cognition: &RuntimeProviderActionContext,
) -> Result<
    (
        RuntimeCognitionCommitRequestV1,
        RuntimeCognitionResponseArtifactV1,
    ),
    String,
> {
    let response = &cognition.response;
    let request = &cognition.request.request_context;
    let response_identity = response.response_artifact_identity();
    response
        .validate_response_artifact_identity(&response_identity)
        .map_err(|error| format!("provider response identity rejected: {error}"))?;
    let capability_root = world.capability_authorization_root().to_string();
    let capability_snapshot_hash = h_v1("oasis7.runtime.manifest.v1", &capability_root).to_string();
    let authority_context_hash =
        h_v1("oasis7.runtime.authority-context.v1", &capability_root).to_string();
    Ok((
        RuntimeCognitionCommitRequestV1 {
            agent_id: request.agent_subject.clone(),
            agent_session_id: request.agent_session_id.clone(),
            agent_turn_id: request.agent_turn_id.clone(),
            decision_request_id: request.decision_request_id.clone(),
            retry_seq: request.retry_seq,
            transport_attempt: request.transport_attempt,
            request_digest: request.request_digest.to_string(),
            observation_digest: request.observation_digest.to_string(),
            context_digest: runtime_provider_context_digest(request),
            capability_snapshot_hash,
            authority_context_hash,
            captured_base_binding: RuntimeCognitionBaseBindingV1 {
                world_id: request.runtime_binding.world_id.clone(),
                branch_id: request.runtime_binding.branch_id.clone(),
                finality_epoch: request.runtime_binding.finality_epoch,
                finality_block_hash: request
                    .runtime_binding
                    .finality_block_hash
                    .as_ref()
                    .map(ToString::to_string),
                finality_status: request.runtime_binding.finality_status.clone(),
                base_tick: request.runtime_binding.base_tick,
                base_world_hash: request.runtime_binding.base_world_hash.to_string(),
                reorg_epoch: request.runtime_binding.reorg_epoch,
                runtime_manifest_hash: request.runtime_binding.runtime_manifest_hash.to_string(),
            },
        },
        RuntimeCognitionResponseArtifactV1 {
            schema_version: response.context_version,
            context_discriminator: response.context_discriminator.clone(),
            context_version: response.context_version,
            agent_session_id: response.agent_session_id.clone(),
            agent_turn_id: response.agent_turn_id.clone(),
            decision_request_id: response.decision_request_id.clone(),
            retry_seq: response.retry_seq,
            transport_attempt: response.transport_attempt,
            request_digest: response.request_digest.to_string(),
            response_digest: response.response_digest.to_string(),
            artifact_digest: response_identity.artifact_digest.to_string(),
        },
    ))
}

fn validate_original_memory_checkpoint(
    world: &RuntimeWorld,
    pending: &PendingProviderServiceIntent,
) -> Result<(), String> {
    let WorldServicePayloadV1::Cognition(signed) = &pending.payload else {
        return Err("restored memory checkpoint operation mismatch".into());
    };
    if derive_correlation(pending.correlation.key.world.clone(), &pending.payload)?
        != pending.correlation
    {
        return Err("restored memory checkpoint correlation mismatch".into());
    }
    let cognition = &pending.cognition;
    let request = &cognition.request.request_context;
    let turn = &cognition.request.turn_context;
    request
        .validate_production_lane()
        .map_err(|error| error.to_string())?;
    turn.validate_for_agent(&request.agent_subject)
        .map_err(|error| error.to_string())?;
    if turn.agent_session_id != request.agent_session_id
        || turn.agent_turn_id != request.agent_turn_id
        || turn.decision_request_id != request.decision_request_id
        || turn.request_digest != request.request_digest
        || Digest32::from(turn.memory_snapshot.digest.clone()) != request.memory_snapshot_digest
        || Digest32::from(turn.goal_snapshot.digest.clone()) != request.goal_snapshot_digest
        || h_v1("oasis7.cognition.continuation.v1", &turn.continuation)
            != request.continuation_digest
        || serde_json::to_value(&cognition.memory_write_intents)
            .map_err(|error| error.to_string())?
            != serde_json::to_value(
                &cognition
                    .response
                    .base_decision_response
                    .memory_write_intents,
            )
            .map_err(|error| error.to_string())?
    {
        return Err("restored memory original context or captured intents mismatch".into());
    }
    let (mut original, artifact) = provider_cognition_commit_inputs(world, cognition)?;
    original.capability_snapshot_hash = signed.request.request.capability_snapshot_hash.clone();
    original.authority_context_hash = signed.request.request.authority_context_hash.clone();
    if serde_json::to_value(original).map_err(|error| error.to_string())?
        != serde_json::to_value(&signed.request.request).map_err(|error| error.to_string())?
        || serde_json::to_value(artifact).map_err(|error| error.to_string())?
            != serde_json::to_value(&signed.request.response_artifact)
                .map_err(|error| error.to_string())?
    {
        return Err("restored memory signed request or response artifact mismatch".into());
    }
    Ok(())
}

fn validate_provider_service_receipt(
    pending: &PendingProviderServiceIntent,
    receipt: &ProviderServiceCognitionReceipt,
) -> Result<(), String> {
    let WorldServicePayloadV1::Cognition(signed) = &pending.payload else {
        return Err("canonical cognition receipt has wrong pending operation".into());
    };
    authority::verify_read_request("cognition", signed)
        .map_err(|error| format!("canonical cognition request signature invalid: {error}"))?;
    let request = &signed.request.request;
    let marker = &receipt.commit_record;
    let lineage = &receipt.lineage;
    let mut response_artifact = serde_json::to_value(&signed.request.response_artifact)
        .map_err(|error| format!("canonical response artifact encoding failed: {error}"))?;
    response_artifact["outer_lineage"] = serde_json::json!({
        "agent_id": request.agent_id,
        "world_id": request.captured_base_binding.world_id,
        "branch_id": request.captured_base_binding.branch_id,
        "finality_epoch": request.captured_base_binding.finality_epoch,
        "finality_block_hash": request.captured_base_binding.finality_block_hash,
        "finality_status": request.captured_base_binding.finality_status,
        "base_tick": request.captured_base_binding.base_tick,
        "base_world_hash": request.captured_base_binding.base_world_hash,
        "reorg_epoch": request.captured_base_binding.reorg_epoch,
        "runtime_manifest_hash": request.captured_base_binding.runtime_manifest_hash,
    });
    let exact_response_artifact_digest = oasis7_agent_api::world_cognition::cognition_digest_v1(
        "oasis7.cognition.response.v1",
        &response_artifact,
    );
    if marker.response_artifact_digest.is_empty()
        || marker.response_artifact_digest != exact_response_artifact_digest
    {
        return Err("canonical cognition response artifact digest mismatch".into());
    }
    lineage
        .validate()
        .map_err(|error| format!("canonical receipt lineage invalid: {error:?}"))?;
    if marker.status != "committed"
        || marker.world_id != request.captured_base_binding.world_id
        || marker.branch_id != request.captured_base_binding.branch_id
        || marker.finality_epoch != request.captured_base_binding.finality_epoch
        || marker.finality_block_hash != request.captured_base_binding.finality_block_hash
        || marker.finality_status != request.captured_base_binding.finality_status
        || marker.reorg_epoch != request.captured_base_binding.reorg_epoch
        || marker.parent_tick != request.captured_base_binding.base_tick
        || marker.normalized_base_binding() != request.captured_base_binding
        || marker.agent_id != request.agent_id
        || marker.agent_session_id != request.agent_session_id
        || marker.agent_turn_id != request.agent_turn_id
        || marker.decision_request_id != request.decision_request_id
        || marker.request_digest != request.request_digest
        || lineage
            != &RuntimeReceiptLineageV1::from_commit_record(
                marker,
                request.agent_id.clone(),
                request.agent_session_id.clone(),
                request.agent_turn_id.clone(),
                request.decision_request_id.clone(),
                request.request_digest.clone(),
                marker.feedback_id.clone(),
            )
    {
        return Err("canonical cognition receipt request/world/lineage mismatch".into());
    }
    let feedback = &receipt.feedback;
    if feedback.status != "committed"
        || feedback.runtime_receipt_id.as_deref() != Some(lineage.receipt_id.as_str())
        || feedback.feedback_id != lineage.feedback_id
        || feedback.agent_subject != request.agent_id
        || feedback.agent_session_id != request.agent_session_id
        || feedback.agent_turn_id != request.agent_turn_id
        || feedback.decision_request_id != request.decision_request_id
        || feedback.request_digest.to_string() != request.request_digest
    {
        return Err("canonical cognition feedback identity mismatch".into());
    }
    Ok(())
}

struct VerifiedProviderServiceMemoryAuthority<'a> {
    pending: &'a PendingProviderServiceIntent,
    receipt: &'a ProviderServiceCognitionReceipt,
}

impl<'a> VerifiedProviderServiceMemoryAuthority<'a> {
    fn new(
        pending: &'a PendingProviderServiceIntent,
        receipt: &'a ProviderServiceCognitionReceipt,
    ) -> Result<Self, String> {
        validate_provider_service_receipt(pending, receipt)?;
        Ok(Self { pending, receipt })
    }
}

fn service_memory_authority_scope_error() -> oasis7_agent_api::CognitionError {
    oasis7_agent_api::CognitionError::new(
        "provider_service_memory_authority_scope",
        "validated service receipt authorizes only its matching memory transition",
    )
}

impl RuntimeAuthority for VerifiedProviderServiceMemoryAuthority<'_> {
    type Lease = ();
    type Receipt = ProviderServiceCognitionReceipt;
    type Continuation = ();

    fn validate_lease(
        &self,
        _lease: &Self::Lease,
        _request: &oasis7_agent_api::ContinuousAgentRequestContextV1,
    ) -> Result<oasis7_agent_api::CognitionLeaseConsumptionViewV1, oasis7_agent_api::CognitionError>
    {
        Err(service_memory_authority_scope_error())
    }

    fn verify_receipt_readback(
        &self,
        _feedback: &oasis7_agent_api::FeedbackEnvelopeV1,
        _receipt: &Self::Receipt,
        _response_identity: &oasis7_agent_api::ResponseArtifactIdentityV1,
    ) -> Result<oasis7_agent_api::RuntimeReceiptLineageV1, oasis7_agent_api::CognitionError> {
        Err(service_memory_authority_scope_error())
    }

    fn verify_memory_receipt(
        &self,
        receipt: &Self::Receipt,
        context: Option<&MemoryWritePolicyContextV1>,
    ) -> Result<oasis7_agent_api::RuntimeReceiptLineageV1, oasis7_agent_api::CognitionError> {
        let context = context.ok_or_else(service_memory_authority_scope_error)?;
        let WorldServicePayloadV1::Cognition(signed) = &self.pending.payload else {
            return Err(service_memory_authority_scope_error());
        };
        let request = &signed.request.request;
        if !std::ptr::eq(receipt, self.receipt)
            || context.agent_id != request.agent_id
            || context.agent_session_id != request.agent_session_id
            || context.agent_turn_id != request.agent_turn_id
            || context.request_digest != request.request_digest
            || context.source != "provider"
            || context.provenance != "provider_unverified"
        {
            return Err(oasis7_agent_api::CognitionError::new(
                "provider_service_memory_context_mismatch",
                "service-authorized memory context differs from the original signed request",
            ));
        }
        Ok(oasis7_agent_api::RuntimeReceiptLineageV1::from(
            &receipt.lineage,
        ))
    }

    fn validated_feedback_history(
        &self,
    ) -> Result<
        Vec<oasis7_agent_harness::FeedbackHistoryProjection>,
        oasis7_agent_api::CognitionError,
    > {
        Err(service_memory_authority_scope_error())
    }

    fn continuation_projection(
        &self,
        _continuation: &Self::Continuation,
    ) -> Result<ContinuationHostProjection, oasis7_agent_api::CognitionError> {
        Err(service_memory_authority_scope_error())
    }
}

/// Pure gate probe: no live actor, sidecar, canonical state or recovery marker is changed.
pub fn project_original_receipt_memory(
    pending: serde_json::Value,
    receipt: serde_json::Value,
) -> serde_json::Value {
    let mut store = MemoryWriteStore::default();
    let result: Result<(), String> = (|| {
        let pending: PendingProviderServiceIntent =
            serde_json::from_value(pending).map_err(|error| error.to_string())?;
        let receipt: ProviderServiceCognitionReceipt =
            serde_json::from_value(receipt).map_err(|error| error.to_string())?;
        let world = RuntimeWorld::new();
        validate_original_memory_checkpoint(&world, &pending)?;
        validate_provider_service_receipt(&pending, &receipt)?;
        let authority = VerifiedProviderServiceMemoryAuthority::new(&pending, &receipt)?;
        project_receipt_memory(
            &pending.cognition.request.turn_context,
            &receipt.feedback,
            &receipt.lineage,
            &receipt,
            &authority,
            &pending.cognition.memory_write_intents,
            &mut store,
        )
        .map_err(|error| error.to_string())
    })();
    serde_json::json!({
        "accepted": result.is_ok(),
        "error_category": result.err().map(|_| "receipt_memory_gate_rejected"),
        "memory_store": store,
    })
}
