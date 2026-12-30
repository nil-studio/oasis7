//! Unit tests for rejected-action slot recovery, outcome closing, fence-superseded
//! clearing, expired-lease auto-retirement, and fail-closed unsettled/committed guards.
use super::*;
use oasis7_client_api::world_service::task_context::{
    PreparedTaskContextV1, TASK_CONTEXT_PREPARE_PATH, TASK_CONTEXT_READ_PATH, TaskContextGetV1,
    TaskContextPrepareV1, TaskPublicContextV1,
};
use oasis7_client_api::world_service::{
    AdmissionDurability, ReadWorldViewResponse, SignedReadRequest, SubmitIntentRequest,
};
use oasis7_client_api::world_service_wire::CanonicalIntentResultV1;

fn committed_reply_with_commit(
    correlation: oasis7_client_api::world_service::RequestCorrelation,
    commit: CommitRef,
    receipt: Value,
) -> IntentResponse<Value> {
    IntentResponse::<Value> {
        gameplay_submit_tick: None,
        terminal_recovery_authority: None,
        formal_profile: None,
        execution_evidence_scope: None,
        contract_version: 1,
        correlation,
        outcome: IntentOutcome::Committed {
            commit: Box::new(commit),
            receipt,
        },
    }
}

fn committed_reply(
    correlation: oasis7_client_api::world_service::RequestCorrelation,
    receipt: Value,
) -> IntentResponse<Value> {
    committed_reply_with_commit(
        correlation,
        crate::verified_task_view::tests::fixture("agent:a")
            .1
            .version
            .commit,
        receipt,
    )
}

fn status_reply(
    correlation: oasis7_client_api::world_service::RequestCorrelation,
    outcome: IntentOutcome<Value>,
) -> IntentResponse<Value> {
    IntentResponse::<Value> {
        gameplay_submit_tick: None,
        terminal_recovery_authority: None,
        formal_profile: None,
        execution_evidence_scope: None,
        contract_version: 1,
        correlation,
        outcome,
    }
}

fn build_view_with_control(
    control: &GameTaskControlV1,
    logical_tick: u64,
) -> ReadWorldViewResponse<Value> {
    let (_, mut view) = crate::verified_task_view::tests::fixture("agent:a");
    view.logical_tick = logical_tick;
    view.version.commit.binding.governing_manifest_ref = digest('7');
    view.version.commit.binding.finality_ref =
        request_digest("finality", &(0u64, "pending", Option::<String>::None)).unwrap();
    view.continuation.commit = view.version.commit.clone();
    view.view["state"]["time"] = json!(logical_tick);
    view.view["game_task_control"] = serde_json::to_value(control).unwrap();
    view.view["runtime_binding"] = json!({
        "world_id": "world",
        "branch_id": "main",
        "finality_epoch": 0,
        "finality_block_hash": null,
        "finality_status": "pending",
        "base_tick": logical_tick,
        "base_world_hash": digest('6'),
        "reorg_epoch": 0,
        "runtime_manifest_hash": digest('7')
    });
    view
}

fn sample_action_payload_for_control(
    control: &GameTaskControlV1,
    key_hex: &str,
) -> WorldServicePayloadV1 {
    let request = RuntimeCognitionCommitRequestV1 {
        agent_id: control.agent_id.clone(),
        agent_session_id: "session".into(),
        agent_turn_id: "turn".into(),
        decision_request_id: "request".into(),
        retry_seq: 1,
        transport_attempt: 1,
        request_digest: digest('1'),
        observation_digest: digest('2'),
        context_digest: digest('3'),
        capability_snapshot_hash: digest('4'),
        authority_context_hash: digest('5'),
        captured_base_binding: serde_json::from_value(json!({
            "world_id": control.world_id,
            "branch_id": control.branch_id,
            "finality_epoch": 0,
            "finality_block_hash": null,
            "finality_status": "pending",
            "base_tick": 0,
            "base_world_hash": digest('6'),
            "reorg_epoch": control.reorg_epoch.0,
            "runtime_manifest_hash": digest('7')
        }))
        .unwrap(),
    };
    let mut response_artifact = RuntimeCognitionResponseArtifactV1 {
        schema_version: 1,
        context_discriminator: RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR.into(),
        context_version: 1,
        agent_session_id: request.agent_session_id.clone(),
        agent_turn_id: request.agent_turn_id.clone(),
        decision_request_id: request.decision_request_id.clone(),
        retry_seq: 1,
        transport_attempt: 1,
        request_digest: request.request_digest.clone(),
        response_digest: digest('8'),
        artifact_digest: String::new(),
    };
    response_artifact.refresh_artifact_digest();
    WorldServicePayloadV1::Cognition(
        authority::sign_read_request(
            "cognition",
            CognitionIntentV1 {
                request,
                action: Action::MoveAgent {
                    agent_id: control.agent_id.clone(),
                    to: GeoPos::new(1, 2, 3),
                },
                response_artifact,
                delegation_generation: 1,
                causal_proposal: None,
                task_fence: Some(GameTaskFenceV1::from_control(control)),
            },
            key_hex,
        )
        .unwrap(),
    )
}

#[test]
fn rejected_action_outcome_executor_aborted_terminates_and_clears_slot() {
    let snapshot: GoalExecutionSnapshotV1 = serde_json::from_slice(include_bytes!(
        "../../oasis7_game_client/testdata/task-context/native-snapshot.json"
    ))
    .unwrap();
    snapshot.validate().unwrap();
    let expected_world = snapshot.read_commit.world.clone();
    let control = snapshot.control.clone();
    let fence = GameTaskFenceV1::from_control(&control);
    let agent_id = control.agent_id.clone();
    let scope = TaskSlotScope::new(
        &expected_world.world_id,
        &expected_world.genesis_digest,
        &agent_id,
    )
    .unwrap();
    let key_hex = hex::encode([73; 32]);

    let prepare_req = authority::sign_read_request(
        TASK_CONTEXT_PREPARE_PATH,
        TaskContextPrepareV1 {
            authority_mode: Some(TaskContextAuthorityModeV1::NativeExecutorV1),
            schema_revision: snapshot.schema_revision,
            fence: fence.clone(),
            client_operation_id: "op-rej-abort".into(),
            client_nonce: "aa".repeat(32),
        },
        &key_hex,
    )
    .unwrap();
    let valid_until_tick = DecimalU64(
        (snapshot.captured_base_binding.base_tick + 16)
            .min(snapshot.authority_valid_until_tick().unwrap()),
    );
    let mut prepared = PreparedTaskContextV1 {
        schema_revision: snapshot.schema_revision,
        prepare_proof: prepare_req.clone(),
        snapshot: snapshot.clone(),
        identity: TaskContextIdentityV1 {
            authority_mode: Some(TaskContextAuthorityModeV1::NativeExecutorV1),
            native_authorization_root: snapshot
                .native_authority
                .as_ref()
                .map(|a| a.native_authorization_root.clone()),
            schema_revision: snapshot.schema_revision,
            fence: fence.clone(),
            agent_session_id: "session".into(),
            agent_turn_id: "turn".into(),
            decision_request_id: "request".into(),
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
    prepared.validate_against(&prepare_req).unwrap();

    let prefix_intent =
        oasis7_client_api::world_service::task_context::public_prefix(&prepared).unwrap();
    let prefix_payload = WorldServicePayloadV1::Scheduler(
        authority::sign_read_request("scheduler", prefix_intent, &key_hex).unwrap(),
    );
    let action_payload = sample_action_payload_for_control(&control, &key_hex);

    let prefix_corr = oasis7_client_api::world_service_correlation::derive_correlation(
        expected_world.clone(),
        &prefix_payload,
    )
    .unwrap();
    let prefix_req = SubmitIntentRequest {
        contract_version: 1,
        correlation: prefix_corr,
        deadline_unix_ms: None,
        signed_payload: prefix_payload.clone(),
    };

    let expected_world_srv = expected_world.clone();
    let prepared_srv = prepared.clone();
    let prefix_req_srv = prefix_req.clone();

    // Expected requests:
    // 0: outcome("executor_aborted") -> LOOKUP_PATH (action -> Rejected Conflict)
    // 1: outcome("executor_aborted") -> TASK_CONTEXT_READ_PATH (captured context)
    // 2: outcome("executor_aborted") -> SUBMIT_PATH (TaskProviderFailure executor_aborted -> Committed)
    // 3: recover_operation -> LOOKUP_PATH (action -> Rejected Conflict)
    // 4: recover_operation -> LOOKUP_PATH (outcome -> Committed)
    // 5: reconcile_agent_slot -> LOOKUP_PATH (action -> Rejected Conflict)
    // 6: reconcile_agent_slot -> LOOKUP_PATH (outcome -> Committed)
    let (endpoint, seen_paths, server) =
        spawn_scripted_server(7, move |_, path, body, stream| match path {
            LOOKUP_PATH => {
                let lookup: AuthenticatedLookup = serde_json::from_slice(body).unwrap();
                let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
                    expected_world_srv.clone(),
                    &lookup.original,
                )
                .unwrap();
                let reply = match &lookup.original {
                    WorldServicePayloadV1::Cognition(_) => status_reply(
                        correlation,
                        IntentOutcome::Rejected {
                            reason: WorldServiceErrorKind::Conflict,
                            rejection_code: None,
                        },
                    ),
                    WorldServicePayloadV1::Scheduler(_) => committed_reply_with_commit(
                        correlation,
                        prepared_srv.snapshot.read_commit.clone(),
                        json!({"terminated": true}),
                    ),
                    other => panic!("unexpected lookup payload: {other:?}"),
                };
                write_signed_json(stream, LOOKUP_PATH, &lookup, reply);
            }
            TASK_CONTEXT_READ_PATH => {
                let req: SignedReadRequest<TaskContextGetV1> =
                    serde_json::from_slice(body).unwrap();
                let capture_commit = prepared_srv.snapshot.read_commit.clone();
                let captured = CapturedTaskContextV1 {
                    schema_revision: 1,
                    capture_commit: capture_commit.clone(),
                    capture_proof: CanonicalIntentResultV1 {
                        request: prefix_req_srv.clone(),
                        action_id: 1,
                        committed_height: capture_commit.position,
                        receipt: json!({"ok": true}),
                        rejected: None,
                    },
                    current_public_context: TaskPublicContextV1 {
                        read_commit: capture_commit,
                        captured_base_binding: prepared_srv.snapshot.captured_base_binding.clone(),
                        provider_authority: prepared_srv.snapshot.provider_authority.clone(),
                        native_authority: prepared_srv.snapshot.native_authority.clone(),
                        actor_observation: prepared_srv.snapshot.actor_observation.clone(),
                    },
                    prepared: prepared_srv.clone(),
                };
                captured.validate_against(&req).unwrap();
                write_signed_json(stream, TASK_CONTEXT_READ_PATH, &req, captured);
            }
            SUBMIT_PATH => {
                let submit: SubmitIntentRequest<WorldServicePayloadV1> =
                    serde_json::from_slice(body).unwrap();
                let WorldServicePayloadV1::Scheduler(ref signed) = submit.signed_payload else {
                    panic!("expected scheduler outcome");
                };
                let SchedulerOperationV1::TaskProviderFailure { ref reason, .. } =
                    signed.request.operation
                else {
                    panic!("expected TaskProviderFailure");
                };
                assert_eq!(reason, "executor_aborted");
                write_signed_json(
                    stream,
                    SUBMIT_PATH,
                    &submit,
                    committed_reply_with_commit(
                        submit.correlation.clone(),
                        prepared_srv.snapshot.read_commit.clone(),
                        json!({"aborted": true}),
                    ),
                );
            }
            other => panic!("unexpected path: {other}"),
        });

    let (_cleanup, client) = test_client(
        endpoint,
        [73; 32],
        expected_world,
        &agent_id,
        Some(TaskContextAuthorityModeV1::NativeExecutorV1),
    );
    client
        .cache_intent(ClientStateKind::Prefix, "op-rej-abort", prefix_payload)
        .unwrap();
    client
        .cache_intent(ClientStateKind::Action, "op-rej-abort", action_payload)
        .unwrap();
    {
        let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
        guard
            .register_active(
                TaskSlotRecord::new(scope.clone(), "op-rej-abort", fence, 100).unwrap(),
            )
            .unwrap();
    }

    let outcome_resp = client.outcome("op-rej-abort", "executor_aborted").unwrap();
    assert!(matches!(
        outcome_resp.outcome,
        IntentOutcome::Committed { .. }
    ));

    let recovered = client.recover_operation("op-rej-abort").unwrap();
    assert_eq!(
        recovered.disposition,
        OperationDisposition::ContextTerminated {
            reason: "executor_aborted".into()
        }
    );

    let reconciled = reconcile_agent_slot(&client).unwrap();
    server.join().unwrap();

    match reconciled {
        SlotReconciliation::ClearedTerminal { reason, .. } => {
            assert_eq!(reason, TerminalClearReason::ContextTerminated);
        }
        other => panic!("expected ClearedTerminal(ContextTerminated), got {other:?}"),
    }
    assert!(seen_paths.lock().unwrap().iter().any(|p| p == SUBMIT_PATH));
    let guard = client.state.lock_task_slot(scope).unwrap();
    assert!(guard.active().is_none());
}

#[test]
fn rejected_action_fence_superseded_clears_slot_without_retire_expired() {
    let old_control = sample_control([7; 32], "3");
    let mut new_control = sample_control([7; 32], "3");
    new_control.active_goal_revision = DecimalU64(2);
    new_control.latest_goal_revision = DecimalU64(2);
    new_control
        .active_goal_reference
        .as_mut()
        .unwrap()
        .goal_revision = DecimalU64(2);
    let old_fence = GameTaskFenceV1::from_control(&old_control);
    let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();
    let new_control_srv = new_control.clone();

    // 0: recover_operation -> LOOKUP_PATH (action -> Rejected Conflict)
    // 1: known_stale_rejection -> LOOKUP_PATH (action -> Rejected Conflict)
    // 2: known_stale_rejection -> VIEW_JSON_PATH (bumped goal_revision -> fence mismatch -> None)
    // 3: reconcile_active_slot -> VIEW_JSON_PATH (active_goal_revision bumped 1 -> 2)
    let (endpoint, seen_paths, server) =
        spawn_scripted_server(4, move |_, path, body, stream| match path {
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
                let reply = status_reply(
                    correlation,
                    IntentOutcome::Rejected {
                        reason: WorldServiceErrorKind::Conflict,
                        rejection_code: None,
                    },
                );
                write_signed_json(stream, LOOKUP_PATH, &lookup, reply);
            }
            VIEW_JSON_PATH => {
                let req: SignedReadRequest<oasis7_client_api::world_service::ReadWorldViewRequest> =
                    serde_json::from_slice(body).unwrap();
                let view = build_view_with_control(&new_control_srv, 10);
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
            "op-rej-fence",
            sample_prefix_payload(&old_control, "16", &client.key_hex),
        )
        .unwrap();
    client
        .cache_intent(
            ClientStateKind::Action,
            "op-rej-fence",
            sample_action_payload(&old_control, &client.key_hex),
        )
        .unwrap();
    {
        let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
        guard
            .register_active(
                TaskSlotRecord::new(scope.clone(), "op-rej-fence", old_fence, 100).unwrap(),
            )
            .unwrap();
    }

    let result = reconcile_agent_slot(&client).unwrap();
    server.join().unwrap();

    match result {
        SlotReconciliation::ClearedTerminal { reason, .. } => {
            assert_eq!(reason, TerminalClearReason::FenceSuperseded);
        }
        other => panic!("expected ClearedTerminal(FenceSuperseded), got {other:?}"),
    }
    assert!(!seen_paths.lock().unwrap().iter().any(|p| p == SUBMIT_PATH));
    let guard = client.state.lock_task_slot(scope).unwrap();
    assert!(guard.active().is_none());
}

#[test]
fn rejected_action_expired_lease_auto_retires_and_clears_slot() {
    let control = sample_control([7; 32], "3");
    let fence = GameTaskFenceV1::from_control(&control);
    let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();
    let control_srv = control.clone();

    // Expected requests:
    // 0: recover_operation -> LOOKUP_PATH (action -> Rejected Conflict)
    // 1: known_stale_rejection -> LOOKUP_PATH (action -> Rejected Conflict)
    // 2: known_stale_rejection -> VIEW_JSON_PATH (no stale feedback -> None)
    // 3: reconcile_active_slot -> VIEW_JSON_PATH (tick 20 > 16, same fence)
    // 4: terminate_context -> LOOKUP_PATH (action -> Rejected Conflict)
    // 5: terminate_context -> LOOKUP_PATH (prefix -> Committed)
    // 6: terminate_context -> VIEW_JSON_PATH (tick 20 > 16, same fence)
    // 7: outcome("context_expired") -> LOOKUP_PATH (action -> Rejected Conflict)
    // 8: outcome("context_expired") -> LOOKUP_PATH (prefix -> Committed)
    // 9: outcome("context_expired") -> VIEW_JSON_PATH (tick 20 > 16, same fence + runtime_binding)
    // 10: outcome("context_expired") -> SUBMIT_PATH (TaskProviderFailure context_expired -> Committed)
    let (endpoint, seen_paths, server) =
        spawn_scripted_server(11, move |_, path, body, stream| match path {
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
                let reply = match &lookup.original {
                    WorldServicePayloadV1::Cognition(_) => status_reply(
                        correlation,
                        IntentOutcome::Rejected {
                            reason: WorldServiceErrorKind::Conflict,
                            rejection_code: None,
                        },
                    ),
                    WorldServicePayloadV1::Scheduler(_) => {
                        committed_reply(correlation, json!({"prefix": "ok"}))
                    }
                    other => panic!("unexpected lookup payload: {other:?}"),
                };
                write_signed_json(stream, LOOKUP_PATH, &lookup, reply);
            }
            VIEW_JSON_PATH => {
                let req: SignedReadRequest<oasis7_client_api::world_service::ReadWorldViewRequest> =
                    serde_json::from_slice(body).unwrap();
                let view = build_view_with_control(&control_srv, 20);
                write_signed_json(stream, VIEW_JSON_PATH, &req, view);
            }
            SUBMIT_PATH => {
                let submit: SubmitIntentRequest<WorldServicePayloadV1> =
                    serde_json::from_slice(body).unwrap();
                let WorldServicePayloadV1::Scheduler(ref signed) = submit.signed_payload else {
                    panic!("expected scheduler outcome payload");
                };
                let SchedulerOperationV1::TaskProviderFailure { ref reason, .. } =
                    signed.request.operation
                else {
                    panic!("expected TaskProviderFailure");
                };
                assert_eq!(reason, "context_expired");
                write_signed_json(
                    stream,
                    SUBMIT_PATH,
                    &submit,
                    committed_reply(submit.correlation.clone(), json!({"retired": true})),
                );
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
            "op-rej-expired",
            sample_prefix_payload(&control, "16", &client.key_hex),
        )
        .unwrap();
    client
        .cache_intent(
            ClientStateKind::Action,
            "op-rej-expired",
            sample_action_payload(&control, &client.key_hex),
        )
        .unwrap();
    {
        let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
        guard
            .register_active(
                TaskSlotRecord::new(scope.clone(), "op-rej-expired", fence, 100).unwrap(),
            )
            .unwrap();
    }

    let result = reconcile_agent_slot(&client).unwrap();
    server.join().unwrap();

    assert!(matches!(result, SlotReconciliation::RetiredExpired { .. }));
    assert!(seen_paths.lock().unwrap().iter().any(|p| p == SUBMIT_PATH));
    let guard = client.state.lock_task_slot(scope).unwrap();
    assert!(guard.active().is_none());
}

#[test]
fn rejected_action_within_active_lease_requires_recovery_with_actionable_reason() {
    let control = sample_control([7; 32], "3");
    let fence = GameTaskFenceV1::from_control(&control);
    let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();
    let control_srv = control.clone();

    // 0: recover_operation -> LOOKUP_PATH (action -> Rejected Conflict)
    // 1: known_stale_rejection -> LOOKUP_PATH (action -> Rejected Conflict)
    // 2: known_stale_rejection -> VIEW_JSON_PATH (no stale feedback -> None)
    // 3: reconcile_active_slot -> VIEW_JSON_PATH (tick 10 <= 16, same fence)
    let (endpoint, seen_paths, server) =
        spawn_scripted_server(4, move |_, path, body, stream| match path {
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
                let reply = status_reply(
                    correlation,
                    IntentOutcome::Rejected {
                        reason: WorldServiceErrorKind::Conflict,
                        rejection_code: None,
                    },
                );
                write_signed_json(stream, LOOKUP_PATH, &lookup, reply);
            }
            VIEW_JSON_PATH => {
                let req: SignedReadRequest<oasis7_client_api::world_service::ReadWorldViewRequest> =
                    serde_json::from_slice(body).unwrap();
                let view = build_view_with_control(&control_srv, 10);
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
            "op-rej-active",
            sample_prefix_payload(&control, "16", &client.key_hex),
        )
        .unwrap();
    client
        .cache_intent(
            ClientStateKind::Action,
            "op-rej-active",
            sample_action_payload(&control, &client.key_hex),
        )
        .unwrap();
    {
        let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
        guard
            .register_active(
                TaskSlotRecord::new(scope.clone(), "op-rej-active", fence, 100).unwrap(),
            )
            .unwrap();
    }

    let result = reconcile_agent_slot(&client).unwrap();
    server.join().unwrap();

    match result {
        SlotReconciliation::RecoveryRequired { reason, .. } => {
            assert!(reason.contains("outcome --reason executor_aborted"));
        }
        other => panic!("expected RecoveryRequired, got {other:?}"),
    }
    assert!(!seen_paths.lock().unwrap().iter().any(|p| p == SUBMIT_PATH));
    let guard = client.state.lock_task_slot(scope).unwrap();
    assert_eq!(guard.active().unwrap().operation_id, "op-rej-active");
}

#[test]
fn unsettled_action_never_clears_slot_even_with_cached_prefix() {
    let control = sample_control([7; 32], "3");
    let fence = GameTaskFenceV1::from_control(&control);
    let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();

    for unsettled in [
        IntentOutcome::Unknown,
        IntentOutcome::Pending,
        IntentOutcome::Received {
            durability: AdmissionDurability::Volatile,
        },
    ] {
        let unsettled_srv = unsettled.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_srv = stop.clone();
        listener.set_nonblocking(true).unwrap();
        let server = thread::spawn(move || {
            while !stop_srv.load(std::sync::atomic::Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let (path, body) = read_http(&mut stream);
                        assert_eq!(path, LOOKUP_PATH);
                        let lookup: AuthenticatedLookup = serde_json::from_slice(&body).unwrap();
                        let correlation =
                            oasis7_client_api::world_service_correlation::derive_correlation(
                                WorldIdentity {
                                    world_id: "world".into(),
                                    genesis_digest: "genesis".into(),
                                },
                                &lookup.original,
                            )
                            .unwrap();
                        let reply = status_reply(correlation, unsettled_srv.clone());
                        write_signed_json(&mut stream, LOOKUP_PATH, &lookup, reply);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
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
                "op-unsettled-act",
                sample_prefix_payload(&control, "16", &client.key_hex),
            )
            .unwrap();
        client
            .cache_intent(
                ClientStateKind::Action,
                "op-unsettled-act",
                sample_action_payload(&control, &client.key_hex),
            )
            .unwrap();
        {
            let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
            guard
                .register_active(
                    TaskSlotRecord::new(scope.clone(), "op-unsettled-act", fence.clone(), 100)
                        .unwrap(),
                )
                .unwrap();
        }

        let result = reconcile_agent_slot(&client).unwrap();
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        server.join().unwrap();

        assert!(matches!(
            result,
            SlotReconciliation::RecoveryRequired { .. }
        ));
        let guard = client.state.lock_task_slot(scope.clone()).unwrap();
        assert_eq!(guard.active().unwrap().operation_id, "op-unsettled-act");
    }
}

fn sample_outcome_payload(
    control: &GameTaskControlV1,
    valid_until_tick: &str,
    reason: &str,
    key_hex: &str,
) -> WorldServicePayloadV1 {
    let context: TaskContextIdentityV1 = serde_json::from_value(json!({
        "schema_revision": 1,
        "fence": GameTaskFenceV1::from_control(control),
        "agent_session_id": "session",
        "agent_turn_id": "turn",
        "decision_request_id": "request",
        "retry_seq": 1,
        "transport_attempt": 1,
        "request_commitment": digest('1'),
        "context_commitment": digest('2'),
        "provider_invocation_commitment": digest('3'),
        "valid_until_tick": valid_until_tick
    }))
    .unwrap();
    let base = serde_json::from_value(json!({
        "world_id": "world",
        "branch_id": "main",
        "finality_epoch": 0,
        "finality_block_hash": null,
        "finality_status": "pending",
        "base_tick": 0,
        "base_world_hash": digest('6'),
        "reorg_epoch": 0,
        "runtime_manifest_hash": digest('7')
    }))
    .unwrap();
    WorldServicePayloadV1::Scheduler(
        authority::sign_read_request(
            "scheduler",
            SchedulerIntentV1 {
                task_prefix_binding_revision: 0,
                agent_id: "a".into(),
                request_id: "request:outcome".into(),
                delegation_generation: 1,
                captured_base_binding: base,
                operation: SchedulerOperationV1::TaskProviderFailure {
                    context,
                    reason: reason.into(),
                },
            },
            key_hex,
        )
        .unwrap(),
    )
}

#[test]
fn rejected_outcome_waits_within_lease_then_clears_slot_on_expiry_or_fence_advance() {
    let old_control = sample_control([7; 32], "3");
    let advanced_control = sample_control([7; 32], "4");
    let old_fence = GameTaskFenceV1::from_control(&old_control);
    let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();

    for (tag, view_control, view_tick, expected_clear) in [
        ("active", old_control.clone(), 10_u64, None),
        (
            "expired",
            old_control.clone(),
            17_u64,
            Some(TerminalClearReason::LeaseExpired),
        ),
        (
            "superseded",
            advanced_control,
            10_u64,
            Some(TerminalClearReason::FenceSuperseded),
        ),
    ] {
        let (endpoint, seen_paths, server) =
            spawn_scripted_server(2, move |_, path, body, stream| match path {
                LOOKUP_PATH => {
                    let lookup: AuthenticatedLookup = serde_json::from_slice(body).unwrap();
                    let correlation =
                        oasis7_client_api::world_service_correlation::derive_correlation(
                            WorldIdentity {
                                world_id: "world".into(),
                                genesis_digest: "genesis".into(),
                            },
                            &lookup.original,
                        )
                        .unwrap();
                    let reply = status_reply(
                        correlation,
                        IntentOutcome::Rejected {
                            reason: WorldServiceErrorKind::Conflict,
                            rejection_code: Some("action_rejected".into()),
                        },
                    );
                    write_signed_json(stream, LOOKUP_PATH, &lookup, reply);
                }
                VIEW_JSON_PATH => {
                    let req: SignedReadRequest<
                        oasis7_client_api::world_service::ReadWorldViewRequest,
                    > = serde_json::from_slice(body).unwrap();
                    let view = build_view_with_control(&view_control, view_tick);
                    write_signed_json(stream, VIEW_JSON_PATH, &req, view);
                }
                other => panic!("unexpected path in {tag}: {other}"),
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
        let op_id = format!("op-rej-outcome-{tag}");
        client
            .cache_intent(
                ClientStateKind::Prefix,
                &op_id,
                sample_prefix_payload(&old_control, "16", &client.key_hex),
            )
            .unwrap();
        client
            .cache_intent(
                ClientStateKind::Outcome,
                &op_id,
                sample_outcome_payload(&old_control, "16", "executor_aborted", &client.key_hex),
            )
            .unwrap();
        {
            let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
            guard
                .register_active(
                    TaskSlotRecord::new(scope.clone(), &op_id, old_fence.clone(), 100).unwrap(),
                )
                .unwrap();
        }

        let result = reconcile_agent_slot(&client).unwrap();
        server.join().unwrap();
        assert!(!seen_paths.lock().unwrap().iter().any(|p| p == SUBMIT_PATH));

        match (expected_clear, result) {
            (None, SlotReconciliation::RecoveryRequired { reason, .. }) => {
                assert!(
                    reason.contains("wait for lease expiry"),
                    "unexpected reason: {reason}"
                );
                let guard = client.state.lock_task_slot(scope.clone()).unwrap();
                assert_eq!(guard.active().unwrap().operation_id, op_id);
            }
            (Some(expected_reason), SlotReconciliation::ClearedTerminal { reason, .. }) => {
                assert_eq!(reason, expected_reason);
                let guard = client.state.lock_task_slot(scope.clone()).unwrap();
                assert!(guard.active().is_none());
            }
            other => panic!("unexpected reconciliation in {tag}: {other:?}"),
        }
    }
}

#[test]
fn actionless_history_unavailable_prefix_clears_only_once_expired_or_fence_superseded() {
    let old_control = sample_control([7; 32], "3");
    let advanced_control = sample_control([7; 32], "4");
    let old_fence = GameTaskFenceV1::from_control(&old_control);
    let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();

    for (tag, view_control, view_tick, expected_clear) in [
        ("unexpired", old_control.clone(), 12_u64, None),
        (
            "expired_compacted",
            old_control.clone(),
            52_u64,
            Some(TerminalClearReason::LeaseExpired),
        ),
        (
            "superseded_compacted",
            advanced_control,
            12_u64,
            Some(TerminalClearReason::FenceSuperseded),
        ),
    ] {
        let (endpoint, seen_paths, server) =
            spawn_scripted_server(2, move |_, path, body, stream| match path {
                LOOKUP_PATH => {
                    let lookup: AuthenticatedLookup = serde_json::from_slice(body).unwrap();
                    let correlation =
                        oasis7_client_api::world_service_correlation::derive_correlation(
                            WorldIdentity {
                                world_id: "world".into(),
                                genesis_digest: "genesis".into(),
                            },
                            &lookup.original,
                        )
                        .unwrap();
                    let reply = status_reply(correlation, IntentOutcome::HistoryUnavailable);
                    write_signed_json(stream, LOOKUP_PATH, &lookup, reply);
                }
                VIEW_JSON_PATH => {
                    let req: SignedReadRequest<
                        oasis7_client_api::world_service::ReadWorldViewRequest,
                    > = serde_json::from_slice(body).unwrap();
                    let view = build_view_with_control(&view_control, view_tick);
                    write_signed_json(stream, VIEW_JSON_PATH, &req, view);
                }
                other => panic!("unexpected path in {tag}: {other}"),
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
        let op_id = format!("op-hist-prefix-{tag}");
        client
            .cache_intent(
                ClientStateKind::Prefix,
                &op_id,
                sample_prefix_payload(&old_control, "16", &client.key_hex),
            )
            .unwrap();
        {
            let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
            guard
                .register_active(
                    TaskSlotRecord::new(scope.clone(), &op_id, old_fence.clone(), 100).unwrap(),
                )
                .unwrap();
        }

        let result = reconcile_agent_slot(&client).unwrap();
        server.join().unwrap();
        assert!(!seen_paths.lock().unwrap().iter().any(|p| p == SUBMIT_PATH));

        match (expected_clear, result) {
            (None, SlotReconciliation::RecoveryRequired { .. }) => {
                let guard = client.state.lock_task_slot(scope.clone()).unwrap();
                assert_eq!(guard.active().unwrap().operation_id, op_id);
            }
            (Some(expected_reason), SlotReconciliation::ClearedTerminal { reason, .. }) => {
                assert_eq!(reason, expected_reason);
                let guard = client.state.lock_task_slot(scope.clone()).unwrap();
                assert!(guard.active().is_none());
            }
            other => panic!("unexpected reconciliation in {tag}: {other:?}"),
        }
    }
}
