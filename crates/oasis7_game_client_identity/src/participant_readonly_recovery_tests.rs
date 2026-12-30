use super::*;

fn read_http_json_request(socket: &mut std::net::TcpStream) -> (String, Value) {
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut bytes = Vec::new();
    loop {
        let mut chunk = [0u8; 2048];
        let n = socket.read(&mut chunk).unwrap();
        assert!(n > 0);
        bytes.extend_from_slice(&chunk[..n]);
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
            let length: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .map(|s| s.trim().parse().unwrap())
                .unwrap_or(0);
            if bytes.len() >= end + 4 + length {
                let path = head
                    .lines()
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .to_string();
                let body = if length == 0 {
                    Value::Null
                } else {
                    parse_request::<Value>(&bytes[end + 4..end + 4 + length]).unwrap()
                };
                return (path, body);
            }
        }
    }
}

fn committed_participant_outcome(
    world: &WorldIdentity,
    r: &GameParticipantRegisterV1,
    agent_id: &str,
    binding_id: &str,
    position: u64,
    registered_tick: u64,
) -> IntentOutcome<Value> {
    IntentOutcome::Committed {
        commit: Box::new(CommitRef {
            world: world.clone(),
            binding: ExecutionBinding {
                provider_world_id: "world".into(),
                branch_id: "main".into(),
                finality_ref: "test".into(),
                reorg_generation: 0,
                governing_manifest_ref: "test".into(),
                authority_generation: 1,
                permission_generation: 1,
            },
            position,
            execution_block_hash: format!("test-block-{position}"),
            state_root_ref: format!("test-root-{position}"),
        }),
        receipt: serde_json::to_value(GameParticipantReceiptV1 {
            api_rev: 1,
            imported: false,
            identity_namespace: r.identity_namespace.clone(),
            account_id: r.account_id.clone(),
            world_id: r.world_id.clone(),
            genesis_digest: r.genesis_digest.clone(),
            agent_id: agent_id.into(),
            owner_public_key: r.owner_public_key.clone(),
            owner_binding: binding_id.into(),
            owner_generation: DecimalU64(1),
            client_operation_id: r.client_operation_id.clone(),
            business_digest:
                oasis7_client_api::world_service_correlation::participant_business_digest(r)
                    .unwrap(),
            registered_tick: DecimalU64(registered_tick),
        })
        .unwrap(),
    }
}

fn sign_test_admission(
    world: &WorldIdentity,
    owner: &SignedReadRequest<GameParticipantRegisterV1>,
    valid_from_tick: u64,
    valid_until_tick: u64,
) -> SignedReadRequest<GameParticipantAdmissionV1> {
    ws::sign_read_request(
        GAME_PARTICIPANT_ADMISSION_DOMAIN,
        GameParticipantAdmissionV1 {
            api_rev: 1,
            business_digest:
                oasis7_client_api::world_service_correlation::participant_business_digest(
                    &owner.request,
                )
                .unwrap(),
            identity_namespace: owner.request.identity_namespace.clone(),
            account_id: owner.request.account_id.clone(),
            world_id: world.world_id.clone(),
            genesis_digest: world.genesis_digest.clone(),
            owner_public_key: owner.subject_public_key.clone(),
            branch_id: "main".into(),
            reorg_epoch: DecimalU64(0),
            policy_generation: DecimalU64(1),
            valid_from_tick: DecimalU64(valid_from_tick),
            valid_until_tick: DecimalU64(valid_until_tick),
        },
        &hex::encode([78; 32]),
    )
    .unwrap()
}

fn signed_world_reply(
    service_path: &str,
    body: &Value,
    correlation: RequestCorrelation,
    outcome: IntentOutcome<Value>,
) -> Value {
    let response: IntentResponse<Value> = IntentResponse {
        gameplay_submit_tick: None,
        terminal_recovery_authority: None,
        contract_version: 1,
        formal_profile: None,
        execution_evidence_scope: None,
        correlation,
        outcome,
    };
    let signed = ws::sign_service_response(
        service_path,
        ws::request_digest(service_path, body).unwrap(),
        response,
        &hex::encode([77; 32]),
    )
    .unwrap();
    json!({"api_version":2,"ok":true,"world_response":signed})
}

#[test]
fn received_participant_polls_stay_readonly_across_delayed_commit_and_429_without_reauthorizing_or_resubmitting()
 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_root, c) = config(format!("http://{}", listener.local_addr().unwrap()));
    seed_empty_participant_vaults(&c);
    let client = ParticipantClient::new(c.clone(), PASSWORD).unwrap();
    let op = URL_SAFE_NO_PAD.encode([42u8; 32]);
    let login_op = URL_SAFE_NO_PAD.encode([43u8; 32]);
    client
        .identity
        .store
        .put_original(
            &client.identity.scope,
            &login_op,
            "login-session",
            &IdentitySession {
                account_id: "account-b1".into(),
                cookie: format!("__Host-oasis7_sid={}", URL_SAFE_NO_PAD.encode([12; 32])),
            },
        )
        .unwrap();
    let world = c.world.clone();
    let server = thread::spawn(move || {
        let mut original_owner: Option<SignedReadRequest<GameParticipantRegisterV1>> = None;
        let mut submitted_correlation: Option<RequestCorrelation> = None;
        let mut authorize_calls = 0usize;
        let mut submit_calls = 0usize;
        let mut lookup_calls = 0usize;
        let current_tick = 15u64;
        for _ in 0..18 {
            let (mut socket, _) = listener.accept().unwrap();
            let (path, body) = read_http_json_request(&mut socket);
            let (status, retry_after, reply) = if path.ends_with("/session") {
                (
                    200,
                    None,
                    json!({"api_version":2,"ok":true,"account":{"account_id":"account-b1"}}),
                )
            } else if path.ends_with("/capabilities") {
                (
                    200,
                    None,
                    json!({"api_version":2,"ok":true,"csrf_token":"c".repeat(64)}),
                )
            } else if path.ends_with("/participant/authorize") {
                authorize_calls += 1;
                let owner: SignedReadRequest<GameParticipantRegisterV1> =
                    serde_json::from_value(body).unwrap();
                ws::verify_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, &owner).unwrap();
                original_owner = Some(owner.clone());
                let admission = sign_test_admission(&world, &owner, 10, 70);
                (
                    200,
                    None,
                    json!({"api_version":2,"ok":true,"phase":"participant_authorized","new_registration_enabled":true,"admission":admission}),
                )
            } else if path.ends_with("/participant/submit") {
                submit_calls += 1;
                let request: SubmitIntentRequest<WorldServicePayloadV1> =
                    serde_json::from_value(body.clone()).unwrap();
                submitted_correlation = Some(request.correlation.clone());
                (
                    200,
                    None,
                    signed_world_reply(
                        SUBMIT_PATH,
                        &body,
                        request.correlation,
                        IntentOutcome::Received {
                            durability: AdmissionDurability::Volatile,
                        },
                    ),
                )
            } else if path.ends_with("/participant/lookup") {
                lookup_calls += 1;
                let lookup: AuthenticatedLookup = serde_json::from_value(body.clone()).unwrap();
                let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
                    world.clone(),
                    &lookup.original,
                )
                .unwrap();
                let WorldServicePayloadV1::GameParticipantRegister { owner, admission } =
                    &lookup.original
                else {
                    panic!("unexpected lookup payload");
                };
                assert_eq!(Some(owner), original_owner.as_ref());
                assert!(
                    admission.request.valid_from_tick.0 <= current_tick
                        && current_tick <= admission.request.valid_until_tick.0
                );
                if lookup_calls == 3 {
                    (
                        429,
                        Some(7u64),
                        json!({"api_version":2,"ok":false,"error_code":"rate_limited"}),
                    )
                } else {
                    let outcome: IntentOutcome<Value> = if lookup_calls <= 2 {
                        IntentOutcome::Unknown
                    } else {
                        assert_eq!(submitted_correlation.as_ref(), Some(&correlation));
                        committed_participant_outcome(
                            &world,
                            &owner.request,
                            "agent-b1",
                            "binding-b1",
                            5,
                            12,
                        )
                    };
                    (
                        200,
                        None,
                        signed_world_reply(LOOKUP_PATH, &body, correlation, outcome),
                    )
                }
            } else {
                panic!("unexpected path: {path}");
            };
            let encoded = serde_json::to_vec(&reply).unwrap();
            let reason = if status == 200 {
                "OK"
            } else {
                "Too Many Requests"
            };
            let retry_header = retry_after
                .map(|secs| format!("Retry-After: {secs}\r\n"))
                .unwrap_or_default();
            write!(
                socket,
                "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\n{retry_header}Connection: close\r\n\r\n",
                encoded.len()
            )
            .unwrap();
            socket.write_all(&encoded).unwrap();
        }
        assert_eq!(authorize_calls, 1, "must never re-authorize after Received");
        assert_eq!(submit_calls, 1, "must never re-submit after Received");
        assert_eq!(lookup_calls, 4);
    });

    let first = client.register_detailed(&op, &login_op).unwrap();
    assert_eq!(first.state, "pending");
    assert_eq!(first.next_action, "query_original");
    assert_eq!(first.agent_id, None);

    let second = client.register_detailed(&op, &login_op).unwrap();
    assert_eq!(second.state, "pending");
    assert_eq!(second.next_action, "query_original");

    let err = client.register_detailed(&op, &login_op).unwrap_err();
    let stop = participant_error_stop(err, "participant", &op, "query_original_participant");
    assert_eq!(
        stop,
        json!({
            "stage": "participant",
            "operation_id": op,
            "state": "unknown",
            "blocker": "participant_rate_limited",
            "next_action": "query_original_participant",
            "retry_after_secs": 7
        })
    );

    drop(client);
    let reopened = ParticipantClient::new(c, PASSWORD).unwrap();
    let settled = reopened.register_detailed(&op, &login_op).unwrap();
    assert_eq!(settled.state, "pending");
    assert_eq!(settled.agent_id.as_deref(), Some("agent-b1"));
    assert_eq!(settled.next_action, "verify_canonical_owner_view");

    let cached = reopened.query_original_detailed(&op, &login_op).unwrap();
    assert_eq!(cached, settled);

    server.join().unwrap();
}

#[test]
fn expired_volatile_received_renews_admission_for_same_business_original_without_livelock() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_root, c) = config(format!("http://{}", listener.local_addr().unwrap()));
    seed_empty_participant_vaults(&c);
    let client = ParticipantClient::new(c.clone(), PASSWORD).unwrap();
    let op = URL_SAFE_NO_PAD.encode([51u8; 32]);
    let login_op = URL_SAFE_NO_PAD.encode([52u8; 32]);
    client
        .identity
        .store
        .put_original(
            &client.identity.scope,
            &login_op,
            "login-session",
            &IdentitySession {
                account_id: "account-volatile-exp".into(),
                cookie: format!("__Host-oasis7_sid={}", URL_SAFE_NO_PAD.encode([15; 32])),
            },
        )
        .unwrap();
    let world = c.world.clone();
    let server = thread::spawn(move || {
        let mut original_owner: Option<SignedReadRequest<GameParticipantRegisterV1>> = None;
        let mut authorize_calls = 0usize;
        let mut submit_calls = 0usize;
        let mut lookup_calls = 0usize;
        for _ in 0..21 {
            let (mut socket, _) = listener.accept().unwrap();
            let (path, body) = read_http_json_request(&mut socket);
            let reply = if path.ends_with("/session") {
                json!({"api_version":2,"ok":true,"account":{"account_id":"account-volatile-exp"}})
            } else if path.ends_with("/capabilities") {
                json!({"api_version":2,"ok":true,"csrf_token":"e".repeat(64)})
            } else if path.ends_with("/participant/authorize") {
                authorize_calls += 1;
                let owner: SignedReadRequest<GameParticipantRegisterV1> =
                    serde_json::from_value(body).unwrap();
                ws::verify_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, &owner).unwrap();
                if let Some(prev) = &original_owner {
                    assert_eq!(
                        prev, &owner,
                        "must retain exact immutable business original"
                    );
                } else {
                    original_owner = Some(owner.clone());
                }
                let base_tick = if authorize_calls == 1 { 10u64 } else { 100u64 };
                let admission = sign_test_admission(&world, &owner, base_tick, base_tick + 30);
                json!({"api_version":2,"ok":true,"phase":"participant_authorized","new_registration_enabled":true,"admission":admission})
            } else if path.ends_with("/participant/lookup") {
                lookup_calls += 1;
                let lookup: AuthenticatedLookup = serde_json::from_value(body.clone()).unwrap();
                let correlation = oasis7_client_api::world_service_correlation::derive_correlation(
                    world.clone(),
                    &lookup.original,
                )
                .unwrap();
                let outcome: IntentOutcome<Value> = if lookup_calls == 2 {
                    IntentOutcome::Expired
                } else {
                    IntentOutcome::Unknown
                };
                signed_world_reply(LOOKUP_PATH, &body, correlation, outcome)
            } else if path.ends_with("/participant/submit") {
                submit_calls += 1;
                let request: SubmitIntentRequest<WorldServicePayloadV1> =
                    serde_json::from_value(body.clone()).unwrap();
                let WorldServicePayloadV1::GameParticipantRegister { owner, .. } =
                    &request.signed_payload
                else {
                    panic!("unexpected submit payload");
                };
                assert_eq!(Some(owner), original_owner.as_ref());
                let outcome: IntentOutcome<Value> = if submit_calls == 1 {
                    IntentOutcome::Received {
                        durability: AdmissionDurability::Volatile,
                    }
                } else {
                    committed_participant_outcome(
                        &world,
                        &owner.request,
                        "agent-recovered",
                        "binding-recovered",
                        9,
                        101,
                    )
                };
                signed_world_reply(SUBMIT_PATH, &body, request.correlation, outcome)
            } else {
                panic!("unexpected path: {path}");
            };
            let encoded = serde_json::to_vec(&reply).unwrap();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                encoded.len()
            )
            .unwrap();
            socket.write_all(&encoded).unwrap();
        }
        assert_eq!(authorize_calls, 2);
        assert_eq!(submit_calls, 2);
        assert_eq!(lookup_calls, 3);
    });

    let first = client.register_detailed(&op, &login_op).unwrap();
    assert_eq!(first.state, "pending");
    assert_eq!(first.next_action, "query_original");

    let after_expire = client.query_original_detailed(&op, &login_op).unwrap();
    assert_eq!(after_expire.state, "unknown");
    assert_eq!(after_expire.next_action, "query_original");

    let recovered = client.register_detailed(&op, &login_op).unwrap();
    assert_eq!(recovered.state, "pending");
    assert_eq!(recovered.agent_id.as_deref(), Some("agent-recovered"));
    assert_eq!(recovered.next_action, "verify_canonical_owner_view");

    server.join().unwrap();
}

fn run_expired_saved_admission_recovery_case(already_committed: bool) {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (_root, c) = config(format!("http://{}", listener.local_addr().unwrap()));
    seed_empty_participant_vaults(&c);
    let client = ParticipantClient::new(c.clone(), PASSWORD).unwrap();
    let seed = if already_committed { 61u8 } else { 71u8 };
    let op = URL_SAFE_NO_PAD.encode([seed; 32]);
    let login_op = URL_SAFE_NO_PAD.encode([seed + 1; 32]);
    client
        .identity
        .store
        .put_original(
            &client.identity.scope,
            &login_op,
            "login-session",
            &IdentitySession {
                account_id: "account-expired-proof".into(),
                cookie: format!("__Host-oasis7_sid={}", URL_SAFE_NO_PAD.encode([seed; 32])),
            },
        )
        .unwrap();
    let world = c.world.clone();
    let server_tick = Arc::new(AtomicU64::new(10));
    let server_tick_bg = Arc::clone(&server_tick);
    let expected_sockets = if already_committed { 18 } else { 21 };

    let server = thread::spawn(move || {
        let mut original_owner: Option<SignedReadRequest<GameParticipantRegisterV1>> = None;
        let mut authorize_calls = 0usize;
        let mut submit_calls = 0usize;
        let mut lookup_calls = 0usize;
        for _ in 0..expected_sockets {
            let (mut socket, _) = listener.accept().unwrap();
            let (path, body) = read_http_json_request(&mut socket);
            let tick = server_tick_bg.load(Ordering::SeqCst);
            let (status, reply) = if path.ends_with("/session") {
                (
                    200,
                    json!({"api_version":2,"ok":true,"account":{"account_id":"account-expired-proof"}}),
                )
            } else if path.ends_with("/capabilities") {
                (
                    200,
                    json!({"api_version":2,"ok":true,"csrf_token":"f".repeat(64)}),
                )
            } else if path.ends_with("/participant/authorize") {
                authorize_calls += 1;
                let owner: SignedReadRequest<GameParticipantRegisterV1> =
                    serde_json::from_value(body).unwrap();
                ws::verify_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, &owner).unwrap();
                if let Some(prev) = &original_owner {
                    assert_eq!(prev, &owner, "business original must stay immutable");
                } else {
                    original_owner = Some(owner.clone());
                }
                let admission = sign_test_admission(&world, &owner, tick, tick + 30);
                (
                    200,
                    json!({"api_version":2,"ok":true,"phase":"participant_authorized","new_registration_enabled":true,"admission":admission}),
                )
            } else if path.ends_with("/participant/lookup") {
                lookup_calls += 1;
                let lookup: AuthenticatedLookup = serde_json::from_value(body.clone()).unwrap();
                let WorldServicePayloadV1::GameParticipantRegister { owner, admission } =
                    &lookup.original
                else {
                    panic!("unexpected lookup payload");
                };
                assert_eq!(Some(owner), original_owner.as_ref());
                // Match actual WorldService `validate_admission` + `hosted_identity`
                // forwarding (`StoreError::OutcomeUnknown` -> HTTP 202 `operation_pending`).
                if admission.request.valid_from_tick.0 > tick
                    || admission.request.valid_until_tick.0 < tick
                {
                    (
                        202,
                        json!({"api_version":2,"ok":false,"error_code":"operation_pending"}),
                    )
                } else {
                    let correlation =
                        oasis7_client_api::world_service_correlation::derive_correlation(
                            world.clone(),
                            &lookup.original,
                        )
                        .unwrap();
                    let outcome: IntentOutcome<Value> = if already_committed && submit_calls >= 1 {
                        committed_participant_outcome(
                            &world,
                            &owner.request,
                            "agent-after-proof-expiry",
                            "binding-after-proof-expiry",
                            14,
                            25,
                        )
                    } else {
                        IntentOutcome::Unknown
                    };
                    (
                        200,
                        signed_world_reply(LOOKUP_PATH, &body, correlation, outcome),
                    )
                }
            } else if path.ends_with("/participant/submit") {
                submit_calls += 1;
                let request: SubmitIntentRequest<WorldServicePayloadV1> =
                    serde_json::from_value(body.clone()).unwrap();
                let WorldServicePayloadV1::GameParticipantRegister { owner, admission } =
                    &request.signed_payload
                else {
                    panic!("unexpected submit payload");
                };
                assert_eq!(Some(owner), original_owner.as_ref());
                assert!(
                    admission.request.valid_from_tick.0 <= tick
                        && tick <= admission.request.valid_until_tick.0
                );
                let outcome: IntentOutcome<Value> = if submit_calls == 1 {
                    IntentOutcome::Received {
                        durability: AdmissionDurability::Volatile,
                    }
                } else {
                    committed_participant_outcome(
                        &world,
                        &owner.request,
                        "agent-after-proof-expiry",
                        "binding-after-proof-expiry",
                        15,
                        101,
                    )
                };
                (
                    200,
                    signed_world_reply(SUBMIT_PATH, &body, request.correlation, outcome),
                )
            } else {
                panic!("unexpected path: {path}");
            };
            let encoded = serde_json::to_vec(&reply).unwrap();
            let reason = if status == 200 { "OK" } else { "Accepted" };
            write!(
                socket,
                "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                encoded.len()
            )
            .unwrap();
            socket.write_all(&encoded).unwrap();
        }
        assert_eq!(authorize_calls, 2);
        assert_eq!(lookup_calls, 3);
        assert_eq!(submit_calls, if already_committed { 1 } else { 2 });
    });

    // Initial attempt at tick 10 (valid_until_tick = 40) -> Received(Volatile).
    let first = client.register_detailed(&op, &login_op).unwrap();
    assert_eq!(first.state, "pending");
    assert_eq!(first.next_action, "query_original");

    // World advances past valid_until_tick (100 > 40); client reopens from disk.
    server_tick.store(100, Ordering::SeqCst);
    drop(client);
    let reopened = ParticipantClient::new(c, PASSWORD).unwrap();

    let recovered = if already_committed {
        // Read-only `query_original_detailed` refreshes expired read admission
        // and recovers the committed registration without re-submitting.
        reopened.query_original_detailed(&op, &login_op).unwrap()
    } else {
        // `register_detailed` refreshes expired read admission, confirms
        // eviction (`Unknown`), retires slot 0, and submits slot 1.
        reopened.register_detailed(&op, &login_op).unwrap()
    };
    assert_eq!(recovered.state, "pending");
    assert_eq!(
        recovered.agent_id.as_deref(),
        Some("agent-after-proof-expiry")
    );
    assert_eq!(recovered.next_action, "verify_canonical_owner_view");

    server.join().unwrap();
}

#[test]
fn expired_saved_admission_proof_refreshes_lookup_for_both_committed_and_evicted_registrations() {
    run_expired_saved_admission_recovery_case(true);
    run_expired_saved_admission_recovery_case(false);
}
