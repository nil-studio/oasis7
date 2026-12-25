#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;

#[test]
fn unbound_continuation_admission_requires_a_registered_turn() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("scheduler");
    assert_cognition_followup_replay_err(
        &world.admit_cognition_continuation(proposal(&world)),
        "world .admit_cognition_continuation(proposal(&world))",
    );
}

#[test]
fn production_constructor_installs_a_world_owned_cognition_binding() {
    let world = World::new_production_hardened_with_cognition_binding(
        WORLD_ID, "main", 0, None, "pending", 0,
    )
    .expect("production runtime binding");
    let binding = world
        .current_cognition_runtime_binding()
        .expect("current production binding");
    assert_eq!(binding.world_id, WORLD_ID);
    assert!(binding.base_world_hash.is_canonical_blake3());
}

#[test]
fn production_lease_consumer_releases_only_the_dispatched_wake() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("scheduler");
    let wake = test_continuation_wake(&world, "wake-consumer", "continuation-consumer");
    world
        .install_cognition_continuation_for_test(test_continuation(&wake))
        .expect("install continuation");
    world.enqueue_cognition_wake(wake).expect("enqueue");
    world.step().expect("select lease");
    let consumed = world
        .consume_cognition_wake("wake-consumer", |lease| {
            assert_eq!(lease.wake_id, "wake-consumer");
            Ok(CognitionWakeDispositionV1::Terminal {
                status: ContinuationStatusV1::Completed,
                reason: "provider_terminal".to_string(),
            })
        })
        .expect("consume lease");
    assert_eq!(consumed.wake_id, "wake-consumer");
    assert!(
        world
            .cognition_in_flight_wakes()
            .expect("leases")
            .is_empty()
    );
}

#[test]
fn continuation_validity_window_expires_and_releases_wake_before_delivery() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("scheduler");
    bind_test_turn(&mut world);
    let mut expired_proposal = proposal(&world);
    expired_proposal.valid_until_tick = Some(world.state().time);
    expired_proposal.proposal_digest = expired_proposal.proposal_digest();
    let admitted = world
        .admit_cognition_continuation(expired_proposal)
        .expect("admit expiring continuation");

    world.step().expect("advance beyond validity window");
    assert_eq!(world.cognition()["continuations"][0]["status"], "expired");
    assert_eq!(
        world.cognition()["continuations"][0]["terminal_disposition"],
        "expired"
    );
    assert!(
        world
            .cognition_in_flight_wakes()
            .expect("leases")
            .is_empty()
    );
    assert!(
        world.cognition()["cognition_journal"]["events"]
            .as_array()
            .expect("events")
            .iter()
            .any(|event| event["event_kind"] == "ContinuationExpired"
                && event["continuation_id"] == admitted.continuation_id)
    );
}

#[test]
fn stale_replan_context_releases_old_continuation_without_budget_spend() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("scheduler");
    bind_test_turn(&mut world);
    let admitted_proposal = proposal(&world);
    world
        .admit_cognition_continuation(admitted_proposal.clone())
        .expect("admit continuation");
    world.step().expect("advance to wake tick");
    let wake_id = world
        .cognition_in_flight_wakes()
        .expect("in-flight wake")
        .first()
        .expect("leased wake")
        .wake_id
        .clone();
    let mut stale = admitted_proposal;
    stale.goal_digest = digest(90);
    stale.proposal_digest = stale.proposal_digest();
    let error = world
        .handoff_cognition_wake(
            &wake_id,
            CognitionWakeDispositionV1::Replan {
                proposal: stale,
                budget_spent: 1,
            },
        )
        .expect_err("stale context must not be replanned");
    assert!(format!("{error:?}").contains("cognition_context_mismatch"));
    assert!(
        world
            .cognition_in_flight_wakes()
            .expect("leases")
            .is_empty()
    );
    assert_eq!(world.cognition()["continuations"][0]["status"], "rejected");
    assert_eq!(
        world.cognition()["continuations"][0]["remaining_budget"]["value"],
        2
    );
}

#[test]
fn current_context_is_required_before_budget_and_partial_budget_requeues_wake() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("scheduler");
    bind_test_turn(&mut world);
    let admitted_proposal = proposal(&world);
    let admitted = world
        .admit_cognition_continuation(admitted_proposal.clone())
        .expect("admit continuation");
    world.step().expect("advance to wake tick");

    let mut stale_context = CognitionContextDigestsV1::from_proposal(&admitted_proposal);
    stale_context.goal_digest = digest(99);
    let error = world
        .consume_cognition_continuation_budget_with_context(
            &admitted.continuation_id,
            1,
            stale_context,
        )
        .expect_err("stale current context must fail closed before debit");
    assert!(format!("{error:?}").contains("cognition_context_mismatch"));
    assert_eq!(
        world.cognition_continuations()[0]["remaining_budget"]["value"],
        2
    );

    let mut partial_world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("scheduler");
    bind_test_turn(&mut partial_world);
    let partial_proposal = proposal(&partial_world);
    let partial_admitted = partial_world
        .admit_cognition_continuation(partial_proposal.clone())
        .expect("admit continuation");
    partial_world.step().expect("select wake");
    let consumed = partial_world
        .consume_cognition_continuation_budget_with_context(
            &partial_admitted.continuation_id,
            1,
            CognitionContextDigestsV1::from_proposal(&partial_proposal),
        )
        .expect("partial budget consumption");
    assert_eq!(consumed.remaining_budget.value, 1);
    assert_eq!(consumed.status, ContinuationStatusV1::Scheduled);
    assert_eq!(
        partial_world.cognition_scheduler_snapshot()["in_flight"],
        json!({})
    );
    assert!(
        partial_world.cognition_scheduler_snapshot()["active"]
            .as_array()
            .expect("active wakes")
            .iter()
            .any(|wake| wake["wake_id"] == partial_admitted.wake_id)
    );
    partial_world.step().expect("reselect partial wake");
    let completed = partial_world
        .consume_cognition_continuation_budget_with_context(
            &partial_admitted.continuation_id,
            1,
            CognitionContextDigestsV1::from_proposal(&partial_proposal),
        )
        .expect("final budget consumption");
    assert_eq!(completed.status, ContinuationStatusV1::Completed);
    assert!(
        partial_world
            .cognition_in_flight_wakes()
            .expect("leases")
            .is_empty()
    );
}

#[test]
fn scheduler_backpressure_is_a_real_pending_status_and_recovers_to_scheduled() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("scheduler");
    bind_test_turn(&mut world);
    let first = world
        .admit_cognition_continuation(proposal(&world))
        .expect("first continuation");
    world
        .start_cognition_turn(
            AGENT_ID,
            "session.runtime-hardening-second",
            "turn.runtime-hardening-second",
            "request.runtime-hardening-second",
            &digest(5),
        )
        .expect("register second turn");
    let mut second_proposal = proposal(&world);
    second_proposal.continuation_proposal_id = "proposal.runtime-hardening-second".to_string();
    second_proposal.agent_session_id = "session.runtime-hardening-second".to_string();
    second_proposal.agent_turn_id = "turn.runtime-hardening-second".to_string();
    second_proposal.decision_request_id = "request.runtime-hardening-second".to_string();
    second_proposal.proposal_digest = second_proposal.proposal_digest();
    let second = world
        .admit_cognition_continuation(second_proposal)
        .expect("backpressured continuation is admitted durably");
    assert_eq!(second.status, ContinuationStatusV1::Pending);
    assert_eq!(world.cognition()["continuations"][1]["status"], "pending");
    assert_eq!(
        world.cognition_scheduler_snapshot()["backpressure_count"],
        1
    );

    world.step().expect("select first wake");
    world
        .handoff_cognition_wake(
            &first.wake_id,
            CognitionWakeDispositionV1::Terminal {
                status: ContinuationStatusV1::Completed,
                reason: "provider_terminal".to_string(),
            },
        )
        .expect("release first wake");
    world
        .recover_cognition_scheduler(world.state().time)
        .expect("recover backpressure after capacity release");
    assert_eq!(world.cognition()["continuations"][1]["status"], "scheduled");
    assert_eq!(
        world.cognition_scheduler_snapshot()["backpressure_count"],
        0
    );
}

#[test]
fn in_flight_expiry_is_serviced_even_when_no_ready_queue_entry_remains() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("scheduler");
    bind_test_turn(&mut world);
    let mut expiring = proposal(&world);
    expiring.valid_until_tick = Some(1);
    expiring.proposal_digest = expiring.proposal_digest();
    let admitted = world
        .admit_cognition_continuation(expiring)
        .expect("admit expiring continuation");
    world.step().expect("lease wake");
    assert!(
        world
            .cognition_in_flight_wakes()
            .expect("in-flight")
            .iter()
            .any(|wake| wake.wake_id == admitted.wake_id)
    );
    world
        .service_cognition_scheduler_tick(2)
        .expect("service expiry for in-flight wake");
    assert!(
        world
            .cognition_in_flight_wakes()
            .expect("leases")
            .is_empty()
    );
    assert_eq!(world.cognition()["continuations"][0]["status"], "expired");
}

#[cfg(feature = "test_tier_full")]
#[test]
fn recovery_rejects_a_rehashed_out_of_order_lifecycle_event() {
    let mut world = World::new();
    let decision = envelope(&world);
    let prepared = world
        .prepare_cognition_envelope(
            decision.clone(),
            Some(response_artifact_for_envelope(&decision)),
        )
        .expect("prepare");
    world
        .finalize_cognition_commit(&prepared.commit_id)
        .expect("commit");
    let dir = temp_dir("out-of-order-lifecycle");
    world.save_to_dir(&dir).expect("save");
    let mut snapshot = read_snapshot(&dir);
    let events = snapshot["cognition"]["cognition_journal"]["events"]
        .as_array_mut()
        .expect("events");
    let submitted = events
        .iter_mut()
        .find(|event| event["event_kind"] == "DecisionEnvelopeSubmitted")
        .expect("submitted event");
    submitted["event_kind"] = json!("WorldReceiptLinked");
    submitted["kind"] = json!("WorldReceiptLinked");
    let mut parent = String::new();
    for event in events.iter_mut() {
        event["parent_event_digest"] = json!(parent);
        let mut payload = event.clone();
        let payload_object = payload.as_object_mut().expect("payload object");
        payload_object.remove("journal_seq");
        payload_object.remove("parent_event_digest");
        payload_object.remove("payload_digest");
        payload_object.remove("event_digest");
        event["payload_digest"] = json!(cognition_digest_v1(
            "oasis7.cognition.event-payload.v1",
            &payload
        ));
        let mut unsigned = event.clone();
        unsigned
            .as_object_mut()
            .expect("event object")
            .remove("event_digest");
        let digest = cognition_digest_v1("oasis7.cognition.event.v1", &unsigned);
        event["event_digest"] = json!(digest.clone());
        parent = digest;
    }
    snapshot["cognition"]["cognition_journal"]["head_digest"] = json!(cognition_digest_v1(
        "oasis7.cognition.journal-head.v1",
        &json!({
            "head_seq": snapshot["cognition"]["cognition_journal"]["head_seq"],
            "events": snapshot["cognition"]["cognition_journal"]["events"]
        })
    ));
    write_snapshot(&dir, &snapshot);
    fs::remove_dir_all(dir.join(".distfs-state")).expect("force JSON recovery");
    assert_cognition_followup_replay_err(&World::load_from_dir(&dir), "World::load_from_dir(&dir)");
    let _ = fs::remove_dir_all(dir);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn committed_marker_remains_recoverable_after_reorg_rebind_as_history() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("scheduler");
    bind_test_turn(&mut world);
    let decision = envelope(&world);
    let prepared = world
        .prepare_cognition_envelope(
            decision.clone(),
            Some(response_artifact_for_envelope(&decision)),
        )
        .expect("prepare");
    let committed = world
        .finalize_cognition_commit(&prepared.commit_id)
        .expect("commit");
    world
        .invalidate_cognition_for_reorg(1)
        .expect("record reorg history");
    world
        .bind_cognition_runtime(WORLD_ID, "main", 0, None, "pending", 1)
        .expect("rebind canonical runtime");
    let dir = temp_dir("committed-history-after-rebind");
    world.save_to_dir(&dir).expect("save rebound world");
    fs::remove_dir_all(dir.join(".distfs-state")).expect("force JSON recovery");
    let restored = World::load_from_dir(&dir).expect("historical marker survives rebind");
    assert_eq!(restored.cognition()["recovery"]["disposition"], "committed");
    assert_eq!(
        restored.cognition()["recovery"]["receipt"]["receipt_id"],
        committed.receipt_id
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn direct_feedback_allocator_requires_durable_receipt_lineage() {
    let mut world = World::new();
    bind_test_turn(&mut world);
    let decision = envelope(&world);
    let prepared = world
        .prepare_cognition_envelope(
            decision.clone(),
            Some(response_artifact_for_envelope(&decision)),
        )
        .expect("prepare");
    let committed = world
        .finalize_cognition_commit(&prepared.commit_id)
        .expect("commit");
    let lineage = world
        .read_runtime_receipt_lineage(&committed.receipt_id)
        .expect("durable receipt lineage");
    let action_id = committed
        .action_id
        .strip_prefix("action:")
        .expect("action prefix")
        .parse::<u64>()
        .expect("action id");
    let request = RuntimeFeedbackRequestV1 {
        feedback_id: Some(lineage.feedback_id.clone()),
        agent_subject: lineage.agent_id.clone(),
        agent_session_id: lineage.agent_session_id.clone(),
        agent_turn_id: lineage.agent_turn_id.clone(),
        decision_request_id: lineage.decision_request_id.clone(),
        candidate_action_id: Some(action_id),
        runtime_receipt_id: Some(lineage.receipt_id.clone()),
        status: "committed".to_string(),
        request_digest: lineage.request_digest.clone(),
        reject_reason: None,
    };
    let feedback = world
        .allocate_runtime_feedback_with_projection(
            request.clone(),
            RuntimeFeedbackProjectionV1 {
                envelope_digest: Some(lineage.envelope_digest.clone()),
                ..RuntimeFeedbackProjectionV1::default()
            },
        )
        .expect("direct allocator accepts exact durable lineage");
    assert_eq!(feedback.feedback_id, lineage.feedback_id);
    let mut mismatch = request;
    mismatch.candidate_action_id = Some(action_id.saturating_add(1));
    assert!(
        format!(
            "{:?}",
            world
                .allocate_runtime_feedback(mismatch)
                .expect_err("lineage mismatch")
        )
        .contains("feedback_receipt_lineage_mismatch")
    );
}

#[test]
fn missing_selection_evaluation_is_rejected_before_resume() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("scheduler");
    bind_test_turn(&mut world);
    let admitted_proposal = proposal(&world);
    let admitted = world
        .admit_cognition_continuation(admitted_proposal.clone())
        .expect("admit continuation");
    world.step().expect("select wake");
    let mut snapshot = world.snapshot();
    snapshot.cognition["continuation_evaluations"] = json!({});
    world = World::from_snapshot(snapshot, world.journal().clone()).expect("mutated snapshot");
    let error = world
        .handoff_cognition_wake_with_context(
            &admitted.wake_id,
            CognitionWakeDispositionV1::Terminal {
                status: ContinuationStatusV1::Completed,
                reason: "provider_terminal".to_string(),
            },
            CognitionContextDigestsV1::from_proposal(&admitted_proposal),
        )
        .expect_err("a selected wake without durable evaluation must fail closed");
    assert!(format!("{error:?}").contains("cognition_wake_evaluation_missing"));
    assert_eq!(world.cognition_continuations()[0]["status"], "rejected");
    assert!(
        world
            .cognition_in_flight_wakes()
            .expect("leases")
            .is_empty()
    );
}

#[test]
fn invalid_resume_persists_terminal_cleanup_even_when_nested_handoff_fails() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("scheduler");
    bind_test_turn(&mut world);
    let original = proposal(&world);
    let admitted = world
        .admit_cognition_continuation(original.clone())
        .expect("admit continuation");
    world.step().expect("select wake");
    let wake_id = admitted.wake_id.clone();
    let mut stale = original.clone();
    stale.goal_digest = digest(98);
    stale.agent_session_id = "session.resume-invalid".to_string();
    stale.agent_turn_id = "turn.resume-invalid".to_string();
    stale.decision_request_id = "request.resume-invalid".to_string();
    stale.proposal_digest = stale.proposal_digest();
    let error = world
        .resume_cognition_wake_with_context(
            &wake_id,
            stale,
            1,
            CognitionContinuationResumeRequestV1 {
                agent_session_id: "session.resume-invalid".to_string(),
                agent_turn_id: "turn.resume-invalid".to_string(),
                decision_request_id: "request.resume-invalid".to_string(),
                request_digest: digest(80),
                context_digest: digest(81),
            },
            CognitionContextDigestsV1::from_proposal(&original),
        )
        .expect_err("invalid nested handoff must fail");
    assert!(format!("{error:?}").contains("cognition_context_mismatch"));
    assert_eq!(world.cognition_continuations()[0]["status"], "rejected");
    assert!(
        world
            .cognition_in_flight_wakes()
            .expect("leases")
            .is_empty()
    );
}

#[test]
fn wake_handoff_revalidates_current_state_head_before_budget_debit() {
    let mut world = World::new()
        .try_with_cognition_scheduler(policy(), 1)
        .expect("scheduler");
    bind_test_turn(&mut world);
    let admitted = world
        .admit_cognition_continuation(proposal(&world))
        .expect("admit continuation");
    world.step().expect("advance to wake tick");
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-evidence-mutation".to_string(),
        pos: super::super::pos(0, 0),
    });
    world.step().expect("mutate world evidence head");
    let error = world
        .consume_cognition_continuation_budget(&admitted.continuation_id, 1)
        .expect_err("stale selected evidence must not spend budget");
    assert!(format!("{error:?}").contains("cognition_wake_evidence_stale"));
    assert!(
        world
            .cognition_in_flight_wakes()
            .expect("leases")
            .is_empty()
    );
    assert_eq!(
        world.cognition()["continuations"][0]["remaining_budget"]["value"],
        2
    );
}

fn assert_cognition_followup_replay_err<T, E: std::fmt::Debug>(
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
