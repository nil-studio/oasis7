use super::*;
use std::sync::{Arc, Mutex};

pub(super) use super::mock_http::{
    MockHttpResponse, RecordedHttpRequest, RuntimeLiveMockHttpServer, provider_context_response,
    spawn_runtime_live_mock_http_server, spawn_runtime_live_mock_http_server_until_drop,
    spawn_runtime_live_mock_http_server_with_provider_probes,
};

#[cfg(feature = "test_tier_full")]
#[path = "auth_actions_agent_chat.rs"]
mod agent_chat_tests;
#[cfg(feature = "test_tier_full")]
#[path = "auth_actions_authoritative_recovery.rs"]
mod authoritative_recovery_tests;
#[cfg(feature = "test_tier_full")]
#[path = "auth_actions_claims.rs"]
mod claim_action_tests;

pub(super) fn lock_shared_script_minimal_server() -> SharedServerFeedbackReset<'static> {
    super::tests_support::lock_shared_script_minimal_server()
}

#[cfg(feature = "test_tier_full")]
#[test]
fn runtime_script_mode_rejects_agent_chat_gameplay_actions_and_blocks_step_control() {
    let mut server = lock_shared_script_minimal_server();
    let agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("seed agent");

    let chat_err = server
        .handle_agent_chat(crate::viewer::AgentChatRequest {
            agent_id: agent_id.clone(),
            player_id: Some("player-a".to_string()),
            public_key: None,
            auth: None,
            message: "hello".to_string(),
            intent_tick: None,
            intent_seq: None,
            world_id: None,
            reorg_epoch: None,
            authority_scope: None,
            replaces_intent_id: None,
            canonical_authority: None,
        })
        .expect_err("script mode should reject chat");
    assert_eq!(chat_err.code, "llm_mode_required");

    let (public_key, private_key) = test_signer(87);
    let action_request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: "build_factory_smelter_mk1".to_string(),
            target_agent_id: agent_id,
            actor_agent_id: None,
            player_id: "player-a".to_string(),
            public_key: None,
            auth: None,
        },
        87,
        public_key.as_str(),
        private_key.as_str(),
    );
    let action_err = server
        .handle_gameplay_action(action_request)
        .expect_err("script mode should reject gameplay actions");
    assert_eq!(action_err.code, "llm_mode_required");

    let (mut writer, client) = test_writer_pair();
    let mut session = RuntimeLiveSession::new();
    server
        .apply_control_mode(
            LiveControl::Step { count: 1 },
            Some(1),
            &mut session,
            &mut writer,
        )
        .expect("control handled");
    writer.flush().expect("flush response");

    let ack =
        read_control_completion_ack(&client, Duration::from_millis(250)).expect("blocked step ack");
    assert_eq!(ack.status, ControlCompletionStatus::Blocked);
    assert_eq!(ack.error_code.as_deref(), Some("llm_mode_required"));
    assert!(
        ack.error_message
            .as_deref()
            .is_some_and(|message| message.contains("--llm"))
    );

    let feedback = server
        .latest_player_gameplay_feedback
        .as_ref()
        .expect("blocked feedback recorded");
    assert_eq!(feedback.stage, "blocked");
    assert!(
        feedback
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("--llm"))
    );
}

// Offline gameplay initializes the runner *before* checking auth. Clearing
// feedback or removing credentials cannot unregister its existing agents.
// Give each case its own process, including an empty configuration directory
// because LlmAgentConfig consults the local file before the environment.
fn in_isolated_llm_case(case: &str) -> bool {
    const CHILD: &str = "OASIS7_ISOLATED_VIEWER_LLM_CASE";
    if std::env::var(CHILD).as_deref() == Ok(case) {
        return true;
    }
    let module = module_path!().split_once("::").expect("test module").1;
    let dir = runtime_live_temp_dir(case);
    let result = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .arg("--exact")
        .arg(format!("{module}::{case}"))
        .env_clear()
        // CI runs test artifacts from a bundle with its own library path.
        .envs(
            [
                "LD_LIBRARY_PATH",
                "DYLD_LIBRARY_PATH",
                "PATH",
                "SystemRoot",
                "RUST_MIN_STACK",
            ]
            .into_iter()
            .filter_map(|key| std::env::var_os(key).map(|value| (key, value))),
        )
        .env(CHILD, case)
        .current_dir(&dir)
        .output();
    std::fs::remove_dir_all(dir).expect("remove isolated test directory");
    let output = result.expect("launch isolated Viewer case");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "isolated {case} failed: {stdout} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

fn assert_missing_provider(reason: Option<&str>) {
    let reason = reason.expect("missing provider must have a diagnostic");
    // Only report the stage, never provider URLs, credentials or payloads.
    let stage = if reason.starts_with("runtime live shadow kernel rebuild failed")
        || reason == "canonical Agent observation unavailable"
    {
        "shadow kernel sync"
    } else if reason.contains("MissingEnv") {
        "runner configuration (missing setting)"
    } else if reason.contains("llm init failed for") {
        "runner configuration (other)"
    } else if reason.contains("configured and reachable LLM provider") {
        "provider initialization"
    } else {
        "decision or unexpected error"
    };
    assert!(
        reason.contains("configured and reachable LLM provider")
            && reason.contains("llm init failed for")
            && reason.contains("MissingEnv"),
        "expected missing credentials during LLM initialization; got {stage}"
    );
}

#[test]
fn runtime_llm_mode_enforces_player_id_auth_proof_and_session_registration() {
    if !in_isolated_llm_case(
        "runtime_llm_mode_enforces_player_id_auth_proof_and_session_registration",
    ) {
        return;
    }
    let _guard = lock_test_llm_env();
    let mut server = lock_shared_unconfigured_llm_minimal_server();
    let agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("seed agent");

    for player_id in [None, Some(String::new()), Some(" \t".into())] {
        let error = server
            .handle_agent_chat(crate::viewer::AgentChatRequest {
                agent_id: agent_id.clone(),
                player_id,
                public_key: None,
                auth: None,
                message: "hello".into(),
                intent_tick: None,
                intent_seq: None,
                world_id: None,
                reorg_epoch: None,
                authority_scope: None,
                replaces_intent_id: None,
                canonical_authority: None,
            })
            .expect_err("chat requires a player identity before authentication");
        assert_eq!(error.code, "player_id_required");
        assert_eq!(error.agent_id.as_deref(), Some(agent_id.as_str()));
    }

    let auth_err = server
        .handle_gameplay_action(crate::viewer::GameplayActionRequest {
            action_id: "build_factory_smelter_mk1".to_string(),
            target_agent_id: agent_id.clone(),
            actor_agent_id: None,
            player_id: "player-a".to_string(),
            public_key: None,
            auth: None,
        })
        .expect_err("missing auth should fail");
    assert_eq!(auth_err.code, "auth_proof_required");

    let (public_key, private_key) = test_signer(24);
    let request = signed_agent_chat_request(
        crate::viewer::AgentChatRequest {
            agent_id,
            player_id: Some("player-a".to_string()),
            public_key: None,
            auth: None,
            message: "hello".to_string(),
            intent_tick: Some(1),
            intent_seq: Some(2),
            world_id: None,
            reorg_epoch: None,
            authority_scope: None,
            replaces_intent_id: None,
            canonical_authority: None,
        },
        1,
        public_key.as_str(),
        private_key.as_str(),
    );
    let session_err = server
        .handle_agent_chat(request)
        .expect_err("session register should be required before agent chat");
    assert_eq!(session_err.code, "session_not_found");
}

#[test]
fn runtime_step_control_reports_llm_init_failed_when_provider_unavailable() {
    if !in_isolated_llm_case(
        "runtime_step_control_reports_llm_init_failed_when_provider_unavailable",
    ) {
        return;
    }
    let mut server = lock_shared_unconfigured_llm_minimal_server();
    let (mut writer, client) = test_writer_pair();
    let mut session = RuntimeLiveSession::new();

    server
        .apply_control_mode(
            LiveControl::Step { count: 1 },
            Some(7),
            &mut session,
            &mut writer,
        )
        .expect("control handled");
    writer.flush().expect("flush response");

    let ack = read_control_completion_ack(&client, Duration::from_millis(250))
        .expect("blocked init failure ack");
    assert_eq!(ack.status, ControlCompletionStatus::Blocked);
    assert_eq!(ack.error_code.as_deref(), Some("llm_init_failed"));
    assert_eq!(ack.request_id, 7);
    assert_missing_provider(ack.error_message.as_deref());

    let feedback = server
        .latest_player_gameplay_feedback
        .as_ref()
        .expect("blocked feedback recorded");
    assert_eq!(feedback.stage, "blocked");
    assert_missing_provider(feedback.reason.as_deref());
    assert!(
        feedback.reason == ack.error_message,
        "ACK and feedback reasons differ"
    );
}

#[test]
fn runtime_background_play_stops_when_llm_access_is_unavailable() {
    if !in_isolated_llm_case("runtime_background_play_stops_when_llm_access_is_unavailable") {
        return;
    }
    let mut server = lock_shared_unconfigured_llm_minimal_server();
    let baseline_time = server.world.state().time;
    let (mut writer, _client) = test_writer_pair();
    let mut session = RuntimeLiveSession::new();
    session.playing = true;

    server
        .advance_runtime(&mut session, &mut writer, "play", 1, None, false)
        .expect("play loop handled");

    assert!(
        !session.playing,
        "background play should stop without LLM access"
    );
    assert_eq!(
        server.world.state().time,
        baseline_time,
        "background play must not advance world time without active LLM access"
    );
    let feedback = server
        .latest_player_gameplay_feedback
        .as_ref()
        .expect("blocked feedback recorded");
    assert_eq!(feedback.action, "play");
    assert_eq!(feedback.stage, "blocked");
    assert_missing_provider(feedback.reason.as_deref());
}

#[cfg(feature = "test_tier_full")]
#[test]
fn runtime_background_play_tolerates_transient_llm_failure_after_confirmed_progress() {
    let _guard = runtime_provider_env_lock().lock().expect("env lock");
    clear_runtime_provider_env();
    let request_count = Arc::new(Mutex::new(0_usize));
    let base_url = spawn_runtime_live_mock_http_server(3, {
        let request_count = Arc::clone(&request_count);
        move |request| {
            let count = if request.path == "/v1/world-simulator/decision-context" {
                let mut count = request_count.lock().expect("request count lock");
                *count += 1;
                *count
            } else {
                0
            };
            match (request.method.as_str(), request.path.as_str(), count) {
                ("POST", "/v1/world-simulator/decision-context", 1) => {
                    let decoded: crate::simulator::ContinuousAgentRequestContextV1 =
                        serde_json::from_slice(request.body.as_slice())
                            .expect("decode outer decision request");
                    let response = crate::simulator::DecisionResponse {
                        decision: crate::simulator::ProviderDecision::Act {
                            action_ref: "move_agent".to_string(),
                            action: oasis7_simulator::Action::MoveAgent {
                                agent_id: decoded
                                    .base_decision_request
                                    .observation
                                    .agent_id
                                    .clone(),
                                to: decoded
                                    .base_decision_request
                                    .observation
                                    .observation
                                    .self_state
                                    .location_ref
                                    .clone(),
                            },
                        },
                        module_command: None,
                        provider_error: None,
                        diagnostics: crate::simulator::ProviderDiagnostics::default(),
                        trace_payload: crate::simulator::ProviderTraceEnvelope::default(),
                        memory_write_intents: Vec::new(),
                    };
                    MockHttpResponse {
                        status_code: 200,
                        body: serde_json::to_string(&provider_context_response(&decoded, response))
                            .expect("encode outer decision response"),
                    }
                }
                ("POST", "/v1/world-simulator/feedback-context", 0) => {
                    let feedback: crate::simulator::FeedbackEnvelopeV1 =
                        serde_json::from_slice(request.body.as_slice())
                            .expect("decode Runtime feedback");
                    assert_eq!(
                        feedback.status, "committed",
                        "the initial provider action should retain its captured base"
                    );
                    assert!(feedback.runtime_receipt_id.is_some());
                    MockHttpResponse {
                        status_code: 200,
                        body: serde_json::json!({"ok": true}).to_string(),
                    }
                }
                ("POST", "/v1/world-simulator/decision-context", _) => MockHttpResponse {
                    status_code: 503,
                    body: serde_json::json!({
                        "ok": false,
                        "error": "provider temporarily unavailable"
                    })
                    .to_string(),
                },
                _ => MockHttpResponse {
                    status_code: 404,
                    body: serde_json::json!({"ok": false, "error": "not_found"}).to_string(),
                },
            }
        }
    });
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_DECISION_SOURCE_ENV,
            "provider_backed",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(VIEWER_AGENT_PROVIDER_URL_ENV, base_url);
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_PROVIDER_PROFILE_ENV,
            "oasis7_p0_low_freq_npc",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_EXECUTION_LANE_ENV,
            "player_parity",
        );
    }

    let test_world_id = format!("live-runtime-{}", WorldScenario::Minimal.as_str());
    let test_finality_block_hash =
        crate::simulator::h_v1("oasis7.viewer.test.finality-block.v1", &test_world_id).to_string();
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm)
            .with_test_cognition_runtime_binding(
                "main",
                0,
                Some(test_finality_block_hash),
                "verified",
                0,
            ),
    )
    .expect("runtime server");
    server
        .world
        .test_world_mut()
        .install_test_provider_capability_fixture("agent-0")
        .expect("install Runtime provider capability fixture");
    let (mut writer, _client) = test_writer_pair();
    let mut session = RuntimeLiveSession::new();
    session.playing = true;

    let progress_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    server
        .advance_runtime(&mut session, &mut writer, "play", 1, None, false)
        .expect("first background play tick advances");
    while server.confirmed_player_gameplay_progress_time.is_none()
        && std::time::Instant::now() < progress_deadline
    {
        server
            .advance_runtime(&mut session, &mut writer, "play", 1, None, false)
            .expect("background play progress polling should be tolerated");
        if server.confirmed_player_gameplay_progress_time.is_none() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    let progress_confirmed = server.confirmed_player_gameplay_progress_time.is_some();
    let advanced_time = server.world.state().time;
    let baseline_journal_len = server.world.test_world().journal().events.len();

    let mut failure_observed = false;
    let failure_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !failure_observed && std::time::Instant::now() < failure_deadline {
        server
            .advance_runtime(&mut session, &mut writer, "play", 1, None, false)
            .expect("transient provider failure should be tolerated");
        if session.transient_play_failures == 1 {
            failure_observed = true;
        } else {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    clear_runtime_provider_env();
    drop(_guard);

    assert!(
        progress_confirmed,
        "successful background play should confirm gameplay progress"
    );
    assert!(
        failure_observed,
        "async provider failure should be observed"
    );
    assert!(
        session.playing,
        "background play should remain active during transient failure budget"
    );
    assert_eq!(session.transient_play_failures, 1);
    assert!(
        server.world.state().time == advanced_time,
        "the Runtime base must remain stable while the transient provider response is pending"
    );
    assert!(
        !server.world.test_world().journal().events[baseline_journal_len..]
            .iter()
            .any(|event| matches!(
                event.body,
                crate::runtime::WorldEventBody::Domain(
                    crate::runtime::DomainEvent::ActionAccepted { .. }
                ) | crate::runtime::WorldEventBody::EffectQueued(_)
                    | crate::runtime::WorldEventBody::ReceiptAppended(_)
            )),
        "transient provider failure must not create an action, effect, or receipt"
    );
    let feedback = server
        .latest_player_gameplay_feedback
        .as_ref()
        .expect("blocked feedback recorded");
    assert_eq!(feedback.action, "play");
    assert_eq!(feedback.stage, "blocked");
    assert!(
        feedback
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("provider temporarily unavailable"))
    );
}

#[path = "auth_actions_background_and_rebind_tests.rs"]
mod background_and_rebind_tests;
