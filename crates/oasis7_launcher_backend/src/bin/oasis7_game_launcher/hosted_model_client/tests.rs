use super::*;
use oasis7_model_provider::{
    connection::Limits,
    preset::{Protocol, ProviderId, ProviderPreset, RequestLimits},
};
use std::sync::atomic::{AtomicBool, Ordering};

const SECRET: &str = "fixture-key-never-returned";
fn principal(account: &str, session: &str) -> Principal {
    Principal {
        account_id: account.into(),
        session_id: session.into(),
        auth_ref: format!("auth:{session}"),
    }
}
// Construct directly: production new() changes process-wide core-dump limits.
fn fixture() -> (HostedModelClient, Arc<AtomicBool>) {
    let current = Arc::new(AtomicBool::new(true));
    let authority = Arc::clone(&current);
    let limits = Limits::default();
    let manager = ConnectionManager::new(
        Arc::new(move |_: &Principal| authority.load(Ordering::SeqCst)),
        Arc::new(|_: &Principal, _: &BindingTarget| false),
        Arc::new(MonotonicClock::default()),
        limits.clone(),
    )
    .unwrap();
    (
        HostedModelClient {
            management_only: false,
            config: Config {
                enabled: true,
                legacy_execution_enabled: true,
                public_origin: "https://localhost".into(),
                display_name: "Test executor".into(),
                location: "Local test".into(),
                memory_only_controls_confirmed: true,
                limits,
                executors: vec![],
                presets: vec![ProviderPreset {
                    id: "test".into(),
                    provider: ProviderId::DeepSeek,
                    protocol: Protocol::ChatCompletions,
                    model: "deepseek-chat".into(),
                    routes: vec![],
                    revision: 1,
                    limits: RequestLimits::default(),
                }],
            },
            manager,
            executors: Arc::new(
                executor::Executors::load(&[], Arc::new(Mutex::new(None))).unwrap(),
            ),
            executions: execution::Executions::default(),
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
fn create(host: &HostedModelClient, p: &Principal) -> Value {
    let reply = request(
        host,
        p,
        "POST",
        "/model-connections",
        json!({"preset_id":"test","raw_key":SECRET,"consent":true}),
    );
    assert_eq!(reply.status, 200);
    reply.body["connection"].clone()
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
fn revoked_authority_cannot_store_a_key_and_create_rejects_transport_overrides() {
    let (host, current) = fixture();
    let p = principal("a", "one");
    current.store(false, Ordering::SeqCst);
    assert_eq!(
        request(
            &host,
            &p,
            "POST",
            "/model-connections",
            json!({"preset_id":"test","raw_key":SECRET,"consent":true})
        )
        .status,
        404
    );
    current.store(true, Ordering::SeqCst);
    for field in ["owner", "base_url", "baseURL", "headers"] {
        let mut body = json!({"preset_id":"test","raw_key":SECRET,"consent":true});
        body[field] = json!({"injected":SECRET});
        assert_eq!(
            request(&host, &p, "POST", "/model-connections", body).status,
            400
        );
    }
    let list = request(&host, &p, "GET", "/model-connections", Value::Null);
    assert_eq!(list.body["connections"], json!([]));
}
#[test]
fn connection_ownership_is_opaque_across_account_and_session() {
    let (host, _) = fixture();
    let p = principal("a", "one");
    let c = create(&host, &p);
    let id = c["id"].as_str().unwrap();
    for other in [principal("b", "two"), principal("a", "two")] {
        // Probe ownership fails before the provider transport can be reached.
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
    assert_eq!(host.capabilities()["executor_available"], false);
    let c = create(&host, &p);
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
    let capabilities = host.capabilities();
    assert_eq!(capabilities["presets"][0]["provider_id"], "deepseek");
    assert_eq!(
        serde_json::to_value(oasis7_model_provider::preset::ProviderId::OpenRouter).unwrap(),
        "openrouter"
    );
}

#[test]
fn operator_device_configuration_is_optional_but_requires_absolute_private_device_reference() {
    let (mut host, _) = fixture();
    assert!(host.config.validate().is_ok());
    host.config.executors.push(config::ExecutorConfig {
        account_id: "a".into(),
        device_config_path: "relative-device.json".into(),
    });
    assert!(host.config.validate().is_err());
    host.config.executors[0].device_config_path =
        std::env::temp_dir().join("missing-byok-sdk-device.json");
    assert!(host.config.validate().is_ok());
    // A browser key/account label cannot bootstrap a missing SDK signer/config.
    assert!(executor::Executors::load(&host.config.executors, Arc::new(Mutex::new(None))).is_err());
}
#[test]
fn activate_accepts_only_target_reference_and_explicit_displayed_limits() {
    let base = json!({"expected_version":1,"consent":true,"target_ref":{"agent_id":"agent"},"limits":Limits::default()});
    assert!(serde_json::from_value::<execution::Activate>(base.clone()).is_ok());
    for field in [
        "account_id",
        "owner_binding",
        "executor_id",
        "device_config_path",
        "world_id",
        "raw_key",
    ] {
        let mut body = base.clone();
        body["target_ref"][field] = json!("injected");
        assert!(
            serde_json::from_value::<execution::Activate>(body).is_err(),
            "{field}"
        );
    }
}

#[test]
fn explicit_stop_hides_finished_failure_and_late_old_generation() {
    let (host, _) = fixture();
    let p = principal("a", "one");
    let connection = create(&host, &p);
    let id = connection["id"].as_str().unwrap();
    let generation = connection["generation"].as_u64().unwrap();
    let stale = json!({"phase":"finished","reason":"model_failed","model_failure":"output_limit","generation":generation});
    host.executions.set(id, stale.clone());
    let path = format!("/model-connections/{id}");
    let stopped = request(
        &host,
        &p,
        "POST",
        &format!("{path}/stop"),
        json!({"expected_version":connection["version"],"operation_id":"stop-after-failure"}),
    );
    assert_eq!(stopped.status, 200);
    assert_eq!(stopped.body["connection"]["execution"]["phase"], "stopped");
    assert!(stopped.body["connection"]["execution"]["model_failure"].is_null());
    host.executions.set(id, stale);
    let read = request(&host, &p, "GET", &path, json!({}));
    assert_eq!(read.body["connection"]["execution"]["phase"], "stopped");
    let later = host
        .manager
        .stop(
            &p,
            id,
            stopped.body["connection"]["version"].as_u64().unwrap(),
        )
        .unwrap();
    let finished = json!({"phase":"finished","reason":"model_failed","model_failure":"output_limit","generation":later.generation});
    host.executions.set(id, finished.clone());
    let replay = request(
        &host,
        &p,
        "POST",
        &format!("{path}/stop"),
        json!({"expected_version":connection["version"],"operation_id":"stop-after-failure"}),
    );
    assert_eq!(replay.status, 200);
    assert_eq!(replay.body["connection"]["execution"], finished);
}

#[test]
fn management_pages_keep_65_records_and_bind_continuation_to_session_and_cut() {
    let (host, _) = fixture();
    let p = principal("owner", "session");
    for _ in 0..64 {
        let c = create(&host, &p);
        let reply = request(
            &host,
            &p,
            "DELETE",
            &format!("/model-connections/{}", c["id"].as_str().unwrap()),
            json!({"expected_version":1}),
        );
        assert_eq!(reply.status, 200);
    }
    let active = create(&host, &p);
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
fn probe_replay_reports_terminal_failure_without_new_provider_work() {
    use oasis7_model_provider::connection::ProbeStart;
    let (host, _) = fixture();
    let p = principal("owner", "session");
    let c = create(&host, &p);
    let id = c["id"].as_str().unwrap();
    let ProbeStart::Operation(operation) = host.manager.begin_probe(&p, id, 1, "original").unwrap()
    else {
        panic!("new operation required")
    };
    let permit = operation.reserve_phase(0, 1).unwrap();
    permit.finish(None, false).unwrap();
    let before = host.manager.snapshot(&p, id).unwrap();
    let reply = request(
        &host,
        &p,
        "POST",
        &format!("/model-connections/{id}/probe"),
        json!({"expected_version":1,"operation_id":"original","consent":true}),
    );
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body["operation_state"], "failed");
    assert_eq!(reply.body["connection"]["version"], before.version);
    assert_eq!(reply.body["connection"]["calls_spent"], before.budget.calls);
    assert_eq!(
        host.manager
            .probe_status(&principal("other", "session"), id, "original"),
        Err(ConnectionError::Unavailable)
    );
}

#[test]
fn management_capacity_is_distinct_from_model_call_budget() {
    let (host, _) = fixture();
    let p = principal("owner", "session");
    for _ in 0..8 {
        create(&host, &p);
    }
    let response = request(
        &host,
        &p,
        "POST",
        "/model-connections",
        json!({"preset_id":"test","raw_key":SECRET,"consent":true}),
    );
    assert_eq!(response.body["error_code"], "connection_capacity_exceeded");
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
fn probe_pre_admission_conflict_is_explicitly_not_started() {
    let (host, _) = fixture();
    let p = principal("owner", "session");
    let c = create(&host, &p);
    let id = c["id"].as_str().unwrap();
    host.manager.stop(&p, id, 1).unwrap();
    let reply = request(
        &host,
        &p,
        "POST",
        &format!("/model-connections/{id}/probe"),
        json!({"expected_version":1,"operation_id":"not-admitted","consent":true}),
    );
    assert_eq!(reply.body["error_code"], "version_conflict");
    assert_eq!(reply.body["operation_state"], "not_started");
    assert_eq!(host.manager.snapshot(&p, id).unwrap().budget.calls, 0);
}

#[test]
fn stop_pre_admission_conflict_is_explicitly_not_started() {
    let (host, _) = fixture();
    let p = principal("owner", "session");
    let c = create(&host, &p);
    let id = c["id"].as_str().unwrap();
    host.manager.stop(&p, id, 1).unwrap();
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
    let (mut host, current) = fixture();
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
    let connection = create(&host, &first);
    host.management_only = true;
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
    let input = serde_json::from_value(json!({"expected_version":1,"consent":true,
        "target_ref":{"agent_id":"agent"},"limits":host.manager.limits()}))
    .unwrap();
    let failure = host
        .start_execution(&second, "not-a-connection", input)
        .unwrap_err();
    assert_eq!(failure.body["error_code"], "legacy_execution_disabled");
}

#[test]
fn browser_startup_uses_management_only_without_loading_legacy_devices() {
    let (host, _) = fixture();
    let mut config = json!({"enabled":true,"public_origin":"https://localhost",
        "display_name":"Test executor","location":"Local test",
        "memory_only_controls_confirmed":true,"limits":host.config.limits,
        "presets":host.config.presets,"executors":[{"account_id":"a",
        "device_config_path":"/browser-mode-must-not-read-this-private-device"}]});
    let path =
        std::env::temp_dir().join(format!("browser-management-{}.toml", uuid::Uuid::new_v4()));
    for (browser, legacy, expected) in [
        (None, None, "management_only"),
        (Some("0"), None, "management_only"),
        (Some("0"), Some(false), "management_only"),
        (Some("1"), Some(true), "management_only"),
        (None, Some(true), "device_unavailable"),
        (Some("0"), Some(true), "device_unavailable"),
        (Some("invalid"), Some(true), "invalid_browser_flag"),
        (Some("0"), Some(true), "session_execution"),
    ] {
        if let Some(legacy) = legacy {
            config["legacy_execution_enabled"] = json!(legacy);
        } else {
            config
                .as_object_mut()
                .unwrap()
                .remove("legacy_execution_enabled");
        }
        if expected == "session_execution" {
            config["executors"] = json!([]);
        }
        std::fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.env_remove("OASIS7_BROWSER_BYOK_ENABLED");
        if let Some(browser) = browser {
            child.env("OASIS7_BROWSER_BYOK_ENABLED", browser);
        }
        let output = child
            .env("OASIS7_AGENT_CLIENT_CONFIG", &path)
            .env("OASIS7_TEST_EXPECTED_HOSTED_POLICY", expected)
            .args([
                "--ignored",
                "--exact",
                "hosted_model_client::tests::browser_management_startup_child",
                "--nocapture",
            ])
            .output()
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(
            output.status.success(),
            "startup policy {browser:?}/{legacy:?} expected {expected}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
}

#[test]
#[ignore = "executed by browser_startup_uses_management_only_without_loading_legacy_devices"]
fn browser_management_startup_child() {
    let fixture = IdentityService::model_executor_test_fixture();
    let identity = Arc::new(Mutex::new(Some(fixture.service)));
    let expected = std::env::var("OASIS7_TEST_EXPECTED_HOSTED_POLICY").unwrap();
    let startup = HostedModelClient::from_env(&identity);
    match expected.as_str() {
        "device_unavailable" => assert_eq!(
            startup.err().as_deref(),
            Some("configured executor device unavailable")
        ),
        "invalid_browser_flag" => assert_eq!(
            startup.err().as_deref(),
            Some("OASIS7_BROWSER_BYOK_ENABLED must be 0 or 1")
        ),
        _ => {
            let host = startup.unwrap().unwrap();
            assert_eq!(host.capabilities()["legacy_execution_policy"], expected);
            assert_eq!(host.management_only, expected == "management_only");
            assert!(!host.executors.available(&principal("a", "one")));
        }
    }
}
