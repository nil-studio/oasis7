use super::*;
use oasis7_agent_api::game::{DecimalU64, GameExecutorBindingV1, GameGoalReferenceV1};
use oasis7_client_storage::identity_store::IdentityStore;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::Arc,
    thread,
    time::Duration,
};

#[path = "executor_gateway_test_fixture.rs"]
mod fixture;
use fixture::*;

#[test]
fn current_delegate_b_can_only_lookup_a_verified_original_from_old_delegate_a_same_resource() {
    let (_root, identity, vault, mut current) = fixture("https://identity.invalid".into());
    current.task_revision = DecimalU64(5);
    current.executor_epoch = DecimalU64(3);
    let current_binding = current.executor_binding.as_mut().unwrap();
    current_binding.executor_epoch = DecimalU64(3);
    current_binding.delegation_generation = DecimalU64(4);
    let context = ExecutorGatewayContext::open(
        identity,
        "login".into(),
        vault,
        PASSWORD,
        current.clone(),
        service_key(),
        65536,
    )
    .unwrap();
    let old_private = hex::encode([96; 32]);
    let old_public = ws::sign_read_request("fixture", (), &old_private)
        .unwrap()
        .subject_public_key;
    assert_ne!(old_public, context.public_key());
    let mut old = current.clone();
    old.task_revision = DecimalU64(3);
    old.branch_id = "old-branch".into();
    old.executor_epoch = DecimalU64(1);
    let old_binding = old.executor_binding.as_mut().unwrap();
    old_binding.executor_epoch = DecimalU64(1);
    old_binding.delegation_generation = DecimalU64(1);
    old_binding.executor_public_key = old_public.clone();
    old_binding.executor_id = "old-executor-a".into();
    let original = historical_prefix(old.clone(), &old_private);
    let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
        context.world(),
        &original,
    )
    .unwrap();
    let lookup = AuthenticatedLookup {
        request: LookupIntentRequest {
            contract_version: 1,
            key: correlation.key.clone(),
        },
        original: original.clone(),
    };
    assert!(context.operation(LOOKUP_PATH, &lookup).is_ok());
    let submit = SubmitIntentRequest {
        contract_version: 1,
        correlation,
        deadline_unix_ms: None,
        signed_payload: original.clone(),
    };
    assert_err_contains(
        context.operation(SUBMIT_PATH, &submit),
        "executor intent subject mismatch",
    );
    let old_prepare = ws::sign_read_request(
        TASK_CONTEXT_PREPARE_PATH,
        TaskContextPrepareV1 {
            authority_mode: None,
            schema_revision: 1,
            fence: old.clone(),
            client_operation_id: "old-prepare".into(),
            client_nonce: "e".repeat(64),
        },
        &old_private,
    )
    .unwrap();
    assert_err_contains(
        context.operation(TASK_CONTEXT_PREPARE_PATH, &old_prepare),
        "executor request subject mismatch",
    );
    assert_err_contains(
        context.verify_payload_kind(
            &historical_prefix(old.clone(), &hex::encode([97; 32])),
            true,
        ),
        "original executor signer or delegation generation differs from original fence",
    );
    let mut invalid = original.clone();
    if let WorldServicePayloadV1::Scheduler(s) = &mut invalid {
        s.signature_hex = "0".repeat(128);
    }
    assert_err_contains(context.verify_payload_kind(&invalid, true), "signature");
    let mut wrong_generation = old.clone();
    wrong_generation
        .executor_binding
        .as_mut()
        .unwrap()
        .delegation_generation = DecimalU64(2);
    let mut bad = historical_prefix(wrong_generation, &old_private);
    if let WorldServicePayloadV1::Scheduler(s) = &mut bad {
        s.request.delegation_generation = 1;
        *s = ws::sign_read_request("scheduler", s.request.clone(), &old_private).unwrap();
    }
    assert_err_contains(
        context.verify_payload_kind(&bad, true),
        "original executor signer or delegation generation differs from original fence",
    );
    for field in ["task", "agent", "genesis", "owner_generation"] {
        let mut other = old.clone();
        match field {
            "task" => other.task_id = "different-task".into(),
            "agent" => other.agent_id = "different-agent".into(),
            "genesis" => other.genesis_digest = "different-genesis".into(),
            _ => other.owner_generation.0 += 1,
        };
        assert_err_contains(
            context.verify_payload_kind(&historical_prefix(other, &old_private), true),
            if field == "agent" {
                "executor gateway denies owner and unscoped intents"
            } else {
                "historical executor original belongs to another resource"
            },
        );
    }
    let owner_private = hex::encode([91; 32]);
    let mut owner = old;
    owner.executor_binding.as_mut().unwrap().executor_public_key = owner.owner_public_key.clone();
    assert_err_contains(
        context.verify_payload_kind(&historical_prefix(owner, &owner_private), true),
        "original executor signer or delegation generation differs from original fence",
    );
}
#[test]
fn only_fixed_read_drift_categories_cross_gateway_transport() {
    for (path, code) in [
        (TASK_RECIPE_QUOTE_PATH, TASK_QUOTE_BASE_DRIFT),
        (TASK_FACTORY_QUOTE_PATH, TASK_QUOTE_DELIVERY_DRIFT),
        (TASK_CONTEXT_READ_PATH, TASK_CONTEXT_READ_DELIVERY_DRIFT),
    ] {
        let error = json!({"status":409,"code":code});
        assert_eq!(fixed_read_drift(path, &error), Some(code));
        assert_eq!(fixed_read_drift(SUBMIT_PATH, &error), None);
        let mut private = error.clone();
        private["private_body"] = json!("never surface");
        assert_eq!(fixed_read_drift(path, &private), None);
        let mut wrong_status = error;
        wrong_status["status"] = json!(403);
        assert_eq!(fixed_read_drift(path, &wrong_status), None);
    }
    assert_eq!(
        fixed_read_drift(
            TASK_CONTEXT_READ_PATH,
            &json!({"status":409,"code":TASK_QUOTE_BASE_DRIFT})
        ),
        None
    );
    assert_eq!(
        fixed_read_drift(
            TASK_FACTORY_QUOTE_PATH,
            &json!({"status":409,"code":"untrusted response text"})
        ),
        None
    );
}
#[test]
fn native_client_uses_real_gateway_without_exposing_seed_and_rejects_wrong_domain_reply() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (root, identity, vault, fence) =
        fixture(format!("http://{}", listener.local_addr().unwrap()));
    let client = crate::device_client::Client::from_authenticated_config(
        crate::device_client::ExecutorDeviceConfig {
            authority_mode: None,
            identity,
            login_operation: "login".into(),
            executor_vault_directory: vault,
            service_public_key: service_key(),
            fence: fence.clone(),
            state_directory: root.0.join("operation-state"),
        },
        PASSWORD,
    )
    .unwrap();
    assert!(client.key_hex.is_empty());
    assert!(client.remote.config().read_private_key_hex.is_empty());
    let expected_fence = fence.clone();
    let server = thread::spawn(move || {
        let mut original = None;
        let mut nonces = std::collections::BTreeSet::new();
        let mut calls = 0;
        for _ in 0..4 {
            let (mut socket, _) = listener.accept().unwrap();
            let (path, body) = read_http(&mut socket);
            let reply = if path.ends_with("/session") {
                json!({"api_version":2,"ok":true,"account":{"account_id":"account"}})
            } else if path.ends_with("/capabilities") {
                json!({"api_version":2,"ok":true,"csrf_token":"c".repeat(64)})
            } else {
                assert!(path.ends_with("/entry-executor/control"));
                let outer: EntryExecutorControlRequestV1 = serde_json::from_value(body).unwrap();
                assert_eq!(outer.access.fence, expected_fence);
                ws::verify_read_request(VIEW_JSON_PATH, &outer.access.read).unwrap();
                assert!(nonces.insert(outer.access.read.request.observation_nonce.unwrap()));
                let EntryExecutorOperationV1::Describe(inner) = outer.operation else {
                    panic!("unexpected gateway operation")
                };
                ws::verify_read_request(DESCRIBE_PATH, &inner).unwrap();
                if let Some(expected) = &original {
                    assert_eq!(expected, &inner);
                } else {
                    original = Some(inner.clone());
                }
                calls += 1;
                let signed = ws::sign_service_response(
                    if calls == 1 {
                        DESCRIBE_PATH
                    } else {
                        LOOKUP_PATH
                    },
                    ws::request_digest(DESCRIBE_PATH, &inner).unwrap(),
                    DescribeWorldResponse {
                        formal_profile: None,
                        execution_evidence_scope: None,
                        contract_version: 1,
                        world: WorldIdentity {
                            world_id: "world".into(),
                            genesis_digest: "genesis".into(),
                        },
                        binding: ExecutionBinding {
                            provider_world_id: "world".into(),
                            branch_id: "main".into(),
                            finality_ref: "fixture".into(),
                            reorg_generation: 0,
                            governing_manifest_ref: "manifest".into(),
                            authority_generation: 1,
                            permission_generation: 1,
                        },
                        capabilities: Vec::new(),
                        availability: WorldAvailability {
                            readable: true,
                            writable: true,
                            recovering: false,
                            reason: None,
                            retry_after_ms: None,
                        },
                        current_view: None,
                    },
                    &hex::encode([91; 32]),
                )
                .unwrap();
                json!({"api_version":2,"ok":true,"world_response":signed})
            };
            let bytes = serde_json::to_vec(&reply).unwrap();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            socket.write_all(&bytes).unwrap();
        }
        assert_eq!(calls, 2);
    });
    let first = client.remote.describe().unwrap();
    assert_eq!(first.world, client.world);
    assert!(matches!(client.remote.describe(), Err(Error::Assurance(_))));
    server.join().unwrap();
}
#[test]
fn vault_is_resource_bound_and_owner_routes_and_other_task_fences_fail_before_network() {
    let (_root, identity, vault, fence) = fixture("https://identity.invalid".into());
    let context = ExecutorGatewayContext::open(
        identity.clone(),
        "login".into(),
        vault.clone(),
        PASSWORD,
        fence.clone(),
        service_key(),
        65536,
    )
    .unwrap();
    assert_err_contains(
        context.sign_read("game_goal_publish", json!({})),
        "executor gateway cannot sign this operation",
    );
    assert_err_contains(
        context.operation("/v1/world/private-goal/prepare", &json!({})),
        "executor gateway route not allowed",
    );
    let mut other = fence.clone();
    other.agent_id = "delegated-b".into();
    other.task_id = "task-b".into();
    let proof = ws::sign_read_request(
        TASK_CONTEXT_PREPARE_PATH,
        TaskContextPrepareV1 {
            authority_mode: None,
            schema_revision: 1,
            fence: other.clone(),
            client_operation_id: "prepare".into(),
            client_nonce: "a".repeat(64),
        },
        &context.private_key(),
    )
    .unwrap();
    assert_err_contains(
        context.operation(TASK_CONTEXT_PREPARE_PATH, &proof),
        "executor operation belongs to another task fence",
    );
    assert_err_contains(
        ExecutorGatewayContext::open(
            identity,
            "login".into(),
            vault,
            PASSWORD,
            other,
            service_key(),
            65536,
        ),
        "executor vault belongs to another task resource",
    );
    let mut exposed = transport_config(&context);
    exposed.read_private_key_hex = "01".repeat(32);
    assert_err_contains(
        crate::WorldServiceTransport::new_authenticated(exposed, Arc::new(context)),
        "executor transport differs from pinned resource or exposes a raw read key",
    );
}

#[test]
fn authenticated_device_retains_exact_private_original_after_restart_and_rejects_new_cache_directory()
 {
    let (root, identity, vault, fence) = fixture("https://identity.invalid".into());
    let config = || crate::device_client::ExecutorDeviceConfig {
        authority_mode: None,
        identity: identity.clone(),
        login_operation: "login".into(),
        executor_vault_directory: vault.clone(),
        service_public_key: service_key(),
        fence: fence.clone(),
        state_directory: root.0.join("operation-state"),
    };
    let legacy_json = json!({
        "identity":identity,"login_operation":"login","executor_vault_directory":vault,
        "service_public_key":service_key(),"fence":fence,"state_directory":root.0.join("operation-state")
    });
    let legacy: crate::device_client::ExecutorDeviceConfig =
        serde_json::from_value(legacy_json.clone()).unwrap();
    assert!(legacy.authority_mode.is_none());
    let mut explicit = legacy_json;
    explicit["authority_mode"] = json!("native_executor_v1");
    let explicit_config: crate::device_client::ExecutorDeviceConfig =
        serde_json::from_value(explicit.clone()).unwrap();
    assert_eq!(
        explicit_config.authority_mode,
        Some(oasis7_agent_api::game::TaskContextAuthorityModeV1::NativeExecutorV1)
    );
    explicit["authority_mode"] = json!("fallback");
    assert_err_contains(
        serde_json::from_value::<crate::device_client::ExecutorDeviceConfig>(explicit),
        "unknown variant",
    );
    let client =
        crate::device_client::Client::from_authenticated_config(config(), PASSWORD).unwrap();
    assert!(client.key_hex.is_empty());
    assert_err_contains(
        client.sign("game_goal_publish", json!({})),
        "executor request scope or signing domain rejected",
    );
    let proof = client
        .sign(
            TASK_CONTEXT_PREPARE_PATH,
            TaskContextPrepareV1 {
                authority_mode: None,
                schema_revision: 1,
                fence: fence.clone(),
                client_operation_id: "original-prepare".into(),
                client_nonce: "b".repeat(64),
            },
        )
        .unwrap();
    use crate::operation_store::{ClientStateKind, ClientStateV1};
    client
        .state
        .put_client_state(
            ClientStateKind::Prepare,
            "original-prepare",
            &ClientStateV1::ContextPrepare(Box::new(proof.clone())),
        )
        .unwrap();
    let before = serde_json::to_value(&proof).unwrap();
    assert!(before["request"].get("authority_mode").is_none());
    let original_bytes = serde_json::to_vec(&proof).unwrap();
    let original_cbor = serde_cbor::to_vec(&proof).unwrap();
    let original_digest = ws::request_digest(TASK_CONTEXT_PREPARE_PATH, &proof).unwrap();
    drop(client);
    let restarted =
        crate::device_client::Client::from_authenticated_config(config(), PASSWORD).unwrap();
    let recovered = restarted.original_prepare("original-prepare").unwrap();
    assert_eq!(before, serde_json::to_value(&recovered).unwrap());
    assert_eq!(original_bytes, serde_json::to_vec(&recovered).unwrap());
    assert_eq!(original_cbor, serde_cbor::to_vec(&recovered).unwrap());
    assert_eq!(
        original_digest,
        ws::request_digest(TASK_CONTEXT_PREPARE_PATH, &recovered).unwrap()
    );
    let mut native = config();
    native.authority_mode =
        Some(oasis7_agent_api::game::TaskContextAuthorityModeV1::NativeExecutorV1);
    let native = crate::device_client::Client::from_authenticated_config(native, PASSWORD).unwrap();
    assert_err_contains(
        native.original_prepare("original-prepare"),
        "cached preparation scope mismatch",
    );
    let mut native_request = recovered.request.clone();
    native_request.authority_mode =
        Some(oasis7_agent_api::game::TaskContextAuthorityModeV1::NativeExecutorV1);
    native_request.schema_revision = 2;
    native_request.client_operation_id = "native-prepare".into();
    let native_proof = native
        .sign(TASK_CONTEXT_PREPARE_PATH, native_request)
        .unwrap();
    verify_prepare(&native_proof).unwrap();
    native
        .state
        .put_client_state(
            ClientStateKind::Prepare,
            "native-prepare",
            &ClientStateV1::ContextPrepare(Box::new(native_proof.clone())),
        )
        .unwrap();
    assert_eq!(
        serde_cbor::to_vec(&native.original_prepare("native-prepare").unwrap()).unwrap(),
        serde_cbor::to_vec(&native_proof).unwrap()
    );
    assert_err_contains(
        restarted.original_prepare("native-prepare"),
        "cached preparation scope mismatch",
    );
    assert_eq!(
        before,
        serde_json::to_value(restarted.original_prepare("original-prepare").unwrap()).unwrap()
    );
    drop(native);
    let mut moved = config();
    moved.state_directory = root.0.join("other-operation-state");
    assert_err_contains(
        crate::device_client::Client::from_authenticated_config(moved, PASSWORD),
        "executor original operation state rejected",
    );
    drop(restarted);
    std::fs::remove_file(root.0.join("operation-state/.key-verifier-v1")).unwrap();
    assert_err_contains(
        crate::device_client::Client::from_authenticated_config(config(), PASSWORD),
        "executor original operation state rejected",
    );
    std::fs::remove_dir_all(root.0.join("operation-state")).unwrap();
    assert_err_contains(
        crate::device_client::Client::from_authenticated_config(config(), PASSWORD),
        "executor original operation state rejected",
    );
    assert!(!root.0.join("operation-state").exists());
    std::fs::create_dir(root.0.join("operation-state")).unwrap();
    std::fs::set_permissions(
        root.0.join("operation-state"),
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    assert_err_contains(
        crate::device_client::Client::from_authenticated_config(config(), PASSWORD),
        "executor original operation state rejected",
    );
    assert!(
        std::fs::read_dir(root.0.join("operation-state"))
            .unwrap()
            .next()
            .is_none()
    );
}

#[test]
fn private_gateway_verifies_original_typed_cbor_not_normalized_json_payload() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_root, identity, vault, fence) =
        fixture(format!("http://{}", listener.local_addr().unwrap()));
    let context = Arc::new(
        ExecutorGatewayContext::open(
            identity,
            "login".into(),
            vault,
            PASSWORD,
            fence.clone(),
            service_key(),
            65536,
        )
        .unwrap(),
    );
    let proof = context
        .sign_native_request(
            TASK_CONTEXT_PREPARE_PATH,
            TaskContextPrepareV1 {
                authority_mode: None,
                schema_revision: 1,
                fence,
                client_operation_id: "typed-prepare".into(),
                client_nonce: "c".repeat(64),
            },
        )
        .unwrap();
    let expected = serde_json::to_value(&proof).unwrap();
    let transport =
        crate::WorldServiceTransport::new_authenticated(transport_config(&context), context)
            .unwrap();
    let server = thread::spawn(move || {
        for _ in 0..3 {
            let (mut socket, _) = listener.accept().unwrap();
            let (path, body) = read_http(&mut socket);
            let reply = if path.ends_with("/session") {
                json!({"api_version":2,"ok":true,"account":{"account_id":"account"}})
            } else if path.ends_with("/capabilities") {
                json!({"api_version":2,"ok":true,"csrf_token":"c".repeat(64)})
            } else {
                let outer: EntryExecutorControlRequestV1 = serde_json::from_value(body).unwrap();
                let EntryExecutorOperationV1::PrepareContext(original) = outer.operation else {
                    panic!("wrong private route")
                };
                assert_eq!(serde_json::to_value(&original).unwrap(), expected);
                // Integer map keys have a different canonical CBOR preimage
                // from JSON object strings. The transport must retain R.
                let payload = std::collections::BTreeMap::from([(7u64, "typed".to_string())]);
                let signed = ws::sign_service_response(
                    TASK_CONTEXT_PREPARE_PATH,
                    ws::request_digest(TASK_CONTEXT_PREPARE_PATH, &original).unwrap(),
                    payload,
                    &hex::encode([91; 32]),
                )
                .unwrap();
                let normalized: SignedServiceResponse<Value> =
                    serde_json::from_value(serde_json::to_value(&signed).unwrap()).unwrap();
                assert_err_contains(
                    ws::verify_service_response(
                        TASK_CONTEXT_PREPARE_PATH,
                        &signed.request_digest,
                        &normalized,
                        &service_key(),
                    ),
                    "signature",
                );
                json!({"api_version":2,"ok":true,"world_response":signed})
            };
            let bytes = serde_json::to_vec(&reply).unwrap();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            socket.write_all(&bytes).unwrap();
        }
    });
    let response: SignedServiceResponse<std::collections::BTreeMap<u64, String>> = transport
        .private_signed_response(TASK_CONTEXT_PREPARE_PATH, &proof, 65536)
        .unwrap();
    assert_eq!(response.payload.get(&7).map(String::as_str), Some("typed"));
    server.join().unwrap();
}

#[test]
fn review_native_submit_never_posts_after_slow_auth_expires_tool_deadline() {
    use crate::request_deadline::test_clock::ManualClock;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Instant;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let (root, identity, vault, fence) =
        fixture(format!("http://{}", listener.local_addr().unwrap()));
    let private = hex::encode(
        ExecutorControlStore::open(&vault, PASSWORD)
            .unwrap()
            .executor_seed(),
    );
    let payload = historical_prefix(fence.clone(), &private);
    let request = SubmitIntentRequest {
        contract_version: 1,
        correlation: oasis7_client_api::world_service_correlation::derive_correlation(
            WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            &payload,
        )
        .unwrap(),
        deadline_unix_ms: None,
        signed_payload: payload,
    };
    let client = crate::device_client::Client::from_authenticated_config(
        crate::device_client::ExecutorDeviceConfig {
            authority_mode: None,
            identity,
            login_operation: "login".into(),
            executor_vault_directory: vault,
            service_public_key: service_key(),
            fence,
            state_directory: root.0.join("operation-state"),
        },
        PASSWORD,
    )
    .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let posts = Arc::new(AtomicUsize::new(0));
    let sessions = Arc::new(AtomicUsize::new(0));
    let lookups = Arc::new(AtomicUsize::new(0));
    let capabilities = Arc::new(AtomicUsize::new(0));
    let (done, count, auth) = (stop.clone(), posts.clone(), sessions.clone());
    let (queries, caps) = (lookups.clone(), capabilities.clone());
    // Keep the complete signed, durable Lookup/Submit path, but advance time
    // only once submit authentication arrives. CPU/fsync scheduling before
    // that phase must not accidentally test an earlier deadline rejection.
    let clock = ManualClock::new(Instant::now());
    let _clock_scope = clock.enter();
    let deadline = clock.now() + Duration::from_millis(500);
    let server_clock = clock.clone();
    let server = thread::spawn(move || {
        while !done.load(Ordering::SeqCst) {
            let (mut socket, _) = match listener.accept() {
                Ok(value) => value,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(1));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            socket.set_nonblocking(false).unwrap();
            let (path, body) = read_http(&mut socket);
            let reply = if path.ends_with("/session") {
                if auth.fetch_add(1, Ordering::SeqCst) == 0 {
                    server_clock.advance(Duration::from_millis(800));
                }
                json!({"api_version":2,"ok":true,"account":{"account_id":"account"}})
            } else if path.ends_with("/capabilities") {
                caps.fetch_add(1, Ordering::SeqCst);
                json!({"api_version":2,"ok":true,"csrf_token":"c".repeat(64)})
            } else {
                let outer: EntryExecutorControlRequestV1 = serde_json::from_value(body).unwrap();
                let (path, digest, correlation) = match outer.operation {
                    EntryExecutorOperationV1::Lookup(original) => {
                        queries.fetch_add(1, Ordering::SeqCst);
                        (
                            LOOKUP_PATH,
                            ws::request_digest(LOOKUP_PATH, &original).unwrap(),
                            oasis7_client_api::world_service_correlation::derive_correlation(
                                WorldIdentity {
                                    world_id: "world".into(),
                                    genesis_digest: "genesis".into(),
                                },
                                &original.original,
                            )
                            .unwrap(),
                        )
                    }
                    EntryExecutorOperationV1::Submit(original) => {
                        assert!(server_clock.now() >= deadline);
                        count.fetch_add(1, Ordering::SeqCst);
                        (
                            SUBMIT_PATH,
                            ws::request_digest(SUBMIT_PATH, &original).unwrap(),
                            original.correlation,
                        )
                    }
                    _ => panic!("unexpected operation"),
                };
                let response: IntentResponse<Value> = IntentResponse {
                    terminal_recovery_authority: None,
                    contract_version: 1,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    correlation,
                    outcome: IntentOutcome::Unknown,
                };
                json!({"api_version":2,"ok":true,"world_response":ws::sign_service_response(path,digest,response,&hex::encode([91;32])).unwrap()})
            };
            let bytes = serde_json::to_vec(&reply).unwrap();
            let _ = write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            );
            let _ = socket.write_all(&bytes);
        }
    });
    crate::fresh_submit_timing::take_output();
    let timing = crate::fresh_submit_timing::test_scope();
    crate::fresh_submit_timing::arm();
    let result = client.submit_new_and_poll_until(&request, deadline);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    assert_eq!(
        sessions.load(Ordering::SeqCst),
        1,
        "fixture did not reach submit auth phase: {result:?}"
    );
    assert_eq!(
        posts.load(Ordering::SeqCst),
        0,
        "new Submit POST started after auth crossed the tool deadline"
    );
    assert_eq!(lookups.load(Ordering::SeqCst), 0, "no late recovery lookup");
    assert_eq!(
        capabilities.load(Ordering::SeqCst),
        0,
        "no late capabilities request"
    );
    assert_err_any(
        result,
        &[
            "original result query window exhausted; retain original operation",
            "tool deadline elapsed; retain original operation",
        ],
    );
    drop(timing);
    let lines = crate::fresh_submit_timing::take_output();
    let record: Value = serde_json::from_str(&lines[0]).unwrap();
    let stages: Vec<_> = record["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["stage"].as_str().unwrap())
        .collect();
    assert_eq!(
        stages,
        [
            "gateway_prepare_begin",
            "gateway_original_ready",
            "session_http_send",
            "session_call_return"
        ]
    );
}

#[test]
fn trusted_first_gateway_send_posts_submit_before_any_recovery_lookup() {
    use crate::operation_store::ClientStateKind;
    use std::time::Instant;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (root, identity, vault, fence) =
        fixture(format!("http://{}", listener.local_addr().unwrap()));
    let client = crate::device_client::Client::from_authenticated_config(
        crate::device_client::ExecutorDeviceConfig {
            authority_mode: None,
            identity,
            login_operation: "login".into(),
            executor_vault_directory: vault,
            service_public_key: service_key(),
            fence: fence.clone(),
            state_directory: root.0.join("operation-state"),
        },
        PASSWORD,
    )
    .unwrap();
    let WorldServicePayloadV1::Scheduler(template) =
        historical_prefix(fence, &hex::encode([7; 32]))
    else {
        unreachable!()
    };
    let signed = client.sign("scheduler", template.request).unwrap();
    let original = client
        .cache_intent(
            ClientStateKind::Prefix,
            "first-gateway-send",
            WorldServicePayloadV1::Scheduler(signed),
        )
        .unwrap();
    let expected = original.clone();
    let server = thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut controls = 0;
        for _ in 0..3 {
            let mut socket = loop {
                assert!(Instant::now() < deadline, "missing bounded HTTP request");
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1))
                    }
                    Err(error) => panic!("accept failed: {error}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            let (path, body) = read_http(&mut socket);
            let reply = if path.ends_with("/session") {
                json!({"api_version":2,"ok":true,"account":{"account_id":"account"}})
            } else if path.ends_with("/capabilities") {
                json!({"api_version":2,"ok":true,"csrf_token":"c".repeat(64)})
            } else {
                let outer: EntryExecutorControlRequestV1 = serde_json::from_value(body).unwrap();
                let EntryExecutorOperationV1::Submit(submitted) = outer.operation else {
                    panic!("first native operation must be Submit, never Lookup")
                };
                assert_eq!(submitted, expected);
                controls += 1;
                let response: IntentResponse<Value> = IntentResponse {
                    terminal_recovery_authority: None,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    contract_version: 1,
                    correlation: expected.correlation.clone(),
                    outcome: IntentOutcome::Rejected {
                        reason: WorldServiceErrorKind::Conflict,
                    },
                };
                let signed = ws::sign_service_response(
                    SUBMIT_PATH,
                    ws::request_digest(SUBMIT_PATH, &submitted).unwrap(),
                    response,
                    &hex::encode([91; 32]),
                )
                .unwrap();
                json!({"api_version":2,"ok":true,"world_response":signed})
            };
            let bytes = serde_json::to_vec(&reply).unwrap();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            socket.write_all(&bytes).unwrap();
        }
        assert_eq!(controls, 1);
    });
    crate::fresh_submit_timing::take_output();
    let timing = crate::fresh_submit_timing::test_scope();
    crate::fresh_submit_timing::arm();
    let response = client
        .submit_new_and_poll_until(&original, Instant::now() + Duration::from_secs(3))
        .unwrap();
    assert_eq!(response.correlation, original.correlation);
    assert!(matches!(
        response.outcome,
        IntentOutcome::Rejected {
            reason: WorldServiceErrorKind::Conflict
        }
    ));
    server.join().unwrap();
    drop(timing);
    let lines = crate::fresh_submit_timing::take_output();
    let record: Value = serde_json::from_str(&lines[0]).unwrap();
    let stages: Vec<_> = record["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["stage"].as_str().unwrap())
        .collect();
    assert_eq!(
        stages,
        [
            "gateway_prepare_begin",
            "gateway_original_ready",
            "session_http_send",
            "session_call_return",
            "caps_http_send",
            "caps_call_return",
            "submit_http_send",
            "submit_call_return"
        ]
    );
}

#[test]
fn gateway_maps_429_to_cooldown_and_400_403_409_to_rejected() {
    let http_err = |status, code: &str, retry_after| IdentityHttpError::HttpStatus {
        status,
        error_code: code.into(),
        retry_after,
        message: format!("{code}; retain original operation"),
    };
    assert!(matches!(
        map_identity_gateway_error(http_err(429, "rate_limited", Some(Duration::from_secs(7)))),
        Error::Cooldown { status: 429, retry_after } if retry_after == Duration::from_secs(7)
    ));
    assert!(matches!(
        map_identity_gateway_error(http_err(429, "rate_limited", None)),
        Error::Cooldown { status: 429, retry_after } if retry_after == Duration::from_secs(DEFAULT_COOLDOWN_SECS)
    ));
    for (status, code) in [
        (400u16, "identity_outcome_unknown"),
        (403, "authentication_failed"),
        (409, "identity_conflict"),
    ] {
        assert!(matches!(
            map_identity_gateway_error(http_err(status, code, None)),
            Error::Rejected { status: s, message } if s == status && message == code
        ));
    }
    assert!(matches!(
        map_identity_gateway_error(http_err(502, "identity_outcome_unknown", None)),
        Error::Transport(_)
    ));
    assert!(matches!(
        map_identity_gateway_error(IdentityHttpError::Transport("timeout".into())),
        Error::Transport(_)
    ));

    // End-to-end loopback check: 429 Retry-After -> Cooldown, 409 -> Rejected.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_root, identity, vault, fence) =
        fixture(format!("http://{}", listener.local_addr().unwrap()));
    let context = ExecutorGatewayContext::open(
        identity,
        "login".into(),
        vault,
        PASSWORD,
        fence,
        service_key(),
        65536,
    )
    .unwrap();
    let describe = context
        .sign_read(
            DESCRIBE_PATH,
            DescribeWorldRequest {
                contract_version: 1,
                expected_world: context.world(),
                trust_config_ref: service_key(),
            },
        )
        .unwrap();
    let server = thread::spawn(move || {
        let mut posts = 0usize;
        for _ in 0..4 {
            let (mut socket, _) = listener.accept().unwrap();
            let (path, _body) = read_http(&mut socket);
            let (status, extra, reply) = if path.ends_with("/session") {
                (
                    "200 OK",
                    "",
                    json!({"api_version":2,"ok":true,"account":{"account_id":"account"}}),
                )
            } else if path.ends_with("/capabilities") {
                (
                    "200 OK",
                    "",
                    json!({"api_version":2,"ok":true,"csrf_token":"c".repeat(64)}),
                )
            } else {
                posts += 1;
                if posts == 1 {
                    (
                        "429 Too Many Requests",
                        "Retry-After: 5\r\n",
                        json!({"api_version":2,"ok":false,"error_code":"rate_limited"}),
                    )
                } else {
                    (
                        "409 Conflict",
                        "",
                        json!({"api_version":2,"ok":false,"error_code":"idempotency_conflict"}),
                    )
                }
            };
            let bytes = serde_json::to_vec(&reply).unwrap();
            write!(
                socket,
                "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            socket.write_all(&bytes).unwrap();
        }
    });
    assert!(matches!(
        context.response_bytes(DESCRIBE_PATH, &describe, 65536).unwrap_err(),
        Error::Cooldown { status: 429, retry_after } if retry_after == Duration::from_secs(5)
    ));
    assert!(matches!(
        context.response_bytes(DESCRIBE_PATH, &describe, 65536).unwrap_err(),
        Error::Rejected { status: 409, message } if message == "identity_conflict"
    ));
    server.join().unwrap();
}

#[test]
fn gateway_maps_allowlisted_upstream_error_codes_without_leaking_body() {
    let http_err = |status, code: &str| IdentityHttpError::HttpStatus {
        status,
        error_code: code.into(),
        retry_after: None,
        message: format!("{code}; retain original operation"),
    };
    for (status, code) in [
        (400u16, "upstream_invalid_request"),
        (403, "upstream_forbidden"),
        (409, "upstream_conflict"),
    ] {
        assert!(matches!(
            map_identity_gateway_error(http_err(status, code)),
            Error::Rejected { status: s, message } if s == status && message == code
        ));
    }
    assert!(matches!(
        map_identity_gateway_error(http_err(503, "upstream_unavailable")),
        Error::Transport(_)
    ));

    // End-to-end loopback check through identity_http allowlist -> executor_gateway.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_root, identity, vault, fence) =
        fixture(format!("http://{}", listener.local_addr().unwrap()));
    let context = ExecutorGatewayContext::open(
        identity,
        "login".into(),
        vault,
        PASSWORD,
        fence,
        service_key(),
        65536,
    )
    .unwrap();
    let describe = context
        .sign_read(
            DESCRIBE_PATH,
            DescribeWorldRequest {
                contract_version: 1,
                expected_world: context.world(),
                trust_config_ref: service_key(),
            },
        )
        .unwrap();
    let server = thread::spawn(move || {
        let mut posts = 0usize;
        for _ in 0..7 {
            let (mut socket, _) = listener.accept().unwrap();
            let (path, _body) = read_http(&mut socket);
            let (status, reply) = if path.ends_with("/session") {
                (
                    "200 OK",
                    json!({"api_version":2,"ok":true,"account":{"account_id":"account"}}),
                )
            } else if path.ends_with("/capabilities") {
                (
                    "200 OK",
                    json!({"api_version":2,"ok":true,"csrf_token":"c".repeat(64)}),
                )
            } else {
                posts += 1;
                match posts {
                    1 => (
                        "403 Forbidden",
                        json!({"api_version":2,"ok":false,"error_code":"upstream_forbidden","detail":"secret-upstream-body"}),
                    ),
                    2 => (
                        "400 Bad Request",
                        json!({"api_version":2,"ok":false,"error_code":"upstream_invalid_request","detail":"secret-upstream-body"}),
                    ),
                    _ => (
                        "503 Service Unavailable",
                        json!({"api_version":2,"ok":false,"error_code":"upstream_unavailable","detail":"secret-upstream-body"}),
                    ),
                }
            };
            let bytes = serde_json::to_vec(&reply).unwrap();
            write!(
                socket,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            socket.write_all(&bytes).unwrap();
        }
    });
    assert!(matches!(
        context.response_bytes(DESCRIBE_PATH, &describe, 65536).unwrap_err(),
        Error::Rejected { status: 403, message } if message == "upstream_forbidden"
    ));
    assert!(matches!(
        context.response_bytes(DESCRIBE_PATH, &describe, 65536).unwrap_err(),
        Error::Rejected { status: 400, message } if message == "upstream_invalid_request"
    ));
    assert!(matches!(
        context
            .response_bytes(DESCRIBE_PATH, &describe, 65536)
            .unwrap_err(),
        Error::Transport(_)
    ));
    server.join().unwrap();
}
