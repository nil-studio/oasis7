use super::recovery_ledger::{
    RECOVERY_METRIC_SCHEMA_VERSION, RecoveryActionEvidence, RecoveryErrorEvidence, RecoveryEvent,
    RecoveryLedger, RecoveryLineage, assess_recovery_events, metric_summary,
};
use super::*;
use oasis7_agent_api::{FeedbackEnvelopeV1, cognition_response_digest};
use oasis7_provider_decision::decision_provider::{
    DecisionProvider, DecisionResponse, golden_decision_provider_fixtures,
};
use oasis7_provider_decision::provider_loopback_http::ContinuousAgentResponseContextV1;
use oasis7_simulator::Action;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[path = "target_context_legacy_tests.rs"]
mod target_context_legacy_tests;

#[path = "provider_info_tests.rs"]
mod provider_info_tests;

const ORIGIN_DIGEST: &str =
    "blake3:0000000000000000000000000000000000000000000000000000000000000000";
const SECOND_ORIGIN_DIGEST: &str =
    "blake3:1111111111111111111111111111111111111111111111111111111111111111";
const RECOVERY_DIGEST: &str =
    "blake3:2222222222222222222222222222222222222222222222222222222222222222";

#[test]
fn parse_options_accepts_provider_loopback_http() {
    let options = parse_options(
        [
            "--provider",
            "provider_loopback_http",
            "--scenario-id",
            "P0-002",
            "--benchmark-run-id",
            "run-1",
            "--agent-provider-url",
            "http://127.0.0.1:5841",
            "--out-dir",
            ".tmp/parity",
        ]
        .into_iter(),
    )
    .expect("parse options");
    assert_eq!(options.provider, BenchProviderKind::ProviderLoopbackHttp);
    assert_eq!(options.scenario_id, "P0-002");
    assert_eq!(options.benchmark_run_id, "run-1");
    assert_eq!(
        options.provider_base_url.as_deref(),
        Some("http://127.0.0.1:5841")
    );
    assert_eq!(
        options.agent_provider_profile,
        DEFAULT_PROVIDER_AGENT_PROFILE
    );
}

#[test]
fn parse_options_rejects_provider_loopback_http_without_base_url() {
    let err = parse_options(
        [
            "--provider",
            "provider_loopback_http",
            "--benchmark-run-id",
            "run-1",
        ]
        .into_iter(),
    )
    .expect_err("missing base url should fail");
    assert!(err.contains("--agent-provider-url"));
}

#[test]
fn parse_options_accepts_custom_provider_agent_profile() {
    let options = parse_options(
        [
            "--provider",
            "provider_loopback_http",
            "--benchmark-run-id",
            "run-2",
            "--agent-provider-url",
            "http://127.0.0.1:5841",
            "--agent-provider-profile",
            "oasis7_p1_memory_loop",
        ]
        .into_iter(),
    )
    .expect("parse custom profile");
    assert_eq!(options.agent_provider_profile, "oasis7_p1_memory_loop");
}

#[test]
fn parse_options_defaults_use_real_provider_timeout_budget() {
    let options =
        parse_options(["--benchmark-run-id", "run-defaults"].into_iter()).expect("parse defaults");
    assert_eq!(options.timeout_ms, 15_000);
    assert_eq!(options.agent_provider_connect_timeout_ms, 15_000);
}

#[test]
fn builtin_parity_short_term_goal_matches_memory_summary() {
    assert_eq!(
        builtin_parity_short_term_goal("P0-001").as_deref(),
        parity_memory_summary("P0-001")
    );
    assert_eq!(builtin_parity_short_term_goal("unknown"), None);
}

fn sample_patrol_observation() -> Observation {
    Observation {
        time: 7,
        agent_id: "agent-1".to_string(),
        pos: oasis7_agent_api::world_action::GeoPos {
            x_cm: 0,
            y_cm: 0,
            z_cm: 0,
        },
        self_resources: Default::default(),
        visibility_range_cm: 1_000,
        visible_agents: Vec::new(),
        visible_locations: vec![
            oasis7_simulator::ObservedLocation {
                location_id: "loc-1".to_string(),
                name: "base".to_string(),
                pos: oasis7_agent_api::world_action::GeoPos {
                    x_cm: 0,
                    y_cm: 0,
                    z_cm: 0,
                },
                profile: Default::default(),
                distance_cm: 0,
            },
            oasis7_simulator::ObservedLocation {
                location_id: "loc-2".to_string(),
                name: "neighbor".to_string(),
                pos: oasis7_agent_api::world_action::GeoPos {
                    x_cm: 100,
                    y_cm: 0,
                    z_cm: 0,
                },
                profile: Default::default(),
                distance_cm: 100,
            },
        ],
        module_lifecycle: Default::default(),
        module_market: Default::default(),
        power_market: Default::default(),
        social_state: Default::default(),
    }
}

#[test]
fn builtin_parity_guardrail_reroutes_non_patrol_decisions_and_keeps_valid_move() {
    let observation = sample_patrol_observation();
    let valid_move = AgentDecision::Act(Action::MoveAgent {
        agent_id: "agent-1".to_string(),
        to: "loc-2".to_string(),
    });
    for (candidate, expected_note_substr) in [
        (AgentDecision::Wait, Some("builtin_parity_guardrail")),
        (
            AgentDecision::Act(Action::HarvestRadiation {
                agent_id: "agent-1".to_string(),
                max_amount: 3,
            }),
            Some("act:other"),
        ),
        (valid_move.clone(), None),
    ] {
        let (rewritten, note) =
            apply_builtin_parity_guardrail("P0-001", "agent-1", &observation, candidate);
        assert_eq!(rewritten, valid_move);
        match expected_note_substr {
            Some(substr) => assert!(note.unwrap_or_default().contains(substr)),
            None => assert_eq!(note, None),
        }
    }
}

#[test]
fn parity_target_context_is_production_valid() {
    let fixture = golden_decision_provider_fixtures()
        .into_iter()
        .next()
        .expect("golden parity fixture");
    let observation = sample_patrol_observation();
    let (turn_context, request_context) = build_target_context(
        fixture.request,
        &observation,
        fixture.fixture_id.as_str(),
        "parity-session-test",
        0,
    );

    assert_eq!(turn_context.request_digest, request_context.request_digest);
    request_context
        .validate_production_lane()
        .expect("parity target request must satisfy the production lane");
    turn_context
        .validate_for_agent("agent-1")
        .expect("parity target turn context must retain actor identity");
}

#[test]
fn parity_target_context_starts_each_logical_turn_at_transport_attempt_one() {
    let fixture = golden_decision_provider_fixtures()
        .into_iter()
        .next()
        .expect("golden parity fixture");
    let observation = sample_patrol_observation();
    let (_, request_context) = build_target_context(
        fixture.request,
        &observation,
        fixture.fixture_id.as_str(),
        "parity-session-transport-attempt-test",
        7,
    );

    assert_eq!(request_context.retry_seq, 1);
    assert_eq!(
        request_context.transport_attempt, 1,
        "a fresh logical turn must not inherit the previous turn's transport attempt"
    );
}

#[test]
fn summary_exit_codes_and_local_smoke_certification_invariants_hold() {
    assert_eq!(exit_code_for_status("passed"), 0);
    assert_ne!(exit_code_for_status("blocked"), 0);
    assert_ne!(exit_code_for_status("failed"), 0);
    assert_eq!(LOCAL_EXECUTION_AUTHORITY, "simulator_world_kernel");
    assert_eq!(RUNTIME_CERTIFICATION_STATUS, "not_certified");
    assert!(RUNTIME_CERTIFICATION_REASON.contains("local simulator smoke"));
}

#[test]
fn parity_target_context_semantic_retry_increments_and_binds_origin() {
    let fixture = golden_decision_provider_fixtures()
        .into_iter()
        .next()
        .expect("golden parity fixture");
    let observation = sample_patrol_observation();
    let (_, first_request) = build_target_context(
        fixture.request.clone(),
        &observation,
        fixture.fixture_id.as_str(),
        "parity-session-retry-test",
        0,
    );
    let origin = RecoveryLineage {
        agent_id: first_request.agent_subject.clone(),
        agent_session_id: first_request.agent_session_id.clone(),
        recovery_chain_id: "parity-recovery-chain:retry-test".to_string(),
        agent_turn_id: first_request.agent_turn_id.clone(),
        decision_request_id: first_request.decision_request_id.clone(),
        request_digest: first_request.request_digest.to_string(),
    };
    let (retry_turn, retry_request) = target_context::build_target_context_for_retry(
        fixture.request,
        &observation,
        fixture.fixture_id.as_str(),
        "parity-session-retry-test",
        1,
        2,
        &origin,
    );

    assert_eq!(retry_request.retry_seq, 2);
    assert_ne!(retry_request.agent_turn_id, origin.agent_turn_id);
    assert_ne!(
        retry_request.decision_request_id,
        origin.decision_request_id
    );
    assert_ne!(
        retry_request.continuation_digest,
        first_request.continuation_digest
    );
    assert_ne!(retry_request.request_digest, first_request.request_digest);
    let continuation = retry_turn
        .continuation
        .as_ref()
        .expect("semantic retry must carry a continuation proposal");
    assert_eq!(continuation.origin_turn_id, origin.agent_turn_id);
    assert_eq!(continuation.origin_request_digest, origin.request_digest);
    retry_request
        .validate_production_lane()
        .expect("semantic retry request must remain production-valid");
    retry_turn
        .validate_for_agent("agent-1")
        .expect("semantic retry turn must remain agent-valid");
}

#[test]
fn parity_target_route_round_trip_uses_outer_context_endpoints() {
    let fixture = golden_decision_provider_fixtures()
        .into_iter()
        .next()
        .expect("golden parity fixture");
    let observation = sample_patrol_observation();
    let (turn_context, request_context) = build_target_context(
        fixture.request,
        &observation,
        fixture.fixture_id.as_str(),
        "parity-session-route-test",
        0,
    );
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind route test listener");
    let bind = listener.local_addr().expect("route test listener address");
    let paths = Arc::new(Mutex::new(Vec::<String>::new()));
    let paths_for_server = Arc::clone(&paths);
    let response_context = request_context.clone();
    let serve = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept route request");
            let mut request = [0_u8; 8 * 1024];
            let bytes = stream.read(&mut request).expect("read route request");
            let request_text = String::from_utf8_lossy(&request[..bytes]);
            let path = request_text
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or_default()
                .to_string();
            paths_for_server
                .lock()
                .expect("route test path lock")
                .push(path.clone());
            let body = if path == "/v1/world-simulator/decision-context" {
                let base_response = DecisionResponse::wait("parity-route-test-provider");
                serde_json::to_string(&ContinuousAgentResponseContextV1 {
                    base_decision_response: base_response.clone(),
                    context_discriminator: response_context.context_discriminator.clone(),
                    context_version: response_context.context_version,
                    agent_session_id: response_context.agent_session_id.clone(),
                    agent_turn_id: response_context.agent_turn_id.clone(),
                    decision_request_id: response_context.decision_request_id.clone(),
                    retry_seq: response_context.retry_seq,
                    transport_attempt: response_context.transport_attempt,
                    request_digest: response_context.request_digest.clone(),
                    response_digest: cognition_response_digest(&base_response),
                })
                .expect("encode route test response")
            } else {
                r#"{"ok":true}"#.to_string()
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream
                .write_all(response.as_bytes())
                .expect("write route test response");
        }
    });

    let mut adapter = ProviderLoopbackAdapter::new(&format!("http://{bind}"), None, 5_000)
        .expect("create loopback adapter");
    let response = adapter
        .decide_with_continuous_request_context(
            &request_context.base_decision_request,
            &turn_context,
            &request_context,
        )
        .expect("target decision-context request");
    assert_eq!(response.request_digest, request_context.request_digest);
    adapter
        // This is a route-only smoke probe. A local simulator run has no
        // Runtime receipt, so it must use a non-committed disposition here.
        .push_continuous_feedback(&FeedbackEnvelopeV1 {
            feedback_id: "parity-route-test-feedback".to_string(),
            feedback_seq: 1,
            agent_subject: "agent-1".to_string(),
            agent_session_id: request_context.agent_session_id.clone(),
            agent_turn_id: request_context.agent_turn_id.clone(),
            decision_request_id: request_context.decision_request_id.clone(),
            candidate_action_id: None,
            runtime_receipt_id: None,
            status: "failed".to_string(),
            request_digest: request_context.request_digest.clone(),
            reject_reason: Some("local_simulator_smoke_not_runtime_certified".to_string()),
            provenance: "runtime_authoritative".to_string(),
        })
        .expect("target feedback-context request");
    serve.join().expect("route test server should finish");

    assert_eq!(
        *paths.lock().expect("route test path lock"),
        vec![
            "/v1/world-simulator/decision-context".to_string(),
            "/v1/world-simulator/feedback-context".to_string(),
        ]
    );
}

#[test]
fn parse_options_accepts_provider_player_parity_execution_mode() {
    let options = parse_options(
        [
            "--provider",
            "provider_loopback_http",
            "--benchmark-run-id",
            "run-3",
            "--agent-provider-url",
            "http://127.0.0.1:5841",
            "--execution-mode",
            "player_parity",
        ]
        .into_iter(),
    )
    .expect("parse parity execution mode");
    assert_eq!(options.execution_mode, ProviderExecutionMode::PlayerParity);
}

#[test]
fn parse_options_rejects_builtin_player_parity_execution_mode() {
    let err = parse_options(
        [
            "--provider",
            "builtin",
            "--benchmark-run-id",
            "run-4",
            "--execution-mode",
            "player_parity",
        ]
        .into_iter(),
    )
    .expect_err("builtin parity mode should fail");
    assert!(err.contains("provider_loopback_http"));
}

#[test]
fn scenario_goal_completed_uses_p0_rules() {
    let mut action_kind_counts = BTreeMap::new();
    action_kind_counts.insert("move_agent".to_string(), 3);
    assert!(scenario_goal_completed(
        "P0-001",
        &action_kind_counts,
        &BTreeMap::new(),
        0,
        &metric_summary(0, 0),
    ));

    action_kind_counts.clear();
    action_kind_counts.insert("simple_interact".to_string(), 1);
    assert!(scenario_goal_completed(
        "P0-004",
        &action_kind_counts,
        &BTreeMap::new(),
        0,
        &metric_summary(0, 0),
    ));
    assert!(!scenario_goal_completed(
        "P0-004",
        &action_kind_counts,
        &BTreeMap::new(),
        1,
        &metric_summary(0, 0),
    ));
}

fn recovery_lineage(
    agent_id: &str,
    session_id: &str,
    chain_id: &str,
    turn_id: &str,
    request_id: &str,
    request_digest: &str,
) -> RecoveryLineage {
    RecoveryLineage {
        agent_id: agent_id.to_string(),
        agent_session_id: session_id.to_string(),
        recovery_chain_id: chain_id.to_string(),
        agent_turn_id: turn_id.to_string(),
        decision_request_id: request_id.to_string(),
        request_digest: request_digest.to_string(),
    }
}

fn recovery_error(lineage: RecoveryLineage) -> RecoveryErrorEvidence {
    RecoveryErrorEvidence {
        error_code: "timeout".to_string(),
        lineage,
    }
}

fn recovery_action(
    origin: RecoveryLineage,
    recovery_turn: &str,
    recovery_request: &str,
    recovery_digest: &str,
    action_id: u64,
) -> RecoveryActionEvidence {
    let lineage = recovery_lineage(
        &origin.agent_id,
        &origin.agent_session_id,
        &origin.recovery_chain_id,
        recovery_turn,
        recovery_request,
        recovery_digest,
    );
    RecoveryActionEvidence {
        lineage,
        origin,
        action_id,
        authority_ref: format!("fixture-action://action-{action_id}"),
        retry_seq: 2,
    }
}

fn recovery_ledger_with_error_and_resolution(resolution_count: usize) -> RecoveryLedger {
    let mut ledger = RecoveryLedger::new("sample-recovery");
    let origin = recovery_lineage(
        "agent-1",
        "session-1",
        "chain-1",
        "turn-1",
        "request-1",
        ORIGIN_DIGEST,
    );
    ledger.record_recoverable_error(recovery_error(origin.clone()));
    for index in 0..resolution_count {
        let _ = ledger.record_action_committed(recovery_action(
            origin.clone(),
            &format!("turn-{}", index + 2),
            &format!("request-{}", index + 2),
            RECOVERY_DIGEST,
            index as u64 + 1,
        ));
    }
    ledger
}

#[path = "parity_summary_and_cli_tests.rs"]
mod parity_summary_and_cli_tests;

#[test]
fn write_jsonl_and_write_json_replace_atomically_without_leaking_temp_files() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("time")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("oasis7-parity-bench-io-{unique}"));
    let jsonl_path = dir.join("trace.jsonl");
    write_jsonl(&jsonl_path, &[]).expect("initial empty jsonl");
    assert_eq!(std::fs::read(&jsonl_path).expect("read jsonl"), b"");

    let dir_collision = dir.join("collide.jsonl");
    std::fs::create_dir_all(&dir_collision).expect("create colliding dir");
    assert!(write_jsonl(&dir_collision, &[]).is_err());

    let leaked = std::fs::read_dir(&dir)
        .expect("read dir")
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .count();
    assert_eq!(leaked, 0);
    let _ = std::fs::remove_dir_all(&dir);
}
