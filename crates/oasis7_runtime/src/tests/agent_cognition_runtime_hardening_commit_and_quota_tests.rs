#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;

#[cfg(feature = "test_tier_full")]
#[test]
fn scheduler_persists_selected_wake_identity_and_releases_it_on_cancel() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("validated scheduler");
    bind_test_turn(&mut world);
    let admitted = world
        .admit_cognition_continuation(proposal(&world))
        .expect("admit continuation");
    world.step().expect("advance to wake tick");
    let selected = world
        .select_ready_cognition_wakes(world.state().time)
        .expect("select ready wake");
    if selected.is_empty() {
        // The production World tick may already own the scheduler lease.
        assert_eq!(
            world.cognition_scheduler_snapshot()["in_flight"][admitted.wake_id.as_str()]["wake_id"],
            admitted.wake_id
        );
    } else {
        assert_eq!(selected.len(), 1);
    }
    let before = world.cognition_scheduler_snapshot();
    assert_eq!(
        before["in_flight"][admitted.wake_id.as_str()]["wake_id"],
        admitted.wake_id
    );

    let dir = temp_dir("in-flight-wake");
    world.save_to_dir(&dir).expect("save selected wake");
    let mut restored = World::load_from_dir(&dir).expect("restore selected wake");
    assert_eq!(
        restored.cognition_scheduler_snapshot()["in_flight"][admitted.wake_id.as_str()],
        before["in_flight"][admitted.wake_id.as_str()]
    );
    let recovered = restored
        .recover_cognition_scheduler(restored.state().time)
        .expect("recover selected wake without dropping its identity");
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].wake_id, admitted.wake_id);
    assert_eq!(
        restored.cognition_scheduler_snapshot()["active"][0]["wake_id"],
        admitted.wake_id
    );
    restored
        .transition_cognition_continuation(
            admitted.continuation_id.as_str(),
            ContinuationStatusV1::Cancelled,
            restored.state().time,
        )
        .expect("cancel selected continuation");
    assert!(
        restored.cognition_scheduler_snapshot()["in_flight"]
            .get(admitted.wake_id.as_str())
            .is_none(),
        "terminal cancellation must release the exact in-flight wake"
    );
    let kinds: Vec<&str> = restored.cognition()["cognition_journal"]["events"]
        .as_array()
        .expect("journal events")
        .iter()
        .filter_map(|event| event["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"SchedulerWakeSelected"));
    assert!(kinds.contains(&"ContinuationCancelled"));
    let _ = fs::remove_dir_all(dir);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn event_receipt_and_state_only_continuations_admit_without_a_forced_tick() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 8)
        .expect("validated scheduler");
    bind_test_turn(&mut world);
    let cases = [
        (
            "event",
            WakeConditionV1 {
                schema_version: "wake-condition.v1".to_string(),
                kind: "world_event_committed".to_string(),
                logical_tick: None,
                event_digest: Some(digest(21)),
                receipt_id: None,
                subject: None,
                path_or_rule: None,
                operator: None,
                expected_value_bytes: None,
            },
        ),
        (
            "receipt",
            WakeConditionV1 {
                schema_version: "wake-condition.v1".to_string(),
                kind: "receipt_linked".to_string(),
                logical_tick: None,
                event_digest: None,
                receipt_id: Some(digest(22)),
                subject: None,
                path_or_rule: None,
                operator: None,
                expected_value_bytes: None,
            },
        ),
        (
            "state",
            WakeConditionV1 {
                schema_version: "wake-condition.v1".to_string(),
                kind: "state_predicate".to_string(),
                logical_tick: None,
                event_digest: None,
                receipt_id: None,
                subject: Some(PreconditionSubjectV1 {
                    kind: "world".to_string(),
                    id: WORLD_ID.to_string(),
                }),
                path_or_rule: Some("world.logical_tick".to_string()),
                operator: Some("eq".to_string()),
                expected_value_bytes: Some(vec![0]),
            },
        ),
    ];
    let mut state_continuation_id = String::new();
    for (index, (suffix, condition)) in cases.into_iter().enumerate() {
        let turn_id = format!("turn.runtime-hardening-{suffix}");
        let request_id = format!("request.runtime-hardening-{suffix}");
        let request_digest = digest(30 + index as u8);
        world
            .start_cognition_turn(
                AGENT_ID,
                "session.runtime-hardening",
                &turn_id,
                &request_id,
                &request_digest,
            )
            .expect("register untimed cognition turn");
        let mut candidate = proposal(&world);
        candidate.continuation_proposal_id = format!("proposal.untimed-{suffix}");
        candidate.agent_turn_id = turn_id.clone();
        candidate.origin_turn_id = turn_id;
        candidate.decision_request_id = request_id;
        candidate.origin_request_digest = request_digest;
        candidate.wake_conditions = vec![condition];
        candidate.next_wake_tick = None;
        candidate.proposal_digest = candidate.proposal_digest();
        let admitted = world
            .admit_cognition_continuation(candidate)
            .unwrap_or_else(|error| panic!("{suffix} untimed continuation admission: {error:?}"));
        assert!(admitted.next_wake_tick.is_none());
        if suffix == "state" {
            state_continuation_id = admitted.continuation_id;
        }
    }
    let selected = world
        .select_ready_cognition_wakes(world.state().time)
        .expect("state predicate wakes evaluate without a forced tick");
    assert!(
        selected
            .iter()
            .any(|wake| wake.continuation_id == state_continuation_id)
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn cognition_finalize_linearizes_the_world_action_before_publishing_receipt() {
    let mut world = World::new();
    let parent_root = world.current_state_root_hash().expect("parent root");
    let envelope = envelope(&world);
    let prepared = world
        .prepare_cognition_envelope(
            envelope.clone(),
            Some(response_artifact_for_envelope(&envelope)),
        )
        .expect("prepare");
    let committed = world
        .finalize_cognition_commit(&prepared.commit_id)
        .expect("finalize");

    assert_eq!(committed.status, "committed");
    assert_ne!(committed.staged_state_root, parent_root);
    assert_eq!(world.state().time, 1);
    assert!(world.state().agents.contains_key(AGENT_ID));
}

#[cfg(feature = "test_tier_full")]
#[test]
fn continuation_admission_recomputes_digest_binds_authority_and_enqueues_wake() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 2)
        .expect("validated scheduler");
    bind_test_turn(&mut world);
    let proposal = proposal(&world);
    let admitted = world
        .admit_cognition_continuation(proposal.clone())
        .expect("admit proposal");
    assert_eq!(
        admitted.continuation_proposal_id,
        proposal.continuation_proposal_id
    );
    assert!(
        world.cognition()["scheduler_state"]["active"]
            .as_array()
            .expect("active wakes")
            .iter()
            .any(|wake| wake["wake_id"] == admitted.wake_id)
    );

    let mut forged = proposal;
    forged.proposal_digest = digest(10);
    assert_commit_quota_err(
        &world.admit_cognition_continuation(forged),
        "world.admit_cognition_continuation(forged)",
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn scheduler_constructor_is_fallible_and_foreign_wake_is_rejected() {
    let invalid = SchedulerPolicyV1 {
        max_total_wakes_per_tick: 0,
        ..policy()
    };
    assert_commit_quota_err(
        &World::new().try_with_cognition_scheduler(invalid, 1),
        "World::new() .try_with_cognition_scheduler(invalid, 1)",
    );

    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("scheduler");
    world
        .bind_cognition_runtime(WORLD_ID, "main", 0, None, "pending", 0)
        .expect("bind scheduler identity");
    let wake: SchedulerWakeV1 = serde_json::from_value(json!({
        "schema_version": "scheduler-wake.v1",
        "wake_id": "wake-foreign",
        "continuation_id": "continuation-foreign",
        "world_id": "other-world",
        "branch_id": "main",
        "finality_epoch": 0,
        "finality_block_hash": "",
        "finality_status": "pending",
        "reorg_epoch": 0,
        "runtime_manifest_hash": digest(11),
        "agent_id": AGENT_ID,
        "agent_session_id": "session.runtime-hardening",
        "agent_turn_id": "turn.runtime-hardening",
        "decision_request_id": "request.runtime-hardening",
        "next_wake_tick": 1,
        "eligible_since_tick": 0,
        "starvation_deadline_tick": 4,
        "initial_priority": 0,
        "wake_seq": 1,
        "retry_seq": 0,
        "status": "pending",
        "pending_reason": "capacity_available"
    }))
    .expect("wake");
    assert_commit_quota_err(
        &world.enqueue_cognition_wake(wake),
        "world.enqueue_cognition_wake(wake)",
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn response_replay_rejects_missing_or_mismatched_journal_head() {
    let mut world = World::new();
    let envelope = envelope(&world);
    let prepared = world
        .prepare_cognition_envelope(
            envelope.clone(),
            Some(response_artifact_for_envelope(&envelope)),
        )
        .expect("prepare");
    world
        .finalize_cognition_commit(&prepared.commit_id)
        .expect("finalize");
    let mut projection = world.cognition().clone();
    projection["responses"][0]["journal_head"] = json!("blake3:bad");
    let dir = temp_dir("tampered-journal-head");
    world.save_to_dir(&dir).expect("save");
    let mut snapshot = read_snapshot(&dir);
    snapshot["cognition"] = projection;
    write_snapshot(&dir, &snapshot);
    fs::remove_dir_all(dir.join(".distfs-state")).expect("force JSON restore");
    assert_commit_quota_err(&World::load_from_dir(&dir), "World::load_from_dir(&dir)");
    let _ = fs::remove_dir_all(dir);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn generic_prepare_rejects_an_unbound_response_artifact() {
    let mut world = World::new();
    let envelope = envelope(&world);
    let cognition_before = world.cognition().clone();
    let error = world
        .prepare_cognition_envelope(envelope, Some(json!({"decision": "wait"})))
        .expect_err("generic response artifacts cannot cross the typed boundary");
    assert!(matches!(
        error,
        WorldError::DistributedValidationFailed { ref reason }
            if reason.contains("response_artifact_identity_invalid")
    ));
    assert_eq!(world.cognition(), &cognition_before);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn restore_rejects_tampered_cognition_response_or_commit_digests() {
    let mut world = World::new();
    let envelope = envelope(&world);
    let prepared = world
        .prepare_cognition_envelope(
            envelope.clone(),
            Some(response_artifact_for_envelope(&envelope)),
        )
        .expect("prepare");
    world
        .finalize_cognition_commit(&prepared.commit_id)
        .expect("finalize");

    for label in [
        "tampered-response",
        "tampered-commit-digest",
        "noncanonical-response-digest",
    ] {
        let dir = temp_dir(label);
        world.save_to_dir(&dir).expect("save");
        let mut snapshot = read_snapshot(&dir);
        match label {
            "tampered-response" => {
                snapshot["cognition"]["responses"][0]["response_artifact"]["decision"] =
                    json!("tampered");
            }
            "tampered-commit-digest" => {
                let forged_digest = "blake3:forged-commit-receipt-digest";
                snapshot["cognition"]["commit_records"][0]["receipt_digest"] = json!(forged_digest);
                snapshot["cognition"]["receipt_registry"][0]["receipt_digest"] =
                    json!(forged_digest);
                snapshot["cognition"]["receipt_lineage_registry"][0]["receipt_digest"] =
                    json!(forged_digest);
            }
            _ => {
                snapshot["cognition"]["responses"][0]["response_digest"] = json!("forged");
            }
        }
        write_snapshot(&dir, &snapshot);
        fs::remove_dir_all(dir.join(".distfs-state")).expect("force JSON restore");
        assert_commit_quota_err(
            &World::load_from_dir(&dir),
            format!("{label} must fail closed on restore"),
        );
        let _ = fs::remove_dir_all(dir);
    }
}

#[cfg(feature = "test_tier_full")]
#[test]
fn recovery_reconciles_every_committed_marker_not_only_the_latest() {
    let mut world = World::new();
    let first = envelope(&world);
    let first_commit = world
        .prepare_cognition_envelope(first.clone(), Some(response_artifact_for_envelope(&first)))
        .expect("first prepare");
    let first_commit = world
        .finalize_cognition_commit(&first_commit.commit_id)
        .expect("first finalize");

    let mut second = envelope(&world);
    second.agent_turn_id = "turn.runtime-hardening-2".to_string();
    second.decision_request_id = "request.runtime-hardening-2".to_string();
    second.request_digest = digest(10);
    second.retry_seq = 2;
    second.decision_digest = second.derive_decision_digest();
    second.envelope_digest = second.derive_envelope_digest();
    second.provider_invocation_key = second.derive_provider_invocation_key();
    second.envelope_idempotency_key = second.derive_envelope_idempotency_key();
    let second_commit = world
        .prepare_cognition_envelope(
            second.clone(),
            Some(response_artifact_for_envelope(&second)),
        )
        .expect("second prepare");
    let second_commit = world
        .finalize_cognition_commit(&second_commit.commit_id)
        .expect("second finalize");

    let dir = temp_dir("all-committed-markers");
    world.save_to_dir(&dir).expect("save");
    let mut snapshot = read_snapshot(&dir);
    snapshot["cognition"]["receipt_registry"] = json!([{
        "receipt_id": second_commit.receipt_id,
        "receipt_digest": second_commit.receipt_digest
    }]);
    snapshot["cognition"]["idempotency_index"]
        .as_object_mut()
        .expect("idempotency object")
        .remove(&first.envelope_idempotency_key);
    snapshot["cognition"]["receipt_lineage_registry"] = json!([{
        "schema_version": "runtime-receipt-lineage.v1",
        "status": "committed",
        "receipt_id": second_commit.receipt_id,
        "receipt_digest": second_commit.receipt_digest,
        "envelope_digest": second_commit.envelope_digest,
        "action_id": second_commit.action_id,
        "agent_id": second.agent_id,
        "agent_session_id": second.agent_session_id,
        "agent_turn_id": second.agent_turn_id,
        "decision_request_id": second.decision_request_id,
        "request_digest": second.request_digest,
        "feedback_id": second_commit.feedback_id
    }]);
    // The journal is an append-only authority and must remain a contiguous
    // prefix. Remove only the derived receipt/idempotency projections so
    // recovery exercises every committed marker without manufacturing a
    // middle-event gap that must fail closed.
    write_snapshot(&dir, &snapshot);
    fs::remove_dir_all(dir.join(".distfs-state")).expect("force JSON restore");

    let restored = World::load_from_dir(&dir).expect("restore all committed markers");
    assert!(
        restored.cognition()["receipt_registry"]
            .as_array()
            .expect("receipt registry")
            .iter()
            .any(|receipt| receipt["receipt_id"] == first_commit.receipt_id),
        "recovery must repair an earlier committed receipt too"
    );
    let _ = fs::remove_dir_all(dir);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn exact_committed_replay_returns_original_receipt_without_terminal_delta() {
    let mut world = World::new();
    world
        .bind_cognition_runtime(WORLD_ID, "main", 0, None, "pending", 0)
        .expect("bind World authority");
    let request = continuous_commit_request(&world);
    let action: Action = serde_json::from_value(json!({
        "type": "RegisterAgent",
        "data": {"agent_id": AGENT_ID, "pos": {"x_cm": 0, "y_cm": 0, "z_cm": 0}}
    }))
    .expect("runtime action");
    let artifact = continuous_response_artifact(&request);
    let (committed, lineage) = world
        .commit_cognition_action(request.clone(), action.clone(), artifact.clone())
        .expect("first commit");
    let cognition = world.cognition().clone();
    let (replayed, replayed_lineage) = world
        .commit_cognition_action(request, action, artifact)
        .expect("same committed request must replay");
    assert_eq!(replayed, committed);
    assert_eq!(replayed_lineage, lineage);
    assert_eq!(world.cognition(), &cognition);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn committed_cognition_turn_is_closed_after_receipt_link() {
    let mut world = World::new();
    let envelope = envelope(&world);
    let prepared = world
        .prepare_cognition_envelope(
            envelope.clone(),
            Some(response_artifact_for_envelope(&envelope)),
        )
        .expect("prepare");
    world
        .finalize_cognition_commit(&prepared.commit_id)
        .expect("finalize");
    let events = world.cognition()["cognition_journal"]["events"]
        .as_array()
        .expect("cognition events");
    let link = events
        .iter()
        .position(|event| event["kind"] == "WorldReceiptLinked")
        .expect("receipt link");
    assert_eq!(events[link + 1]["kind"], "CognitionTurnCompleted");
    assert_eq!(events[link + 1]["status"], "committed");
}

fn assert_commit_quota_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
