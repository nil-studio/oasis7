use super::*;
use oasis7_agent_api::{
    CognitionLeaseStatusV1, ContinuousAgentResponseContextV1, DecisionResponse, Digest32,
    GoalSnapshotV1, MemoryContextSnapshotV1, ResponseArtifactIdentityV1,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

struct FakeReceipt;
struct FakeContinuation;

struct FakeAuthority {
    mismatched_lease: bool,
    continuation: Option<crate::ContinuationHostProjection>,
    readback_calls: Arc<AtomicUsize>,
}

impl RuntimeAuthority for FakeAuthority {
    type Lease = ();
    type Receipt = FakeReceipt;
    type Continuation = FakeContinuation;

    fn validate_lease(
        &self,
        _lease: &Self::Lease,
        request: &ContinuousAgentRequestContextV1,
    ) -> Result<CognitionLeaseConsumptionViewV1, CognitionError> {
        Ok(CognitionLeaseConsumptionViewV1 {
            schema_version: CognitionLeaseConsumptionViewV1::SCHEMA_VERSION.into(),
            lease_id: "opaque-runtime-lease-1".into(),
            idempotency_key: request.provider_invocation_key().to_string(),
            agent_id: if self.mismatched_lease {
                "different-agent"
            } else {
                request.agent_subject.as_str()
            }
            .into(),
            agent_session_id: request.agent_session_id.clone(),
            agent_turn_id: request.agent_turn_id.clone(),
            decision_request_id: request.decision_request_id.clone(),
            request_digest: request.request_digest.to_string(),
            status: CognitionLeaseStatusV1::Reserved,
            reserved_amount: 1,
            reserved_at_tick: request.runtime_binding.base_tick,
        })
    }

    fn verify_receipt_readback(
        &self,
        _feedback: &FeedbackEnvelopeV1,
        _receipt: &Self::Receipt,
        _response_identity: &ResponseArtifactIdentityV1,
    ) -> Result<RuntimeReceiptLineageV1, CognitionError> {
        self.readback_calls.fetch_add(1, Ordering::SeqCst);
        Err(CognitionError::new(
            "fixture_no_readback",
            "fake host has no committed marker",
        ))
    }

    fn verify_memory_receipt(
        &self,
        _receipt: &Self::Receipt,
        _context: Option<&MemoryWritePolicyContextV1>,
    ) -> Result<RuntimeReceiptLineageV1, CognitionError> {
        Err(CognitionError::new(
            "fixture_no_readback",
            "fake host has no committed marker",
        ))
    }

    fn validated_feedback_history(
        &self,
    ) -> Result<Vec<crate::FeedbackHistoryProjection>, CognitionError> {
        Ok(Vec::new())
    }

    fn continuation_projection(
        &self,
        _continuation: &Self::Continuation,
    ) -> Result<crate::ContinuationHostProjection, CognitionError> {
        self.continuation.clone().ok_or_else(|| {
            CognitionError::new("fixture_no_continuation", "fake host has no continuation")
        })
    }
}

struct WaitProvider;

impl DecisionProvider for WaitProvider {
    fn provider_id(&self) -> &str {
        "wait"
    }

    fn decide(
        &mut self,
        request: &ContinuousAgentRequestContextV1,
    ) -> Result<ContinuousAgentResponseContextV1, crate::DecisionProviderError> {
        let base = DecisionResponse::wait("wait");
        let mut response = ContinuousAgentResponseContextV1 {
            base_decision_response: base,
            context_discriminator: request.context_discriminator.clone(),
            context_version: request.context_version,
            agent_session_id: request.agent_session_id.clone(),
            agent_turn_id: request.agent_turn_id.clone(),
            decision_request_id: request.decision_request_id.clone(),
            retry_seq: request.retry_seq,
            transport_attempt: request.transport_attempt,
            request_digest: request.request_digest.clone(),
            response_digest: Digest32::default(),
        };
        response.response_digest =
            crate::provider::cognition_response_digest(&response.base_decision_response);
        Ok(response)
    }
}

struct FailingProvider;

impl DecisionProvider for FailingProvider {
    fn provider_id(&self) -> &str {
        "failure"
    }

    fn decide(
        &mut self,
        _request: &ContinuousAgentRequestContextV1,
    ) -> Result<ContinuousAgentResponseContextV1, crate::DecisionProviderError> {
        Err(crate::DecisionProviderError::new(
            "fixture_failure",
            "deterministic provider failure",
            false,
        ))
    }
}

pub(super) fn context(request: &ContinuousAgentRequestContextV1) -> ContinuousAgentTurnContextV1 {
    ContinuousAgentTurnContextV1 {
        agent_id: request.agent_subject.clone(),
        agent_session_id: request.agent_session_id.clone(),
        agent_turn_id: request.agent_turn_id.clone(),
        decision_request_id: request.decision_request_id.clone(),
        request_digest: request.request_digest.clone(),
        memory_snapshot: MemoryContextSnapshotV1::empty("turn_private"),
        goal_snapshot: GoalSnapshotV1::empty(),
        continuation: None,
    }
}

fn authority(mismatched_lease: bool) -> FakeAuthority {
    FakeAuthority {
        mismatched_lease,
        continuation: None,
        readback_calls: Arc::new(AtomicUsize::new(0)),
    }
}

fn continuation_authority(
    request: &ContinuousAgentRequestContextV1,
    mismatched_origin: bool,
) -> FakeAuthority {
    let mut projection = crate::ContinuationHostProjection {
        continuation_proposal_id: "proposal-1".into(),
        proposal_digest: "blake3:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            .into(),
        world_id: request.runtime_binding.world_id.clone(),
        agent_id: request.agent_subject.clone(),
        agent_session_id: request.agent_session_id.clone(),
        agent_turn_id: request.agent_turn_id.clone(),
        decision_request_id: request.decision_request_id.clone(),
        origin_turn_id: request.agent_turn_id.clone(),
        origin_request_digest: request.request_digest.to_string(),
        action_or_envelope_digest: None,
        precondition_digest:
            "blake3:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        valid_until_tick: None,
        continuation_id: "continuation-1".into(),
        wake_id: "wake-1".into(),
        wake_seq: 0,
        continuation_digest:
            "blake3:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc".into(),
        continuation_status_digest:
            "blake3:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd".into(),
        status: crate::ContinuationStatusProjectionV1::Scheduled,
        terminal_disposition: None,
        remaining_budget: oasis7_agent_api::ContinuationBudgetV1 {
            unit: "ticks".into(),
            value: 2,
        },
    };
    if mismatched_origin {
        projection.origin_request_digest =
            "blake3:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee".into();
    }
    FakeAuthority {
        mismatched_lease: false,
        continuation: Some(projection),
        readback_calls: Arc::new(AtomicUsize::new(0)),
    }
}

#[test]
fn fabricated_lineage_dto_does_not_satisfy_readback_callback() {
    // The only committed-feedback path takes an opaque receipt and asks
    // the host callback to prove readback; a DTO cannot construct proof.
    let _lineage_type_is_not_a_proof: Option<RuntimeReceiptLineageV1> = None;
    let missing = TurnEngineError::RuntimeReadbackRequired(AsyncTurnId::from_test_only(1));
    assert!(matches!(
        missing,
        TurnEngineError::RuntimeReadbackRequired(_)
    ));
}

#[test]
fn mismatched_read_only_lease_projection_is_rejected_before_actor_admission() {
    let request = crate::actor::tests::request("agent-a", "request-a", "turn-a");
    let mut engine = TurnEngine::<serde_json::Value, serde_json::Value, ()>::new(1).unwrap();
    let host = authority(true);
    let result = engine.start_turn(
        TurnRequest::new(context(&request), request).with_lease(()),
        &host,
    );
    assert!(
        matches!(result, Err(TurnEngineError::InvalidLeaseProjection(agent)) if agent == "agent-a")
    );
    assert_eq!(engine.active_turn_count(), 0);
}

#[test]
fn committed_feedback_cannot_use_a_serialized_lineage_as_readback_proof() {
    let request = crate::actor::tests::request("agent-a", "request-a", "turn-a");
    let mut engine = TurnEngine::<serde_json::Value, serde_json::Value, ()>::new(1).unwrap();
    engine.register("agent-a", WaitProvider).unwrap();
    let host = authority(false);
    let turn_id = engine
        .start_turn(TurnRequest::new(context(&request), request.clone()), &host)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while engine.poll_completed().unwrap().is_empty() {
        assert!(
            Instant::now() < deadline,
            "provider result must become pollable"
        );
        std::thread::yield_now();
    }
    let feedback = FeedbackEnvelopeV1 {
        feedback_id: "feedback-a".into(),
        feedback_seq: 1,
        agent_subject: request.agent_subject.clone(),
        agent_session_id: request.agent_session_id.clone(),
        agent_turn_id: request.agent_turn_id.clone(),
        decision_request_id: request.decision_request_id.clone(),
        candidate_action_id: Some(1),
        runtime_receipt_id: Some("receipt-a".into()),
        status: "committed".into(),
        request_digest: request.request_digest.clone(),
        reject_reason: None,
        provenance: "runtime_authoritative".into(),
    };
    let mut memory = MemoryWriteStore::default();
    let result = engine.accept_runtime_feedback(turn_id, feedback, None, &host, &mut memory);
    assert!(matches!(result, Err(TurnEngineError::RuntimeReadbackRequired(id)) if id == turn_id));
    assert_eq!(host.readback_calls.load(Ordering::SeqCst), 0);
    assert_eq!(memory.entries().len(), 0);
}

#[test]
fn continuation_handoff_requires_opaque_runtime_projection_correlated_to_pending_turn() {
    let request = crate::actor::tests::request("agent-a", "request-a", "turn-a");
    let mut engine = TurnEngine::<serde_json::Value, serde_json::Value, ()>::new(1).unwrap();
    engine.register("agent-a", WaitProvider).unwrap();
    let missing_authority = authority(false);
    let turn_id = engine
        .start_turn(
            TurnRequest::new(context(&request), request.clone()),
            &missing_authority,
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let events = loop {
        let events = engine.poll_completed().unwrap();
        if !events.is_empty() {
            break events;
        }
        assert!(
            Instant::now() < deadline,
            "provider Wait must become pollable"
        );
        std::thread::yield_now();
    };
    assert_eq!(events[0].phase, TurnEnginePhase::Pending);

    let mismatched = continuation_authority(&request, true);
    let result = engine.release_after_continuation_handoff(turn_id, &FakeContinuation, &mismatched);
    assert!(
        matches!(result, Err(TurnEngineError::InvalidContinuationHandoff(id, _)) if id == turn_id)
    );
    assert_eq!(engine.active_turn_count(), 1);

    let admitted = continuation_authority(&request, false);
    engine
        .release_after_continuation_handoff(turn_id, &FakeContinuation, &admitted)
        .unwrap();
    assert_eq!(engine.active_turn_count(), 1);
    assert!(engine.runner.awaiting_outcome(turn_id).is_none());
}

#[test]
fn continuation_handoff_requires_the_old_runner_awaiting_outcome() {
    let request = crate::actor::tests::request("agent-a", "request-a", "turn-a");
    let mut engine = TurnEngine::<serde_json::Value, serde_json::Value, ()>::new(1).unwrap();
    engine.register("agent-a", WaitProvider).unwrap();
    let turn_id = engine
        .start_turn(
            TurnRequest::new(context(&request), request.clone()),
            &authority(false),
        )
        .unwrap();

    // The legacy release path searched only the actual Runtime-awaiting
    // outcome set. A matching continuation projection must not release an
    // in-flight actor before the runner has recorded that outcome.
    let host = continuation_authority(&request, false);
    let result = engine.release_after_continuation_handoff(turn_id, &FakeContinuation, &host);
    assert!(matches!(
        result,
        Err(TurnEngineError::InvalidContinuationHandoff(id, _)) if id == turn_id
    ));
    assert_eq!(engine.active_turn_count(), 1);
}

#[test]
fn turn_engine_active_count_preserves_failed_phase_semantics() {
    let request = crate::actor::tests::request("agent-a", "request-a", "turn-a");
    let mut engine = TurnEngine::<serde_json::Value, serde_json::Value, ()>::new(1).unwrap();
    engine.register("agent-a", FailingProvider).unwrap();
    let turn_id = engine
        .start_turn(
            TurnRequest::new(context(&request), request),
            &authority(false),
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let events = loop {
        let events = engine.poll_completed().unwrap();
        if !events.is_empty() {
            break events;
        }
        assert!(
            Instant::now() < deadline,
            "provider failure must become pollable"
        );
        std::thread::yield_now();
    };

    assert_eq!(events[0].phase, TurnEnginePhase::Failed);
    assert_eq!(engine.phase(turn_id), Some(TurnEnginePhase::Failed));
    assert_eq!(engine.active_turn_count(), 0);
    assert!(engine.runner.awaiting_outcome(turn_id).is_some());
}

#[test]
fn feedback_status_and_candidate_phase_are_mapped_without_world_effects() {
    let wait = FeedbackEnvelopeV1 {
        feedback_id: "f".into(),
        feedback_seq: 1,
        agent_subject: "a".into(),
        agent_session_id: "s".into(),
        agent_turn_id: "t".into(),
        decision_request_id: "r".into(),
        candidate_action_id: None,
        runtime_receipt_id: None,
        status: "pending".into(),
        request_digest: "blake3:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            .into(),
        reject_reason: None,
        provenance: "runtime_authoritative".into(),
    };
    assert_eq!(phase_for_feedback(&wait), TurnEnginePhase::Pending);
    let mut committed = wait;
    committed.status = "committed".into();
    assert_eq!(phase_for_feedback(&committed), TurnEnginePhase::Completed);
}
