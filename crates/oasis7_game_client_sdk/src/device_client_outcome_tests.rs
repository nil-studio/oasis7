use super::*;
use crate::test_support::assert_non_empty_debug_err;
use oasis7_agent_api::game::{GameTaskControlV1, TaskContextIdentityV1};

fn control() -> GameTaskControlV1 {
    let public = authority::sign_read_request("key", (), &hex::encode([7; 32]))
        .unwrap()
        .subject_public_key;
    let control: GameTaskControlV1 = serde_json::from_value(json!({"schema_revision":1,"task_id":"task","world_id":"world","genesis_digest":"genesis","branch_id":"main","reorg_epoch":"0","agent_id":"a","owner_binding":"owner","owner_generation":"1","owner_public_key":public,"task_revision":"3","task_status":"active","latest_goal_revision":"1","active_goal_revision":"1","active_goal_reference":{"goal_revision":"1","goal_ref":"cd".repeat(32),"prepare_operation_id":"goal","publish_operation_id":"publish","activation_committed_height":"2"},"executor_epoch":"1","executor_id":"executor","executor_binding":{"executor_id":"executor","executor_public_key":public,"delegation_generation":"1","executor_epoch":"1"},"created_operation_id":"create"})).unwrap();
    control
}
fn context() -> TaskContextIdentityV1 {
    let control = control();
    serde_json::from_value(json!({
        "schema_revision":1,"fence":GameTaskFenceV1::from_control(&control),
        "agent_session_id":"session","agent_turn_id":"turn","decision_request_id":"request",
        "retry_seq":1,"transport_attempt":1,"request_commitment":format!("blake3:{}","11".repeat(32)),
        "context_commitment":format!("blake3:{}","22".repeat(32)),"provider_invocation_commitment":format!("blake3:{}","33".repeat(32)),
        "valid_until_tick":"16"})).unwrap()
}
#[cfg(any(unix, windows))]
fn fixture() -> (Client, PathBuf, WorldServicePayloadV1) {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).unwrap();
    let root = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("oasis7-outcome-{}", hex::encode(nonce)));
    let config = crate::tests::config("http://127.0.0.1:1".into());
    let client = Client {
        authority_mode: None,
        world: config.expected_world.clone(),
        agent: "a".into(),
        public_key: authority::sign_read_request("key", (), &hex::encode([7; 32]))
            .unwrap()
            .subject_public_key,
        key_hex: hex::encode([7; 32]).into(),
        #[cfg(unix)]
        gateway: None,
        remote: crate::WorldServiceTaskClient::new(config).unwrap(),
        state: crate::operation_store::OperationStore::open(&root, [17; 32]).unwrap(),
    };
    let base = serde_json::from_value(json!({"world_id":"world","branch_id":"main",
        "finality_epoch":0,"finality_block_hash":null,"finality_status":"pending",
        "base_tick":0,"base_world_hash":format!("blake3:{}","1".repeat(64)),
        "reorg_epoch":0,"runtime_manifest_hash":format!("blake3:{}","2".repeat(64))}))
    .unwrap();
    let payload = WorldServicePayloadV1::Scheduler(
        authority::sign_read_request(
            "scheduler",
            SchedulerIntentV1 {
                task_prefix_binding_revision: 0,
                agent_id: "a".into(),
                request_id: "request".into(),
                delegation_generation: 1,
                captured_base_binding: base,
                operation: SchedulerOperationV1::TaskProviderPrefix { context: context() },
            },
            &client.key_hex,
        )
        .unwrap(),
    );
    (client, root, payload)
}
#[test]
fn expired_retirement_requires_strict_expiry_and_current_complete_active_fence() {
    let context = context();
    context.validate().unwrap();
    assert!(validate_expired_retirement(&context, Some(&context.fence), 17).is_ok());
    for tick in [0, 15, 16] {
        assert_non_empty_debug_err(
            &validate_expired_retirement(&context, Some(&context.fence), tick),
            "validate_expired_retirement(&context, Some(&context.fence), tick)",
        );
    }
    assert_non_empty_debug_err(
        &validate_expired_retirement(&context, None, 17),
        "validate_expired_retirement(&context, None, 17)",
    );
    for field in [
        "task_revision",
        "executor_epoch",
        "active_goal_revision",
        "task_status",
        "owner_generation",
    ] {
        let mut value = serde_json::to_value(&context.fence).unwrap();
        value[field] = if field == "task_status" {
            json!("suspended")
        } else {
            json!("99")
        };
        let changed: GameTaskFenceV1 = serde_json::from_value(value).unwrap();
        assert_non_empty_debug_err(
            &validate_expired_retirement(&context, Some(&changed), 17),
            field,
        );
    }
    let mut stopped = context.clone();
    stopped.fence.task_status = oasis7_agent_api::game::GameTaskStatusV1::Suspended;
    assert_non_empty_debug_err(
        &validate_expired_retirement(&stopped, Some(&stopped.fence), 17),
        "validate_expired_retirement(&stopped, Some(&stopped.fence), 17)",
    );
}
#[test]
#[cfg(any(unix, windows))]
fn unresolved_or_rejected_original_prefix_cannot_create_retirement_outcome() {
    for outcome in [
        IntentOutcome::Unknown,
        IntentOutcome::Pending,
        IntentOutcome::HistoryUnavailable,
        IntentOutcome::Expired,
        IntentOutcome::Rejected {
            reason: WorldServiceErrorKind::Conflict,
            rejection_code: None,
        },
    ] {
        let (mut client, root, payload) = fixture();
        let original = client
            .cache_intent(ClientStateKind::Prefix, "ctx", payload)
            .unwrap();
        let response = IntentResponse::<Value> {
            gameplay_submit_tick: None,
            terminal_recovery_authority: None,
            contract_version: 1,
            formal_profile: None,
            execution_evidence_scope: None,
            correlation: original.correlation,
            outcome,
        };
        let (endpoint, server) = crate::tests::serve_payload(
            LOOKUP_PATH,
            serde_json::to_value(response).unwrap(),
            |_| {},
        );
        client.remote = crate::WorldServiceTaskClient::new(crate::tests::config(endpoint)).unwrap();
        assert!(
            client
                .outcome("ctx", "context_expired")
                .unwrap_err()
                .contains("prefix is not committed")
        );
        assert!(
            client
                .cached_intent(ClientStateKind::Outcome, "ctx")
                .unwrap()
                .is_none()
        );
        server.join().unwrap();
        drop(client);
        std::fs::remove_dir_all(root).unwrap();
    }
}
#[test]
#[cfg(any(unix, windows))]
fn competing_original_action_blocks_retirement_without_network_or_new_outcome() {
    let make_action = |client: &Client, payload: &WorldServicePayloadV1| {
        let WorldServicePayloadV1::Scheduler(prefix) = payload else {
            unreachable!()
        };
        let context = context();
        let request = oasis7_agent_api::world_cognition::RuntimeCognitionCommitRequestV1 {
            agent_id: "a".into(),
            agent_session_id: context.agent_session_id,
            agent_turn_id: context.agent_turn_id,
            decision_request_id: context.decision_request_id,
            retry_seq: 1,
            transport_attempt: 1,
            request_digest: context.request_commitment,
            observation_digest: format!("blake3:{}", "44".repeat(32)),
            context_digest: context.context_commitment,
            capability_snapshot_hash: format!("blake3:{}", "55".repeat(32)),
            authority_context_hash: format!("blake3:{}", "66".repeat(32)),
            captured_base_binding: prefix.request.captured_base_binding.clone(),
        };
        let mut artifact = oasis7_agent_api::world_cognition::RuntimeCognitionResponseArtifactV1 {
            schema_version: 1,
            context_discriminator:
                oasis7_agent_api::world_cognition::RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR
                    .into(),
            context_version: 1,
            agent_session_id: request.agent_session_id.clone(),
            agent_turn_id: request.agent_turn_id.clone(),
            decision_request_id: request.decision_request_id.clone(),
            retry_seq: 1,
            transport_attempt: 1,
            request_digest: request.request_digest.clone(),
            response_digest: format!("blake3:{}", "77".repeat(32)),
            artifact_digest: String::new(),
        };
        artifact.refresh_artifact_digest();
        let intent = oasis7_client_api::world_service_wire::CognitionIntentV1 {
            request,
            action: oasis7_agent_api::world_action::Action::MoveAgent {
                agent_id: "a".into(),
                to: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
            },
            response_artifact: artifact,
            delegation_generation: 1,
            causal_proposal: None,
            task_fence: Some(context.fence),
        };
        WorldServicePayloadV1::Cognition(
            authority::sign_read_request("cognition", intent, &client.key_hex).unwrap(),
        )
    };

    // Unreachable transport fails closed without caching an outcome.
    {
        let (client, root, payload) = fixture();
        let action_payload = make_action(&client, &payload);
        let original = client
            .cache_intent(ClientStateKind::Action, "ctx", action_payload)
            .unwrap();
        assert!(
            client
                .outcome("ctx", "context_expired")
                .unwrap_err()
                .contains("original result query")
        );
        assert!(
            client
                .cached_intent(ClientStateKind::Outcome, "ctx")
                .unwrap()
                .is_none()
        );
        assert_eq!(
            serde_json::to_value(
                client
                    .cached_intent(ClientStateKind::Action, "ctx")
                    .unwrap()
                    .unwrap()
            )
            .unwrap(),
            serde_json::to_value(original).unwrap()
        );
        drop(client);
        std::fs::remove_dir_all(root).unwrap();
    }

    // Every non-Rejected canonical outcome blocks outcome() and terminate_context() fail-closed.
    let commit = Box::new(
        crate::verified_task_view::tests::fixture("agent:a")
            .1
            .version
            .commit,
    );
    for outcome in [
        IntentOutcome::Unknown,
        IntentOutcome::Pending,
        IntentOutcome::Received {
            durability: AdmissionDurability::Volatile,
        },
        IntentOutcome::Committed {
            commit,
            receipt: json!({"ok": true}),
        },
        IntentOutcome::HistoryUnavailable,
        IntentOutcome::Expired,
    ] {
        let (mut client, root, payload) = fixture();
        let action_payload = make_action(&client, &payload);
        let original = client
            .cache_intent(ClientStateKind::Action, "ctx", action_payload)
            .unwrap();
        let response = IntentResponse::<Value> {
            gameplay_submit_tick: None,
            terminal_recovery_authority: None,
            contract_version: 1,
            formal_profile: None,
            execution_evidence_scope: None,
            correlation: original.correlation.clone(),
            outcome: outcome.clone(),
        };
        let (endpoint, server) = crate::tests::serve_payload(
            LOOKUP_PATH,
            serde_json::to_value(&response).unwrap(),
            |_| {},
        );
        client.remote = crate::WorldServiceTaskClient::new(crate::tests::config(endpoint)).unwrap();
        assert!(
            client
                .outcome("ctx", "context_expired")
                .unwrap_err()
                .contains("original action")
        );
        server.join().unwrap();

        let (endpoint, server) = crate::tests::serve_payload(
            LOOKUP_PATH,
            serde_json::to_value(&response).unwrap(),
            |_| {},
        );
        client.remote = crate::WorldServiceTaskClient::new(crate::tests::config(endpoint)).unwrap();
        assert!(
            client
                .terminate_context("ctx", &context().fence, ContextTermination::Abort)
                .unwrap_err()
                .contains("original action")
        );
        server.join().unwrap();

        assert!(
            client
                .cached_intent(ClientStateKind::Outcome, "ctx")
                .unwrap()
                .is_none()
        );
        drop(client);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
#[cfg(any(unix, windows))]
fn existing_outcome_cannot_be_replaced_with_a_different_reason() {
    let (client, root, payload) = fixture();
    let WorldServicePayloadV1::Scheduler(prefix) = payload else {
        unreachable!()
    };
    let mut base = prefix.request.captured_base_binding;
    base.base_tick = 17;
    let intent = public_outcome_intent(&context(), base, "context_expired").unwrap();
    let original = client
        .cache_intent(
            ClientStateKind::Outcome,
            "ctx",
            WorldServicePayloadV1::Scheduler(
                authority::sign_read_request("scheduler", intent, &client.key_hex).unwrap(),
            ),
        )
        .unwrap();
    assert!(
        client
            .outcome("ctx", "provider_failed")
            .unwrap_err()
            .contains("different original outcome")
    );
    assert_eq!(
        client
            .cached_intent(ClientStateKind::Outcome, "ctx")
            .unwrap()
            .unwrap(),
        original
    );
    assert!(
        client
            .cached_intent(ClientStateKind::Prefix, "ctx")
            .unwrap()
            .is_none()
    );
    drop(client);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg(any(unix, windows))]
fn lifecycle_termination_rechecks_the_immutable_initial_run_fence_before_creating_an_outcome() {
    for field in [
        "owner_generation",
        "task_revision",
        "active_goal_revision",
        "executor_epoch",
    ] {
        let (mut client, root, payload) = fixture();
        let original = client
            .cache_intent(ClientStateKind::Prefix, "ctx", payload)
            .unwrap();
        let (_, mut response) = crate::verified_task_view::tests::fixture("agent:a");
        response.view["game_task_control"] = serde_json::to_value(control()).unwrap();
        let (endpoint, server) = crate::tests::serve_payload(
            VIEW_JSON_PATH,
            serde_json::to_value(response).unwrap(),
            |_| {},
        );
        client.remote = crate::WorldServiceTaskClient::new(crate::tests::config(endpoint)).unwrap();
        let mut changed = serde_json::to_value(context().fence).unwrap();
        changed[field] = json!("99");
        let initial = serde_json::from_value(changed).unwrap();
        assert!(
            client
                .terminate_context("ctx", &initial, ContextTermination::BudgetExhausted)
                .unwrap_err()
                .contains("task control changed")
        );
        assert!(
            client
                .cached_intent(ClientStateKind::Outcome, "ctx")
                .unwrap()
                .is_none()
        );
        assert_eq!(
            client
                .cached_intent(ClientStateKind::Prefix, "ctx")
                .unwrap()
                .unwrap(),
            original
        );
        server.join().unwrap();
        drop(client);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn operation_storage_obeys_the_existing_platform_contract() {
    let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
        "o7-platform-operation-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    assert!(!root.exists());
    if cfg!(any(unix, windows)) {
        let store = crate::operation_store::OperationStore::open(&root, [17; 32]).unwrap();
        drop(store);
        let reopened =
            crate::operation_store::OperationStore::open_existing(&root, [17; 32]).unwrap();
        drop(reopened);
        std::fs::remove_dir_all(&root).unwrap();
    } else {
        for result in [
            crate::operation_store::OperationStore::open(&root, [17; 32]),
            crate::operation_store::OperationStore::open_existing(&root, [17; 32]),
        ] {
            assert_eq!(
                result.err().unwrap(),
                "private client operation storage unsupported"
            );
        }
    }
    assert!(!root.exists());
}

#[test]
fn active_public_closure_requires_unexpired_lease_and_current_active_fence() {
    let context = context();
    for tick in [0, 4, 16] {
        assert!(validate_active_public_closure(&context, Some(&context.fence), tick).is_ok());
    }
    assert_non_empty_debug_err(
        &validate_active_public_closure(&context, Some(&context.fence), 17),
        "expired lease must not use unexpired active closure",
    );
    assert_non_empty_debug_err(
        &validate_active_public_closure(&context, None, 4),
        "missing task fence",
    );
}

#[cfg(any(unix, windows))]
fn read_http_test_request(stream: &mut std::net::TcpStream) -> (String, Vec<u8>) {
    use std::io::Read;
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut buf = [0_u8; 4096];
    loop {
        let n = stream.read(&mut buf).unwrap();
        assert!(n > 0);
        bytes.extend_from_slice(&buf[..n]);
        if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..end]);
            let path = head
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .to_string();
            let length: usize = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse().unwrap())
                })
                .unwrap();
            if bytes.len() >= end + 4 + length {
                return (path, bytes[end + 4..end + 4 + length].to_vec());
            }
        }
    }
}

#[cfg(any(unix, windows))]
fn fallback_409_step_reply(
    step: usize,
    path: &str,
    body: &[u8],
    expected_prefix_correlation: &RequestCorrelation,
    view_response: &ReadWorldViewResponse<Value>,
    service_key: &str,
) -> (u16, Vec<u8>) {
    let commit = Box::new(view_response.version.commit.clone());
    match (step, path) {
        (0, TASK_CONTEXT_READ_PATH) => (
            409,
            serde_json::to_vec(&json!({"error":"capability_authorization_root_changed"})).unwrap(),
        ),
        (1, LOOKUP_PATH) => {
            let req: AuthenticatedLookup = serde_json::from_slice(body).unwrap();
            assert_eq!(req.request.key, expected_prefix_correlation.key);
            let reply = IntentResponse::<Value> {
                gameplay_submit_tick: None,
                terminal_recovery_authority: None,
                contract_version: 1,
                formal_profile: None,
                execution_evidence_scope: None,
                correlation: expected_prefix_correlation.clone(),
                outcome: IntentOutcome::Committed {
                    commit,
                    receipt: json!({"captured": true}),
                },
            };
            let signed = authority::sign_service_response(
                LOOKUP_PATH,
                authority::request_digest(LOOKUP_PATH, &req).unwrap(),
                reply,
                service_key,
            )
            .unwrap();
            (200, serde_json::to_vec(&signed).unwrap())
        }
        (2, VIEW_JSON_PATH) => {
            let req: SignedReadRequest<Value> = serde_json::from_slice(body).unwrap();
            let signed = authority::sign_service_response(
                VIEW_JSON_PATH,
                authority::request_digest(VIEW_JSON_PATH, &req).unwrap(),
                view_response.clone(),
                service_key,
            )
            .unwrap();
            (200, serde_json::to_vec(&signed).unwrap())
        }
        (3, SUBMIT_PATH) => {
            let req: SubmitIntentRequest<WorldServicePayloadV1> =
                serde_json::from_slice(body).unwrap();
            let WorldServicePayloadV1::Scheduler(ref signed_sched) = req.signed_payload else {
                panic!("expected scheduler outcome");
            };
            assert_eq!(signed_sched.request.captured_base_binding.base_tick, 4);
            let SchedulerOperationV1::TaskProviderFailure { ref reason, .. } =
                signed_sched.request.operation
            else {
                panic!("expected TaskProviderFailure");
            };
            assert_eq!(reason, "executor_aborted");
            let reply = IntentResponse::<Value> {
                gameplay_submit_tick: None,
                terminal_recovery_authority: None,
                contract_version: 1,
                formal_profile: None,
                execution_evidence_scope: None,
                correlation: req.correlation.clone(),
                outcome: IntentOutcome::Committed {
                    commit,
                    receipt: json!({"failed": true}),
                },
            };
            let signed = authority::sign_service_response(
                SUBMIT_PATH,
                authority::request_digest(SUBMIT_PATH, &req).unwrap(),
                reply,
                service_key,
            )
            .unwrap();
            (200, serde_json::to_vec(&signed).unwrap())
        }
        other => panic!("unexpected step/path: {other:?}"),
    }
}

#[cfg(any(unix, windows))]
fn fallback_409_view_fixture(
    delegated_control: &GameTaskControlV1,
) -> ReadWorldViewResponse<Value> {
    let (mut sample_req, mut view_response) = crate::verified_task_view::tests::fixture("agent:a");
    sample_req.min_commit = None;
    let manifest_hash = format!("blake3:{}", "2".repeat(64));
    let finality_ref =
        authority::request_digest("finality", &(0_u64, "pending", Option::<String>::None)).unwrap();
    view_response.version.commit.binding.governing_manifest_ref = manifest_hash.clone();
    view_response.version.commit.binding.finality_ref = finality_ref.clone();
    view_response
        .continuation
        .commit
        .binding
        .governing_manifest_ref = manifest_hash.clone();
    view_response.continuation.commit.binding.finality_ref = finality_ref;
    view_response.view["game_task_control"] = serde_json::to_value(delegated_control).unwrap();
    view_response.view["runtime_binding"] = json!({
        "world_id": "world",
        "branch_id": "main",
        "finality_epoch": 0,
        "finality_block_hash": null,
        "finality_status": "pending",
        "base_tick": 4,
        "base_world_hash": format!("blake3:{}", "1".repeat(64)),
        "reorg_epoch": 0,
        "runtime_manifest_hash": manifest_hash,
    });
    crate::VerifiedTaskWorldView::new(view_response.clone(), &sample_req).unwrap();
    view_response
}

#[test]
#[cfg(any(unix, windows))]
fn unexpired_outcome_falls_back_to_committed_prefix_and_public_view_on_context_read_409() {
    use std::io::Write;
    use std::net::TcpListener;
    let (mut client, root, payload) = fixture();
    let mut delegated_control = control();
    delegated_control.owner_public_key =
        authority::sign_read_request("key", (), &hex::encode([8; 32]))
            .unwrap()
            .subject_public_key;
    let WorldServicePayloadV1::Scheduler(prefix_signed) = payload else {
        unreachable!()
    };
    let mut delegated_context = context();
    delegated_context.fence = GameTaskFenceV1::from_control(&delegated_control);
    let delegated_payload = WorldServicePayloadV1::Scheduler(
        authority::sign_read_request(
            "scheduler",
            SchedulerIntentV1 {
                operation: SchedulerOperationV1::TaskProviderPrefix {
                    context: delegated_context,
                },
                ..prefix_signed.request
            },
            &client.key_hex,
        )
        .unwrap(),
    );
    let prefix = client
        .cache_intent(ClientStateKind::Prefix, "ctx", delegated_payload)
        .unwrap();
    let expected_prefix_correlation = prefix.correlation;
    let view_response = fallback_409_view_fixture(&delegated_control);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let service_key = hex::encode([9; 32]);
    let server = std::thread::spawn(move || {
        for step in 0..4 {
            let (mut stream, _) = listener.accept().unwrap();
            let (path, body) = read_http_test_request(&mut stream);
            let (status, reply_bytes) = fallback_409_step_reply(
                step,
                &path,
                &body,
                &expected_prefix_correlation,
                &view_response,
                &service_key,
            );
            write!(
                stream,
                "HTTP/1.1 {status} Result\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reply_bytes.len()
            )
            .unwrap();
            stream.write_all(&reply_bytes).unwrap();
        }
    });
    let mut cfg = crate::tests::config(endpoint);
    cfg.max_response_bytes = 16 * 1024;
    client.remote = crate::WorldServiceTaskClient::new(cfg).unwrap();
    let result = client.outcome("ctx", "executor_aborted").unwrap();
    assert!(matches!(result.outcome, IntentOutcome::Committed { .. }));
    assert!(
        client
            .cached_intent(ClientStateKind::Outcome, "ctx")
            .unwrap()
            .is_some()
    );
    server.join().unwrap();
    drop(client);
    std::fs::remove_dir_all(root).unwrap();
}
