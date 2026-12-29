#![allow(unused_imports, dead_code)]
use super::*;

#[test]
fn same_key_with_different_digest_is_a_fail_closed_collision() {
    let mut store = AgentCognitionStore::default();
    let first = request(0, 60_000);
    let mut collision = request_fixture(0, 60_000);
    collision["observation_digest"] =
        json!("blake3:9999999999999999999999999999999999999999999999999999999999999999");
    let second = request_from_value(collision);

    store.begin_request(first).expect("first request accepted");
    let error = store
        .begin_request(second)
        .expect_err("same key/different digest must fail closed");
    assert_eq!(error.code(), "request_identity_collision");
}

#[test]
fn one_agent_cannot_hold_two_sessions_but_two_agents_are_partitioned() {
    let mut store = AgentCognitionStore::default();
    store
        .begin_request(request(0, 60_000))
        .expect("first session accepted");

    let mut second_session = request_fixture(0, 60_000);
    second_session["agent_session_id"] = json!("session.agent-1.v2");
    second_session["agent_turn_id"] = json!("turn.agent-1.8");
    second_session["decision_request_id"] = json!("request.agent-1.8");
    let second_session = request_from_value(second_session);
    assert_eq!(
        store
            .begin_request(second_session)
            .expect_err("global per-agent single-flight")
            .code(),
        "agent_busy"
    );

    let mut other_agent = request_fixture(0, 60_000);
    other_agent["agent_subject"] = json!("agent-2");
    other_agent["base_decision_request"]["observation"]["agent_id"] = json!("agent-2");
    other_agent["agent_session_id"] = json!("session.agent-2.v1");
    other_agent["agent_turn_id"] = json!("turn.agent-2.1");
    other_agent["decision_request_id"] = json!("request.agent-2.1");
    store
        .begin_request(request_from_value(other_agent))
        .expect("different agents remain independent");
}

#[test]
fn feedback_partition_rejects_cross_agent_and_preserves_runtime_lineage() {
    let mut store = AgentCognitionStore::default();
    store
        .begin_request(request(0, 60_000))
        .expect("request accepted");
    let feedback: FeedbackEnvelopeV1 = serde_json::from_value(json!({
        "feedback_id": "feedback-1", "feedback_seq": 1,
        "agent_subject": "agent-2", "agent_session_id": "session.agent-2.v1",
        "agent_turn_id": "turn.agent-2.1", "decision_request_id": "request.agent-2.1",
        "candidate_action_id": null, "runtime_receipt_id": null,
        "status": "rejected", "request_digest": "blake3:cross-agent",
        "reject_reason": "no_effect", "provenance": "runtime_authoritative"
    }))
    .expect("decode feedback fixture");

    let diagnostic = store
        .accept_feedback(feedback)
        .expect_err("cross-agent feedback");
    assert_eq!(diagnostic.code(), "cross_agent_feedback");
}

#[test]
fn duplicate_terminal_feedback_id_is_idempotent_after_first_acceptance() {
    let mut store = AgentCognitionStore::default();
    let request_context = request(0, 60_000);
    let request_digest = request_context.request_digest().to_string();
    store
        .begin_request(request_context)
        .expect("request accepted");

    let feedback: FeedbackEnvelopeV1 = serde_json::from_value(json!({
        "feedback_id": "feedback-idempotent-1", "feedback_seq": 1,
        "agent_subject": "agent-1", "agent_session_id": "session.agent-1.v1",
        "agent_turn_id": "turn.agent-1.7", "decision_request_id": "request.agent-1.7",
        "candidate_action_id": 7, "runtime_receipt_id": null,
        "status": "rejected", "request_digest": request_digest,
        "reject_reason": "no_effect", "provenance": "runtime_authoritative"
    }))
    .expect("decode feedback fixture");

    store
        .accept_feedback(feedback.clone())
        .expect("first terminal feedback accepted");
    store
        .accept_feedback(feedback.clone())
        .expect("duplicate feedback_id must be an idempotent no-op");
    let mut tampered = feedback;
    tampered.reject_reason = Some("mutated_after_terminal".to_string());
    assert_eq!(
        store
            .accept_feedback(tampered)
            .expect_err("tampered replay")
            .code(),
        "feedback_id_conflict"
    );
}

#[test]
fn feedback_requires_runtime_provenance_canonical_status_and_nonzero_sequence() {
    let mut store = AgentCognitionStore::default();
    let request_context = request(0, 60_000);
    let request_digest = request_context.request_digest().to_string();
    store
        .begin_request(request_context)
        .expect("request accepted");

    let mut feedback: Value = json!({
        "feedback_id": "feedback-invalid-contract", "feedback_seq": 0,
        "agent_subject": "agent-1", "agent_session_id": "session.agent-1.v1",
        "agent_turn_id": "turn.agent-1.7", "decision_request_id": "request.agent-1.7",
        "candidate_action_id": null, "runtime_receipt_id": null,
        "status": "bogus", "request_digest": request_digest,
        "reject_reason": null, "provenance": "provider_unverified"
    });
    let error = store
        .accept_feedback(serde_json::from_value(feedback.clone()).expect("decode feedback"))
        .expect_err("untrusted status/provenance/sequence must fail closed");
    assert_eq!(error.code(), "feedback_contract_invalid");

    feedback["feedback_seq"] = json!(1);
    feedback["status"] = json!("rejected");
    feedback["provenance"] = json!("runtime_authoritative");
    store
        .accept_feedback(serde_json::from_value(feedback).expect("decode valid feedback"))
        .expect("canonical Runtime feedback accepted");
}

#[test]
fn feedback_sequence_gap_and_same_sequence_collision_fail_closed() {
    let mut store = AgentCognitionStore::default();
    let request_context = request(0, 60_000);
    let request_digest = request_context.request_digest().to_string();
    store
        .begin_request(request_context)
        .expect("request accepted");

    let feedback = |id: &str, seq: u64, reason: &str| {
        serde_json::from_value(json!({
            "feedback_id": id, "feedback_seq": seq,
            "agent_subject": "agent-1", "agent_session_id": "session.agent-1.v1",
            "agent_turn_id": "turn.agent-1.7", "decision_request_id": "request.agent-1.7",
            "candidate_action_id": 7, "runtime_receipt_id": null,
            "status": "pending", "request_digest": request_digest,
            "reject_reason": reason, "provenance": "runtime_authoritative"
        }))
        .expect("decode feedback")
    };

    let gap = store
        .accept_feedback(feedback("feedback-seq-3", 3, "gap"))
        .expect_err("a sequence gap must be held/reported");
    assert_eq!(gap.code(), "feedback_sequence_gap");

    let held_collision = store
        .accept_feedback(feedback("feedback-seq-3b", 3, "different-held"))
        .expect_err("a held sequence reused with a different envelope must collide");
    assert_eq!(held_collision.code(), "feedback_identity_collision");

    store
        .accept_feedback(feedback("feedback-seq-1", 1, "first"))
        .expect("first sequence accepted");
    let collision = store
        .accept_feedback(feedback("feedback-seq-1b", 1, "different"))
        .expect_err("same sequence with a different digest must collide");
    assert_eq!(collision.code(), "feedback_identity_collision");
}

#[test]
fn held_feedback_id_collision_across_future_sequences_does_not_corrupt_replay_state() {
    let mut store = AgentCognitionStore::default();
    let request_context = request(0, 60_000);
    let request_digest = request_context.request_digest().to_string();
    store
        .begin_request(request_context)
        .expect("request accepted");

    let feedback = |id: &str, seq: u64, reason: &str| {
        serde_json::from_value(json!({
            "feedback_id": id,
            "feedback_seq": seq,
            "agent_subject": "agent-1",
            "agent_session_id": "session.agent-1.v1",
            "agent_turn_id": "turn.agent-1.7",
            "decision_request_id": "request.agent-1.7",
            "candidate_action_id": 7,
            "runtime_receipt_id": null,
            "status": "pending",
            "request_digest": request_digest,
            "reject_reason": reason,
            "provenance": "runtime_authoritative"
        }))
        .expect("decode feedback")
    };

    let first_gap = store
        .accept_feedback(feedback("feedback-held-id", 4, "first"))
        .expect_err("the first future envelope must be held");
    assert_eq!(first_gap.code(), "feedback_sequence_gap");

    let exact_hold_replay = store
        .accept_feedback(feedback("feedback-held-id", 4, "first"))
        .expect_err("an exact held replay must remain pending behind the gap");
    assert_eq!(exact_hold_replay.code(), "feedback_sequence_gap");

    let duplicate_id = store
        .accept_feedback(feedback("feedback-held-id", 5, "same ID, new sequence"))
        .expect_err("a held feedback_id reused at another sequence must collide");
    assert_eq!(duplicate_id.code(), "feedback_id_conflict");

    for sequence in 1..=3 {
        store
            .accept_feedback(feedback(
                &format!("feedback-seq-{sequence}"),
                sequence,
                "drain",
            ))
            .expect("contiguous feedback must advance the hold window");
    }

    store
        .accept_feedback(feedback("feedback-seq-5", 5, "after collision"))
        .expect("rejected duplicate must not occupy the later sequence slot");
}

#[test]
fn production_outer_context_preserves_retry_transport_and_runtime_binding() {
    let mut fixture = production_request_fixture(2, 60_000);
    fixture["retry_seq"] = json!(2);
    let request_context = request_from_value(fixture);
    let turn_context = ContinuousAgentTurnContextV1 {
        agent_id: request_context.agent_subject.clone(),
        agent_session_id: request_context.agent_session_id.clone(),
        agent_turn_id: request_context.agent_turn_id.clone(),
        decision_request_id: request_context.decision_request_id.clone(),
        request_digest: request_context.request_digest.clone(),
        memory_snapshot: MemoryContextSnapshotV1::empty("session_private"),
        goal_snapshot: GoalSnapshotV1::empty(),
        continuation: None,
    };
    let mut runner = provider_backed_runner_with_empty_runtime_history("agent-1");
    let turn_id = runner
        .start_turn_with_request_context("agent-1", turn_context, request_context.clone())
        .expect("production outer request accepted");
    let outcome = loop {
        if let Some(outcome) = runner
            .poll_completed()
            .expect("poll provider completion")
            .into_iter()
            .find(|outcome| outcome.turn_id == turn_id)
        {
            break outcome;
        }
        std::thread::yield_now();
    };
    let prepared = outcome
        .prepared_request_context
        .expect("outer context retained through completion");
    assert_eq!(prepared.retry_seq, 2);
    assert_eq!(prepared.transport_attempt, 2);
    assert_eq!(prepared.runtime_binding, request_context.runtime_binding);
    let response = outcome
        .prepared_response_context
        .expect("response identity retained for replay/artifact binding");
    assert_eq!(response.retry_seq, prepared.retry_seq);
    assert_eq!(response.transport_attempt, prepared.transport_attempt);
    assert_eq!(
        response.response_digest,
        cognition_response_digest(&response.base_decision_response)
    );
    let artifact_identity = response.response_artifact_identity();
    response
        .validate_response_artifact_identity(&artifact_identity)
        .expect("response artifact identity binds complete lineage");
    let identity_payload = response
        .response_artifact_identity_payload()
        .expect("encode response artifact identity payload");
    assert_eq!(
        identity_payload["artifact_digest"],
        artifact_identity.artifact_digest.as_str()
    );
}

#[test]
fn retry_awaiting_turn_preserves_identity_and_increments_only_transport_attempt() {
    let request_context = request_from_value({
        let mut fixture = production_request_fixture(1, 60_000);
        fixture["retry_seq"] = json!(1);
        fixture
    });
    let turn_context = production_turn_context(&request_context);
    let mut runner = provider_backed_runner_with_empty_runtime_history("agent-1");
    let turn_id = runner
        .start_turn_with_request_context_and_observation(
            "agent-1",
            production_observation("agent-1", 42),
            turn_context.clone(),
            request_context.clone(),
        )
        .expect("open production provider turn");
    let first = loop {
        if let Some(outcome) = runner
            .poll_completed()
            .expect("poll production turn")
            .into_iter()
            .find(|outcome| outcome.turn_id == turn_id)
        {
            break outcome;
        }
        std::thread::yield_now();
    };
    assert_eq!(
        first
            .prepared_request_context
            .as_ref()
            .map(|context| context.transport_attempt),
        Some(1)
    );

    let retried_turn_id = runner
        .retry_awaiting_turn_with_request_context_and_observation(
            "agent-1",
            production_observation("agent-1", 43),
            turn_context.clone(),
            request_context.clone(),
        )
        .expect("awaiting production turn can retry without re-admission");
    assert_eq!(retried_turn_id, turn_id);
    assert!(runner.provider_is_still_in_flight("agent-1"));
    assert_eq!(runner.active_turn_count(), 1);
    let reentry = runner
        .start_turn_with_request_context_and_observation(
            "agent-1",
            production_observation("agent-1", 43),
            turn_context,
            request_context.clone(),
        )
        .expect_err("retry must preserve the awaiting single-flight guard");
    assert_eq!(reentry.code(), "agent_busy");
    let retry_outcome = loop {
        if let Some(outcome) = runner
            .poll_completed()
            .expect("poll retried production turn")
            .into_iter()
            .find(|outcome| outcome.turn_id == turn_id)
        {
            break outcome;
        }
        std::thread::yield_now();
    };
    let retried_context = retry_outcome
        .prepared_request_context
        .expect("retry retains outer request context");
    assert_eq!(retried_context.transport_attempt, 2);
    assert_eq!(retried_context.retry_seq, 1);
    assert_eq!(
        retried_context.request_digest,
        request_context.request_digest
    );
}

#[test]
fn retry_awaiting_turn_rejects_mismatched_identity_digest_and_terminal_feedback() {
    let request_context = request_from_value({
        let mut fixture = production_request_fixture(1, 60_000);
        fixture["retry_seq"] = json!(1);
        fixture
    });
    let turn_context = production_turn_context(&request_context);
    let mut runner = provider_backed_runner_with_empty_runtime_history("agent-1");
    let turn_id = runner
        .start_turn_with_request_context_and_observation(
            "agent-1",
            production_observation("agent-1", 42),
            turn_context.clone(),
            request_context.clone(),
        )
        .expect("open production provider turn");
    let outcome = loop {
        if let Some(outcome) = runner
            .poll_completed()
            .expect("poll production turn")
            .into_iter()
            .find(|outcome| outcome.turn_id == turn_id)
        {
            break outcome;
        }
        std::thread::yield_now();
    };

    let mut mismatched_context = turn_context.clone();
    mismatched_context.agent_turn_id = "turn.other".to_string();
    let identity_error = runner
        .retry_awaiting_turn_with_request_context_and_observation(
            "agent-1",
            production_observation("agent-1", 43),
            mismatched_context,
            request_context.clone(),
        )
        .expect_err("retry must reject a different turn identity");
    assert!(identity_error.to_string().contains("retry"));

    let mut mismatched_request = request_context.clone();
    mismatched_request.request_digest = Digest32::from(format!("blake3:{}", "9".repeat(64)));
    let digest_error = runner
        .retry_awaiting_turn_with_request_context_and_observation(
            "agent-1",
            production_observation("agent-1", 43),
            turn_context.clone(),
            mismatched_request,
        )
        .expect_err("retry must reject a different request digest");
    assert!(digest_error.to_string().contains("request_digest"));
    assert!(!runner.provider_is_still_in_flight("agent-1"));

    let mut terminal = outcome
        .feedback_for_runtime_status("failed", None)
        .expect("build terminal feedback");
    terminal.provenance = "runtime_authoritative".to_string();
    runner
        .consume_runtime_feedback(
            "agent-1",
            terminal,
            &mut crate::simulator_tests::MemoryWriteStore::default(),
        )
        .expect("Runtime terminal feedback releases the turn");

    let error = runner
        .retry_awaiting_turn_with_request_context_and_observation(
            "agent-1",
            production_observation("agent-1", 43),
            turn_context,
            request_context,
        )
        .expect_err("terminal feedback must make retry unavailable");
    assert_eq!(error.code(), "cognition_error");
    assert!(error.to_string().contains("awaiting"));
}

#[test]
fn production_context_rejects_null_capability_discovery_context() {
    let mut fixture = request_fixture(1, 60_000);
    fixture["retry_seq"] = json!(1);
    let request_context = request_from_value(fixture);
    let error = request_context
        .validate_production_lane()
        .expect_err("production context must carry Runtime capability discovery");
    assert_eq!(error.code(), "missing_capability_context");
}

#[test]
fn production_context_rejects_capability_for_a_different_agent() {
    let mut fixture = production_request_fixture(1, 60_000);
    fixture["retry_seq"] = json!(1);
    fixture["base_decision_request"]["capability_catalog"]["subject"]["agent_id"] =
        json!("agent-2");
    fixture["base_decision_request"]["capability_invocation_context"]["subject"]["agent_id"] =
        json!("agent-2");
    let catalog = fixture["base_decision_request"]["capability_catalog"].clone();
    let invocation = fixture["base_decision_request"]["capability_invocation_context"].clone();
    fixture["capability_catalog_digest"] =
        json!(h_v1(COGNITION_CAPABILITY_CATALOG_DOMAIN, &catalog));
    fixture["capability_invocation_context_digest"] = json!(h_v1(
        COGNITION_CAPABILITY_INVOCATION_CONTEXT_DOMAIN,
        &invocation
    ));
    let request_context = request_from_value(fixture);
    let error = request_context
        .validate_production_lane()
        .expect_err("production context must bind capabilities to the requesting agent");
    assert_eq!(error.code(), "capability_subject_mismatch");
}

#[test]
fn production_provider_behavior_fences_contextless_legacy_entry() {
    let behavior = ProviderBackedAgentBehavior::new(
        "agent-1",
        MockDecisionProvider::new("fenced-provider"),
        vec![ActionCatalogEntry::new("wait", "wait")],
    );
    let mut runner = AsyncAgentRunner::new(1).expect("create runner");
    runner.register(behavior).expect("register fenced provider");
    let outcome = runner
        .run_one_turn()
        .expect("fenced turn completes diagnostically");
    assert_eq!(outcome.lifecycle, AsyncTurnLifecycle::Failed);
    assert_eq!(
        outcome.feedback,
        AsyncTurnFeedback::ProviderError {
            code: "continuous_context_required".to_string()
        }
    );
}

#[test]
fn legacy_provider_lane_requires_explicit_compatibility_selection() {
    let behavior = ProviderBackedAgentBehavior::new_legacy_compatibility(
        "agent-1",
        MockDecisionProvider::new("legacy-provider"),
        vec![ActionCatalogEntry::new("wait", "wait")],
    );
    let mut runner = AsyncAgentRunner::new(1).expect("create runner");
    runner.register(behavior).expect("register legacy provider");
    let outcome = runner
        .run_one_turn()
        .expect("legacy compatibility turn completes");
    assert_eq!(outcome.lifecycle, AsyncTurnLifecycle::Completed);
}

#[test]
fn legacy_feedback_without_committed_receipt_is_ambiguous() {
    let legacy = json!({
        "action_id": 7,
        "success": true,
        "reject_reason": null,
        "emitted_events": [],
        "world_delta_summary": "legacy response"
    });
    let error =
        crate::simulator_tests::continuous_agent_harness::feedback_v1_from_legacy_value(legacy)
            .expect_err("legacy success without committed receipt is ambiguous");
    assert_eq!(error.code(), "legacy_feedback_ambiguous");
}

#[test]
fn cognition_wire_exports_the_shared_v1_types() {
    fn assert_wire_types<
        D: serde::Serialize + serde::de::DeserializeOwned,
        F: serde::Serialize + serde::de::DeserializeOwned,
        M: serde::Serialize + serde::de::DeserializeOwned,
        R: serde::Serialize + serde::de::DeserializeOwned,
    >() {
    }

    assert_wire_types::<Digest32, FinalityBindingV1, MemoryWriteIntentV1, RuntimeBindingV1>();
}
