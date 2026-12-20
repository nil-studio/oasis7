use std::env;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{SystemTime, UNIX_EPOCH};

use super::super::{
    ChainP2pStatusSnapshot, ChainRecoverySnapshot, chain_error_code_for_state,
    execute_gui_agent_action, finalize_chain_start_outcome, gui_agent_capabilities_response,
    query_chain_status_endpoint, snapshot_from_state,
};
use super::*;

#[test]
fn gui_agent_capabilities_include_expected_actions_and_targets() {
    let capabilities = gui_agent_capabilities_response(false);
    let encoded = serde_json::to_value(&capabilities).expect("serialize capabilities");
    let actions = encoded
        .get("actions")
        .and_then(serde_json::Value::as_array)
        .expect("actions array");
    let contains_action = |name: &str| {
        actions
            .iter()
            .any(|item| item.as_str().is_some_and(|value| value == name))
    };
    assert!(contains_action("start_game"));
    assert!(!contains_action("set_chain_network_tier"));
    assert!(contains_action("submit_transfer"));
    assert!(contains_action("query_explorer_mempool"));

    let query_targets = encoded
        .get("query_targets")
        .and_then(serde_json::Value::as_array)
        .expect("query_targets array");
    assert!(query_targets.iter().any(|target| {
        target.get("id").and_then(serde_json::Value::as_str) == Some("transfer.status")
    }));
}

#[test]
fn gui_agent_set_chain_network_tier_updates_config_manifest() {
    let mut state = ServiceState::new(
        "launcher".to_string(),
        "chain".to_string(),
        LauncherConfig::default(),
    );
    state.node_operator = true;
    state.updated_at_unix_ms = 0;

    let response = execute_gui_agent_action(
        &mut state,
        br#"{"action":"set_chain_network_tier","payload":{"tier":"mainnet"}}"#,
        Some("127.0.0.1"),
    );
    let encoded = serde_json::to_value(&response).expect("serialize response");

    assert_eq!(encoded["ok"], serde_json::json!(true));
    assert_eq!(
        encoded["action"],
        serde_json::json!("set_chain_network_tier")
    );
    assert_eq!(
        encoded["state"]["config"]["chain_network_tier"],
        serde_json::json!("mainnet")
    );
    assert_eq!(
        encoded["state"]["config"]["chain_network_tier_manifest"],
        serde_json::json!(
            repo_root_dir()
                .join("doc/testing/templates/network-tier-mainnet.example.json")
                .to_string_lossy()
                .to_string()
        )
    );
    assert_eq!(state.config.chain_network_tier, "mainnet");
    assert!(state.updated_at_unix_ms > 0);
}

#[test]
fn gui_agent_action_rejects_unknown_action_with_invalid_request() {
    let mut state = ServiceState::new(
        "launcher".to_string(),
        "chain".to_string(),
        LauncherConfig::default(),
    );

    let response = execute_gui_agent_action(
        &mut state,
        br#"{"action":"unknown_action","payload":null}"#,
        Some("127.0.0.1"),
    );
    let encoded = serde_json::to_value(&response).expect("serialize response");

    assert_eq!(encoded["ok"], serde_json::json!(false));
    assert_eq!(encoded["action"], serde_json::json!("unknown_action"));
    assert_eq!(encoded["error_code"], serde_json::json!("invalid_request"));
    assert!(encoded.get("state").is_some());
}

#[test]
fn gui_agent_query_chain_disabled_returns_structured_error() {
    let config = LauncherConfig {
        chain_enabled: false,
        ..LauncherConfig::default()
    };
    let mut state = ServiceState::new("launcher".to_string(), "chain".to_string(), config);

    let response = execute_gui_agent_action(
        &mut state,
        br#"{"action":"query_transfer_accounts","payload":null}"#,
        Some("127.0.0.1"),
    );
    let encoded = serde_json::to_value(&response).expect("serialize response");

    assert_eq!(encoded["ok"], serde_json::json!(false));
    assert_eq!(
        encoded["action"],
        serde_json::json!("query_transfer_accounts")
    );
    assert_eq!(encoded["error_code"], serde_json::json!("chain_disabled"));
    assert!(
        encoded
            .get("data")
            .and_then(|value| value.get("error_code"))
            .is_some()
    );
    assert!(encoded.get("state").is_some());
}

#[test]
fn gui_agent_action_response_includes_state_snapshot_fields() {
    let mut state = ServiceState::new(
        "launcher".to_string(),
        "chain".to_string(),
        LauncherConfig::default(),
    );

    let response = execute_gui_agent_action(
        &mut state,
        br#"{"action":"stop_game","payload":null}"#,
        Some("127.0.0.1"),
    );
    let encoded = serde_json::to_value(&response).expect("serialize response");

    assert_eq!(encoded["ok"], serde_json::json!(true));
    assert_eq!(encoded["action"], serde_json::json!("stop_game"));
    assert!(encoded.get("error_code").is_none());
    assert!(encoded.get("state").is_some());
    assert!(
        encoded
            .get("state")
            .and_then(|value| value.get("status"))
            .and_then(serde_json::Value::as_str)
            .is_some()
    );
    assert!(
        encoded
            .get("state")
            .and_then(|value| value.get("chain_status"))
            .and_then(serde_json::Value::as_str)
            .is_some()
    );
}

#[test]
fn finalize_chain_start_outcome_reports_stale_execution_world() {
    let mut state = ServiceState::new(
        "launcher".to_string(),
        "chain".to_string(),
        LauncherConfig::default(),
    );
    state.chain_runtime_status =
        ChainRuntimeStatus::StaleExecutionWorld("stale execution world detected".to_string());
    state.chain_recovery = Some(ChainRecoverySnapshot {
        error_code: "stale_execution_world".to_string(),
        reason: "stale execution world detected".to_string(),
        node_id: "viewer-live-node".to_string(),
        execution_world_dir: "output/chain-runtime/viewer-live-node/reward-runtime-execution-world"
            .to_string(),
        recovery_mode: "fresh_node_id".to_string(),
        reset_required: false,
        fresh_node_id: "viewer-live-node-fresh-1".to_string(),
        fresh_chain_status_bind: "127.0.0.1:5122".to_string(),
        suggested_config: LauncherConfig {
            chain_node_id: "viewer-live-node-fresh-1".to_string(),
            chain_status_bind: "127.0.0.1:5122".to_string(),
            ..LauncherConfig::default()
        },
    });

    let err = finalize_chain_start_outcome(&state, Ok(())).expect_err("should surface stale error");
    assert!(err.contains("stale execution world"));
    assert_eq!(
        chain_error_code_for_state(&state, err.as_str()),
        "stale_execution_world"
    );

    let snapshot = snapshot_from_state(&state, Some("127.0.0.1"));
    let encoded = serde_json::to_value(&snapshot).expect("serialize snapshot");
    assert_eq!(
        encoded["chain_status"],
        serde_json::json!("stale_execution_world")
    );
    assert_eq!(
        encoded["chain_recovery"]["fresh_node_id"],
        serde_json::json!("viewer-live-node-fresh-1")
    );
}

#[test]
fn state_snapshot_redacts_agent_provider_auth_token() {
    let config = LauncherConfig {
        agent_provider_auth_token: "secret-token".to_string(),
        ..LauncherConfig::default()
    };
    let state = ServiceState::new("launcher".to_string(), "chain".to_string(), config);

    let snapshot = snapshot_from_state(&state, Some("127.0.0.1"));
    let encoded = serde_json::to_value(&snapshot).expect("serialize snapshot");

    assert_eq!(
        encoded["config"]["agent_provider_auth_token"],
        serde_json::json!("")
    );
}

#[test]
fn gui_agent_capabilities_include_recover_chain_action() {
    let capabilities = gui_agent_capabilities_response(true);
    let encoded = serde_json::to_value(&capabilities).expect("serialize capabilities");
    let actions = encoded
        .get("actions")
        .and_then(serde_json::Value::as_array)
        .expect("actions array");
    assert!(
        actions
            .iter()
            .any(|item| item.as_str() == Some("recover_chain"))
    );
}

#[test]
fn query_chain_status_endpoint_reads_p2p_payload() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let bind = listener.local_addr().expect("local addr");

    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut request = [0_u8; 512];
        let bytes = stream.read(&mut request).expect("read request");
        let request_text = String::from_utf8_lossy(&request[..bytes]);
        assert!(request_text.starts_with("GET /v1/chain/status HTTP/1.1"));
        let body = r#"{"ok":false,"network_tier":{"chain_id":"oasis7-public-testnet","network_id":"oasis7-public-testnet"},"p2p":{"requested_user_mode":"auto_join","recommended_user_mode":"public_entry","effective_user_mode":"private_safe","applied_effective_user_mode":"private_safe","requires_explicit_public_entry_confirmation":true,"detected_reachability":"public","hole_punch_viability":"viable","relay_available":false,"probe_stable":true,"deployment_mode":"private","node_role_claim":"validator_core","rationale":["observed_reachability=public","public entry confirmation pending"]},"observability":{"status":"warn","summary":"network committed height is ahead by 2","ready":false,"connected_peer_count":1,"active_peer_count":1,"candidate_peer_count":0,"suspect_peer_count":0,"blocked_peer_count":0,"peer_with_issues_count":0,"known_peer_heads":1,"network_head_available":true,"network_height_lag":2,"transport_stable":true,"transport_stability_score":100,"reachability_policy_ok":true,"recent_replication_error_count":0,"storage_degraded":false,"reward_runtime_degraded":false,"alerts":[{"severity":"warn","code":"consensus_network_lag","summary":"network committed height is ahead by 2"}]},"replication":{"local_peer_id":"peer-local","connected_peers":["peer-a"],"peer_healths":[{"peer_id":"peer-a","status":"active","issues":[],"discovery_sources":["bootstrap"],"active_path_kind":"direct"}]}}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream
            .write_all(response.as_bytes())
            .expect("write response should succeed");
    });

    let status_snapshot =
        query_chain_status_endpoint(format!("127.0.0.1:{}", bind.port()).as_str()).expect("ok");
    let identity = status_snapshot.identity.expect("live chain identity");
    assert_eq!(identity.chain_id, "oasis7-public-testnet");
    assert_eq!(identity.network_id, "oasis7-public-testnet");
    let p2p_status = status_snapshot.p2p;
    assert_eq!(p2p_status.recommended_user_mode, "public_entry");
    assert_eq!(
        p2p_status.applied_effective_user_mode.as_deref(),
        Some("private_safe")
    );
    assert!(p2p_status.requires_explicit_public_entry_confirmation);
    assert_eq!(status_snapshot.observability.status, "warn");
    assert_eq!(status_snapshot.observability.network_height_lag, 2);
    assert_eq!(status_snapshot.replication.local_peer_id, "peer-local");
    assert_eq!(
        status_snapshot.replication.connected_peers,
        vec!["peer-a".to_string()]
    );
    server.join().expect("server thread should finish");
}

#[test]
fn snapshot_from_state_includes_chain_p2p_status() {
    let mut state = ServiceState::new(
        "launcher".to_string(),
        "chain".to_string(),
        LauncherConfig::default(),
    );
    state.chain_runtime_status = ChainRuntimeStatus::Ready;
    state.chain_p2p_status = Some(ChainP2pStatusSnapshot {
        requested_user_mode: "auto_join".to_string(),
        recommended_user_mode: "public_entry".to_string(),
        effective_user_mode: "private_safe".to_string(),
        applied_effective_user_mode: Some("private_safe".to_string()),
        requires_explicit_public_entry_confirmation: true,
        detected_reachability: Some("public".to_string()),
        hole_punch_viability: "viable".to_string(),
        relay_available: false,
        probe_stable: true,
        deployment_mode: "private".to_string(),
        node_role_claim: "validator_core".to_string(),
        rationale: vec!["observed_reachability=public".to_string()],
    });
    state.chain_observability_status = Some(super::ChainNodeObservabilitySnapshot {
        status: "warn".to_string(),
        summary: "network committed height is ahead by 2".to_string(),
        ready: false,
        connected_peer_count: 1,
        active_peer_count: 1,
        candidate_peer_count: 0,
        suspect_peer_count: 0,
        blocked_peer_count: 0,
        peer_with_issues_count: 0,
        known_peer_heads: 1,
        network_head_available: true,
        network_height_lag: 2,
        transport_stable: true,
        transport_stability_score: 100,
        reachability_policy_ok: true,
        recent_replication_error_count: 0,
        storage_degraded: false,
        reward_runtime_degraded: false,
        alerts: vec![super::ChainNodeObservabilityAlertSnapshot {
            severity: "warn".to_string(),
            code: "consensus_network_lag".to_string(),
            summary: "network committed height is ahead by 2".to_string(),
        }],
    });
    state.chain_replication_status = Some(super::ChainReplicationSnapshot {
        local_peer_id: "peer-local".to_string(),
        connected_peers: vec!["peer-a".to_string()],
        peer_healths: vec![super::ChainReplicationPeerHealthSnapshot {
            peer_id: "peer-a".to_string(),
            status: "active".to_string(),
            issues: Vec::new(),
            discovery_sources: vec!["bootstrap".to_string()],
            active_path_kind: Some("direct".to_string()),
            source_operator: None,
            source_asn: None,
        }],
        request_peer_scores: std::collections::BTreeMap::new(),
    });

    let snapshot = snapshot_from_state(&state, Some("127.0.0.1"));
    let encoded = serde_json::to_value(&snapshot).expect("serialize snapshot");
    assert_eq!(
        encoded["chain_p2p_status"]["recommended_user_mode"],
        serde_json::json!("public_entry")
    );
    assert_eq!(
        encoded["chain_p2p_status"]["requires_explicit_public_entry_confirmation"],
        serde_json::json!(true)
    );
    assert_eq!(
        encoded["chain_observability_status"]["status"],
        serde_json::json!("warn")
    );
    assert_eq!(
        encoded["chain_observability_status"]["network_height_lag"],
        serde_json::json!(2)
    );
    assert_eq!(
        encoded["chain_replication_status"]["local_peer_id"],
        serde_json::json!("peer-local")
    );
    assert_eq!(
        encoded["chain_replication_status"]["connected_peers"][0],
        serde_json::json!("peer-a")
    );
}

fn make_temp_dir(label: &str) -> PathBuf {
    let mut path = env::temp_dir();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_nanos();
    path.push(format!(
        "oasis7_oasis7_web_launcher_test_{label}_{}_{stamp}",
        std::process::id()
    ));
    fs::create_dir_all(&path).expect("create temp dir");
    path
}

#[test]
fn validate_chain_config_refuses_schema_valid_planned_authority() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../doc/testing/templates/network-tier-persistent-preview-planned.example.json");
    let issues = validate_chain_config(&LauncherConfig {
        chain_enabled: true,
        chain_network_tier_manifest: manifest.to_string_lossy().into_owned(),
        ..LauncherConfig::default()
    });
    assert!(contains_issue(
        &issues,
        "authority activation is planned and unsupported"
    ));
}
