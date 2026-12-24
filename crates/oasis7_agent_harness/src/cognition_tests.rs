use super::*;
use oasis7_agent_api::{GoalSnapshotV1, MemoryContextSnapshotV1};

const DIGEST: &str = "blake3:1111111111111111111111111111111111111111111111111111111111111111";

fn turn(agent: &str, request: &str) -> ContinuousAgentTurnContextV1 {
    ContinuousAgentTurnContextV1 {
        agent_id: agent.into(),
        agent_session_id: "session-1".into(),
        agent_turn_id: "turn-1".into(),
        decision_request_id: request.into(),
        request_digest: Digest32::from(DIGEST),
        memory_snapshot: MemoryContextSnapshotV1::empty("session_private"),
        goal_snapshot: GoalSnapshotV1::empty(),
        continuation: None,
    }
}

fn feedback(agent: &str, seq: u64, id: &str, status: &str) -> FeedbackEnvelopeV1 {
    FeedbackEnvelopeV1 {
        feedback_id: id.into(),
        feedback_seq: seq,
        agent_subject: agent.into(),
        agent_session_id: "session-1".into(),
        agent_turn_id: "turn-1".into(),
        decision_request_id: "request-1".into(),
        candidate_action_id: (status == "committed").then_some(7),
        runtime_receipt_id: (status == "committed").then(|| "receipt-1".into()),
        status: status.into(),
        request_digest: Digest32::from(DIGEST),
        reject_reason: None,
        provenance: "runtime_authoritative".into(),
    }
}

#[test]
fn single_flight_replay_and_terminal_feedback_keep_the_existing_contract() {
    let mut store = AgentCognitionStore::default();
    store.begin_turn(&turn("agent-1", "request-1")).unwrap();
    store.begin_turn(&turn("agent-1", "request-1")).unwrap();
    assert_eq!(
        store
            .begin_turn(&turn("agent-1", "request-2"))
            .unwrap_err()
            .code(),
        "agent_busy"
    );
    store
        .accept_compatibility_feedback(feedback("agent-1", 1, "feedback-1", "committed"))
        .unwrap();
    assert!(store.contains_feedback("agent-1", "session-1", "feedback-1"));
    assert_eq!(
        store
            .begin_turn(&turn("agent-1", "request-1"))
            .unwrap_err()
            .code(),
        "request_replay"
    );
}

#[test]
fn feedback_sequence_gap_is_held_but_not_applied_until_contiguous() {
    let mut store = AgentCognitionStore::default();
    store.begin_turn(&turn("agent-1", "request-1")).unwrap();
    assert_eq!(
        store
            .accept_compatibility_feedback(feedback("agent-1", 2, "feedback-2", "pending"))
            .unwrap_err()
            .code(),
        "feedback_sequence_gap"
    );
    store
        .accept_compatibility_feedback(feedback("agent-1", 1, "feedback-1", "pending"))
        .unwrap();
    assert!(store.contains_feedback("agent-1", "session-1", "feedback-2"));
}

#[test]
fn feedback_from_another_subject_cannot_close_active_turn() {
    let mut store = AgentCognitionStore::default();
    store.begin_turn(&turn("agent-1", "request-1")).unwrap();
    assert_eq!(
        store
            .accept_compatibility_feedback(feedback("agent-2", 1, "forged", "failed"))
            .unwrap_err()
            .code(),
        "cross_agent_feedback"
    );
    assert_eq!(store.active_by_agent.len(), 1);
}

#[test]
fn recovery_imports_acknowledged_replay_metadata_without_replaying_effects() {
    let history = vec![FeedbackHistoryProjection {
        feedback: feedback("agent-1", 1, "feedback-1", "committed"),
        acknowledged: true,
        lineage: None,
    }];
    let mut store = AgentCognitionStore::default();
    store.restore_validated_feedback_history(&history).unwrap();

    assert!(store.feedback_recovery_initialized());
    assert!(store.contains_feedback("agent-1", "session-1", "feedback-1"));
    assert!(store.active_by_agent.is_empty());
    assert!(store.feedback_recovery_blocked.is_empty());
}

#[test]
fn incomplete_feedback_history_fences_only_its_agent_session() {
    let history = vec![FeedbackHistoryProjection {
        feedback: feedback("agent-1", 2, "feedback-gap", "committed"),
        acknowledged: false,
        lineage: None,
    }];
    let mut store = AgentCognitionStore::default();
    store.restore_validated_feedback_history(&history).unwrap();

    assert!(!store.feedback_recovery_initialized());
    assert!(store.feedback_recovery_blocked("agent-1", "session-1"));
    assert!(!store.contains_feedback("agent-1", "session-1", "feedback-gap"));
    assert_eq!(
        store
            .begin_turn(&turn("agent-1", "request-1"))
            .unwrap_err()
            .code(),
        "feedback_recovery_blocked"
    );
    store.begin_turn(&turn("agent-2", "request-2")).unwrap();
}
