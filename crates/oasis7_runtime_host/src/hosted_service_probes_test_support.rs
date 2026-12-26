//! Headless hosted-service replay and receipt-memory validation probes backed by production validators.
#![allow(
    dead_code,
    reason = "Headless required-tier test probes are consumed by cross-crate conformance suites"
)]
#[path = "headless_canonical_provider_host.rs"]
mod headless_canonical_provider_host;
pub use headless_canonical_provider_host::{
    HeadlessCanonicalProviderHost, HeadlessCanonicalProviderHostConfig,
};

use crate::agent_execution::continuous_agent_harness::{
    ContinuousAgentRequestContextV1, ContinuousAgentResponseContextV1, ContinuousAgentTurnContextV1,
};
use crate::cognition_policy::MemoryWriteStore;
use crate::decision_provider::MemoryWriteIntent;
use crate::feedback::project_receipt_memory;
use crate::hosted_service_reconciliation::{
    HostedIntentReconcileIo, ProviderServiceCognitionReceipt,
    VerifiedProviderServiceMemoryAuthority, original_act_requires_replay, original_intent_io,
    original_settlement_io, original_settlement_requires_replay,
    validate_original_memory_checkpoint_parts, validate_provider_service_receipt_payload,
};
use crate::provider_material_capture::ProviderOriginalMaterialRefsV1;
use oasis7_client_api::world_service::{
    LookupIntentRequest, RequestCorrelation, SubmitIntentRequest, SubmitObservation,
    WORLD_SERVICE_CONTRACT_VERSION,
};
use oasis7_runtime::{CognitionLeaseV1, RuntimeReceiptLineageV1, World as RuntimeWorld};
use oasis7_world_service::{
    WorldServicePayloadV1,
    client::{RemoteWorldServiceClient, WorldServicePort},
    wire::SchedulerOperationV1,
};
use serde::{Deserialize, Serialize};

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
    if !original_act_requires_replay(&response, &original.correlation)? {
        return Err("test drive requires genuine unpublished original outcome".into());
    }
    let HostedIntentReconcileIo::Submit(replay) =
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
            HostedIntentReconcileIo::Lookup { .. }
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
            HostedIntentReconcileIo::Submit(_)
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
            HostedIntentReconcileIo::Lookup { .. }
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
    if !original_settlement_requires_replay(&response, &original.correlation)? {
        return Err("unpublished settlement required".into());
    }
    let HostedIntentReconcileIo::Submit(replay) = original_settlement_io(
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

/// Pure gate probe exercising the shared production checkpoint & receipt validators.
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
        validate_original_memory_checkpoint_parts(
            &world,
            &pending.correlation,
            &pending.payload,
            &pending.cognition.request.turn_context,
            &pending.cognition.request.request_context,
            &pending.cognition.response,
            &pending.cognition.memory_write_intents,
        )?;
        validate_provider_service_receipt_payload(&pending.payload, &receipt)?;
        let authority = VerifiedProviderServiceMemoryAuthority::new(&pending.payload, &receipt)?;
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
