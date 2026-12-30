use oasis7_runtime as runtime;
use oasis7_simulator::{Action as SimulatorAction, ActionSubmitter};
#[cfg(test)]
use serde::Serialize;

pub use oasis7_client_api::{
    MainTokenActionAuthProof, MainTokenActionAuthScheme, MainTokenActionParticipantSignature,
    VerifiedMainTokenActionAuth,
    runtime_action_auth::{
        MainTokenActionAuthError, main_token_action_auth_required,
        main_token_controller_nonce_required, sign_main_token_runtime_action_auth,
        sign_main_token_runtime_action_auth_with_context,
        sign_threshold_main_token_runtime_action_auth,
        sign_threshold_main_token_runtime_action_auth_with_context,
        verify_main_token_runtime_action_auth, verify_main_token_runtime_action_auth_for_chain,
    },
};

// One shared wire declaration. Runtime may use a bounded projection without
// depending on this upper application crate; concrete legacy payloads stay here.
pub use oasis7_client_api::consensus_action_wire::ConsensusActionAuthEnvelope;
pub type ConsensusActionPayloadBody =
    oasis7_client_api::consensus_action_wire::ConsensusActionPayloadBody<
        SimulatorAction,
        ActionSubmitter,
        crate::task_cleanup_v2::TaskCleanupSubmitV2,
        crate::SubmitIntentRequest<crate::WorldServicePayloadV1>,
    >;
pub type ConsensusActionPayloadEnvelope =
    oasis7_client_api::consensus_action_wire::ConsensusActionPayloadEnvelope<
        ConsensusActionPayloadBody,
    >;

/// Shared Host checks after decoding and before routing or nested conversion.
/// This does not authenticate the sender or authorize execution.
pub fn validate_committed_envelope_v1(
    envelope: &ConsensusActionPayloadEnvelope,
) -> Result<(), String> {
    oasis7_client_api::consensus_action_wire::validate_committed_payload_metadata_v1(envelope)?;
    if let ConsensusActionPayloadBody::WorldCleanupV2 { request } = &envelope.body {
        request.validate()?;
    }
    Ok(())
}

pub fn encode_consensus_action_payload(
    envelope: &ConsensusActionPayloadEnvelope,
) -> Result<Vec<u8>, String> {
    serde_cbor::to_vec(envelope)
        .map_err(|err| format!("encode consensus action payload envelope failed: {err}"))
}

// Paid canonical producer, kept separate from ingress.
#[path = "consensus_action_payload_producer.rs"]
mod producer;
pub use producer::{
    RuntimeIntentConversionError, convert_paid_catalog_runtime_intent_v1,
    convert_paid_runtime_intent_v1, encode_paid_canonical_consensus_payload_v1,
    encode_paid_canonical_result_v1, encode_paid_direct_cleanup_v2, encode_paid_direct_intent_v1,
};

// Full paid RuntimeAction root, kept separate from ingress.
#[path = "consensus_action_payload_strict.rs"]
mod strict;
pub use strict::{
    CommittedEnvelopeError, CommittedRoutesV1, RetainedCatalogV1, RetainedRecordV1,
    decode_paid_canonical_result_v1, decode_paid_consensus_batch_v1,
    decode_paid_consensus_catalog_v1, decode_paid_runtime_consensus_payload_v1,
    inspect_paid_committed_routes_v1, probe_paid_committed_envelopes_v1,
    probe_paid_consensus_batch_for_simulator_v1, retain_borrowed_committed_catalog_v1,
    retain_paid_committed_catalog_v1,
};

#[path = "consensus_action_payload_simulator.rs"]
mod simulator;
pub use simulator::{decode_paid_simulator_catalog_v1, decode_paid_simulator_power_plant_v1};

#[path = "consensus_action_payload_decode.rs"]
mod decode;
pub use decode::{
    ConsensusPayloadDecodeOpsV1, DecodedConsensusPayloadV1,
    decode_consensus_action_payload_envelope_with,
};

pub fn decode_consensus_action_payload_envelope(
    payload_cbor: &[u8],
) -> Result<ConsensusActionPayloadEnvelope, String> {
    match decode_consensus_action_payload_envelope_with(payload_cbor, &mut decode::Legacy) {
        Ok(result) => result.map(|owner| match owner {
            DecodedConsensusPayloadV1::Envelope(envelope) => envelope,
            DecodedConsensusPayloadV1::LegacyRuntime(action) => {
                ConsensusActionPayloadEnvelope::from_runtime_action(action)
            }
        }),
        Err(never) => match never {},
    }
}

pub fn decode_consensus_action_payload(
    payload_cbor: &[u8],
) -> Result<ConsensusActionPayloadBody, String> {
    decode_consensus_action_payload_envelope(payload_cbor).map(|envelope| envelope.body)
}

#[cfg(test)]
#[path = "consensus_action_payload_origin_tests.rs"]
mod origin_tests;

#[cfg(test)]
#[path = "consensus_action_payload_canonical_producer_tests.rs"]
mod canonical_producer_tests;

#[cfg(test)]
#[path = "consensus_action_payload_power_plant_tests.rs"]
mod power_plant_tests;

// tier_full(slow): 389-LOC legacy scheduler corpus across dual consensus envelopes (>= 300 LOC compile-budgeted suite)
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "consensus_action_payload_scheduler_tests.rs"]
mod scheduler_tests;

#[cfg(test)]
#[path = "consensus_action_payload_scheduler_refusal_tests.rs"]
mod scheduler_refusal_tests;

#[cfg(test)]
#[path = "consensus_action_payload_catalog_tests.rs"]
pub(crate) mod catalog_tests;
