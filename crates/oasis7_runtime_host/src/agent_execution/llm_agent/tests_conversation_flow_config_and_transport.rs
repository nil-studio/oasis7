use super::*;

#[test]
fn llm_config_agent_scoped_goal_overrides_global_value() {
    let mut vars = fixture_provider_env();
    vars.insert(
        ENV_LLM_SHORT_TERM_GOAL.to_string(),
        "global-short".to_string(),
    );
    vars.insert(
        "OASIS7_LLM_SHORT_TERM_GOAL_AGENT_1".to_string(),
        "agent-short".to_string(),
    );

    let config = LlmAgentConfig::from_env_with(|key| vars.get(key).cloned(), "agent-1").unwrap();
    assert_eq!(config.short_term_goal, "agent-short");
    assert_eq!(config.long_term_goal, DEFAULT_LLM_LONG_TERM_GOAL);
}

#[test]
fn llm_env_var_reads_oasis7_prefix() {
    let _env_lock = llm_env_lock().lock().expect("env lock");
    let _primary_guard = EnvVarGuard::capture(ENV_LLM_MODEL);
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(ENV_LLM_MODEL, "oasis7-model");
    }

    assert_eq!(llm_env_var(ENV_LLM_MODEL).as_deref(), Some("oasis7-model"));
}

#[test]
fn llm_env_var_rejects_removed_old_brand_prefix() {
    let _env_lock = llm_env_lock().lock().expect("env lock");
    let _primary_guard = EnvVarGuard::capture(ENV_LLM_MODEL);
    let removed_old_brand_model = removed_old_brand_llm_env("MODEL");
    let _removed_old_brand_guard = EnvVarGuard::capture(removed_old_brand_model.as_str());
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::remove_var(ENV_LLM_MODEL);
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            removed_old_brand_model.as_str(),
            "removed-old-brand-model",
        );
    }

    assert!(llm_env_var(ENV_LLM_MODEL).is_none());
}

#[test]
fn llm_config_from_env_for_agent_rejects_removed_old_brand_prefix() {
    let _env_lock = llm_env_lock().lock().expect("env lock");
    let _model_guard = EnvVarGuard::capture(ENV_LLM_MODEL);
    let _base_url_guard = EnvVarGuard::capture(ENV_LLM_BASE_URL);
    let _api_key_guard = EnvVarGuard::capture(ENV_LLM_API_KEY);
    let removed_old_brand_goal = removed_old_brand_llm_env("SHORT_TERM_GOAL_AGENT_1");
    let removed_old_brand_model = removed_old_brand_llm_env("MODEL");
    let removed_old_brand_base_url = removed_old_brand_llm_env("BASE_URL");
    let removed_old_brand_api_key = removed_old_brand_llm_env("API_KEY");
    let _removed_old_brand_goal_guard = EnvVarGuard::capture(removed_old_brand_goal.as_str());
    let _removed_old_brand_model_guard = EnvVarGuard::capture(removed_old_brand_model.as_str());
    let _removed_old_brand_base_url_guard =
        EnvVarGuard::capture(removed_old_brand_base_url.as_str());
    let _removed_old_brand_api_key_guard = EnvVarGuard::capture(removed_old_brand_api_key.as_str());
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::remove_var(ENV_LLM_MODEL);
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::remove_var(ENV_LLM_BASE_URL);
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::remove_var(ENV_LLM_API_KEY);
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            removed_old_brand_model.as_str(),
            "removed-old-brand-model",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            removed_old_brand_base_url.as_str(),
            "https://removed-old-brand.example.com/v1",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            removed_old_brand_api_key.as_str(),
            "removed-old-brand-secret",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            removed_old_brand_goal.as_str(),
            "removed-old-brand-agent-short",
        );
    }

    let error = LlmAgentConfig::from_env_for_agent("agent-1").expect_err("missing oasis7 env");
    assert!(matches!(
        error,
        LlmConfigError::MissingEnv { key } if key == ENV_LLM_BASE_URL
    ));
}

pub(super) fn removed_old_brand_llm_env(suffix: &str) -> String {
    ["AGENT", "WORLD", "LLM", suffix].join("_")
}

#[test]
fn llm_config_reads_from_config_file() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path_buf = std::env::temp_dir().join(format!("oasis7-llm-config-{unique}.toml"));
    let path = Path::new(&path_buf);
    let content = r#"
model = "fallback-model"
model_provider = "ark"
profile = "default"

[model_providers.ark]
base_url = "https://api.example.com/v1"
auth_token = "secret"

[profiles.default]
model = "gpt-4o-mini"
model_provider = "ark"

[llm]
timeout_ms = 4567
"#;
    std::fs::write(path, content).unwrap();

    let config = LlmAgentConfig::from_config_file(path).unwrap();

    std::fs::remove_file(path).ok();

    assert_eq!(config.model, "gpt-4o-mini");
    assert_eq!(config.base_url, "https://api.example.com/v1");
    assert_eq!(config.api_key, "secret");
    assert_eq!(config.timeout_ms, 4567);
    assert_eq!(config.system_prompt, DEFAULT_LLM_SYSTEM_PROMPT);
    assert_eq!(config.max_decision_steps, DEFAULT_LLM_MAX_DECISION_STEPS);
    assert_eq!(config.max_repair_rounds, DEFAULT_LLM_MAX_REPAIR_ROUNDS);
    assert_eq!(
        config.prompt_max_history_items,
        DEFAULT_LLM_PROMPT_MAX_HISTORY_ITEMS
    );
    assert_eq!(config.prompt_profile, DEFAULT_LLM_PROMPT_PROFILE);
    assert_eq!(
        config.force_replan_after_same_action,
        DEFAULT_LLM_FORCE_REPLAN_AFTER_SAME_ACTION
    );
    assert_eq!(
        config.harvest_max_amount_cap,
        DEFAULT_LLM_HARVEST_MAX_AMOUNT_CAP
    );
    assert_eq!(
        config.execute_until_auto_reenter_ticks,
        DEFAULT_LLM_EXECUTE_UNTIL_AUTO_REENTER_TICKS
    );
    assert_eq!(config.llm_debug_mode, DEFAULT_LLM_DEBUG_MODE);
}

#[test]
fn llm_config_prefers_llm_table_core_fields_over_profile_defaults() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path_buf =
        std::env::temp_dir().join(format!("oasis7-llm-config-llm-core-priority-{unique}.toml"));
    let path = Path::new(&path_buf);
    let content = r#"
model_provider = "ark"
profile = "default"

[model_providers.ark]
base_url = "https://provider.example.com/v1"
auth_token = "provider-secret"

[profiles.default]
model = "profile-model"
model_provider = "ark"

[llm]
model = "llm-model"
base_url = "https://llm.example.com/v1"
api_key = "llm-secret"
"#;
    std::fs::write(path, content).unwrap();

    let config = LlmAgentConfig::from_config_file(path).unwrap();

    std::fs::remove_file(path).ok();

    assert_eq!(config.model, "llm-model");
    assert_eq!(config.base_url, "https://llm.example.com/v1");
    assert_eq!(config.api_key, "llm-secret");
}

#[test]
fn llm_config_reads_agent_scoped_goal_overrides_from_llm_agent_overrides_table() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path_buf = std::env::temp_dir().join(format!(
        "oasis7-llm-config-agent-goal-override-{unique}.toml"
    ));
    let path = Path::new(&path_buf);
    let content = r#"
model_provider = "ark"
profile = "default"

[model_providers.ark]
base_url = "https://api.example.com/v1"
auth_token = "secret"

[profiles.default]
model = "gpt-4o-mini"
model_provider = "ark"

[llm]
short_term_goal = "global-short"

[llm.agent_overrides.AGENT_1]
short_term_goal = "agent-short"
"#;
    std::fs::write(path, content).unwrap();

    let config = LlmAgentConfig::from_config_file_for_agent(path, "agent-1").unwrap();

    std::fs::remove_file(path).ok();

    assert_eq!(config.short_term_goal, "agent-short");
    assert_eq!(config.long_term_goal, DEFAULT_LLM_LONG_TERM_GOAL);
}

#[test]
fn llm_config_rejects_unknown_toml_fields_and_supports_injected_env_fallback() {
    let err = LlmAgentConfig::from_toml_and_env_for_agent(
        "config.toml",
        "[llm]\ntimout_ms = 1234\nbase_url = \"https://api.example.com/v1\"\napi_key = \"secret\"\n",
        "agent-1",
        |_| None,
    )
    .expect_err("misspelled key must fail schema validation");
    match err {
        LlmConfigError::ParseConfigFile { path, message } => {
            assert_eq!(path, "config.toml");
            assert!(
                message.contains("timout_ms"),
                "unexpected message: {message}"
            );
        }
        other => panic!("expected ParseConfigFile, got {other:?}"),
    }

    let valid = LlmAgentConfig::from_toml_and_env_for_agent(
        "config.toml",
        include_str!("../../../../../config.example.toml"),
        "agent-1",
        |_| None,
    )
    .expect("config.example.toml must parse cleanly in LlmAgentConfig");
    assert_eq!(valid.base_url, "https://ark.cn-beijing.volces.com/api/v3");
    assert_eq!(valid.timeout_ms, 180_000);
}

#[test]
fn normalize_openai_api_base_url_handles_suffix_variants() {
    assert_eq!(
        normalize_openai_api_base_url("https://api.example.com/v1"),
        "https://api.example.com/v1"
    );
    assert_eq!(
        normalize_openai_api_base_url("https://api.example.com/v1/"),
        "https://api.example.com/v1"
    );
    assert_eq!(
        normalize_openai_api_base_url("https://api.example.com/v1/chat/completions"),
        "https://api.example.com/v1"
    );
    assert_eq!(
        normalize_openai_api_base_url("https://api.example.com/v1/responses"),
        "https://api.example.com/v1"
    );
}

#[test]
fn openai_client_respects_configured_timeout_without_hidden_retry() {
    let _env_lock = llm_env_lock().lock().expect("env lock");
    let _diagnostic_guard = EnvVarGuard::capture(ENV_LLM_STREAM_DIAGNOSTICS);
    // SAFETY: The shared environment lock isolates the ordinary SDK contract
    // from the parallel opt-in diagnostic transport test.
    unsafe {
        oasis7_hosted_access::process_env::set_var(ENV_LLM_STREAM_DIAGNOSTICS, "0");
    }

    let mut config = base_config();
    config.timeout_ms = 200;
    config.base_url = spawn_slow_openai_like_server(Duration::from_millis(600));
    let client = OpenAiChatCompletionClient::from_config(&config).expect("client");
    let request = LlmCompletionRequest {
        model: config.model.clone(),
        system_prompt: config.system_prompt.clone(),
        user_prompt: "return wait".to_string(),
        debug_mode: false,
        max_model_calls: None,
    };
    let started_at = Instant::now();
    let error = client
        .complete(&request)
        .expect_err("request should time out");

    assert_eq!(client.request_timeout_ms(), 200);
    assert!(
        started_at.elapsed() < Duration::from_secs(2),
        "client should fail fast near the configured timeout instead of retrying with a long fallback"
    );
    match error {
        LlmClientError::Http { message } => {
            assert!(
                message.contains("request timed out after 200ms"),
                "unexpected timeout message: {message}"
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn openai_client_retries_single_concurrency_limit_decode_failure() {
    let _env_lock = llm_env_lock().lock().expect("env lock");
    let _diagnostic_guard = EnvVarGuard::capture(ENV_LLM_STREAM_DIAGNOSTICS);
    // SAFETY: The shared environment lock isolates the ordinary SDK contract
    // from the parallel opt-in diagnostic transport test.
    unsafe {
        oasis7_hosted_access::process_env::set_var(ENV_LLM_STREAM_DIAGNOSTICS, "0");
    }

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind flaky openai server");
    let bind = listener.local_addr().expect("listener addr");
    thread::spawn(move || {
        for attempt in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept request");
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut buffer = [0_u8; 4096];
            let _ = stream.read(&mut buffer);
            let event_payload = if attempt == 0 {
                serde_json::json!({
                    "error": {
                        "type": "rate_limit_error",
                        "message": "Concurrency limit exceeded for account, please retry later"
                    }
                })
                .to_string()
            } else {
                serde_json::json!({
                    "type": "response.completed",
                    "sequence_number": 1,
                    "response": {
                        "id": "resp_retry_ok",
                        "object": "response",
                        "created_at": 1,
                        "completed_at": 2,
                        "model": "gpt-test",
                        "output": [{
                            "type": "function_call",
                            "call_id": "call_decision",
                            "name": "agent_submit_decision",
                            "arguments": "{\"decision\":\"wait\"}"
                        }],
                        "status": "completed",
                        "parallel_tool_calls": false
                    }
                })
                .to_string()
            };
            let body = format!("data: {event_payload}\n\n");
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let mut config = base_config();
    config.timeout_ms = 1_000;
    config.base_url = format!("http://{bind}/v1");
    let client = OpenAiChatCompletionClient::from_config(&config).expect("client");
    let request = LlmCompletionRequest {
        model: config.model.clone(),
        system_prompt: config.system_prompt.clone(),
        user_prompt: "return wait".to_string(),
        debug_mode: false,
        max_model_calls: None,
    };

    let result = client.complete(&request).expect("client should retry once");
    assert!(result.output.contains("\"decision\":\"wait\""));
}

#[test]
fn stream_transport_diagnostic_is_structured_and_redacted() {
    let metadata = StreamTransportMetadata {
        http_status: Some(200),
        request_timeout_ms: 30_000,
        response_version: Some("HTTP/1.1".to_string()),
        content_type: Some("text/event-stream; charset=utf-8".to_string()),
        content_encoding: None,
        transfer_encoding: Some("chunked".to_string()),
        content_length: None,
        connection: Some("keep-alive".to_string()),
        frame_count: 7,
        decoded_frame_count: 6,
        elapsed_ms: 21_158,
        nested_transport_cause: "Transport error: error decoding response body Bearer secret-token"
            .to_string(),
    };

    let rendered = format_stream_transport_diagnostics(&metadata);

    assert!(rendered.contains("http_status=200"));
    assert!(rendered.contains("request_timeout_ms=30000"));
    assert!(rendered.contains("response_version=HTTP/1.1"));
    assert!(rendered.contains("content_type=text/event-stream; charset=utf-8"));
    assert!(rendered.contains("content_encoding=absent"));
    assert!(rendered.contains("transfer_encoding=chunked"));
    assert!(rendered.contains("content_length=absent"));
    assert!(rendered.contains("connection=keep-alive"));
    assert!(rendered.contains("frames=7"));
    assert!(rendered.contains("decoded_frames=6"));
    assert!(rendered.contains("elapsed_ms=21158"));
    assert!(rendered.contains("cause=Transport error: error decoding response body"));
    assert!(!rendered.contains("secret-token"));
}

#[test]
fn instrumented_stream_transport_error_reports_response_metadata() {
    let _env_lock = llm_env_lock().lock().expect("env lock");
    let _diagnostic_guard = EnvVarGuard::capture(ENV_LLM_STREAM_DIAGNOSTICS);
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(ENV_LLM_STREAM_DIAGNOSTICS, "1");
    }

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind truncated stream server");
    let bind = listener.local_addr().expect("truncated stream address");
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept truncated stream request");
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request);
        let event = serde_json::json!({
            "type": "response.completed",
            "sequence_number": 1,
            "response": {
                "id": "resp_transport_metadata",
                "object": "response",
                "created_at": 1,
                "completed_at": 2,
                "model": "gpt-test",
                "output": [{
                    "type": "function_call",
                    "call_id": "call_decision",
                    "name": "agent_submit_decision",
                    "arguments": "{\"decision\":\"wait\"}"
                }],
                "status": "completed",
                "parallel_tool_calls": false
            }
        })
        .to_string();
        let body = format!("data: {event}\n\n");
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            body.len() + 32,
            body
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.shutdown(Shutdown::Both);
    });

    let mut config = base_config();
    config.timeout_ms = 1_000;
    config.base_url = format!("http://{bind}/v1");
    let client = OpenAiChatCompletionClient::from_config(&config).expect("client");
    let request = LlmCompletionRequest {
        model: config.model.clone(),
        system_prompt: config.system_prompt.clone(),
        user_prompt: "return wait".to_string(),
        debug_mode: false,
        max_model_calls: Some(1),
    };

    let error = client
        .complete(&request)
        .expect_err("truncated stream should fail");
    match error {
        LlmClientError::Http { message } => {
            assert!(
                message.contains("http_status=200"),
                "unexpected error: {message}"
            );
            assert!(
                message.contains("request_timeout_ms=1000"),
                "unexpected error: {message}"
            );
            assert!(
                message.contains("response_version=HTTP/1.1"),
                "unexpected error: {message}"
            );
            assert!(
                message.contains("content_type=text/event-stream"),
                "unexpected error: {message}"
            );
            assert!(
                message.contains("content_length="),
                "unexpected error: {message}"
            );
            assert!(message.contains("frames=1"), "unexpected error: {message}");
            assert!(
                message.contains("decoded_frames=1"),
                "unexpected error: {message}"
            );
            assert!(
                message.contains("cause=failure_kind=transport reqwest_kind=decode"),
                "unexpected error: {message}"
            );
            assert!(
                message.contains("source_chain=request or response body error"),
                "unexpected error: {message}"
            );
            assert!(
                message.contains("end of file before message length reached"),
                "unexpected error: {message}"
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

pub(super) fn spawn_slow_openai_like_server(response_delay: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind slow openai server");
    let bind = listener.local_addr().expect("listener addr");
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept request");
        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
        let mut buffer = [0_u8; 4096];
        let _ = stream.read(&mut buffer);
        thread::sleep(response_delay);
        let body = serde_json::json!({
            "id": "resp_test",
            "object": "response",
            "model": "gpt-test",
            "output": [],
            "usage": {
                "input_tokens": 1,
                "output_tokens": 1,
                "total_tokens": 2
            }
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes());
    });
    format!("http://127.0.0.1:{}/v1", bind.port())
}
