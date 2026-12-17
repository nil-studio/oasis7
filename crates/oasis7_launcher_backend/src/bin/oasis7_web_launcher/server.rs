use super::*;
use serde::Serialize;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::Duration;
use tracing::{Level, info};

#[derive(Debug, Serialize)]
struct PlaneErrorResponse {
    ok: bool,
    error_code: String,
    error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    public_state: Option<PublicStateSnapshot>,
}

pub(super) fn run_server(options: CliOptions) -> Result<(), String> {
    install_signal_handler()?;
    TERMINATION_REQUESTED.store(false, Ordering::SeqCst);

    let (listen_host, listen_port) =
        parse_host_port(options.listen_bind.as_str(), "--listen-bind")?;
    let listener = TcpListener::bind((listen_host.as_str(), listen_port)).map_err(|err| {
        format!(
            "failed to bind oasis7_web_launcher at {}:{}: {}",
            listen_host, listen_port, err
        )
    })?;
    listener
        .set_nonblocking(true)
        .map_err(|err| format!("failed to set listener nonblocking: {err}"))?;

    let mut service = ServiceState::new(
        options.launcher_bin,
        options.chain_runtime_bin,
        options.initial_config,
    );
    service.node_operator = options.node_operator;
    let state = Arc::new(Mutex::new(service));
    let trace_session_id = oasis7_observability::resolve_trace_session_id("oasis7_web_launcher");

    println!("oasis7_web_launcher started");
    println!(
        "- console: http://{}:{}",
        normalize_bind_host_for_local_access(listen_host.as_str()),
        listen_port
    );
    println!("- listen bind: {listen_host}:{listen_port}");
    println!("Press Ctrl+C to stop.");
    info!(
        trace_session_id = %trace_session_id,
        listen_host = %listen_host,
        listen_port,
        "web launcher control plane server started"
    );

    loop {
        if TERMINATION_REQUESTED.load(Ordering::SeqCst) {
            break;
        }

        match listener.accept() {
            Ok((stream, peer_addr)) => {
                let shared = Arc::clone(&state);
                thread::spawn(move || {
                    if let Err(err) = handle_connection(stream, Some(peer_addr), shared) {
                        let stderr_message =
                            format!("warning: oasis7_web_launcher request failed: {err}");
                        oasis7_observability::emit_stderr_or_event(
                            Level::WARN,
                            stderr_message.as_str(),
                            "web launcher request handling failed",
                        );
                    }
                });
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(30));
            }
            Err(err) => return Err(format!("accept failed: {err}")),
        }
    }

    let mut state_guard = lock_state(&state);
    poll_service_state(&mut state_guard);
    let _ = stop_process(&mut state_guard);
    if state_guard.node_operator {
        let _ = stop_chain_process(&mut state_guard);
    }
    Ok(())
}

fn handle_connection(
    mut stream: TcpStream,
    peer_addr: Option<SocketAddr>,
    shared_state: Arc<Mutex<ServiceState>>,
) -> Result<(), String> {
    let request = read_http_request(&mut stream)?;
    let path = strip_query(request.path.as_str());
    let request_host = extract_host_header(request.headers.as_slice());
    let (hosted_mode, node_operator) = {
        let state = lock_state(&shared_state);
        (
            deployment_mode_from_config(&state.config),
            state.node_operator,
        )
    };

    if let Some(response) = private_plane_rejection(
        hosted_mode,
        path,
        request_host.as_deref(),
        peer_addr,
        &shared_state,
    ) {
        return write_json_response(&mut stream, 403, &response);
    }
    if hosted_mode.requires_loopback_private_control()
        && request.method == "GET"
        && !path.starts_with("/api/")
        && path != "/healthz"
        && !is_loopback_peer(peer_addr)
    {
        return write_http_response(
            &mut stream,
            403,
            "text/plain; charset=utf-8",
            b"Operator Plane Only",
            false,
        );
    }

    let node_lifecycle_path = matches!(path, "/api/chain/start" | "/api/chain/stop");
    let browser_mutation =
        request.method == "POST" && request.headers.iter().any(|(name, _)| name == "origin");
    if (node_lifecycle_path && !node_operator)
        || (node_operator
            && (!is_loopback_peer(peer_addr)
                || !request_host.as_deref().is_some_and(is_loopback_host)
                || browser_mutation))
    {
        return write_json_response(
            &mut stream,
            403,
            &PlaneErrorResponse {
                ok: false,
                error_code: "node_operator_only".into(),
                error: "node lifecycle requires a dedicated loopback --node-operator instance"
                    .into(),
                public_state: None,
            },
        );
    }

    if node_operator && matches!(path, "/api/start" | "/api/stop") {
        return write_json_response(
            &mut stream,
            403,
            &PlaneErrorResponse {
                ok: false,
                error_code: "player_instance_only".into(),
                error: "player lifecycle requires a player Web Launcher instance".into(),
                public_state: None,
            },
        );
    }

    match (request.method.as_str(), path) {
        ("GET", "/healthz") => {
            write_http_response(&mut stream, 200, "text/plain; charset=utf-8", b"ok", false)?;
            Ok(())
        }
        ("GET", "/api/public/state") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let snapshot = public_snapshot_from_state(&state, request_host.as_deref());
            write_json_response(&mut stream, 200, &snapshot)
        }
        ("GET", "/api/state") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let snapshot = snapshot_from_state(&state, request_host.as_deref());
            write_json_response(&mut stream, 200, &snapshot)
        }
        ("GET", "/api/gui-agent/capabilities") => {
            let response = gui_agent_capabilities_response(node_operator);
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/gui-agent/state") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let snapshot = snapshot_from_state(&state, request_host.as_deref());
            write_json_response(&mut stream, 200, &snapshot)
        }
        ("POST", "/api/gui-agent/action") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let response = execute_gui_agent_action(
                &mut state,
                request.body.as_slice(),
                request_host.as_deref(),
            );
            write_json_response(&mut stream, 200, &response)
        }
        ("POST", "/api/start") => {
            let config = match parse_config_request(request.body.as_slice(), "start") {
                Ok(config) => config,
                Err(error) => {
                    return invalid_start_response(
                        &mut stream,
                        error,
                        request_host.as_deref(),
                        &shared_state,
                    );
                }
            };
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let outcome = start_process(&mut state, config);
            let snapshot = snapshot_from_state(&state, request_host.as_deref());
            let response = ApiResponse {
                ok: outcome.is_ok(),
                error_code: None,
                error: outcome.err(),
                data: None,
                state: snapshot,
            };
            write_json_response(&mut stream, 200, &response)
        }
        ("POST", "/api/stop") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let outcome = stop_process(&mut state);
            poll_service_state(&mut state);
            let snapshot = snapshot_from_state(&state, request_host.as_deref());
            let response = ApiResponse {
                ok: outcome.is_ok(),
                error_code: None,
                error: outcome.err(),
                data: None,
                state: snapshot,
            };
            write_json_response(&mut stream, 200, &response)
        }
        ("POST", "/api/chain/start") => {
            let config = match parse_config_request(request.body.as_slice(), "chain start") {
                Ok(config) => config,
                Err(error) => {
                    return invalid_start_response(
                        &mut stream,
                        error,
                        request_host.as_deref(),
                        &shared_state,
                    );
                }
            };
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let outcome = start_chain_process(&mut state, config);
            poll_service_state(&mut state);
            let outcome = finalize_chain_start_outcome(&state, outcome);
            let snapshot = snapshot_from_state(&state, request_host.as_deref());
            let error = outcome.err();
            let error_code = error
                .as_deref()
                .map(|detail| chain_error_code_for_state(&state, detail).to_string());
            let data = if error.is_some() {
                chain_error_data_for_state(&state)
            } else {
                None
            };
            let response = ApiResponse {
                ok: error.is_none(),
                error_code,
                error,
                data,
                state: snapshot,
            };
            write_json_response(&mut stream, 200, &response)
        }
        ("POST", "/api/chain/stop") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let outcome = stop_chain_process(&mut state);
            poll_service_state(&mut state);
            let snapshot = snapshot_from_state(&state, request_host.as_deref());
            let response = ApiResponse {
                ok: outcome.is_ok(),
                error_code: None,
                error: outcome.err(),
                data: None,
                state: snapshot,
            };
            write_json_response(&mut stream, 200, &response)
        }
        ("POST", "/api/chain/transfer") => {
            let submit_request = match parse_chain_transfer_request(request.body.as_slice()) {
                Ok(request) => request,
                Err(err) => {
                    let response = ChainTransferSubmitResponse::error("invalid_request", err);
                    return write_json_response(&mut stream, 200, &response);
                }
            };
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let response = submit_chain_transfer(&mut state, &submit_request);
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/transfer/accounts") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let response = query_chain_transfer_json(&mut state, "/v1/chain/transfer/accounts");
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/transfer/status") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/transfer/status",
                "/v1/chain/transfer/status",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/transfer/history") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/transfer/history",
                "/v1/chain/transfer/history",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/explorer/overview") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let response = query_chain_transfer_json(&mut state, "/v1/chain/explorer/overview");
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/explorer/transactions") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/explorer/transactions",
                "/v1/chain/explorer/transactions",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/explorer/transaction") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/explorer/transaction",
                "/v1/chain/explorer/transaction",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/explorer/blocks") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/explorer/blocks",
                "/v1/chain/explorer/blocks",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/explorer/block") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/explorer/block",
                "/v1/chain/explorer/block",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/explorer/txs") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/explorer/txs",
                "/v1/chain/explorer/txs",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/explorer/tx") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/explorer/tx",
                "/v1/chain/explorer/tx",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/explorer/search") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/explorer/search",
                "/v1/chain/explorer/search",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/explorer/address") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/explorer/address",
                "/v1/chain/explorer/address",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/explorer/contracts") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/explorer/contracts",
                "/v1/chain/explorer/contracts",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/explorer/contract") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/explorer/contract",
                "/v1/chain/explorer/contract",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/explorer/assets") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/explorer/assets",
                "/v1/chain/explorer/assets",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("GET", "/api/chain/explorer/mempool") => {
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let runtime_target = remap_transfer_runtime_target(
                request.path.as_str(),
                "/api/chain/explorer/mempool",
                "/v1/chain/explorer/mempool",
            );
            let response = query_chain_transfer_json(&mut state, runtime_target.as_str());
            write_json_response(&mut stream, 200, &response)
        }
        ("POST", "/api/chain/feedback") => {
            let submit_request = match parse_chain_feedback_request(request.body.as_slice()) {
                Ok(request) => request,
                Err(err) => {
                    let response = ChainFeedbackSubmitResponse::error(err);
                    return write_json_response(&mut stream, 200, &response);
                }
            };
            let mut state = lock_state(&shared_state);
            poll_service_state(&mut state);
            let response = submit_chain_feedback(&mut state, &submit_request);
            write_json_response(&mut stream, 200, &response)
        }
        ("OPTIONS", _) => write_http_response(&mut stream, 204, "text/plain", b"", false),
        (method, "/api/public/state")
        | (method, "/api/state")
        | (method, "/api/gui-agent/capabilities")
        | (method, "/api/gui-agent/state")
        | (method, "/api/gui-agent/action")
        | (method, "/api/start")
        | (method, "/api/stop")
        | (method, "/api/chain/start")
        | (method, "/api/chain/stop")
        | (method, "/api/chain/transfer")
        | (method, "/api/chain/transfer/accounts")
        | (method, "/api/chain/transfer/status")
        | (method, "/api/chain/transfer/history")
        | (method, "/api/chain/explorer/overview")
        | (method, "/api/chain/explorer/transactions")
        | (method, "/api/chain/explorer/transaction")
        | (method, "/api/chain/explorer/blocks")
        | (method, "/api/chain/explorer/block")
        | (method, "/api/chain/explorer/txs")
        | (method, "/api/chain/explorer/tx")
        | (method, "/api/chain/explorer/search")
        | (method, "/api/chain/explorer/address")
        | (method, "/api/chain/explorer/contracts")
        | (method, "/api/chain/explorer/contract")
        | (method, "/api/chain/explorer/assets")
        | (method, "/api/chain/explorer/mempool")
        | (method, "/api/chain/feedback")
            if method != "GET" && method != "POST" =>
        {
            write_http_response(
                &mut stream,
                405,
                "text/plain; charset=utf-8",
                b"Method Not Allowed",
                false,
            )
        }
        _ => write_http_response(
            &mut stream,
            404,
            "text/plain; charset=utf-8",
            b"Not Found",
            false,
        ),
    }
}

fn invalid_start_response(
    stream: &mut TcpStream,
    error: String,
    request_host: Option<&str>,
    shared_state: &Arc<Mutex<ServiceState>>,
) -> Result<(), String> {
    let state = snapshot_from_state(&lock_state(shared_state), request_host);
    write_json_response(
        stream,
        400,
        &ApiResponse {
            ok: false,
            error_code: Some("invalid_request".into()),
            error: Some(error),
            data: None,
            state,
        },
    )
}

fn private_plane_rejection(
    deployment_mode: DeploymentMode,
    path: &str,
    request_host: Option<&str>,
    peer_addr: Option<SocketAddr>,
    shared_state: &Arc<Mutex<ServiceState>>,
) -> Option<PlaneErrorResponse> {
    if !deployment_mode.requires_loopback_private_control()
        || !path_requires_private_control_plane(path)
        || is_loopback_peer(peer_addr)
    {
        return None;
    }

    let mut state = lock_state(shared_state);
    poll_service_state(&mut state);
    Some(PlaneErrorResponse {
        ok: false,
        error_code: "operator_plane_only".to_string(),
        error: format!(
            "path `{path}` is only available on the private control plane; use the public join URL for player access"
        ),
        public_state: Some(public_snapshot_from_state(&state, request_host)),
    })
}

fn path_requires_private_control_plane(path: &str) -> bool {
    matches!(
        path,
        "/api/state"
            | "/api/gui-agent/capabilities"
            | "/api/gui-agent/state"
            | "/api/gui-agent/action"
            | "/api/start"
            | "/api/stop"
            | "/api/chain/start"
            | "/api/chain/stop"
    )
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn is_loopback_peer(peer_addr: Option<SocketAddr>) -> bool {
    peer_addr.is_some_and(|addr| addr.ip().is_loopback())
}

fn strip_query(path: &str) -> &str {
    path.split('?').next().unwrap_or(path)
}

pub(super) fn remap_transfer_runtime_target(
    request_path: &str,
    api_prefix: &str,
    runtime_prefix: &str,
) -> String {
    let suffix = request_path.strip_prefix(api_prefix).unwrap_or_default();
    format!("{runtime_prefix}{suffix}")
}

fn extract_host_header(headers: &[(String, String)]) -> Option<String> {
    headers
        .iter()
        .find(|(name, _)| name == "host")
        .map(|(_, value)| normalize_host_header(value.as_str()))
        .filter(|value| !value.is_empty())
}

fn normalize_host_header(raw: &str) -> String {
    let value = raw.trim();
    if value.starts_with('[')
        && let Some((host, _)) = value.rsplit_once(']')
    {
        return host.trim_start_matches('[').to_string();
    }
    if let Some((host, _port)) = value.rsplit_once(':') {
        if host.contains(':') {
            return value.to_string();
        }
        return host.to_string();
    }
    value.to_string()
}

#[cfg(test)]
mod tests {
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
            let error =
                super::parse_options(["--node-operator", "--listen-bind", bind]).unwrap_err();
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
        let (status, payload) =
            control_request(&state, "POST", "/api/chain/stop", "", "localhost", "");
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
            let (status, result) =
                control_request(&state, "POST", "/api/start", "{", "localhost", "");
            assert_eq!(status, if node_operator { 403 } else { 400 });
            assert_eq!(
                result["error_code"],
                if node_operator {
                    "player_instance_only"
                } else {
                    "invalid_request"
                },
            );
            let (status, result) =
                control_request(&state, "POST", "/api/stop", "", "localhost", "");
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
            let (actual_status, payload) =
                control_request(&state, "POST", path, body, "localhost", "");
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
        let _guard = hosted_strong_auth_test_env_lock().lock().expect("env lock");
        clear_hosted_strong_auth_env();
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
        clear_hosted_strong_auth_env();
    }
}
