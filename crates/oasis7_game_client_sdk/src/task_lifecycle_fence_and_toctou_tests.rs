#![allow(unused_imports, dead_code)]
use super::*;

#[test]
fn fence_superseded_context_ready_clears_index_without_retire_expired() {
    let old_control = sample_control([7; 32], "3");
    let new_control = sample_control([7; 32], "4");
    let old_fence = GameTaskFenceV1::from_control(&old_control);
    let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();

    let (endpoint, seen_paths, server) =
        spawn_scripted_server(2, move |_, path, body, stream| match path {
            LOOKUP_PATH => {
                let lookup: AuthenticatedLookup = serde_json::from_slice(body).unwrap();
                let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
                    WorldIdentity {
                        world_id: "world".into(),
                        genesis_digest: "genesis".into(),
                    },
                    &lookup.original,
                )
                .unwrap();
                let reply = IntentResponse::<Value> {
                    gameplay_submit_tick: None,
                    terminal_recovery_authority: None,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    contract_version: 1,
                    correlation,
                    outcome: IntentOutcome::Committed {
                        commit: Box::new(
                            crate::verified_task_view::tests::fixture("agent:a")
                                .1
                                .version
                                .commit,
                        ),
                        receipt: json!({"prefix": "ok"}),
                    },
                };
                write_signed_json(stream, LOOKUP_PATH, &lookup, reply);
            }
            VIEW_JSON_PATH => {
                let req: oasis7_client_api::world_service::SignedReadRequest<
                    oasis7_client_api::world_service::ReadWorldViewRequest,
                > = serde_json::from_slice(body).unwrap();
                let (_, mut view) = crate::verified_task_view::tests::fixture("agent:a");
                view.logical_tick = 20;
                view.view["state"]["time"] = json!(20);
                view.view["game_task_control"] = serde_json::to_value(&new_control).unwrap();
                write_signed_json(stream, VIEW_JSON_PATH, &req, view);
            }
            other => panic!("unexpected path: {other}"),
        });

    let (_cleanup, client) = test_client(
        endpoint,
        [7; 32],
        WorldIdentity {
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
        },
        "a",
        None,
    );
    client
        .cache_intent(
            ClientStateKind::Prefix,
            "op-old-fence",
            sample_prefix_payload(&old_control, "16", &client.key_hex),
        )
        .unwrap();
    {
        let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
        guard
            .register_active(
                TaskSlotRecord::new(scope.clone(), "op-old-fence", old_fence, 100).unwrap(),
            )
            .unwrap();
    }

    let result = reconcile_agent_slot(&client).unwrap();
    server.join().unwrap();

    assert!(matches!(
        result,
        SlotReconciliation::ClearedTerminal {
            reason: TerminalClearReason::FenceSuperseded,
            ..
        }
    ));
    assert!(!seen_paths.lock().unwrap().iter().any(|p| p == SUBMIT_PATH));
    let guard = client.state.lock_task_slot(scope).unwrap();
    assert!(guard.active().is_none());
}

#[test]
fn lock_free_snapshot_and_baseline_drift_returns_replan_required_without_opening_turn() {
    let snapshot: GoalExecutionSnapshotV1 = serde_json::from_slice(include_bytes!(
        "../../oasis7_game_client/testdata/task-context/native-snapshot.json"
    ))
    .unwrap();
    snapshot.validate().unwrap();
    let expected_world = snapshot.read_commit.world.clone();
    let agent_id = snapshot.control.agent_id.clone();
    let scope_id = format!("agent:{agent_id}");
    let snapshot_for_server = snapshot.clone();
    let control_for_server = snapshot.control.clone();
    let world_for_server = expected_world.clone();
    let scope_for_server = scope_id.clone();

    // 2 calls for read_lock_free_goal_snapshot (VIEW + SNAPSHOT),
    // then 2 calls for acquire_write_context_checked (VIEW + SNAPSHOT) which returns ReplanRequired
    // without ever sending prepare/submit!
    let (endpoint, seen_paths, server) =
        spawn_scripted_server(4, move |_, path, body, stream| match path {
            VIEW_JSON_PATH => {
                let req: oasis7_client_api::world_service::SignedReadRequest<
                    oasis7_client_api::world_service::ReadWorldViewRequest,
                > = serde_json::from_slice(body).unwrap();
                let (_, mut view) = crate::verified_task_view::tests::fixture(&scope_for_server);
                view.version.commit.world = world_for_server.clone();
                view.version.commit.binding.provider_world_id = world_for_server.world_id.clone();
                view.version.commit.binding.branch_id = control_for_server.branch_id.clone();
                view.version.commit.binding.reorg_generation = control_for_server.reorg_epoch.0;
                view.continuation.commit = view.version.commit.clone();
                view.view["game_task_control"] = serde_json::to_value(&control_for_server).unwrap();
                write_signed_json(stream, VIEW_JSON_PATH, &req, view);
            }
            TASK_SNAPSHOT_PATH => {
                let req: oasis7_client_api::world_service::SignedReadRequest<
                    TaskGoalSnapshotRequestV1,
                > = serde_json::from_slice(body).unwrap();
                write_signed_json(stream, TASK_SNAPSHOT_PATH, &req, &snapshot_for_server);
            }
            other => panic!("unexpected path (must not open write context): {other}"),
        });

    let (_cleanup, client) = test_client(
        endpoint,
        [73; 32],
        expected_world.clone(),
        &agent_id,
        Some(TaskContextAuthorityModeV1::NativeExecutorV1),
    );

    let observed = read_lock_free_goal_snapshot(&client).unwrap();
    assert_eq!(
        observed.baseline.goal_revision,
        snapshot.control.active_goal_revision
    );
    assert_eq!(
        observed.baseline.native_authorization_root,
        snapshot
            .native_authority
            .as_ref()
            .map(|a| a.native_authorization_root.clone())
    );

    // Simulate baseline drift before late write-context acquisition.
    let mut drifted_baseline = observed.baseline.clone();
    drifted_baseline.goal_revision = DecimalU64(drifted_baseline.goal_revision.0 + 1);
    drifted_baseline.native_authorization_root = Some(digest('f'));

    let acquisition =
        acquire_write_context_checked(&client, "op-new", Some(&drifted_baseline), 200).unwrap();
    server.join().unwrap();

    match acquisition {
        WriteContextAcquisition::ReplanRequired { reasons, .. } => {
            assert!(reasons.contains(&BaselineDriftReason::GoalRevisionChanged));
            assert!(reasons.contains(&BaselineDriftReason::AuthorizationRootChanged));
        }
        WriteContextAcquisition::Acquired { .. } => {
            panic!("expected ReplanRequired, got Acquired")
        }
        WriteContextAcquisition::RecoveryRequired { reason, .. } => {
            panic!("expected ReplanRequired, got RecoveryRequired: {reason}")
        }
        WriteContextAcquisition::Rejected { reason, .. } => {
            panic!("expected ReplanRequired, got Rejected: {reason:?}")
        }
    }
    assert!(!seen_paths.lock().unwrap().iter().any(|p| p == SUBMIT_PATH));
    let scope = TaskSlotScope::new(
        &expected_world.world_id,
        &expected_world.genesis_digest,
        &agent_id,
    )
    .unwrap();
    let guard = client.state.lock_task_slot(scope).unwrap();
    assert!(
        guard.active().is_none(),
        "ReplanRequired must not register an active write slot"
    );
}

#[test]
fn transient_prepare_failure_leaves_slot_index_clean() {
    use oasis7_client_api::world_service::task_context::TASK_CONTEXT_PREPARE_PATH;

    let snapshot: GoalExecutionSnapshotV1 = serde_json::from_slice(include_bytes!(
        "../../oasis7_game_client/testdata/task-context/native-snapshot.json"
    ))
    .unwrap();
    snapshot.validate().unwrap();
    let expected_world = snapshot.read_commit.world.clone();
    let agent_id = snapshot.control.agent_id.clone();
    let scope_id = format!("agent:{agent_id}");
    let snapshot_for_server = snapshot.clone();
    let control_for_server = snapshot.control.clone();
    let world_for_server = expected_world.clone();
    let scope_for_server = scope_id.clone();

    // 0: VIEW_JSON_PATH (snapshot fence)
    // 1: TASK_SNAPSHOT_PATH (lock-free snapshot)
    // 2: VIEW_JSON_PATH (prefix -> original_prepare -> task_fence)
    // 3: TASK_CONTEXT_PREPARE_PATH -> HTTP 500 failure before Prefix is cached
    let (endpoint, seen_paths, server) = spawn_scripted_server(4, move |_, path, body, stream| {
        match path {
            VIEW_JSON_PATH => {
                let req: oasis7_client_api::world_service::SignedReadRequest<
                    oasis7_client_api::world_service::ReadWorldViewRequest,
                > = serde_json::from_slice(body).unwrap();
                let (_, mut view) = crate::verified_task_view::tests::fixture(&scope_for_server);
                view.version.commit.world = world_for_server.clone();
                view.version.commit.binding.provider_world_id = world_for_server.world_id.clone();
                view.version.commit.binding.branch_id = control_for_server.branch_id.clone();
                view.version.commit.binding.reorg_generation = control_for_server.reorg_epoch.0;
                view.continuation.commit = view.version.commit.clone();
                view.view["game_task_control"] = serde_json::to_value(&control_for_server).unwrap();
                write_signed_json(stream, VIEW_JSON_PATH, &req, view);
            }
            TASK_SNAPSHOT_PATH => {
                let req: oasis7_client_api::world_service::SignedReadRequest<
                    TaskGoalSnapshotRequestV1,
                > = serde_json::from_slice(body).unwrap();
                write_signed_json(stream, TASK_SNAPSHOT_PATH, &req, &snapshot_for_server);
            }
            TASK_CONTEXT_PREPARE_PATH => {
                write!(
                    stream,
                    "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            }
            other => panic!("unexpected path: {other}"),
        }
    });

    let (_cleanup, client) = test_client(
        endpoint,
        [73; 32],
        expected_world.clone(),
        &agent_id,
        Some(TaskContextAuthorityModeV1::NativeExecutorV1),
    );

    let err = acquire_write_context_checked(&client, "op-transient-prepare", None, 300)
        .err()
        .expect("prepare failure must return Err");
    server.join().unwrap();
    assert!(!err.is_empty());
    assert!(!seen_paths.lock().unwrap().iter().any(|p| p == SUBMIT_PATH));

    let scope = TaskSlotScope::new(
        &expected_world.world_id,
        &expected_world.genesis_digest,
        &agent_id,
    )
    .unwrap();
    let guard = client.state.lock_task_slot(scope).unwrap();
    assert!(
        guard.active().is_none(),
        "failed prepare must not leave a permanently locked slot in the index"
    );
    drop(guard);
    assert!(matches!(
        reconcile_agent_slot(&client).unwrap(),
        SlotReconciliation::Vacant
    ));
}

#[test]
fn toctou_fence_advance_between_snapshot_and_prefix_returns_replan_required_without_registering_or_submitting()
 {
    use oasis7_client_api::world_service::task_context::{
        PreparedTaskContextV1, TASK_CONTEXT_PREPARE_PATH, TaskContextPrepareV1,
    };

    let snapshot: GoalExecutionSnapshotV1 = serde_json::from_slice(include_bytes!(
        "../../oasis7_game_client/testdata/task-context/native-snapshot.json"
    ))
    .unwrap();
    snapshot.validate().unwrap();
    let expected_world = snapshot.read_commit.world.clone();
    let agent_id = snapshot.control.agent_id.clone();
    let scope_id = format!("agent:{agent_id}");

    let mut bumped_snapshot = snapshot.clone();
    bumped_snapshot.control.task_revision = DecimalU64(snapshot.control.task_revision.0 + 1);
    bumped_snapshot.native_authority.as_mut().unwrap().fence =
        GameTaskFenceV1::from_control(&bumped_snapshot.control);
    bumped_snapshot.validate().unwrap();
    let bumped_control = bumped_snapshot.control.clone();
    let initial_control = snapshot.control.clone();
    let snapshot_for_server = snapshot.clone();
    let world_for_server = expected_world.clone();
    let scope_for_server = scope_id.clone();

    // 0: VIEW_JSON_PATH (snapshot fence -> task_revision 3)
    // 1: TASK_SNAPSHOT_PATH (snapshot -> task_revision 3)
    // 2: VIEW_JSON_PATH (prefix -> original_prepare -> task_fence -> task_revision 4!)
    // 3: TASK_CONTEXT_PREPARE_PATH (returns valid PreparedTaskContextV1 for task_revision 4)
    let (endpoint, seen_paths, server) =
        spawn_scripted_server(4, move |index, path, body, stream| match path {
            VIEW_JSON_PATH => {
                let req: oasis7_client_api::world_service::SignedReadRequest<
                    oasis7_client_api::world_service::ReadWorldViewRequest,
                > = serde_json::from_slice(body).unwrap();
                let control = if index == 0 {
                    &initial_control
                } else {
                    &bumped_control
                };
                let (_, mut view) = crate::verified_task_view::tests::fixture(&scope_for_server);
                view.version.commit.world = world_for_server.clone();
                view.version.commit.binding.provider_world_id = world_for_server.world_id.clone();
                view.version.commit.binding.branch_id = control.branch_id.clone();
                view.version.commit.binding.reorg_generation = control.reorg_epoch.0;
                view.continuation.commit = view.version.commit.clone();
                view.view["game_task_control"] = serde_json::to_value(control).unwrap();
                write_signed_json(stream, VIEW_JSON_PATH, &req, view);
            }
            TASK_SNAPSHOT_PATH => {
                let req: oasis7_client_api::world_service::SignedReadRequest<
                    TaskGoalSnapshotRequestV1,
                > = serde_json::from_slice(body).unwrap();
                write_signed_json(stream, TASK_SNAPSHOT_PATH, &req, &snapshot_for_server);
            }
            TASK_CONTEXT_PREPARE_PATH => {
                let req: oasis7_client_api::world_service::SignedReadRequest<TaskContextPrepareV1> =
                    serde_json::from_slice(body).unwrap();
                let valid_until_tick = DecimalU64(
                    (bumped_snapshot.captured_base_binding.base_tick + 16)
                        .min(bumped_snapshot.authority_valid_until_tick().unwrap()),
                );
                let mut prepared = PreparedTaskContextV1 {
                    schema_revision: bumped_snapshot.schema_revision,
                    prepare_proof: req.clone(),
                    snapshot: bumped_snapshot.clone(),
                    identity: TaskContextIdentityV1 {
                        authority_mode: req.request.authority_mode,
                        native_authorization_root: bumped_snapshot
                            .native_authority
                            .as_ref()
                            .map(|a| a.native_authorization_root.clone()),
                        schema_revision: bumped_snapshot.schema_revision,
                        fence: GameTaskFenceV1::from_control(&bumped_snapshot.control),
                        agent_session_id: "session-toctou".into(),
                        agent_turn_id: "turn-toctou".into(),
                        decision_request_id: "req-toctou".into(),
                        retry_seq: 1,
                        transport_attempt: 1,
                        request_commitment: digest('1'),
                        context_commitment: digest('2'),
                        provider_invocation_commitment: digest('3'),
                        valid_until_tick,
                    },
                    reference_salt: "cc".repeat(32),
                    valid_until_tick,
                };
                prepared.identity.request_commitment = prepared
                    .commitment("oasis7/private-task-request/v1")
                    .unwrap();
                prepared.identity.context_commitment = prepared
                    .commitment("oasis7/private-task-context/v1")
                    .unwrap();
                prepared.identity.provider_invocation_commitment = prepared
                    .commitment("oasis7/private-task-invocation/v1")
                    .unwrap();
                prepared.validate_against(&req).unwrap();
                write_signed_json(stream, TASK_CONTEXT_PREPARE_PATH, &req, prepared);
            }
            other => panic!("unexpected path (must not submit prefix): {other}"),
        });

    let (_cleanup, client) = test_client(
        endpoint,
        [73; 32],
        expected_world.clone(),
        &agent_id,
        Some(TaskContextAuthorityModeV1::NativeExecutorV1),
    );

    let baseline = ObservationBaseline::from_snapshot(&snapshot);
    let acquisition =
        acquire_write_context_checked(&client, "op-toctou", Some(&baseline), 400).unwrap();
    server.join().unwrap();

    match acquisition {
        WriteContextAcquisition::ReplanRequired { reasons, .. } => {
            assert!(reasons.contains(&BaselineDriftReason::FenceChanged));
        }
        WriteContextAcquisition::Acquired { .. } => {
            panic!("expected ReplanRequired on TOCTOU fence advance, got Acquired")
        }
        WriteContextAcquisition::RecoveryRequired { reason, .. } => {
            panic!("expected ReplanRequired, got RecoveryRequired: {reason}")
        }
        WriteContextAcquisition::Rejected { reason, .. } => {
            panic!("expected ReplanRequired, got Rejected: {reason:?}")
        }
    }
    assert!(!seen_paths.lock().unwrap().iter().any(|p| p == SUBMIT_PATH));
    let scope = TaskSlotScope::new(
        &expected_world.world_id,
        &expected_world.genesis_digest,
        &agent_id,
    )
    .unwrap();
    let guard = client.state.lock_task_slot(scope).unwrap();
    assert!(
        guard.active().is_none(),
        "TOCTOU ReplanRequired must not register an active write slot"
    );
}
