use super::{
    ChainAgentClaimActionResponse, ChainAgentClaimReleaseSubmitRequest,
    ChainAgentClaimSubmitRequest, maybe_handle_agent_claim_request,
    reset_agent_claim_api_state_for_tests,
};
use crate::cli::DEFAULT_NODE_ID;
use ed25519_dalek::SigningKey;
use oasis7_agent_api::world_action::GeoPos;
use oasis7_client_api::runtime_action_auth::{
    sign_claim_agent_action, sign_release_agent_claim_action,
};
use oasis7_node::{NodeConfig, NodeRole, NodeRuntime};
use oasis7_runtime::{Action, MainTokenSupplyState, World};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::submit_api_test_support::{
    NoopExecutionHook, decode_http_json_response, tcp_stream_pair, wait_for_committed_height,
};

fn agent_claim_api_test_guard() -> MutexGuard<'static, ()> {
    static GUARD: OnceLock<Mutex<()>> = OnceLock::new();
    GUARD
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn claim_test_signer(seed: u8) -> (String, String, String) {
    let sk_bytes = [seed; 32];
    let sk = SigningKey::from_bytes(&sk_bytes);
    let pk_hex = hex::encode(sk.verifying_key().to_bytes());
    let acct = format!("oc:pk:{pk_hex}");
    (acct, pk_hex, hex::encode(sk_bytes))
}

fn build_signed_claim_request(
    claimer_agent_id: &str,
    target_agent_id: &str,
    chain_id: &str,
    nonce: u64,
    seed: u8,
) -> ChainAgentClaimSubmitRequest {
    let (owner_account_id, public_key, private_key) = claim_test_signer(seed);
    let (_, proof) = sign_claim_agent_action(
        claimer_agent_id,
        target_agent_id,
        owner_account_id.as_str(),
        chain_id,
        nonce,
        public_key.as_str(),
        private_key.as_str(),
    )
    .expect("sign claim agent request");
    ChainAgentClaimSubmitRequest {
        claimer_agent_id: claimer_agent_id.to_string(),
        target_agent_id: target_agent_id.to_string(),
        owner_account_id,
        chain_id: chain_id.to_string(),
        nonce,
        public_key,
        signature: proof.signature.expect("claim signature"),
        max_fee: None,
    }
}

fn build_signed_release_request(
    claimer_agent_id: &str,
    target_agent_id: &str,
    chain_id: &str,
    nonce: u64,
    seed: u8,
) -> ChainAgentClaimReleaseSubmitRequest {
    let (owner_account_id, public_key, private_key) = claim_test_signer(seed);
    let (_, proof) = sign_release_agent_claim_action(
        claimer_agent_id,
        target_agent_id,
        owner_account_id.as_str(),
        chain_id,
        nonce,
        public_key.as_str(),
        private_key.as_str(),
    )
    .expect("sign release agent claim request");
    ChainAgentClaimReleaseSubmitRequest {
        claimer_agent_id: claimer_agent_id.to_string(),
        target_agent_id: target_agent_id.to_string(),
        owner_account_id,
        chain_id: chain_id.to_string(),
        nonce,
        public_key,
        signature: proof.signature.expect("release signature"),
    }
}

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("duration")
        .as_nanos();
    std::env::temp_dir().join(format!("oasis7-agent-claim-api-{prefix}-{unique}"))
}

fn started_runtime(node_id: &str, world_id: &str) -> Arc<Mutex<NodeRuntime>> {
    let config = NodeConfig::new(node_id, world_id, NodeRole::Sequencer)
        .expect("node config")
        .with_tick_interval(Duration::from_millis(20))
        .expect("tick interval");
    let mut node_runtime = NodeRuntime::new(config).with_execution_hook(NoopExecutionHook);
    node_runtime.start().expect("start node runtime");
    Arc::new(Mutex::new(node_runtime))
}

fn stop_runtime(runtime: &Arc<Mutex<NodeRuntime>>) {
    runtime
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .stop()
        .expect("stop node runtime");
}

fn register_agent(world: &mut World, agent_id: &str) {
    world.submit_action(Action::RegisterAgent {
        agent_id: agent_id.to_string(),
        pos: GeoPos::new(0, 0, 0),
    });
    world.step().expect("register agent");
}

fn configure_claim_world() -> World {
    let mut world = oasis7_runtime_world_host::world::new();
    world
        .set_governance_execution_policy(oasis7_runtime::GovernanceExecutionPolicy {
            epoch_length_ticks: 1,
            ..oasis7_runtime::GovernanceExecutionPolicy::default()
        })
        .expect("set governance policy");
    register_agent(&mut world, "alice");
    register_agent(&mut world, "bob");
    world
        .set_agent_reputation_score("alice", 0)
        .expect("set reputation");
    world.set_main_token_supply(MainTokenSupplyState {
        total_supply: 325_000_000_000,
        circulating_supply: 0,
        ..MainTokenSupplyState::default()
    });
    world
}

fn save_world(world: &World, prefix: &str) -> PathBuf {
    let dir = unique_temp_dir(prefix);
    fs::create_dir_all(&dir).expect("create temp dir");
    world.save_to_dir(&dir).expect("save world");
    dir
}

fn auto_funding_claim_world_dir() -> PathBuf {
    let mut world = configure_claim_world();
    world
        .set_main_token_treasury_balance(
            oasis7_runtime::MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
            325_000_000_000,
        )
        .expect("seed dedicated pool");
    world.step().expect("persist auto-funding world state root");
    save_world(&world, "auto-funding")
}

fn dispatch_claim_http(
    runtime: &Arc<Mutex<NodeRuntime>>,
    world_dir: &Path,
    world_id: &str,
    path: &str,
    body: &str,
) -> (u16, ChainAgentClaimActionResponse) {
    let http_request = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:5121\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    )
    .into_bytes();
    let (mut server_stream, mut client_stream) = tcp_stream_pair();
    let handled = maybe_handle_agent_claim_request(
        &mut server_stream,
        &http_request,
        runtime,
        "POST",
        path,
        path,
        DEFAULT_NODE_ID,
        world_id,
        world_dir,
    )
    .expect("handler should process request");
    assert!(handled);
    drop(server_stream);
    client_stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set client timeout");
    let mut response_bytes = Vec::new();
    client_stream
        .read_to_end(&mut response_bytes)
        .expect("read handler response");
    decode_http_json_response(&response_bytes)
}

#[test]
fn agent_claim_submit_handler_rejects_unsigned_forged_wrong_chain_and_replayed_requests() {
    let _guard = agent_claim_api_test_guard();
    reset_agent_claim_api_state_for_tests();
    let world_id = "world-agent-claim-auth-guards";
    let runtime = Arc::new(Mutex::new(NodeRuntime::new(
        NodeConfig::new(
            "node-agent-claim-auth-guards",
            world_id,
            NodeRole::Sequencer,
        )
        .expect("node config"),
    )));
    let chain_id = runtime.lock().unwrap().effective_chain_id().to_string();
    let world_dir = auto_funding_claim_world_dir();

    // 1. Legacy unsigned payload is rejected with 400 invalid_request.
    let (status, resp) = dispatch_claim_http(
        &runtime,
        world_dir.as_path(),
        world_id,
        "/v1/chain/agent-claim/submit",
        r#"{"claimer_agent_id":"alice","target_agent_id":"bob"}"#,
    );
    assert_eq!(status, 400);
    assert_eq!(resp.error_code.as_deref(), Some("invalid_request"));

    // 2. Mismatched signer public key vs owner_account_id is rejected with 401 invalid_auth.
    let mut mismatched = build_signed_claim_request("alice", "bob", &chain_id, 1, 41);
    let (other_owner, _, _) = claim_test_signer(42);
    mismatched.owner_account_id = other_owner;
    let (status, resp) = dispatch_claim_http(
        &runtime,
        world_dir.as_path(),
        world_id,
        "/v1/chain/agent-claim/submit",
        &serde_json::to_string(&mismatched).unwrap(),
    );
    assert_eq!(status, 401);
    assert_eq!(resp.error_code.as_deref(), Some("invalid_auth"));

    // 3. Wrong chain_id is rejected with 401 invalid_auth.
    let wrong_chain = build_signed_claim_request("alice", "bob", "wrong-chain-id", 1, 41);
    let (status, resp) = dispatch_claim_http(
        &runtime,
        world_dir.as_path(),
        world_id,
        "/v1/chain/agent-claim/submit",
        &serde_json::to_string(&wrong_chain).unwrap(),
    );
    assert_eq!(status, 401);
    assert_eq!(resp.error_code.as_deref(), Some("invalid_auth"));

    // 4. Signed request with missing claimer fails in preflight with 409 action_rejected.
    let missing_claimer = build_signed_claim_request("unknown-agent", "bob", &chain_id, 1, 41);
    let (status, resp) = dispatch_claim_http(
        &runtime,
        world_dir.as_path(),
        world_id,
        "/v1/chain/agent-claim/submit",
        &serde_json::to_string(&missing_claimer).unwrap(),
    );
    assert_eq!(status, 409);
    assert_eq!(resp.error_code.as_deref(), Some("action_rejected"));
    assert!(
        resp.error
            .as_deref()
            .is_some_and(|e| e.contains("agent not found"))
    );
}

#[test]
fn agent_claim_submit_and_release_handlers_accept_valid_owner_signatures() {
    let _guard = agent_claim_api_test_guard();
    reset_agent_claim_api_state_for_tests();
    let world_id = "world-agent-claim-auto-funding";
    let runtime = started_runtime("node-agent-claim-auto-funding", world_id);
    let chain_id = runtime.lock().unwrap().effective_chain_id().to_string();
    let world_dir = auto_funding_claim_world_dir();

    let (expected_owner, _, _) = claim_test_signer(55);
    let claim_req = build_signed_claim_request("alice", "bob", &chain_id, 1, 55);
    let (status, response) = dispatch_claim_http(
        &runtime,
        world_dir.as_path(),
        world_id,
        "/v1/chain/agent-claim/submit",
        &serde_json::to_string(&claim_req).unwrap(),
    );
    assert_eq!(status, 200, "{response:?}");
    assert!(response.ok);
    let preview = response.preview.expect("claim preview");
    assert_eq!(preview.auto_issued_restricted_amount, Some(325_000_000_000));
    assert_eq!(preview.slot_index, Some(1));
    assert_eq!(
        preview.owner_account_id.as_deref(),
        Some(expected_owner.as_str())
    );

    // Persist the claimed world so we can test /v1/chain/agent-claim/release preflight + auth.
    let mut world =
        oasis7_runtime_world_host::world::load_from_dir(&world_dir).expect("load world");
    let (claim_action, _) = {
        let (acct, pk, sk) = claim_test_signer(55);
        sign_claim_agent_action("alice", "bob", &acct, &chain_id, 1, &pk, &sk).unwrap()
    };
    world.submit_action(claim_action);
    world.step().expect("apply signed claim");
    let claimed_dir = save_world(&world, "claimed-for-release");

    // Replayed nonce=1 or non-owner signer (seed=56) on release is rejected with 409 action_rejected.
    let replay_release = build_signed_release_request("alice", "bob", &chain_id, 1, 55);
    let (st_replay, _) = dispatch_claim_http(
        &runtime,
        claimed_dir.as_path(),
        world_id,
        "/v1/chain/agent-claim/release",
        &serde_json::to_string(&replay_release).unwrap(),
    );
    assert_eq!(st_replay, 409);

    let non_owner_release = build_signed_release_request("alice", "bob", &chain_id, 1, 56);
    let (st_non_owner, _) = dispatch_claim_http(
        &runtime,
        claimed_dir.as_path(),
        world_id,
        "/v1/chain/agent-claim/release",
        &serde_json::to_string(&non_owner_release).unwrap(),
    );
    assert_eq!(st_non_owner, 409);

    // Owner release with monotonic nonce=2 succeeds with 200.
    let valid_release = build_signed_release_request("alice", "bob", &chain_id, 2, 55);
    let (st_ok, rel_resp) = dispatch_claim_http(
        &runtime,
        claimed_dir.as_path(),
        world_id,
        "/v1/chain/agent-claim/release",
        &serde_json::to_string(&valid_release).unwrap(),
    );
    assert_eq!(st_ok, 200, "{rel_resp:?}");
    assert!(rel_resp.ok);

    wait_for_committed_height(&runtime, 1);
    stop_runtime(&runtime);
}

#[test]
fn claim_agent_submission_preserves_the_original_action() {
    let (acct, pk, sk) = claim_test_signer(71);
    let (action, _) =
        sign_claim_agent_action("claimant", "target", &acct, "oasis7-main", 1, &pk, &sk).unwrap();
    let payload = super::build_runtime_action_payload(action).unwrap();
    super::super::runtime_submission::check_canonical_submission(&payload, false);
}
