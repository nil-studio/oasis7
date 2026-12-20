use super::*;
use super::{config::Limits, preset::ProviderId, records::ConnectionState};
use std::sync::atomic::{AtomicBool, Ordering};

const SECRET: &str = "fixture-key-never-returned";
fn principal(account: &str, session: &str) -> Principal {
    Principal {
        account_id: account.into(),
        session_id: session.into(),
        auth_ref: format!("auth:{session}"),
    }
}
// Construct directly: production startup changes process-wide core-dump limits.
fn fixture() -> (HostedModelClient, Arc<AtomicBool>) {
    let current = Arc::new(AtomicBool::new(true));
    let authority = Arc::clone(&current);
    let manager = ConnectionManager::new(
        Arc::new(move |_: &Principal| authority.load(Ordering::SeqCst)),
        Arc::new(MonotonicClock::default()),
    );
    let config: Config = serde_json::from_value(management_config()).unwrap();
    config.validate().unwrap();
    (
        HostedModelClient {
            capabilities: config.into_capabilities().unwrap(),
            manager,
        },
        current,
    )
}
fn request(
    host: &HostedModelClient,
    p: &Principal,
    method: &str,
    suffix: &str,
    body: Value,
) -> IdentityReply {
    let reply = host.handle(p, method, &format!("{PREFIX}{suffix}"), body);
    assert!(
        !reply.body.to_string().contains(SECRET),
        "credential appeared in response"
    );
    assert!(reply.cookies.is_empty());
    reply
}
// Seed existing connection state without reopening the retired HTTP write path.
fn seed_connection(host: &HostedModelClient, p: &Principal) -> ConnectionSnapshot {
    host.manager.seed(p, "test", false).unwrap()
}
#[test]
fn disabled_model_receiver_does_not_advertise_a_credential_form() {
    let reply = disabled("not_configured");
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body["enabled"], false);
    assert_eq!(reply.body["authenticated"], false);
    assert_eq!(reply.body["executor_available"], false);
    assert_eq!(reply.body["presets"], json!([]));
    assert!(reply.body.get("trusted_executor").is_none());
}
#[test]
fn connection_ownership_is_opaque_across_account_and_session() {
    let (host, _) = fixture();
    let p = principal("a", "one");
    let c = snapshot(&seed_connection(&host, &p));
    let id = c["id"].as_str().unwrap();
    for other in [principal("b", "two"), principal("a", "two")] {
        // Check ownership before disclosing even a disabled operation.
        for (method, action) in [
            ("GET", ""),
            ("POST", "/probe"),
            ("POST", "/activate"),
            ("POST", "/stop"),
            ("DELETE", ""),
        ] {
            let reply = request(
                &host,
                &other,
                method,
                &format!("/model-connections/{id}{action}"),
                json!({}),
            );
            assert_eq!(reply.status, 404);
            assert_eq!(reply.body["error_code"], "not_found");
        }
    }
}
#[test]
fn executor_unavailable_and_stop_cas_replay_are_distinct_from_forget() {
    let (host, _) = fixture();
    let p = principal("a", "one");
    assert_eq!(host.capabilities["executor_available"], false);
    let c = snapshot(&seed_connection(&host, &p));
    let path = format!("/model-connections/{}", c["id"].as_str().unwrap());
    let v = c["version"].as_u64().unwrap();
    assert_eq!(
        request(
            &host,
            &p,
            "POST",
            &format!("{path}/activate"),
            json!({"expected_version":v,"consent":true})
        )
        .status,
        409
    );
    let stop = |version| json!({"expected_version":version,"operation_id":"stop-operation-one"});
    assert_eq!(
        request(&host, &p, "POST", &format!("{path}/stop"), stop(v + 1)).body["error_code"],
        "version_conflict"
    );
    let stopped = request(&host, &p, "POST", &format!("{path}/stop"), stop(v));
    assert_eq!(stopped.status, 200);
    let replay = request(&host, &p, "POST", &format!("{path}/stop"), stop(v));
    assert!(
        stopped.body == replay.body,
        "same operation must replay its existing projection"
    );
    assert_eq!(stopped.body["connection"]["run_state"], "stopped");
    assert_eq!(
        request(&host, &p, "DELETE", &path, json!({"expected_version":v})).body["error_code"],
        "version_conflict"
    );
    let version = stopped.body["connection"]["version"].as_u64().unwrap();
    let forgotten = request(
        &host,
        &p,
        "DELETE",
        &path,
        json!({"expected_version":version}),
    );
    assert_eq!(forgotten.status, 200);
    assert_eq!(forgotten.body["connection"]["state"], "revoked");
    assert_eq!(forgotten.body["connection"]["calls_spent"], 0);
}

#[test]
fn no_deployment_config_does_not_construct_a_key_receiver() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .args([
            "--ignored",
            "--exact",
            "hosted_model_client::tests::unconfigured_receiver_child",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "isolated default-off configuration failed"
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "child filter must execute its assertion"
    );
}
#[test]
#[ignore = "executed by no_deployment_config_does_not_construct_a_key_receiver in a clean environment"]
fn unconfigured_receiver_child() {
    assert!(Config::from_env().unwrap().is_none());
    let identity = Arc::new(Mutex::new(None));
    assert!(HostedModelClient::from_env(&identity).unwrap().is_none());
}

#[test]
fn capability_presets_use_the_web_provider_contract_without_acronym_splitting() {
    let (host, _) = fixture();
    let capabilities = host.capabilities;
    assert_eq!(capabilities["presets"][0]["provider_id"], "deepseek");
    assert_eq!(
        serde_json::to_value(ProviderId::OpenRouter).unwrap(),
        "openrouter"
    );
}

#[test]
fn management_pages_keep_65_records_and_bind_continuation_to_session_and_cut() {
    let (host, _) = fixture();
    let p = principal("owner", "session");
    for _ in 0..64 {
        let c = snapshot(&seed_connection(&host, &p));
        let reply = request(
            &host,
            &p,
            "DELETE",
            &format!("/model-connections/{}", c["id"].as_str().unwrap()),
            json!({"expected_version":1}),
        );
        assert_eq!(reply.status, 200);
    }
    let active = snapshot(&seed_connection(&host, &p));
    let first = request(&host, &p, "GET", "/model-connections", Value::Null);
    assert_eq!(first.body["connections"].as_array().unwrap().len(), 64);
    assert_eq!(first.body["page_limit"], 64);
    let continuation = format!(
        "/model-connections/pages/{}",
        first.body["next_cursor"].as_str().unwrap()
    );
    let second = request(&host, &p, "GET", &continuation, Value::Null);
    assert_eq!(second.status, 200);
    assert_eq!(second.body["connections"].as_array().unwrap().len(), 1);
    assert!(second.body["next_cursor"].is_null());
    let ids: std::collections::HashSet<_> = first.body["connections"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second.body["connections"].as_array().unwrap())
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 65);
    assert!(ids.contains(active["id"].as_str().unwrap()));
    let active_path = format!("/model-connections/{}", active["id"].as_str().unwrap());
    assert_eq!(
        request(&host, &p, "GET", &active_path, Value::Null).body["connection"]["version"],
        1
    );
    assert_eq!(
        request(
            &host,
            &principal("owner", "other-session"),
            "GET",
            &continuation,
            Value::Null
        )
        .body["error_code"],
        "list_changed"
    );
    assert_eq!(
        request(
            &host,
            &principal("other-owner", "session"),
            "GET",
            &active_path,
            Value::Null
        )
        .status,
        404
    );
    assert_eq!(
        request(
            &host,
            &p,
            "POST",
            &format!("{active_path}/stop"),
            json!({"expected_version":1,"operation_id":"change-list-cut"})
        )
        .status,
        200
    );
    assert_eq!(
        request(&host, &p, "GET", &continuation, Value::Null).body["error_code"],
        "list_changed"
    );
}

#[test]
fn management_capacity_is_distinct_from_model_call_budget() {
    let (host, _) = fixture();
    let p = principal("owner", "session");
    for _ in 0..8 {
        seed_connection(&host, &p);
    }
    assert!(matches!(
        host.manager.seed(&p, "test", false),
        Err(ConnectionError::CapacityExceeded)
    ));
    let page = request(&host, &p, "GET", "/model-connections", Value::Null);
    assert_eq!(
        page.body["management_limits"]["retained_records_per_process"],
        4096
    );
    assert!(
        page.body["connections"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["calls_spent"] == 0)
    );
}

#[test]
fn stop_pre_admission_conflict_is_explicitly_not_started() {
    let (host, _) = fixture();
    let p = principal("owner", "session");
    let c = snapshot(&seed_connection(&host, &p));
    let id = c["id"].as_str().unwrap();
    host.manager
        .stop_operation(&p, id, 1, "prior-stop")
        .unwrap();
    let reply = request(
        &host,
        &p,
        "POST",
        &format!("/model-connections/{id}/stop"),
        json!({"expected_version":1,"operation_id":"not-admitted"}),
    );
    assert_eq!(reply.body["error_code"], "version_conflict");
    assert_eq!(reply.body["operation_state"], "not_started");
    let reply = request(
        &host,
        &p,
        "POST",
        &format!("/model-connections/{id}/stop"),
        json!({"expected_version":2,"operation_id":"next-explicit-stop"}),
    );
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body["connection"]["version"], 3);
}

#[test]
fn browser_mode_blocks_creation_for_two_current_sessions_and_retains_management() {
    let (host, current) = fixture();
    let mut identity = IdentityService::model_executor_test_fixture();
    let token = "b".repeat(43);
    let digest = |value: &str| {
        let mut bytes = b"session\0".to_vec();
        bytes.extend_from_slice(value.as_bytes());
        blake3::keyed_hash(&identity.service.config.session_key, &bytes)
            .to_hex()
            .to_string()
    };
    let first_key = format!("session:{}", digest(&identity.token));
    let second_key = format!("session:{}", digest(&token));
    identity
        .service
        .store
        .transaction(|tx| {
            let mut session = tx
                .get::<super::super::hosted_identity::model::AccountSession>(&first_key)?
                .unwrap()
                .value;
            session.session_id = "session-two".into();
            session.token_digest = second_key.clone();
            tx.create(
                &second_key,
                "session",
                Some("a"),
                Some(session.expires_at),
                &session,
            )?;
            Ok(())
        })
        .unwrap();
    let first = identity
        .service
        .model_principal(
            &format!("GET /v1/agent-client/capabilities HTTP/1.1\r\nCookie: __Host-oasis7_sid={}\r\n\r\n", identity.token),
            false,
        )
        .unwrap();
    let second = identity
        .service
        .model_principal(&format!("GET /v1/agent-client/capabilities HTTP/1.1\r\nCookie: __Host-oasis7_sid={token}\r\n\r\n"), false)
        .unwrap();
    assert_ne!(first.session_id, second.session_id);
    assert!(identity.service.model_session_current(&first));
    assert!(identity.service.model_session_current(&second));
    let connection = snapshot(&seed_connection(&host, &first));
    assert!(current.load(Ordering::SeqCst));
    for actor in [&first, &second] {
        let cap = request(&host, actor, "GET", "/capabilities", Value::Null);
        assert_eq!(cap.body["legacy_execution_policy"], "management_only");
        assert_eq!(cap.body["executor_available"], false);
        assert_eq!(
            request(
                &host,
                actor,
                "POST",
                "/model-connections",
                json!({"preset_id":"test","raw_key":SECRET,"consent":true})
            )
            .status,
            409
        );
        assert_eq!(
            request(&host, actor, "GET", "/model-connections", Value::Null).status,
            200
        );
    }
    let path = format!("/model-connections/{}", connection["id"].as_str().unwrap());
    for action in ["probe", "activate", "lease"] {
        let reply = request(
            &host,
            &first,
            "POST",
            &format!("{path}/{action}"),
            json!({"expected_version":connection["version"],"consent":true,"operation_id":"blocked"}),
        );
        assert_eq!(reply.status, 409);
        assert_eq!(reply.body["error_code"], "legacy_execution_disabled");
    }
    let stopped = request(
        &host,
        &first,
        "POST",
        &format!("{path}/stop"),
        json!({"expected_version":connection["version"],"operation_id":"stop-before-forget"}),
    );
    assert_eq!(stopped.status, 200);
    assert_eq!(
        request(&host, &first, "GET", &path, Value::Null).status,
        200
    );
    assert_eq!(
        request(
            &host,
            &first,
            "DELETE",
            &path,
            json!({"expected_version":stopped.body["connection"]["version"]})
        )
        .status,
        200
    );
}

fn management_config() -> Value {
    json!({
        "enabled": true,
        "public_origin": "https://localhost",
        "display_name": "Test management",
        "location": "Local test",
        "memory_only_controls_confirmed": true,
        "limits": Limits::default(),
        "presets": [{
            "id": "test", "provider": "deepseek", "protocol": "chat_completions",
            "model": "deepseek-chat", "revision": 1, "routes": [],
            "limits": {
                "max_input_bytes": 262144, "max_response_bytes": 2097152,
                "max_output_tokens": 4096, "timeout_ms": 30000,
            },
        }],
    })
}

#[test]
fn only_the_public_management_projection_survives_startup() {
    let (host, _) = fixture();
    let principal = principal("owner", "session");
    let expected = json!({
        "ok": true, "enabled": true, "authenticated": true,
        "trusted_executor": {
            "trusted": true, "display_name": "Test management",
            "location": "Local test", "origin": "https://localhost",
        },
        "presets": [{
            "id": "test", "provider_id": "deepseek", "model_id": "deepseek-chat",
            "protocol": "chat_completions", "revision": 1, "routes": [],
            "streaming": false, "verification": "experimental_fixture_only",
        }],
        "limits": {
            "max_calls": 100, "max_tokens": 100000, "max_input_tokens": 8192,
            "max_output_tokens": 2048, "max_concurrent": 2, "lease_ms": 120000,
            "absolute_ms": 1800000, "renew_interval_ms": 30000,
        },
        "executor_available": false, "reason": "game_executor_unavailable",
        "legacy_execution_policy": "management_only",
    });
    assert_eq!(host.capabilities, expected);
    let mut first = request(&host, &principal, "GET", "/capabilities", Value::Null);
    assert_eq!(first.body, expected);
    first.body["presets"][0]["model_id"] = json!("changed");
    assert_eq!(
        request(&host, &principal, "GET", "/capabilities", Value::Null).body,
        expected
    );
}

#[test]
fn management_still_rejects_invalid_session_and_request_limits() {
    let mut invalid = management_config();
    invalid["limits"]["renew_interval_ms"] = json!(120001);
    let config: Config = serde_json::from_value(invalid).unwrap();
    assert_eq!(
        config.into_capabilities().unwrap_err(),
        "invalid model session limits"
    );

    let mut invalid = management_config();
    invalid["presets"][0]["limits"]["timeout_ms"] = json!(0);
    let config: Config = serde_json::from_value(invalid).unwrap();
    assert_eq!(
        config.validate().unwrap_err(),
        "invalid trusted agent client deployment"
    );
}

#[test]
fn retired_config_keys_fail_closed() {
    let clean = management_config();
    assert!(
        serde_json::from_value::<Config>(clean.clone())
            .unwrap()
            .validate()
            .is_ok()
    );
    for (name, value) in [
        ("legacy_execution_enabled", json!(true)),
        ("legacy_execution_enabled", json!(false)),
        ("executors", json!([])),
    ] {
        let mut old = clean.clone();
        old[name] = value;
        let failure = serde_json::from_value::<Config>(old).err().unwrap();
        assert!(
            failure
                .to_string()
                .contains(&format!("unknown field `{name}`"))
        );
    }
}

#[test]
fn configured_receiver_starts_with_real_identity_and_no_executor() {
    const CHILD: &str = "OASIS7_TEST_HOSTED_MODEL_MANAGEMENT_CHILD";
    if std::env::var_os(CHILD).is_some() {
        assert_configured_receiver_starts();
        return;
    }
    let path =
        std::env::temp_dir().join(format!("hosted-management-{}.toml", uuid::Uuid::new_v4()));
    std::fs::write(&path, toml::to_string(&management_config()).unwrap()).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env(CHILD, "1")
        .env("OASIS7_AGENT_CLIENT_CONFIG", &path)
        .args([
            "--exact",
            "hosted_model_client::tests::configured_receiver_starts_with_real_identity_and_no_executor",
        ])
        .output();
    std::fs::remove_file(path).unwrap();
    let output = output.unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("1 passed"), "{stdout}");
}

fn assert_configured_receiver_starts() {
    let fixture = IdentityService::model_executor_test_fixture();
    let identity = Arc::new(Mutex::new(Some(fixture.service)));
    let startup = HostedModelClient::from_env(&identity);
    if std::env::consts::FAMILY != "unix" {
        assert_eq!(
            startup.err().as_deref(),
            Some("session model receiver is not qualified on this platform")
        );
        return;
    }
    let host = startup.unwrap().unwrap();
    let principal = identity
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .model_principal(
            &format!(
                "GET / HTTP/1.1\r\nCookie: __Host-oasis7_sid={}\r\n\r\n",
                fixture.token
            ),
            false,
        )
        .unwrap();
    let cap = request(&host, &principal, "GET", "/capabilities", Value::Null);
    assert_eq!(cap.body["legacy_execution_policy"], "management_only");
    assert_eq!(cap.body["executor_available"], false);
    let denied = request(&host, &principal, "POST", "/model-connections", json!({}));
    assert_eq!(denied.status, 409);
    assert_eq!(denied.body["error_code"], "legacy_execution_disabled");
    let list = request(&host, &principal, "GET", "/model-connections", Value::Null);
    assert_eq!(list.status, 200);
    assert_eq!(list.body["connections"], json!([]));
}

#[test]
fn existing_active_connection_stays_visible_until_its_owner_stops_it() {
    let (host, _) = fixture();
    let owner = principal("owner", "session");
    let active = host.manager.seed(&owner, "test", true).unwrap();
    let id = &active.id;
    let path = format!("/model-connections/{id}");
    let response = request(&host, &owner, "GET", &path, Value::Null);
    assert_eq!(response.body["connection"]["run_state"], "running");
    let list = request(&host, &owner, "GET", "/model-connections", Value::Null);
    assert_eq!(list.body["connections"][0]["run_state"], "running");
    for action in ["probe", "activate", "lease"] {
        let denied = request(
            &host,
            &owner,
            "POST",
            &format!("{path}/{action}"),
            json!({}),
        );
        assert_eq!(denied.body["error_code"], "legacy_execution_disabled");
    }
    let stop = json!({"expected_version":active.version,"operation_id":"stop-existing"});
    let other = principal("owner", "another-session");
    assert_eq!(
        request(&host, &other, "POST", &format!("{path}/stop"), stop.clone()).status,
        404
    );
    let stopped = request(&host, &owner, "POST", &format!("{path}/stop"), stop);
    assert_eq!(stopped.status, 200);
    assert_eq!(stopped.body["connection"]["run_state"], "stopped");
    assert_eq!(stopped.body["connection"]["calls_spent"], 2);
    assert_eq!(stopped.body["connection"]["tokens_reserved"], 20);
    assert!(
        host.manager
            .snapshot(&owner, id)
            .unwrap()
            .active_version
            .is_none()
    );
}

#[test]
fn invalidated_session_and_expired_records_never_return_to_running() {
    use std::sync::atomic::AtomicU64;
    struct TestClock(AtomicU64);
    impl records::Clock for TestClock {
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }
    let clock = Arc::new(TestClock(AtomicU64::new(100)));
    let current = Arc::new(AtomicBool::new(true));
    let authority = Arc::clone(&current);
    let manager = ConnectionManager::new(
        Arc::new(move |_: &Principal| authority.load(Ordering::SeqCst)),
        clock.clone(),
    );
    let owner = principal("owner", "one");
    let mut wrong_ref = owner.clone();
    wrong_ref.auth_ref.push_str("-changed");
    let first = manager.seed(&owner, "test", true).unwrap();
    assert!(matches!(
        manager.snapshot(&wrong_ref, &first.id),
        Err(ConnectionError::Unavailable)
    ));
    assert!(manager.list(&wrong_ref).unwrap().is_empty());
    clock.0.store(first.expires_at_ms, Ordering::SeqCst);
    manager.sweep().unwrap();
    clock.0.store(1, Ordering::SeqCst);
    let expired = manager.snapshot(&owner, &first.id).unwrap();
    assert_eq!(expired.state, ConnectionState::Expired);
    assert_eq!(expired.run_state, RunState::Stopped);
    assert_eq!(expired.active_version, None);
    assert_eq!(
        manager.stop_operation(&owner, &first.id, first.version, "late"),
        Err(ConnectionError::Unavailable)
    );

    let next = manager.seed(&owner, "test", true).unwrap();
    current.store(false, Ordering::SeqCst);
    manager.sweep().unwrap();
    assert!(matches!(
        manager.list(&owner),
        Err(ConnectionError::Unavailable)
    ));
    current.store(true, Ordering::SeqCst);
    let revoked = manager.snapshot(&owner, &next.id).unwrap();
    assert_eq!(revoked.state, ConnectionState::Revoked);
    assert_eq!(revoked.run_state, RunState::Stopped);
    assert_eq!(revoked.active_version, None);
    assert_eq!(revoked.budget.tokens, 20);
}

#[test]
fn concurrent_stops_have_one_winner_and_replay_after_forget_cannot_restore_activity() {
    let (host, _) = fixture();
    let p = principal("owner", "one");
    let active = host.manager.seed(&p, "test", true).unwrap();
    let path = format!("/model-connections/{}", active.id);
    let stop = |op: &str| {
        request(
            &host,
            &p,
            "POST",
            &format!("{path}/stop"),
            json!({"expected_version":1,"operation_id":op}),
        )
    };
    let barrier = std::sync::Barrier::new(2);
    let race = |op| {
        barrier.wait();
        stop(op).status
    };
    let (left, right) = std::thread::scope(|s| {
        let left = s.spawn(|| race("first"));
        let right = race("second");
        (left.join().unwrap(), right)
    });
    let winner = match (left, right) {
        (200, 409) => "first",
        (409, 200) => "second",
        _ => panic!("unexpected stop outcomes {left} {right}"),
    };
    let forgotten = request(&host, &p, "DELETE", &path, json!({"expected_version":2}));
    assert_eq!(forgotten.status, 200);
    assert_eq!(forgotten.body["connection"]["state"], "revoked");
    assert_eq!(forgotten.body["connection"]["tokens_reserved"], 20);
    let replay = stop(winner);
    assert_eq!(replay.status, 200);
    assert_eq!(replay.body, forgotten.body);
    assert_eq!(stop("new").status, 404);
}
