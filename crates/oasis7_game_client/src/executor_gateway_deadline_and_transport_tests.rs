#![allow(unused_imports, dead_code)]
use super::*;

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
                    gameplay_submit_tick: None,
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
                    gameplay_submit_tick: None,
                    terminal_recovery_authority: None,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    contract_version: 1,
                    correlation: expected.correlation.clone(),
                    outcome: IntentOutcome::Rejected {
                        reason: WorldServiceErrorKind::Conflict,
                        rejection_code: None,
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
            reason: WorldServiceErrorKind::Conflict,
            ..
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
