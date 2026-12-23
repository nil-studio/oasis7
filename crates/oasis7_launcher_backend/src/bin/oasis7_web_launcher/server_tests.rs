use super::super::{
    LauncherConfig, ServiceState, deployment_mode_from_config,
    hosted_access::hosted_strong_auth_test_env_lock, public_snapshot_from_state,
};
use super::{is_loopback_peer, path_requires_private_control_plane, private_plane_rejection};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};

fn clear_hosted_strong_auth_env() {
    for name in [
        "OASIS7_HOSTED_STRONG_AUTH_PUBLIC_KEY",
        "OASIS7_HOSTED_STRONG_AUTH_PRIVATE_KEY",
        "OASIS7_HOSTED_STRONG_AUTH_APPROVAL_CODE",
    ] {
        // SAFETY: This test/setup code mutates process environment in a controlled scope.
        unsafe {
            std::env::remove_var(name);
        }
    }
}

#[test]
fn node_operator_requires_numeric_loopback_and_is_disabled_by_default() {
    assert!(
        !super::parse_options(std::iter::empty())
            .unwrap()
            .node_operator
    );
    assert!(super::parse_options(["--deployment-mode", "trusted_local_only"]).is_err());
    for bind in ["127.0.0.1:5411", "[::1]:5411"] {
        assert!(
            super::parse_options([
                "--node-operator",
                "--listen-bind",
                bind,
                "--deployment-mode",
                "trusted_local_only",
                "--chain-disable",
            ])
            .unwrap()
            .node_operator
        );
    }
    for bind in [
        "0.0.0.0:5411",
        "[::]:5411",
        "localhost:5411",
        "192.0.2.1:5411",
    ] {
        let error = super::parse_options(["--node-operator", "--listen-bind", bind]).unwrap_err();
        assert!(error.contains("explicit loopback IP"), "{error}");
    }
}

fn control_request(
    state: &Arc<Mutex<ServiceState>>,
    method: &str,
    path: &str,
    body: &str,
    host: &str,
    extra_headers: &str,
) -> (u16, serde_json::Value) {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let (server, peer) = listener.accept().unwrap();
    write!(
            client,
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{extra_headers}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len(),
        ).unwrap();
    super::handle_connection(server, Some(peer), Arc::clone(state)).unwrap();
    let mut response = String::new();
    client.read_to_string(&mut response).unwrap();
    let (headers, payload) = response.split_once("\r\n\r\n").unwrap();
    let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(payload).unwrap())
}

#[test]
fn player_and_dedicated_operator_enforce_node_lifecycle_admission() {
    let config = LauncherConfig::default();
    let state = Arc::new(Mutex::new(ServiceState::new(
        "unused-launcher".into(),
        "unused-chain".into(),
        config.clone(),
    )));
    for path in ["/api/chain/start", "/api/chain/stop"] {
        let (status, payload) = control_request(&state, "POST", path, "{", "localhost", "");
        assert_eq!(status, 403);
        assert_eq!(payload["error_code"], "node_operator_only");
    }
    for action in [
        "start_chain",
        "stop_chain",
        "recover_chain",
        "set_chain_network_tier",
    ] {
        let body = serde_json::json!({"action": action, "payload": {"tier": "mainnet"}});
        let (status, payload) = control_request(
            &state,
            "POST",
            "/api/gui-agent/action",
            &body.to_string(),
            "localhost",
            "",
        );
        assert_eq!(status, 200);
        assert_eq!(payload["error_code"], "node_operator_only");
    }
    {
        let player = state.lock().unwrap();
        assert_eq!(player.config, config);
        assert!(player.running.is_none() && player.chain_running.is_none());
    }

    state.lock().unwrap().node_operator = true;
    for (host, headers) in [
        ("untrusted.example", ""),
        ("localhost", "Origin: https://untrusted.example\r\n"),
    ] {
        let (status, _) = control_request(&state, "POST", "/api/chain/stop", "", host, headers);
        assert_eq!(status, 403);
        let (status, _) = control_request(
            &state,
            "POST",
            "/api/gui-agent/action",
            r#"{"action":"stop_chain"}"#,
            host,
            headers,
        );
        assert_eq!(status, 403);
    }
    let (status, _) = control_request(&state, "GET", "/api/state", "", "untrusted.example", "");
    assert_eq!(status, 403);
    let (status, _) = control_request(&state, "GET", "/api/state", "", "localhost", "");
    assert_eq!(status, 200);
    let (status, payload) =
        control_request(&state, "POST", "/api/chain/start", "{", "localhost", "");
    assert_eq!(status, 400);
    assert_eq!(payload["error_code"], "invalid_request");
    let (status, payload) = control_request(&state, "POST", "/api/chain/stop", "", "localhost", "");
    assert_eq!(status, 200);
    assert_eq!(payload["ok"], true);
}

#[test]
fn operator_does_not_advertise_or_accept_player_lifecycle() {
    let config = LauncherConfig {
        chain_enabled: false,
        chain_world_id: "retained-node-world".into(),
        ..LauncherConfig::default()
    };
    let state = Arc::new(Mutex::new(ServiceState::new(
        "unused-launcher".into(),
        "unused-chain".into(),
        config.clone(),
    )));
    for node_operator in [false, true] {
        state.lock().unwrap().node_operator = node_operator;
        let (status, capabilities) = control_request(
            &state,
            "GET",
            "/api/gui-agent/capabilities",
            "",
            "localhost",
            "",
        );
        assert_eq!(status, 200);
        let actions = capabilities["actions"].as_array().unwrap();
        for action in ["start_game", "stop_game"] {
            assert_eq!(actions.iter().any(|item| item == action), !node_operator);
            let request = if action == "start_game" {
                serde_json::json!({"action": action, "payload": {"scenario": "retired"}})
            } else {
                serde_json::json!({"action": action})
            };
            let (status, result) = control_request(
                &state,
                "POST",
                "/api/gui-agent/action",
                &request.to_string(),
                "localhost",
                "",
            );
            assert_eq!(status, 200);
            if node_operator {
                assert_eq!(result["error_code"], "player_instance_only");
            } else if action == "start_game" {
                assert_eq!(result["error_code"], "invalid_request");
            } else {
                assert_eq!(result["ok"], true);
            }
        }
        for action in [
            "start_chain",
            "stop_chain",
            "recover_chain",
            "set_chain_network_tier",
        ] {
            assert_eq!(actions.iter().any(|item| item == action), node_operator);
        }
        for action in [
            "submit_transfer",
            "submit_feedback",
            "query_explorer_overview",
            "query_transfer_status",
        ] {
            assert!(
                actions.iter().any(|item| item == action),
                "missing {action}"
            );
        }
        let (status, result) = control_request(&state, "POST", "/api/start", "{", "localhost", "");
        assert_eq!(status, if node_operator { 403 } else { 400 });
        assert_eq!(
            result["error_code"],
            if node_operator {
                "player_instance_only"
            } else {
                "invalid_request"
            },
        );
        let (status, result) = control_request(&state, "POST", "/api/stop", "", "localhost", "");
        assert_eq!(status, if node_operator { 403 } else { 200 });
        if node_operator {
            assert_eq!(result["error_code"], "player_instance_only");
        }
        for path in ["/api/public/state", "/api/state", "/api/gui-agent/state"] {
            let (status, _) = control_request(&state, "GET", path, "", "localhost", "");
            assert_eq!(status, 200);
        }
        for path in ["/api/chain/transfer/status", "/api/chain/explorer/overview"] {
            let (status, result) = control_request(&state, "GET", path, "", "localhost", "");
            assert_eq!(status, 200);
            assert_eq!(result["error_code"], "chain_disabled");
        }
        let (status, result) = control_request(
            &state,
            "POST",
            "/api/chain/feedback",
            r#"{"category":"bug","title":"Support fixture","description":"Detail","platform":"test","game_version":"test"}"#,
            "localhost",
            "",
        );
        assert_eq!(status, 200);
        assert_eq!(result["error"], "chain runtime is disabled");
        let state = state.lock().unwrap();
        assert_eq!(state.config, config);
        assert!(state.running.is_none() && state.chain_running.is_none());
    }
}

#[test]
fn retired_scenario_is_rejected_before_http_start_mutates_state() {
    let config = LauncherConfig {
        chain_world_id: "current-node-world".into(),
        ..LauncherConfig::default()
    };
    let state = Arc::new(Mutex::new(ServiceState::new(
        "unused-launcher".into(),
        "unused-chain".into(),
        config.clone(),
    )));
    let requests = [
        (false, "/api/start", r#"{"scenario":"sandbox"}"#, 400),
        (
            true,
            "/api/chain/start",
            r#"{"scenario":"","chain_world_id":"replacement"}"#,
            400,
        ),
        (
            false,
            "/api/gui-agent/action",
            r#"{"action":"start_game","payload":{"scenario":"sandbox"}}"#,
            200,
        ),
        (
            true,
            "/api/gui-agent/action",
            r#"{"action":"start_chain","payload":{"config":{"scenario":null,"chain_world_id":"replacement"}}}"#,
            200,
        ),
    ];
    for (node_operator, path, body, status) in requests {
        state.lock().unwrap().node_operator = node_operator;
        let (actual_status, payload) = control_request(&state, "POST", path, body, "localhost", "");
        assert_eq!(actual_status, status);
        assert_eq!(payload["ok"], false);
        assert_eq!(payload["error_code"], "invalid_request");
        assert!(
            payload["error"]
                .as_str()
                .unwrap()
                .contains("scenario is no longer accepted")
        );
        assert_eq!(
            payload["state"]["config"]["chain_world_id"],
            "current-node-world"
        );
        assert!(payload["state"]["config"].get("scenario").is_none());

        let state = state.lock().unwrap();
        assert_eq!(state.config, config);
        assert!(state.running.is_none() && state.chain_running.is_none());
    }
}

#[test]
fn hosted_mode_requires_private_control_plane_for_operator_routes() {
    assert!(path_requires_private_control_plane("/api/state"));
    assert!(path_requires_private_control_plane("/api/gui-agent/action"));
    assert!(!path_requires_private_control_plane("/api/public/state"));
    assert!(!path_requires_private_control_plane(
        "/api/chain/explorer/overview"
    ));
}

#[test]
fn loopback_detection_matches_localhost_only() {
    assert!(is_loopback_peer(Some(SocketAddr::new(
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        5410,
    ))));
    assert!(!is_loopback_peer(Some(SocketAddr::new(
        IpAddr::V4(Ipv4Addr::new(39, 104, 204, 172)),
        5410,
    ))));
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn hosted_mode_rejects_remote_private_state_request() {
    let mut config = LauncherConfig::default();
    config.deployment_mode = "hosted_public_join".to_string();
    let state = Arc::new(Mutex::new(ServiceState::new(
        "launcher".to_string(),
        "chain".to_string(),
        config,
    )));
    let deployment_mode = {
        let guard = state.lock().expect("lock");
        deployment_mode_from_config(&guard.config)
    };

    let response = private_plane_rejection(
        deployment_mode,
        "/api/state",
        Some("39.104.204.172"),
        Some(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(39, 104, 204, 172)),
            5410,
        )),
        &state,
    )
    .expect("should reject");
    assert_eq!(response.error_code, "operator_plane_only");
    assert!(response.public_state.is_some());
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn hosted_mode_rejects_remote_private_control_plane_matrix() {
    let _guard = hosted_strong_auth_test_env_lock().lock().expect("env lock");
    clear_hosted_strong_auth_env();

    let private_paths = [
        "/api/state",
        "/api/gui-agent/capabilities",
        "/api/gui-agent/state",
        "/api/gui-agent/action",
        "/api/start",
        "/api/stop",
        "/api/chain/start",
        "/api/chain/stop",
    ];

    let mut config = LauncherConfig::default();
    config.deployment_mode = "hosted_public_join".to_string();
    let state = Arc::new(Mutex::new(ServiceState::new(
        "launcher".to_string(),
        "chain".to_string(),
        config,
    )));
    let deployment_mode = {
        let guard = state.lock().expect("lock");
        deployment_mode_from_config(&guard.config)
    };
    let remote_peer = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(39, 104, 204, 172)), 5410);

    for path in private_paths {
        let response = private_plane_rejection(
            deployment_mode,
            path,
            Some("play.example.com"),
            Some(remote_peer),
            &state,
        )
        .unwrap_or_else(|| panic!("path should reject on remote public origin: {path}"));
        assert_eq!(response.error_code, "operator_plane_only");
        assert!(
            response.error.contains(path),
            "error should mention rejected path: {path}"
        );
        let public_state = response
            .public_state
            .as_ref()
            .unwrap_or_else(|| panic!("path should expose public snapshot: {path}"));
        assert_eq!(
            public_state.hosted_access.verdict,
            "hosted_public_join_blocked_until_strong_auth"
        );
        assert!(
            public_state.game_url.contains("play.example.com"),
            "public snapshot should stay on public host for path: {path}"
        );
    }
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn public_snapshot_exposes_hosted_access_contract() {
    let _guard = hosted_strong_auth_test_env_lock().lock().expect("env lock");
    clear_hosted_strong_auth_env();

    let mut config = LauncherConfig::default();
    config.deployment_mode = "hosted_public_join".to_string();
    let state = ServiceState::new("launcher".to_string(), "chain".to_string(), config);
    let snapshot = public_snapshot_from_state(&state, Some("127.0.0.1"));
    assert_eq!(snapshot.hosted_access.deployment_mode, "hosted_public_join");
    assert_eq!(
        snapshot.hosted_access.verdict,
        "hosted_public_join_blocked_until_strong_auth"
    );
    assert_eq!(
        snapshot.hosted_access.local_chain_runtime,
        "blocked_for_public_player_plane"
    );
    assert_eq!(
        snapshot.hosted_access.node_admission,
        "operator_managed_node_onboarding_only"
    );
    assert!(snapshot.hosted_access.action_matrix.iter().any(|policy| {
        policy.action_id == "main_token_transfer"
            && policy.required_auth == "strong_auth"
            && policy.availability == "blocked_until_strong_auth"
    }));
    assert!(snapshot.hosted_access.action_matrix.iter().any(|policy| {
        policy.action_id == "agent_chat"
            && policy.required_auth == "player_session"
            && policy.availability == "public_player_plane"
    }));
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn public_snapshot_keeps_asset_lane_blocked_when_prompt_reauth_env_is_ready() {
    struct ClearEnvOnDrop;
    impl Drop for ClearEnvOnDrop {
        fn drop(&mut self) {
            clear_hosted_strong_auth_env();
        }
    }
    let _guard = hosted_strong_auth_test_env_lock().lock().expect("env lock");
    clear_hosted_strong_auth_env();
    let _clear_on_drop = ClearEnvOnDrop;
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        std::env::set_var(
            "OASIS7_HOSTED_STRONG_AUTH_PUBLIC_KEY",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        std::env::set_var(
            "OASIS7_HOSTED_STRONG_AUTH_PRIVATE_KEY",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        std::env::set_var("OASIS7_HOSTED_STRONG_AUTH_APPROVAL_CODE", "preview-code");
    }

    let mut config = LauncherConfig::default();
    config.deployment_mode = "hosted_public_join".to_string();
    let state = ServiceState::new("launcher".to_string(), "chain".to_string(), config);
    let snapshot = public_snapshot_from_state(&state, Some("127.0.0.1"));
    assert!(snapshot.hosted_access.action_matrix.iter().any(|policy| {
        policy.action_id == "prompt_control_apply"
            && policy.required_auth == "strong_auth"
            && policy.availability == "public_player_plane_with_backend_reauth_preview"
    }));
    assert!(snapshot.hosted_access.action_matrix.iter().any(|policy| {
        policy.action_id == "main_token_transfer"
            && policy.required_auth == "strong_auth"
            && policy.availability == "blocked_until_strong_auth"
    }));
}
