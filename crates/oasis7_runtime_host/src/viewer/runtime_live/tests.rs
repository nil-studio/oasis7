#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;
use oasis7_agent_api::{
    DEFAULT_PROVIDER_ACTION_SCHEMA_VERSION, DEFAULT_PROVIDER_OBSERVATION_SCHEMA_VERSION,
    ProviderExecutionMode,
};
use oasis7_simulator::AgentDecision;
use oasis7_simulator::ResourceOwner;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(feature = "test_tier_full")]
#[path = "tests/agent_memory_correction_control.rs"]
mod agent_memory_correction_control;
mod auth_actions;
#[cfg(feature = "test_tier_full")]
mod auth_actions_collect_data;
mod auth_actions_feedback;
#[cfg(feature = "test_tier_full")]
mod auth_actions_fragment_replenishment;
#[cfg(feature = "test_tier_full")]
#[path = "tests/auth_actions_provider_context.rs"]
mod auth_actions_provider_context;
#[cfg(feature = "test_tier_full")]
#[path = "tests/auth_actions_provider_continuation_restart.rs"]
mod auth_actions_provider_continuation_restart;
#[cfg(feature = "test_tier_full")]
#[path = "tests/auth_actions_provider_stale.rs"]
mod auth_actions_provider_stale;
mod authoritative;
#[cfg(feature = "test_tier_full")]
mod background_play;
#[cfg(feature = "test_tier_full")]
#[path = "tests/canonical_goal_snapshot_privacy.rs"]
mod canonical_goal_snapshot_privacy;
#[path = "tests/capability_backpressure.rs"]
mod capability_backpressure;
mod chain_sync;
#[cfg(feature = "test_tier_full")]
mod claim_choice;
#[cfg(feature = "test_tier_full")]
mod claim_runway;
#[cfg(feature = "test_tier_full")]
mod director_capability;
#[cfg(feature = "test_tier_full")]
mod fine_grain_translation;
mod flywheel_counterfactual_and_storm;
#[cfg(feature = "test_tier_full")]
mod governance_vote_quote;
mod industrial_progression;
#[cfg(feature = "test_tier_full")]
mod industrial_progression_grind;
#[cfg(feature = "test_tier_full")]
mod industrial_progression_preview;
#[cfg(feature = "test_tier_full")]
mod industrial_progression_readiness;
mod mining_power_cutover;
#[path = "tests/mock_http.rs"]
mod mock_http;
mod module_visual_runtime;
#[cfg(feature = "test_tier_full")]
mod paused_start;
#[path = "tests/periodic_connection_lifecycle.rs"]
mod periodic_connection_lifecycle;
#[path = "tests/periodic_late_completion.rs"]
mod periodic_late_completion;
#[cfg(feature = "test_tier_full")]
#[path = "tests/power_projection.rs"]
mod power_projection;
#[cfg(feature = "test_tier_full")]
mod power_sale_quote;
mod prompt_control_cutover;
#[cfg(feature = "test_tier_full")]
#[path = "tests/prompt_control_enhanced.rs"]
mod prompt_control_enhanced;
#[cfg(feature = "test_tier_full")]
#[path = "tests/prompt_control_terminal.rs"]
mod prompt_control_terminal;
mod prompt_control_write_intent;
#[cfg(feature = "test_tier_full")]
#[path = "tests/provider_continuation_drains.rs"]
mod provider_continuation_drains;
#[cfg(feature = "test_tier_full")]
mod provider_settings;
#[cfg(unix)]
#[path = "tests/pure_api_canonical_chat_interop.rs"]
mod pure_api_canonical_chat_interop;
#[path = "tests/runtime_live_core.rs"]
mod runtime_live_core;
#[cfg(feature = "test_tier_full")]
mod runtime_live_server_config;
mod schedule_recipe_quote;
#[cfg(feature = "test_tier_full")]
mod snapshot_fallback;
#[cfg(feature = "test_tier_full")]
mod snapshot_first_chat_unlock_preview;
#[cfg(feature = "test_tier_full")]
mod snapshot_generated_world;
mod snapshot_micro_depot;
mod snapshot_progress;
#[cfg(feature = "test_tier_full")]
mod snapshot_progress_empty_world;
mod snapshot_provider_probe;
#[cfg(feature = "test_tier_full")]
mod snapshot_reprioritize;
#[cfg(feature = "test_tier_full")]
mod social_quote;
#[cfg(feature = "test_tier_full")]
mod social_quote_capability;
#[path = "tests_support.rs"]
pub(in crate::viewer::runtime_live) mod tests_support;
#[cfg(feature = "test_tier_full")]
mod transfer_material_quote;
#[cfg(feature = "test_tier_full")]
mod wait_resolution_quote;
use tests_support::*;

fn send_runtime_live_request(writer: &mut BufWriter<TcpStream>, request: &ViewerRequest) {
    serde_json::to_writer(&mut *writer, request).expect("write request");
    writer.write_all(b"\n").expect("write newline");
    writer.flush().expect("flush request");
}
fn read_runtime_live_snapshot(reader: &mut BufReader<TcpStream>) -> WorldSnapshot {
    loop {
        let response = read_runtime_live_response(reader);
        if let ViewerResponse::Snapshot { snapshot } = response {
            return snapshot;
        }
    }
}

fn read_runtime_live_response(reader: &mut BufReader<TcpStream>) -> ViewerResponse {
    let mut line = String::new();
    reader.read_line(&mut line).expect("read response");
    serde_json::from_str(line.trim_end()).expect("decode response")
}

fn seed_agent_chat_oc(server: &mut ViewerRuntimeLiveServer, agent_id: &str) {
    server
        .world
        .test_world_mut()
        .set_main_token_supply(crate::runtime::MainTokenSupplyState {
            total_supply: 1_000_000,
            circulating_supply: 1_000_000,
            ..crate::runtime::MainTokenSupplyState::default()
        });
    let funding_key = server
        .world
        .state()
        .resolve_agent_owner_account_id(agent_id)
        .ok()
        .flatten()
        .unwrap_or_else(|| agent_id.to_string());
    server
        .world
        .test_world_mut()
        .set_main_token_account_balance(funding_key.as_str(), 1, 0)
        .expect("seed agent chat OC");
}

fn test_writer_pair() -> (BufWriter<TcpStream>, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let addr = listener.local_addr().expect("listener local addr");
    let client = TcpStream::connect(addr).expect("connect test client");
    let (server, _) = listener.accept().expect("accept test peer");
    (BufWriter::new(server), client)
}

fn read_response_line(peer: &TcpStream, timeout: Duration) -> Option<String> {
    let stream = peer.try_clone().expect("clone test peer");
    stream
        .set_read_timeout(Some(timeout))
        .expect("set read timeout");
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) => None,
        Ok(_) => Some(line),
        Err(err) => {
            if matches!(
                err.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) {
                None
            } else {
                panic!("read response line failed: {err}");
            }
        }
    }
}

fn read_available_runtime_live_responses(
    peer: &TcpStream,
    timeout: Duration,
) -> Vec<ViewerResponse> {
    let stream = peer.try_clone().expect("clone test peer");
    stream
        .set_read_timeout(Some(timeout))
        .expect("set read timeout");
    let mut reader = BufReader::new(stream);
    let mut responses = Vec::new();
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim_end();
                if !trimmed.is_empty() {
                    responses.push(serde_json::from_str(trimmed).expect("decode response"));
                }
            }
            Err(err) => {
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) {
                    break;
                }
                panic!("read response line failed: {err}");
            }
        }
    }
    responses
}

fn read_control_completion_ack(
    peer: &TcpStream,
    timeout: Duration,
) -> Option<crate::viewer::ControlCompletionAck> {
    let stream = peer.try_clone().expect("clone test peer");
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .expect("set read timeout");
    let mut reader = BufReader::new(stream);
    let start = Instant::now();
    let mut line = String::new();
    while start.elapsed() < timeout {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => continue,
            Ok(_) => {}
            Err(err) => {
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) {
                    continue;
                }
                panic!("read response line failed: {err}");
            }
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(response) = serde_json::from_str::<crate::viewer::ViewerResponse>(trimmed) else {
            continue;
        };
        if let crate::viewer::ViewerResponse::ControlCompletionAck { ack } = response {
            return Some(ack);
        }
    }
    None
}

fn wait_for_runtime_live_server(addr: &str) {
    for _ in 0..50 {
        if TcpStream::connect(addr).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("runtime live server did not start listening at {addr}");
}

fn runtime_live_temp_dir(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "oasis7_runtime_live_{label}_{}_{}",
        std::process::id(),
        test_now_unix_ms()
    ));
    std::fs::create_dir_all(&dir).expect("create runtime live temp dir");
    dir
}

fn prompt_write_protocol() -> crate::viewer::protocol::NegotiatedViewerProtocol {
    crate::viewer::protocol::NegotiatedViewerProtocol {
        version: VIEWER_PROTOCOL_VERSION,
        capabilities: vec![crate::viewer::protocol::PROMPT_CONTROL_RESULT_CAPABILITY.into()],
    }
}

fn signed_prompt_control_apply_request(
    mut request: crate::viewer::PromptControlApplyRequest,
    intent: crate::viewer::PromptControlAuthIntent,
    nonce: u64,
    public_key_hex: &str,
    private_key_hex: &str,
) -> crate::viewer::PromptControlApplyRequest {
    request.public_key = Some(public_key_hex.to_string());
    let proof = crate::viewer::sign_prompt_control_apply_auth_proof(
        intent,
        &request,
        nonce,
        public_key_hex,
        private_key_hex,
    )
    .expect("sign prompt auth");
    request.auth = Some(proof);
    request
}

fn signed_agent_chat_request(
    mut request: crate::viewer::AgentChatRequest,
    nonce: u64,
    public_key_hex: &str,
    private_key_hex: &str,
) -> crate::viewer::AgentChatRequest {
    request.public_key = Some(public_key_hex.to_string());
    if request.intent_seq.is_none() {
        request.intent_seq = Some(nonce);
    }
    if request.world_id.is_none() {
        request.world_id = Some("live-runtime-minimal".to_string());
    }
    if request.reorg_epoch.is_none() {
        request.reorg_epoch = Some(0);
    }
    if request.authority_scope.is_none() {
        request.authority_scope = Some("player_agent_chat".to_string());
    }
    let proof =
        crate::viewer::sign_agent_chat_auth_proof(&request, nonce, public_key_hex, private_key_hex)
            .expect("sign agent chat auth");
    request.auth = Some(proof);
    request
}

fn signed_gameplay_action_request(
    mut request: crate::viewer::GameplayActionRequest,
    nonce: u64,
    public_key_hex: &str,
    private_key_hex: &str,
) -> crate::viewer::GameplayActionRequest {
    request.public_key = Some(public_key_hex.to_string());
    let proof = crate::viewer::sign_gameplay_action_auth_proof(
        &request,
        nonce,
        public_key_hex,
        private_key_hex,
    )
    .expect("sign gameplay action auth");
    request.auth = Some(proof);
    request
}

fn signed_session_register_request(
    mut request: crate::viewer::AuthoritativeSessionRegisterRequest,
    nonce: u64,
    public_key_hex: &str,
    private_key_hex: &str,
) -> crate::viewer::AuthoritativeSessionRegisterRequest {
    request.public_key = Some(public_key_hex.to_string());
    let proof = crate::viewer::sign_session_register_auth_proof(
        &request,
        nonce,
        public_key_hex,
        private_key_hex,
    )
    .expect("sign session register auth");
    request.auth = Some(proof);
    request
}

fn register_runtime_session(
    server: &mut ViewerRuntimeLiveServer,
    player_id: &str,
    agent_id: Option<&str>,
    nonce: u64,
    public_key_hex: &str,
    private_key_hex: &str,
) -> AuthoritativeRecoveryAck<u64> {
    register_runtime_session_with_options(
        server,
        player_id,
        agent_id,
        false,
        nonce,
        public_key_hex,
        private_key_hex,
    )
}

fn register_runtime_session_with_options(
    server: &mut ViewerRuntimeLiveServer,
    player_id: &str,
    agent_id: Option<&str>,
    force_rebind: bool,
    nonce: u64,
    public_key_hex: &str,
    private_key_hex: &str,
) -> AuthoritativeRecoveryAck<u64> {
    let request = signed_session_register_request(
        crate::viewer::AuthoritativeSessionRegisterRequest {
            player_id: player_id.to_string(),
            public_key: None,
            registration_grant: None,
            auth: None,
            requested_agent_id: agent_id.map(ToOwned::to_owned),
            force_rebind,
        },
        nonce,
        public_key_hex,
        private_key_hex,
    );
    let (ack, emit_snapshot_after_ack) = server
        .handle_authoritative_recovery(AuthoritativeRecoveryCommand::RegisterSession { request })
        .expect("register session");
    assert!(!emit_snapshot_after_ack);
    ack
}
#[cfg(feature = "test_tier_full")]
#[path = "tests/recipe_substitution_read.rs"]
mod recipe_substitution_read;

#[cfg(feature = "test_tier_full")]
mod gameplay_result_lookup;
#[cfg(feature = "test_tier_full")]
#[path = "tests/live_control_state.rs"]
mod live_control_state;

const _: () = {
    let _ = (
        std::mem::size_of::<(super::WorldInitConfig, &super::Path)>(),
        periodic_service_io::Executor::outstanding_for_test,
        ViewerRuntimeLiveServer::bind_player_session_agent,
        ViewerRuntimeLiveServer::test_serve_shared_stream_with_connection,
        ViewerRuntimeLiveServer::current_owner_authority,
        crate::viewer::auth::sign_agency_control_auth_proof_for_test,
    );
};
