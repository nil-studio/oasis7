//! P0.1 RED fixtures for the continuous-agent identity and wire contract.
//!
//! These tests intentionally target the neutral cognition API described by
//! issue #3602.  The API is not present in the legacy provider adapter yet;
//! this file is the immutable behavior contract for the implementation slice.

use super::*;
use crate::simulator_tests::{
    AgentCognitionStore, AsyncAgentRunner, COGNITION_CAPABILITY_CATALOG_DOMAIN,
    COGNITION_CAPABILITY_INVOCATION_CONTEXT_DOMAIN, ContinuousAgentRequestContextV1,
    ContinuousAgentResponseContextV1, ContinuousAgentTurnContextV1, Digest32, FeedbackEnvelopeV1,
    FinalityBindingV1, GoalSnapshotV1, MemoryContextSnapshotV1, MemoryWriteIntentV1,
    RuntimeBindingV1, cognition_response_digest, h_v1,
};
use oasis7_runtime::{
    AgentContinuation, AgentDecisionEnvelopeV1, MvccValidator, WakeConditionV1,
    WakeConditionValidator,
};
use oasis7_wasm_abi::AgentCommandResponse;
use serde_json::{Value, json};

const REQUEST_DOMAIN: &str = "oasis7.cognition.request.v1";
const PROVIDER_INVOCATION_DOMAIN: &str = "oasis7.cognition.provider-invocation.v1";
const CONTEXT_DISCRIMINATOR: &str = "oasis7.continuous-agent-context";

fn inner_request() -> Value {
    serde_json::to_value(
        &golden_decision_provider_fixtures()
            .into_iter()
            .next()
            .expect("golden provider fixture")
            .request,
    )
    .expect("serialize inner decision request")
}

pub(super) fn request_fixture(transport_attempt: u64, timeout_budget_ms: u64) -> Value {
    let mut base_decision_request = inner_request();
    base_decision_request["timeout_budget_ms"] = json!(timeout_budget_ms);
    json!({
        "base_decision_request": base_decision_request,
        "context_discriminator": CONTEXT_DISCRIMINATOR,
        "context_version": 1,
        "protocol_version": "continuous-agent-v1",
        "agent_session_id": "session.agent-1.v1",
        "agent_turn_id": "turn.agent-1.7",
        "decision_request_id": "request.agent-1.7",
        "retry_seq": 0,
        "transport_attempt": transport_attempt,
        "agent_subject": "agent-1",
        "runtime_binding": {
            "world_id": "world-1",
            "branch_id": "main",
            "finality_epoch": 7,
            "finality_block_hash": "blake3:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "finality_status": "verified",
            "base_tick": 42,
            "base_world_hash": "blake3:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "reorg_epoch": 3,
            "runtime_manifest_hash": "blake3:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
        },
        "observation_digest": "blake3:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
        "capability_catalog_digest": "blake3:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
        "capability_invocation_context_digest": "blake3:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        "memory_snapshot_digest": "blake3:1111111111111111111111111111111111111111111111111111111111111111",
        "goal_snapshot_digest": "blake3:2222222222222222222222222222222222222222222222222222222222222222",
        "continuation_digest": "blake3:3333333333333333333333333333333333333333333333333333333333333333",
        "adapter_protocol_version": "loopback-http-v1",
        "budget_contract": {"max_latency_ms": 60_000, "max_repair_attempts": 2, "max_model_calls": 4, "max_tool_calls": 3},
        "request_digest": "blake3:4444444444444444444444444444444444444444444444444444444444444444"
    })
}

pub(super) fn production_request_fixture(transport_attempt: u64, timeout_budget_ms: u64) -> Value {
    let mut fixture = request_fixture(transport_attempt, timeout_budget_ms);
    let subject = json!({
        "kind": "agent",
        "agent_id": "agent-1",
        "owner_binding": "owner-1",
        "generation": 1
    });
    let presenter = json!({
        "presenter_id": "provider-1",
        "presenter_kind": "provider",
        "session_id": "session.agent-1.v1"
    });
    let audience = json!({
        "world_id": "world-1",
        "branch_id": "main",
        "finality_epoch": 7,
        "target_kind": "world"
    });
    let catalog = json!({
        "snapshot_id": "catalog.agent-1.v1",
        "world_id": "world-1",
        "world_head": 42,
        "branch_id": "main",
        "finality_epoch": 7,
        "logical_tick": 42,
        "module_registry_hash": "blake3:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "policy_hash": "blake3:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        "revocation_epoch": 0,
        "subject": subject,
        "presenter": presenter,
        "audience": audience,
        "entries": [],
        "valid_until_tick": 100
    });
    let invocation = json!({
        "grant_id": "grant.agent-1.v1",
        "subject": catalog["subject"].clone(),
        "presenter": catalog["presenter"].clone(),
        "audience": catalog["audience"].clone(),
        "catalog_snapshot_id": "catalog.agent-1.v1",
        "module_id": "",
        "module_version": "",
        "response_nonce": "nonce.agent-1.v1"
    });
    fixture["base_decision_request"]["capability_catalog"] = catalog.clone();
    fixture["base_decision_request"]["capability_invocation_context"] = invocation.clone();
    fixture["capability_catalog_digest"] =
        json!(h_v1(COGNITION_CAPABILITY_CATALOG_DOMAIN, &catalog));
    fixture["capability_invocation_context_digest"] = json!(h_v1(
        COGNITION_CAPABILITY_INVOCATION_CONTEXT_DOMAIN,
        &invocation
    ));
    fixture
}

fn derived_request_digest(fixture: &Value) -> Digest32 {
    let mut canonical = fixture.clone();
    let object = canonical
        .as_object_mut()
        .expect("request fixture is an object");
    object.remove("request_digest");
    object.remove("transport_attempt");
    let base = object
        .get_mut("base_decision_request")
        .and_then(Value::as_object_mut)
        .expect("base decision request is an object");
    base.remove("timeout_budget_ms");
    base.get_mut("observation")
        .and_then(Value::as_object_mut)
        .expect("provider observation envelope is an object")
        .remove("timeout_budget_ms");
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&canonical)
        .expect("request fixture must be canonically encodable");
    h_v1(REQUEST_DOMAIN, &bytes)
}

pub(super) fn request_from_value(mut fixture: Value) -> ContinuousAgentRequestContextV1 {
    fixture["request_digest"] = json!(derived_request_digest(&fixture));
    serde_json::from_value(fixture).expect("decode ContinuousAgentRequestContextV1 fixture")
}

fn request(transport_attempt: u64, timeout_budget_ms: u64) -> ContinuousAgentRequestContextV1 {
    request_from_value(request_fixture(transport_attempt, timeout_budget_ms))
}

pub(super) fn production_turn_context(
    request_context: &ContinuousAgentRequestContextV1,
) -> ContinuousAgentTurnContextV1 {
    ContinuousAgentTurnContextV1 {
        agent_id: request_context.agent_subject.clone(),
        agent_session_id: request_context.agent_session_id.clone(),
        agent_turn_id: request_context.agent_turn_id.clone(),
        decision_request_id: request_context.decision_request_id.clone(),
        request_digest: request_context.request_digest.clone(),
        memory_snapshot: MemoryContextSnapshotV1::empty("session_private"),
        goal_snapshot: GoalSnapshotV1::empty(),
        continuation: None,
    }
}

pub(super) fn production_observation(agent_id: &str, time: u64) -> Observation {
    Observation {
        time,
        agent_id: agent_id.to_string(),
        pos: oasis7_simulator::GeoPos::new(0, 0, 0),
        self_resources: Default::default(),
        visibility_range_cm: 0,
        visible_agents: Vec::new(),
        visible_locations: Vec::new(),
        module_lifecycle: Default::default(),
        module_market: Default::default(),
        power_market: Default::default(),
        social_state: Default::default(),
    }
}

fn runtime_condition(value: Value) -> WakeConditionV1 {
    serde_json::from_value(value).expect("decode runtime WakeConditionV1 fixture")
}

fn runtime_continuation() -> AgentContinuation {
    serde_json::from_value(json!({
        "schema_version": "agent-continuation.v1",
        "continuation_id": "continuation-identity-1",
        "wake_id": "wake-identity-1",
        "world_id": "world-1",
        "branch_id": "main",
        "finality_epoch": 7,
        "finality_block_hash": "blake3:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "finality_status": "verified",
        "reorg_epoch": 3,
        "runtime_manifest_hash": "blake3:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
        "agent_id": "agent-1",
        "agent_session_id": "session.agent-1.v1",
        "agent_turn_id": "turn.agent-1.7",
        "decision_request_id": "request.agent-1.7",
        "origin_turn_id": "turn.agent-1.6",
        "origin_request_digest": "blake3:1111111111111111111111111111111111111111111111111111111111111111",
        "continuation_proposal_id": "proposal-identity-1",
        "proposal_digest": "blake3:2222222222222222222222222222222222222222222222222222222222222222",
        "action_or_envelope_digest": null,
        "wake_conditions": [{
            "schema_version": "wake-condition.v1",
            "kind": "at_or_after_tick",
            "logical_tick": 42
        }],
        "next_wake_tick": 42,
        "remaining_budget": {"unit": "steps", "value": 2},
        "valid_until_tick": 100,
        "precondition_digest": "blake3:3333333333333333333333333333333333333333333333333333333333333333",
        "wake_seq": 1,
        "status": "pending",
        "terminal_disposition": null
    }))
    .expect("decode runtime continuation fixture")
}

fn runtime_envelope_with_finality(
    finality_status: &str,
    finality_block_hash: &str,
) -> AgentDecisionEnvelopeV1 {
    serde_json::from_value(json!({
        "schema_version": "agent-decision-envelope.v1",
        "world_id": "world-identity-finality",
        "agent_id": "agent-identity-finality",
        "branch_id": "main",
        "finality_epoch": 0,
        "finality_block_hash": finality_block_hash,
        "finality_status": finality_status,
        "agent_session_id": "session.identity-finality",
        "agent_turn_id": "turn.identity-finality",
        "decision_request_id": "request.identity-finality",
        "retry_seq": 0,
        "base_tick": 0,
        "base_world_hash": "blake3:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        "reorg_epoch": 0,
        "runtime_manifest_hash": "blake3:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
        "capability_snapshot_hash": "blake3:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
        "authority_context_hash": "blake3:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
        "observation_digest": "blake3:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        "context_digest": "blake3:1111111111111111111111111111111111111111111111111111111111111111",
        "issued_at_tick": 0,
        "valid_until_tick": 10,
        "preconditions": [],
        "decision_kind": "wait",
        "action": {"type": "wait"},
        "request_digest": "blake3:2222222222222222222222222222222222222222222222222222222222222222",
        "decision_digest": "blake3:3333333333333333333333333333333333333333333333333333333333333333",
        "envelope_digest": "blake3:4444444444444444444444444444444444444444444444444444444444444444",
        "provider_invocation_key": "blake3:5555555555555555555555555555555555555555555555555555555555555555",
        "envelope_idempotency_key": "blake3:6666666666666666666666666666666666666666666666666666666666666666",
        "origin_intent_ref": null,
        "source": "provider"
    }))
    .expect("decode runtime finality envelope fixture")
}

fn response_fixture(decision: Value) -> Value {
    json!({
        "base_decision_response": {
            "decision": decision,
            "provider_error": null,
            "diagnostics": {},
            "trace_payload": {},
            "memory_write_intents": []
        },
        "context_discriminator": CONTEXT_DISCRIMINATOR,
        "context_version": 1,
        "agent_session_id": "session.agent-1.v1",
        "agent_turn_id": "turn.agent-1.7",
        "decision_request_id": "request.agent-1.7",
        "retry_seq": 0,
        "transport_attempt": 0,
        "request_digest": "blake3:4444444444444444444444444444444444444444444444444444444444444444"
    })
}

#[test]
fn request_digest_golden_excludes_request_digest_and_transport_attempt() {
    let first = request(0, 60_000);
    let retried = request(1, 60_000);

    assert_eq!(
        first
            .canonical_request_bytes()
            .expect("canonical request bytes"),
        retried
            .canonical_request_bytes()
            .expect("canonical retry bytes")
    );
    assert_eq!(
        first.request_digest().expect("request digest"),
        retried.request_digest()
    );
    assert_eq!(
        first
            .provider_invocation_key()
            .expect("provider invocation key"),
        retried.provider_invocation_key()
    );
    assert_eq!(
        first
            .provider_invocation_key()
            .expect("provider invocation key"),
        h_v1(
            PROVIDER_INVOCATION_DOMAIN,
            &first.request_digest().expect("request digest")
        )
    );
    assert_eq!(
        h_v1(
            REQUEST_DOMAIN,
            &first.canonical_request_bytes().expect("canonical bytes")
        ),
        first.request_digest().expect("request digest")
    );
}

#[test]
fn provider_key_is_invariant_to_timeout_and_transport_attempt() {
    let baseline = request(0, 100);
    let timeout_changed = request(0, 5_000);
    let transport_retry = request(9, 100);

    assert_eq!(
        baseline.provider_invocation_key().expect("provider key"),
        timeout_changed
            .provider_invocation_key()
            .expect("provider key")
    );
    assert_eq!(
        baseline.provider_invocation_key().expect("provider key"),
        transport_retry
            .provider_invocation_key()
            .expect("provider key")
    );
}

#[test]
fn provider_key_is_invariant_to_nested_observation_timeout_and_transport_attempt() {
    let baseline = request(0, 100);
    let mut nested_timeout = request_fixture(0, 100);
    nested_timeout["base_decision_request"]["observation"]["timeout_budget_ms"] = json!(5_000);
    let nested_timeout = request_from_value(nested_timeout);

    assert!(
        baseline
            .canonical_request_bytes()
            .expect("canonical baseline bytes")
            == nested_timeout
                .canonical_request_bytes()
                .expect("canonical retry bytes"),
        "nested provider observation timeout must be excluded from canonical bytes"
    );
    assert_eq!(
        baseline.request_digest(),
        nested_timeout.request_digest(),
        "nested provider observation timeout is transport metadata"
    );
    assert_eq!(
        baseline.provider_invocation_key(),
        nested_timeout.provider_invocation_key(),
        "nested provider observation timeout must not split provider dedupe"
    );
}

#[test]
fn runtime_wake_condition_identity_is_shared_and_order_insensitive() {
    let tick = runtime_condition(json!({
        "schema_version": "wake-condition.v1",
        "kind": "at_or_after_tick",
        "logical_tick": 42
    }));
    let receipt = runtime_condition(json!({
        "schema_version": "wake-condition.v1",
        "kind": "receipt_linked",
        "receipt_id": "blake3:9999999999999999999999999999999999999999999999999999999999999999"
    }));
    let canonical = WakeConditionValidator::canonicalize(vec![tick, receipt])
        .expect("canonicalize runtime wake conditions");
    let mut reversed = canonical.clone();
    reversed.reverse();

    let digest = WakeConditionValidator::conditions_digest(&canonical);
    assert!(
        digest.starts_with("blake3:"),
        "wake condition identity must use the shared BLAKE3 rendering"
    );
    assert_eq!(
        digest,
        WakeConditionValidator::conditions_digest(&reversed),
        "wake condition identity must hash the canonical sorted list"
    );
}

#[test]
fn runtime_continuation_status_identity_covers_binding_fields_and_uses_blake3() {
    let continuation = runtime_continuation();
    let digest = continuation.status_digest();
    assert!(
        digest.starts_with("blake3:"),
        "continuation status identity must use the shared BLAKE3 rendering"
    );

    let mut finality_changed = continuation.clone();
    finality_changed.finality_epoch += 1;
    assert_ne!(
        digest,
        finality_changed.status_digest(),
        "status identity must bind the Runtime finality tuple"
    );

    let mut proposal_changed = continuation;
    proposal_changed.proposal_digest =
        "blake3:9999999999999999999999999999999999999999999999999999999999999999".to_string();
    assert_ne!(
        digest,
        proposal_changed.status_digest(),
        "status identity must bind the continuation proposal digest"
    );
}

#[test]
fn outer_request_roundtrips_and_unknown_version_fails_closed() {
    let fixture = request_fixture(0, 60_000);
    let context: ContinuousAgentRequestContextV1 =
        serde_json::from_value(fixture.clone()).expect("decode outer request");
    let encoded = serde_json::to_value(&context).expect("encode outer request");
    let decoded: ContinuousAgentRequestContextV1 =
        serde_json::from_value(encoded).expect("round-trip outer request");
    assert_eq!(context, decoded);

    let mut unknown_version = fixture;
    unknown_version["context_version"] = json!(99);
    let error = request_from_value(unknown_version)
        .validate()
        .expect_err("unknown context version must fail closed");
    assert_eq!(error.code(), "unsupported_context_version");
}

#[test]
fn outer_request_rejects_unknown_authority_fields_during_decode() {
    let mut fixture = request_fixture(0, 60_000);
    fixture["unknown_authority_field"] = json!("must-fail-closed");
    let error = serde_json::from_value::<ContinuousAgentRequestContextV1>(fixture)
        .expect_err("unknown outer request authority fields must not be discarded");
    assert!(error.to_string().contains("unknown field"), "{error}");
}

#[test]
fn declared_request_digest_mismatch_fails_closed_at_harness_ingress() {
    let mut context = request_from_value(request_fixture(0, 60_000));
    context.request_digest =
        Digest32::from("blake3:9999999999999999999999999999999999999999999999999999999999999999");
    let mut store = AgentCognitionStore::default();
    let error = store
        .begin_request(context)
        .expect_err("declared digest mismatch must fail closed before acceptance");
    assert_eq!(error.code(), "request_digest_mismatch");
}

#[test]
fn harness_finality_binding_rejects_unknown_status_and_missing_verified_hash() {
    let mut unknown_status = request_fixture(0, 60_000);
    unknown_status["runtime_binding"]["finality_status"] = json!("unknown");
    let unknown_status = request_from_value(unknown_status);
    assert_eq!(
        unknown_status
            .validate()
            .expect_err("unknown finality status must fail closed")
            .code(),
        "recovery_pending"
    );

    let mut missing_verified_hash = request_fixture(0, 60_000);
    missing_verified_hash["runtime_binding"]["finality_block_hash"] = Value::Null;
    let missing_verified_hash = request_from_value(missing_verified_hash);
    assert_eq!(
        missing_verified_hash
            .validate()
            .expect_err("verified finality requires a block hash")
            .code(),
        "recovery_pending"
    );

    let mut pending_without_hash = request_fixture(0, 60_000);
    pending_without_hash["runtime_binding"]["finality_status"] = json!("pending");
    pending_without_hash["runtime_binding"]["finality_block_hash"] = Value::Null;
    let pending_without_hash = request_from_value(pending_without_hash);
    pending_without_hash
        .validate()
        .expect("pending finality may omit its block hash");
}

#[test]
fn runtime_finality_digest_type_rejects_unprefixed_block_hash() {
    let candidate = runtime_envelope_with_finality("verified", &"a".repeat(64));
    let error = MvccValidator::validate(&crate::world::new(), &candidate)
        .expect_err("runtime must reject an untyped finality block hash");
    assert_eq!(error.code(), "recovery_pending");
}

#[test]
fn outer_response_preserves_all_six_tagged_provider_decisions() {
    let fixture = golden_decision_provider_fixtures()
        .into_iter()
        .next()
        .expect("golden provider fixture");
    let query = ProviderDecision::Query {
        query_ref: "query-1".to_string(),
        query: AgentQuery::QuoteMicroDepotInstall(Action::MoveAgent {
            agent_id: "agent-1".to_string(),
            to: "loc-2".to_string(),
        }),
    };
    let module_command = ProviderDecision::ModuleCommand {
        module_command: ProviderModuleCommand {
            module_id: "m.weather".to_string(),
            module_version: "0.1.0".to_string(),
            namespace: "weather".to_string(),
            name: "observe".to_string(),
            schema_version: 1,
            schema_hash: "blake3:module".to_string(),
            payload: vec![1, 2, 3],
        },
    };
    let command_response: AgentCommandResponse = serde_json::from_value(json!({
        "response_nonce": "nonce-1",
        "subject": {"kind": "agent", "agent_id": "agent-1", "owner_binding": "owner-1", "generation": 1},
        "presenter": {"presenter_id": "provider-1", "presenter_kind": "provider"},
        "audience": {
            "world_id": "world-1", "branch_id": "main", "finality_epoch": 1,
            "target_kind": "module_instance", "target_id": "instance-1"
        },
        "catalog_snapshot_id": "catalog-1",
        "selected_entry": {
            "module_id": "m.weather", "module_version": "0.1.0", "namespace": "weather",
            "command": "observe", "schema_version": 1, "schema_hash": "0000000000000000000000000000000000000000000000000000000000000000",
            "max_payload_bytes": 128
        },
        "envelope": {
            "namespace": "weather", "name": "observe", "schema_version": 1,
            "schema_hash": "0000000000000000000000000000000000000000000000000000000000000000",
            "payload": [1, 2, 3]
        },
        "provider_id": "provider-1", "trace_id": "trace-1"
    }))
    .expect("decode typed module response");
    let decisions: Vec<Value> = vec![
        serde_json::to_value(ProviderDecision::Wait).expect("encode wait decision"),
        serde_json::to_value(ProviderDecision::WaitTicks { ticks: 3 })
            .expect("encode wait-ticks decision"),
        serde_json::to_value(fixture.expected_decision).expect("encode act decision"),
        serde_json::to_value(query).expect("encode query decision"),
        serde_json::to_value(module_command).expect("encode module command decision"),
        serde_json::to_value(ProviderDecision::ModuleCommandResponse {
            response: command_response,
        })
        .expect("encode module response decision"),
    ];

    for decision in decisions {
        let response: ContinuousAgentResponseContextV1 =
            serde_json::from_value(response_fixture(decision.clone()))
                .expect("decode outer response");
        let encoded = serde_json::to_value(response).expect("encode outer response");
        assert_eq!(encoded["base_decision_response"]["decision"], decision);
    }
}

#[test]
fn outer_response_and_feedback_reject_unknown_authority_fields_during_decode() {
    let mut response = response_fixture(
        serde_json::to_value(ProviderDecision::Wait).expect("encode wait decision"),
    );
    response["unknown_authority_field"] = json!(true);
    assert_eq!(
        ContinuousAgentResponseContextV1::validate_value(&response)
            .expect_err("unknown response field must use the stable contract error")
            .code(),
        "unknown_context_field"
    );

    let feedback = json!({
        "feedback_id": "feedback-unknown-field",
        "feedback_seq": 1,
        "agent_subject": "agent-1",
        "agent_session_id": "session-1",
        "agent_turn_id": "turn-1",
        "decision_request_id": "request-1",
        "status": "pending",
        "request_digest": "blake3:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "provenance": "runtime_authoritative",
        "unknown_authority_field": "must-fail-closed"
    });
    assert_eq!(
        FeedbackEnvelopeV1::validate_value(&feedback)
            .expect_err("unknown outer feedback authority fields must not be discarded")
            .code(),
        "unknown_context_field"
    );

    let mut request = request_fixture(0, 60_000);
    request["unknown_authority_field"] = json!(true);
    let request_error = ContinuousAgentRequestContextV1::validate_value(&request)
        .expect_err("unknown request field must use the stable contract error");
    assert_eq!(request_error.code(), "unknown_context_field");
}

#[path = "agent_cognition_identity_feedback_and_replay_tests.rs"]
mod feedback_and_replay_tests;
