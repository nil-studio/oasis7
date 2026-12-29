//! Shared headless hosted-service replay decisions and receipt-memory validators.
use crate::agent_execution::continuous_agent_harness::{
    ContinuousAgentRequestContextV1, ContinuousAgentResponseContextV1,
    ContinuousAgentTurnContextV1, Digest32, FeedbackEnvelopeV1,
};
use crate::decision_provider::MemoryWriteIntent;
use oasis7_agent_api::h_v1;
use oasis7_agent_harness::{
    ContinuationHostProjection, MemoryWritePolicyContextV1, RuntimeAuthority,
};
use oasis7_client_api::world_service::{
    IntentOutcome, IntentResponse, LookupIntentRequest, RequestCorrelation, SubmitIntentRequest,
    WORLD_SERVICE_CONTRACT_VERSION,
};
use oasis7_runtime::{
    RuntimeCognitionBaseBindingV1, RuntimeCognitionCommitRequestV1,
    RuntimeCognitionResponseArtifactV1, RuntimeReceiptLineageV1, World as RuntimeWorld,
    WorldCommitRecordV1,
};
use oasis7_world_service::{WorldServicePayloadV1, authority, derive_correlation};
use serde::{Deserialize, Serialize};

pub enum HostedIntentReconcileIo {
    Submit(SubmitIntentRequest<WorldServicePayloadV1>),
    Lookup {
        request: LookupIntentRequest,
        original: WorldServicePayloadV1,
    },
}

pub fn original_intent_io(
    correlation: &RequestCorrelation,
    payload: &WorldServicePayloadV1,
    submit: bool,
) -> HostedIntentReconcileIo {
    if submit {
        HostedIntentReconcileIo::Submit(SubmitIntentRequest {
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            correlation: correlation.clone(),
            deadline_unix_ms: None,
            signed_payload: payload.clone(),
        })
    } else {
        HostedIntentReconcileIo::Lookup {
            request: LookupIntentRequest {
                contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                key: correlation.key.clone(),
            },
            original: payload.clone(),
        }
    }
}

/// Existing durable requests first reconcile by Lookup. Only a verified
/// Unknown authorizes replay; an ActView transition is not that evidence.
/// Dispatch reservation consumes submit before any completion is applied.
pub fn original_settlement_io(
    correlation: &RequestCorrelation,
    payload: &WorldServicePayloadV1,
    submit: bool,
    existed: bool,
    replay_authorized: bool,
) -> HostedIntentReconcileIo {
    original_intent_io(
        correlation,
        payload,
        submit && (!existed || replay_authorized),
    )
}

/// An authenticated Unknown reports no published receipt, not an empty Node
/// admission queue. Replay only the original key and signed bytes; canonical
/// admission/execution deduplication owns any already received effect.
pub fn original_act_requires_replay(
    response: &IntentResponse<serde_json::Value>,
    original: &RequestCorrelation,
) -> Result<bool, String> {
    response
        .validate(original)
        .map_err(|error| error.to_string())?;
    Ok(matches!(response.outcome, IntentOutcome::Unknown))
}

pub fn original_settlement_requires_replay(
    response: &IntentResponse<serde_json::Value>,
    original: &RequestCorrelation,
) -> Result<bool, String> {
    response
        .validate(original)
        .map_err(|error| error.to_string())?;
    Ok(matches!(response.outcome, IntentOutcome::Unknown))
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub struct ProviderServiceCognitionReceipt {
    pub commit_record: WorldCommitRecordV1,
    pub lineage: RuntimeReceiptLineageV1,
    pub feedback: FeedbackEnvelopeV1,
    #[serde(default)]
    pub raw_feedback: serde_json::Value,
}

pub fn decode_provider_service_receipt(
    value: serde_json::Value,
) -> Result<ProviderServiceCognitionReceipt, String> {
    let raw = value
        .get("feedback")
        .cloned()
        .ok_or("canonical feedback payload missing")?;
    let mut receipt: ProviderServiceCognitionReceipt =
        serde_json::from_value(value).map_err(|error| error.to_string())?;
    receipt.raw_feedback = raw;
    Ok(receipt)
}

pub fn runtime_provider_context_digest(request: &ContinuousAgentRequestContextV1) -> String {
    let mut logical_request = request.clone();
    logical_request.transport_attempt = 1;
    h_v1("oasis7.cognition.context.v1", &logical_request).to_string()
}

pub fn build_provider_cognition_commit_inputs(
    world: &RuntimeWorld,
    request: &ContinuousAgentRequestContextV1,
    response: &ContinuousAgentResponseContextV1,
) -> Result<
    (
        RuntimeCognitionCommitRequestV1,
        RuntimeCognitionResponseArtifactV1,
    ),
    String,
> {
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

pub fn validate_original_memory_checkpoint_parts(
    world: &RuntimeWorld,
    correlation: &RequestCorrelation,
    payload: &WorldServicePayloadV1,
    turn: &ContinuousAgentTurnContextV1,
    request: &ContinuousAgentRequestContextV1,
    response: &ContinuousAgentResponseContextV1,
    memory_write_intents: &[MemoryWriteIntent],
) -> Result<(), String> {
    let WorldServicePayloadV1::Cognition(signed) = payload else {
        return Err("restored memory checkpoint operation mismatch".into());
    };
    if &derive_correlation(correlation.key.world.clone(), payload)? != correlation {
        return Err("restored memory checkpoint correlation mismatch".into());
    }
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
        || serde_json::to_value(memory_write_intents).map_err(|error| error.to_string())?
            != serde_json::to_value(&response.base_decision_response.memory_write_intents)
                .map_err(|error| error.to_string())?
    {
        return Err("restored memory original context or captured intents mismatch".into());
    }
    let (mut original, artifact) =
        build_provider_cognition_commit_inputs(world, request, response)?;
    // The canonical service supplies these authority roots, not the local shadow world.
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

pub fn validate_provider_service_receipt_payload(
    payload: &WorldServicePayloadV1,
    receipt: &ProviderServiceCognitionReceipt,
) -> Result<(), String> {
    let WorldServicePayloadV1::Cognition(signed) = payload else {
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
        let mut fields = Vec::new();
        if marker.normalized_base_binding() != request.captured_base_binding {
            fields.push("normalized_base_binding");
        }
        if fields.is_empty() {
            fields.push("other_request_world_or_lineage_fields");
        }
        return Err(format!(
            "canonical cognition receipt request/world/lineage mismatch: fields={}",
            fields.join(",")
        ));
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

/// Memory authority bound to a service receipt only after the full
/// signed-request/response-artifact/commit/lineage/feedback validator accepts
/// the original pending request.
pub struct VerifiedProviderServiceMemoryAuthority<'a> {
    payload: &'a WorldServicePayloadV1,
    receipt: &'a ProviderServiceCognitionReceipt,
}

impl<'a> VerifiedProviderServiceMemoryAuthority<'a> {
    pub fn new(
        payload: &'a WorldServicePayloadV1,
        receipt: &'a ProviderServiceCognitionReceipt,
    ) -> Result<Self, String> {
        validate_provider_service_receipt_payload(payload, receipt)?;
        Ok(Self { payload, receipt })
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
        let WorldServicePayloadV1::Cognition(signed) = self.payload else {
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
