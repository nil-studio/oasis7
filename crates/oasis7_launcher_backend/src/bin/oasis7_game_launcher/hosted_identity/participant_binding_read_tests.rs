use super::super::super::store::IdentityStore;
use super::*;
const PATH: &str = "/participant/binding";

fn read_binding(service: &mut IdentityService, token: &str) -> Result<Value, StoreError> {
    service
        .participant_route("POST", PATH, Some(token), &json!({}), now_ms())
        .unwrap()
}

#[test]
fn session_is_required_and_the_browser_cannot_choose_the_lookup_subject() {
    let mut f = IdentityService::model_executor_test_fixture();
    let service = &mut f.service;
    assert!(matches!(read_binding(service, &f.token),
        Err(StoreError::Rejected(code)) if code == "participant_unavailable"));
    service.participant_entry = Some(entry("http://127.0.0.1:9".into()));
    for (method, token, body, error) in [
        ("POST", None, json!({}), "session_expired"),
        (
            "GET",
            Some(f.token.as_str()),
            json!({}),
            "method_not_allowed",
        ),
        (
            "POST",
            Some(f.token.as_str()),
            json!({"account_id":"a"}),
            "invalid_request",
        ),
        (
            "POST",
            Some(f.token.as_str()),
            json!({"world_id":"other"}),
            "invalid_request",
        ),
        ("POST", Some(f.token.as_str()), json!([]), "invalid_request"),
    ] {
        assert!(
            matches!(service.participant_route(method, PATH, token, &body, now_ms()).unwrap(),
            Err(StoreError::Rejected(code)) if code == error)
        );
    }
}

fn exchange(listener: &TcpListener, path: &str, respond: impl FnOnce(Value) -> Value) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(std::time::Instant::now() < deadline, "missing {path}");
                thread::sleep(Duration::from_millis(2));
            }
            Err(e) => panic!("could not accept {path}: {e}"),
        }
    };
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut bytes = Vec::new();
    let body = loop {
        let mut chunk = [0; 4096];
        let n = socket.read(&mut chunk).unwrap();
        assert!(n > 0);
        bytes.extend_from_slice(&chunk[..n]);
        assert!(bytes.len() < 65536);
        if let Some(start) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..start]);
            assert!(head.starts_with(&format!("POST {path} HTTP/")));
            let len: usize = head
                .to_ascii_lowercase()
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            if bytes.len() == start + 4 + len {
                break serde_json::from_slice(&bytes[start + 4..]).unwrap();
            }
        }
    };
    let body = serde_json::to_vec(&respond(body)).unwrap();
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .unwrap();
    socket.write_all(&body).unwrap();
}

fn upstream(
    service: &mut IdentityService,
    state: Value,
    alter: impl FnOnce(&mut Value) + Send + 'static,
    wrong_key: bool,
) -> thread::JoinHandle<()> {
    upstream_path(
        service,
        state,
        alter,
        wrong_key,
        PARTICIPANT_BINDING_PATH,
        false,
    )
}

fn upstream_path(
    service: &mut IdentityService,
    state: Value,
    alter: impl FnOnce(&mut Value) + Send + 'static,
    wrong_key: bool,
    path: &'static str,
    enabled: bool,
) -> thread::JoinHandle<()> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let configured = entry(format!("http://{}", listener.local_addr().unwrap()));
    let issuer = configured.issuer_public_key.clone();
    service.participant_entry = Some(configured);
    thread::spawn(move || {
        exchange(&listener, PARTICIPANT_POLICY_PATH, |value| {
            let req: SignedReadRequest<ParticipantPolicyRequestV1> =
                serde_json::from_value(value).unwrap();
            verify_read_request(PARTICIPANT_POLICY_PATH, &req).unwrap();
            assert_eq!(req.subject_public_key, issuer);
            let view = json!({"available":enabled,"world_id":"world","genesis_digest":"genesis","branch_id":"main","reorg_epoch":"3","logical_tick":"20",
                "policy":{"api_rev":1,"enabled":enabled,"registry_complete":true,"identity_namespace":owner(8,"op").request.identity_namespace,
                    "issuer_public_key":issuer,"world_id":"world","genesis_digest":"genesis","generation":9,"max_grant_ticks":30,"max_participants":100}});
            serde_json::to_value(
                sign_service_response(
                    PARTICIPANT_POLICY_PATH,
                    request_digest(PARTICIPANT_POLICY_PATH, &req).unwrap(),
                    view,
                    &hex::encode([90; 32]),
                )
                .unwrap(),
            )
            .unwrap()
        });
        exchange(&listener, path, |value| {
            let req: SignedReadRequest<ParticipantBindingRequestV1> =
                serde_json::from_value(value).unwrap();
            verify_read_request(path, &req).unwrap();
            assert_eq!(req.subject_public_key, issuer);
            let r = &req.request;
            r.validate().unwrap();
            assert_eq!(r.account_id, "a");
            assert_eq!(
                r.identity_namespace,
                owner(8, "op").request.identity_namespace
            );
            assert_eq!(r.policy_generation, DecimalU64(9));
            assert_eq!(r.reorg_epoch, DecimalU64(3));
            assert_eq!(r.valid_from_tick, DecimalU64(20));
            assert_eq!(r.valid_until_tick, DecimalU64(36));
            let digest = request_digest(path, &req).unwrap();
            let mut payload = json!({
                "schema_revision":1,"world":r.expected_world,"branch_id":"main","reorg_epoch":"3",
                "policy_generation":"9","logical_tick":"21","observation_nonce":r.observation_nonce,
                "state":state,"request_digest":digest
            });
            alter(&mut payload);
            let key = if wrong_key { 89 } else { 90 };
            serde_json::to_value(
                sign_service_response(path, digest, payload, &hex::encode([key; 32])).unwrap(),
            )
            .unwrap()
        });
    })
}

#[test]
fn a_bound_participant_wins_over_old_intents_while_closed_and_only_exposes_the_summary() {
    let mut f = IdentityService::model_executor_test_fixture();
    let server = configure(&mut f.service, |_| {});
    authorize(&mut f.service, &f.token, &owner(8, "op")).unwrap();
    server.join().unwrap();
    let state = json!({"status":"bound","agent_id":"agent-1",
        "owner_key_digest":participant_owner_key_digest(&owner(8,"op").subject_public_key).unwrap(),
        "owner_generation":"1","control_generation":"0"});
    let server = upstream(&mut f.service, state.clone(), |_| {}, false);
    let result = read_binding(&mut f.service, &f.token).unwrap();
    server.join().unwrap();
    assert_eq!(
        result,
        json!({"api_version":2,"ok":true,"phase":"participant_binding","account_id":"a",
        "world":{"world_id":"world","genesis_digest":"genesis"},
        "identity_namespace":owner(8,"op").request.identity_namespace,
        "state":state,"can_create_owner":false,"next_action":"verify_original_owner"})
    );
}

#[test]
fn an_empty_authoritative_view_never_grants_registration_even_after_restart() {
    let mut f = IdentityService::model_executor_test_fixture();
    for pending in [false, true] {
        if pending {
            let server = configure(&mut f.service, |_| {});
            authorize(&mut f.service, &f.token, &owner(8, "initial-op")).unwrap();
            server.join().unwrap();
            f.service.store = IdentityStore::open(
                &f.service.config.sqlite_path,
                f.service.config.namespace.clone(),
                f.service.config.rp.clone(),
            )
            .unwrap();
        }
        let server = upstream(&mut f.service, json!({"status":"unknown"}), |_| {}, false);
        let result = read_binding(&mut f.service, &f.token).unwrap();
        server.join().unwrap();
        assert_eq!(result["can_create_owner"], false);
        if pending {
            assert_eq!(
                result["state"],
                json!({"status":"pending","client_operation_id":"initial-op"})
            );
        } else {
            assert_eq!(result["state"], json!({"status":"unknown"}));
        }
    }
}

#[test]
fn a_policy_mismatch_stops_before_disclosing_the_account_to_the_node() {
    for field in ["world", "issuer", "namespace", "complete", "tick"] {
        let mut f = IdentityService::model_executor_test_fixture();
        let server = configure(&mut f.service, move |view| match field {
            "world" => view["genesis_digest"] = json!("other"),
            "issuer" => view["policy"]["issuer_public_key"] = json!("ff".repeat(32)),
            "namespace" => view["policy"]["identity_namespace"]["instance_epoch"] = json!("3"),
            "complete" => view["policy"]["registry_complete"] = json!(false),
            _ => view["logical_tick"] = json!(u64::MAX.to_string()),
        });
        assert!(matches!(read_binding(&mut f.service, &f.token),
            Err(StoreError::Rejected(code)) if code == "participant_unavailable"));
        server.join().unwrap();
    }
}

#[test]
fn drift_or_invalid_proof_does_not_fall_back_to_a_local_result() {
    for field in ["nonce", "world", "key", "tick", "digest", "extra"] {
        let mut f = IdentityService::model_executor_test_fixture();
        let server = upstream(
            &mut f.service,
            json!({"status":"unknown"}),
            move |reply| match field {
                "nonce" => reply["observation_nonce"] = json!("ab".repeat(32)),
                "world" => reply["world"]["genesis_digest"] = json!("other"),
                "tick" => reply["logical_tick"] = json!("37"),
                "digest" => reply["request_digest"] = json!("ff".repeat(32)),
                "extra" => reply["state"]["inventory"] = json!([]),
                _ => {}
            },
            field == "key",
        );
        assert!(matches!(
            read_binding(&mut f.service, &f.token),
            Err(StoreError::Rejected(_))
        ));
        server.join().unwrap();
    }
}

#[test]
fn session_revocation_while_awaiting_the_world_blocks_delivery() {
    let mut f = IdentityService::model_executor_test_fixture();
    let cfg = &f.service.config;
    let (path, ns, rp) = (
        cfg.sqlite_path.clone(),
        cfg.namespace.clone(),
        cfg.rp.clone(),
    );
    let server = upstream(
        &mut f.service,
        json!({"status":"unknown"}),
        move |_| {
            let mut db = IdentityStore::open(&path, ns, rp).unwrap();
            db.transaction(|tx| {
                let mut a = tx.get::<AccountRecord>("account:a")?.unwrap();
                a.value.security_epoch += 1;
                tx.replace(
                    "account:a",
                    a.row_version,
                    "account",
                    Some("a"),
                    None,
                    &a.value,
                )
            })
            .unwrap();
        },
        false,
    );
    assert!(matches!(read_binding(&mut f.service,&f.token),
        Err(StoreError::Rejected(code)) if code == "session_expired"));
    server.join().unwrap();
}

#[path = "participant_reservation_tests.rs"]
mod reservation_tests;
