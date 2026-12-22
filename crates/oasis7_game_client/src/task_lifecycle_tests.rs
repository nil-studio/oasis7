use super::*;
use oasis7_agent_api::game::{GameTaskControlV1, TaskContextIdentityV1};
use oasis7_agent_api::world_action::{Action, GeoPos};
use oasis7_agent_api::world_cognition::{
    RuntimeCognitionCommitRequestV1, RuntimeCognitionResponseArtifactV1,
};
use oasis7_client_api::world_service as authority;
use oasis7_client_api::world_service::{
    LOOKUP_PATH, SUBMIT_PATH, VIEW_JSON_PATH, WorldIdentity, request_digest, sign_service_response,
};
use oasis7_client_api::world_service_wire::{
    AuthenticatedLookup, CognitionIntentV1, SchedulerIntentV1,
};
use serde_json::json;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

fn digest(ch: char) -> String {
    format!("blake3:{}", ch.to_string().repeat(64))
}

fn test_client(
    endpoint: String,
    signer_seed: [u8; 32],
    world: WorldIdentity,
    agent: &str,
    authority_mode: Option<TaskContextAuthorityModeV1>,
) -> (crate::test_directory::DirectoryCleanup, Client) {
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).unwrap();
    let root: PathBuf = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("oasis7-task-lifecycle-{}", hex::encode(nonce)));
    let cleanup = crate::test_directory::DirectoryCleanup(root.clone());
    let key_hex = hex::encode(signer_seed);
    let public_key = authority::sign_read_request("key", (), &key_hex)
        .unwrap()
        .subject_public_key;
    let mut config = crate::tests::config(endpoint);
    config.expected_world = world.clone();
    config.scope_id = format!("agent:{agent}");
    config.read_private_key_hex = key_hex.clone();
    config.max_response_bytes =
        oasis7_client_api::world_service::task_context::MAX_PRIVATE_CONTEXT_BYTES;
    config.timeout = Duration::from_secs(3);
    let client = Client {
        authority_mode,
        remote: crate::WorldServiceTaskClient::new(config).unwrap(),
        world,
        agent: agent.to_owned(),
        public_key,
        key_hex: key_hex.into(),
        state: crate::operation_store::OperationStore::open(&root, [29; 32]).unwrap(),
        #[cfg(unix)]
        gateway: None,
    };
    (cleanup, client)
}

fn sample_control(signer_seed: [u8; 32], task_revision: &str) -> GameTaskControlV1 {
    let public = authority::sign_read_request("key", (), &hex::encode(signer_seed))
        .unwrap()
        .subject_public_key;
    serde_json::from_value(json!({
        "schema_revision": 1,
        "task_id": "task",
        "world_id": "world",
        "genesis_digest": "genesis",
        "branch_id": "main",
        "reorg_epoch": "0",
        "agent_id": "a",
        "owner_binding": "owner",
        "owner_generation": "1",
        "owner_public_key": public,
        "task_revision": task_revision,
        "task_status": "active",
        "latest_goal_revision": "1",
        "active_goal_revision": "1",
        "active_goal_reference": {
            "goal_revision": "1",
            "goal_ref": "cd".repeat(32),
            "prepare_operation_id": "goal",
            "publish_operation_id": "publish",
            "activation_committed_height": "2"
        },
        "executor_epoch": "1",
        "executor_id": "executor",
        "executor_binding": {
            "executor_id": "executor",
            "executor_public_key": public,
            "delegation_generation": "1",
            "executor_epoch": "1"
        },
        "created_operation_id": "create"
    }))
    .unwrap()
}

fn sample_prefix_payload(
    control: &GameTaskControlV1,
    valid_until_tick: &str,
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
                request_id: "request".into(),
                delegation_generation: 1,
                captured_base_binding: base,
                operation: SchedulerOperationV1::TaskProviderPrefix { context },
            },
            key_hex,
        )
        .unwrap(),
    )
}

fn sample_action_payload(control: &GameTaskControlV1, key_hex: &str) -> WorldServicePayloadV1 {
    let request = RuntimeCognitionCommitRequestV1 {
        agent_id: "a".into(),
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
                    agent_id: "a".into(),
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

fn read_http(stream: &mut TcpStream) -> (String, Vec<u8>) {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut b = [0u8; 1];
        stream.read_exact(&mut b).unwrap();
        head.push(b[0]);
    }
    let head_str = String::from_utf8(head).unwrap();
    let path = head_str.split_whitespace().nth(1).unwrap().to_owned();
    let len: usize = head_str
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().unwrap())
        })
        .unwrap();
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).unwrap();
    (path, body)
}

fn write_signed_json<T: Serialize>(
    stream: &mut TcpStream,
    path: &str,
    req: &impl Serialize,
    payload: T,
) {
    let digest = request_digest(path, req).unwrap();
    let signed = sign_service_response(path, digest, payload, &hex::encode([9; 32])).unwrap();
    let bytes = serde_json::to_vec(&signed).unwrap();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    )
    .unwrap();
    stream.write_all(&bytes).unwrap();
}

fn spawn_scripted_server(
    expected_requests: usize,
    handler: impl Fn(usize, &str, &[u8], &mut TcpStream) + Send + 'static,
) -> (String, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let seen_paths = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = seen_paths.clone();
    let handle = thread::spawn(move || {
        for index in 0..expected_requests {
            let (mut stream, _) = listener.accept().unwrap();
            let (path, body) = read_http(&mut stream);
            seen_clone.lock().unwrap().push(path.clone());
            handler(index, &path, &body, &mut stream);
        }
    });
    (endpoint, seen_paths, handle)
}

#[test]
fn crash_after_action_committed_clears_index_without_retire_expired() {
    let control = sample_control([7; 32], "3");
    let fence = GameTaskFenceV1::from_control(&control);
    let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();

    let (endpoint, seen_paths, server) = spawn_scripted_server(1, move |_, path, body, stream| {
        assert_eq!(path, LOOKUP_PATH);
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
                receipt: json!({"ok": true}),
            },
        };
        write_signed_json(stream, LOOKUP_PATH, &lookup, reply);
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
            "op-committed",
            sample_prefix_payload(&control, "16", &client.key_hex),
        )
        .unwrap();
    client
        .cache_intent(
            ClientStateKind::Action,
            "op-committed",
            sample_action_payload(&control, &client.key_hex),
        )
        .unwrap();
    {
        let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
        guard
            .register_active(
                TaskSlotRecord::new(scope.clone(), "op-committed", fence, 100).unwrap(),
            )
            .unwrap();
    }

    let result = reconcile_agent_slot(&client).unwrap();
    server.join().unwrap();

    assert!(matches!(
        result,
        SlotReconciliation::ClearedTerminal {
            reason: TerminalClearReason::ActionCommitted,
            ..
        }
    ));
    assert_eq!(*seen_paths.lock().unwrap(), vec![LOOKUP_PATH.to_owned()]);
    assert!(
        client
            .cached_intent(ClientStateKind::Outcome, "op-committed")
            .unwrap()
            .is_none()
    );
    let guard = client.state.lock_task_slot(scope).unwrap();
    assert!(guard.active().is_none());
}

#[test]
fn unsettled_action_fails_closed_and_preserves_index() {
    use std::sync::atomic::{AtomicBool, Ordering};

    for outcome in [
        IntentOutcome::HistoryUnavailable,
        IntentOutcome::Rejected {
            reason: WorldServiceErrorKind::Unauthorized,
            rejection_code: None,
        },
        IntentOutcome::Pending,
    ] {
        let control = sample_control([7; 32], "3");
        let fence = GameTaskFenceV1::from_control(&control);
        let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();
        let outcome_clone = outcome.clone();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let stop_server = stop.clone();
        let server = thread::spawn(move || {
            while !stop_server.load(Ordering::Relaxed) {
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
                        let reply = IntentResponse::<Value> {
                            terminal_recovery_authority: None,
                            formal_profile: None,
                            execution_evidence_scope: None,
                            contract_version: 1,
                            correlation,
                            outcome: outcome_clone.clone(),
                        };
                        write_signed_json(&mut stream, LOOKUP_PATH, &lookup, reply);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("unexpected accept error: {error}"),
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
                ClientStateKind::Action,
                "op-unsettled",
                sample_action_payload(&control, &client.key_hex),
            )
            .unwrap();
        {
            let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
            guard
                .register_active(
                    TaskSlotRecord::new(scope.clone(), "op-unsettled", fence, 100).unwrap(),
                )
                .unwrap();
        }

        let result = reconcile_agent_slot(&client).unwrap();
        stop.store(true, Ordering::Relaxed);
        server.join().unwrap();

        assert!(matches!(
            result,
            SlotReconciliation::RecoveryRequired { .. }
        ));
        let guard = client.state.lock_task_slot(scope).unwrap();
        assert_eq!(guard.active().unwrap().operation_id, "op-unsettled");
    }
}

#[test]
fn empty_expired_context_ready_emits_retire_expired_and_clears_index() {
    let control = sample_control([7; 32], "3");
    let fence = GameTaskFenceV1::from_control(&control);
    let scope = TaskSlotScope::new("world", "genesis", "a").unwrap();
    let control_clone = control.clone();

    // Expected requests:
    // 0: recover_operation -> LOOKUP_PATH (prefix Committed)
    // 1: reconcile_active_slot -> VIEW_JSON_PATH (tick 20 > 16, same fence)
    // 2: terminate_context -> LOOKUP_PATH (prefix Committed)
    // 3: terminate_context -> VIEW_JSON_PATH (tick 20 > 16, same fence)
    // 4: outcome("context_expired") -> LOOKUP_PATH (prefix Committed)
    // 5: outcome("context_expired") -> VIEW_JSON_PATH (tick 20 > 16, same fence + runtime_binding)
    // 6: outcome("context_expired") -> SUBMIT_PATH (TaskProviderFailure context_expired -> Committed)
    let (endpoint, seen_paths, server) =
        spawn_scripted_server(7, move |_, path, body, stream| match path {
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
                view.version.commit.binding.governing_manifest_ref = digest('7');
                view.version.commit.binding.finality_ref =
                    request_digest("finality", &(0u64, "pending", Option::<String>::None)).unwrap();
                view.continuation.commit = view.version.commit.clone();
                view.view["state"]["time"] = json!(20);
                view.view["game_task_control"] = serde_json::to_value(&control_clone).unwrap();
                view.view["runtime_binding"] = json!({
                    "world_id": "world",
                    "branch_id": "main",
                    "finality_epoch": 0,
                    "finality_block_hash": null,
                    "finality_status": "pending",
                    "base_tick": 20,
                    "base_world_hash": digest('6'),
                    "reorg_epoch": 0,
                    "runtime_manifest_hash": digest('7')
                });
                write_signed_json(stream, VIEW_JSON_PATH, &req, view);
            }
            SUBMIT_PATH => {
                let submit: oasis7_client_api::world_service::SubmitIntentRequest<
                    WorldServicePayloadV1,
                > = serde_json::from_slice(body).unwrap();
                let WorldServicePayloadV1::Scheduler(ref signed) = submit.signed_payload else {
                    panic!("expected scheduler outcome payload");
                };
                let SchedulerOperationV1::TaskProviderFailure { ref reason, .. } =
                    signed.request.operation
                else {
                    panic!("expected TaskProviderFailure");
                };
                assert_eq!(reason, "context_expired");
                let reply = IntentResponse::<Value> {
                    terminal_recovery_authority: None,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    contract_version: 1,
                    correlation: submit.correlation.clone(),
                    outcome: IntentOutcome::Committed {
                        commit: Box::new(
                            crate::verified_task_view::tests::fixture("agent:a")
                                .1
                                .version
                                .commit,
                        ),
                        receipt: json!({"retired": true}),
                    },
                };
                write_signed_json(stream, SUBMIT_PATH, &submit, reply);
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
            "op-expired",
            sample_prefix_payload(&control, "16", &client.key_hex),
        )
        .unwrap();
    {
        let mut guard = client.state.lock_task_slot(scope.clone()).unwrap();
        guard
            .register_active(TaskSlotRecord::new(scope.clone(), "op-expired", fence, 100).unwrap())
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
        "../testdata/task-context/native-snapshot.json"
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
        "../testdata/task-context/native-snapshot.json"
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
        "../testdata/task-context/native-snapshot.json"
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

#[path = "task_lifecycle_rejected_action_tests.rs"]
mod rejected_action_tests;
