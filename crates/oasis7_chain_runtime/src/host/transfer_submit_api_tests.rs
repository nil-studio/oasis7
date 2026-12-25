#![cfg(feature = "test_tier_full")]

use super::super::explorer_p0_api::{
    ExplorerBlocksResponse, ExplorerSearchResponse, ExplorerTxResponse, ExplorerTxsResponse,
};
use super::explorer_p1_api::{
    ExplorerAddressResponse, ExplorerAssetsResponse, ExplorerContractResponse,
    ExplorerContractsResponse, ExplorerMempoolResponse,
};
use super::{
    ChainExplorerOverviewResponse, ChainTransferAccountsResponse, ChainTransferHistoryResponse,
    ChainTransferStatusResponse, ChainTransferSubmitRequest, ChainTransferSubmitResponse,
    TransferLifecycleStatus, build_transfer_submit_action_payload,
    maybe_handle_transfer_submit_request, parse_transfer_submit_request,
    verify_transfer_submit_request_auth,
};
use crate::transfer_submit_api::preflight_validate_transfer_request;
use ed25519_dalek::SigningKey;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_client_api::MainTokenWireAmount;
use oasis7_node::{
    NodeConfig, NodeExecutionCommitContext, NodeExecutionCommitResult, NodeExecutionHook, NodeRole,
    NodeRuntime,
};
use oasis7_runtime::{
    Action, EconomicContractFulfillmentKind, EconomicContractState, EconomicContractStatus,
    MainTokenAccountBalance, MainTokenConfig, MainTokenSupplyState, WorldState,
    main_token_account_id_from_node_public_key,
};
use oasis7_world_service::consensus_action_payload::{
    ConsensusActionPayloadBody, decode_consensus_action_payload,
    sign_main_token_runtime_action_auth,
};
use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, fs};

#[path = "transfer_submit_api_explorer_tests.rs"]
mod explorer_tests;
#[path = "transfer_submit_api_status_history_tests.rs"]
mod status_history_tests;

fn tcp_stream_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
    let bind = listener.local_addr().expect("read local addr");
    let client = TcpStream::connect(bind).expect("connect loopback client");
    let (server, _) = listener.accept().expect("accept loopback connection");
    (server, client)
}

#[derive(Debug)]
struct NoopExecutionHook;

impl NodeExecutionHook for NoopExecutionHook {
    fn on_commit(
        &mut self,
        context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        Ok(NodeExecutionCommitResult {
            execution_height: context.height,
            execution_block_hash: format!("noop-block-{}", context.height),
            execution_state_root: format!("noop-root-{}", context.height),
        })
    }
}

fn decode_http_json_response<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> (u16, T) {
    let boundary = bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("response must include HTTP body separator");
    let header = std::str::from_utf8(&bytes[..boundary]).expect("response header utf-8");
    let status = header
        .split_whitespace()
        .nth(1)
        .and_then(|token| token.parse::<u16>().ok())
        .expect("response status code");
    let payload =
        serde_json::from_slice::<T>(&bytes[(boundary + 4)..]).expect("response json payload");
    (status, payload)
}

fn make_temp_dir(label: &str) -> std::path::PathBuf {
    let mut path = env::temp_dir();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_nanos();
    path.push(format!(
        "oasis7_transfer_submit_api_tests_{label}_{}_{}",
        std::process::id(),
        stamp
    ));
    fs::create_dir_all(&path).expect("create temp dir");
    path
}

fn reset_transfer_state_for_tests() {
    super::with_transfer_tracker(|tracker| {
        tracker.by_action_id.clear();
        tracker.action_order.clear();
    });
    super::NEXT_TRANSFER_ACTION_ID.store(1, Ordering::Relaxed);
    super::super::explorer_p0_api::reset_store_for_tests();
}

fn lock_transfer_test_state() -> std::sync::MutexGuard<'static, ()> {
    static TEST_GUARD: OnceLock<Mutex<()>> = OnceLock::new();
    let guard = TEST_GUARD.get_or_init(|| Mutex::new(()));
    let guard = guard
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    reset_transfer_state_for_tests();
    guard
}

fn transfer_test_signer(seed: u8) -> (String, String) {
    let private_key = [seed; 32];
    let signing_key = SigningKey::from_bytes(&private_key);
    (
        hex::encode(signing_key.verifying_key().to_bytes()),
        hex::encode(private_key),
    )
}

fn build_signed_transfer_request_with_accounts(
    from_account_id: String,
    to_account_id: String,
    amount: MainTokenWireAmount,
    nonce: u64,
    public_key: String,
    private_key: String,
) -> ChainTransferSubmitRequest {
    let mut request = ChainTransferSubmitRequest {
        from_account_id,
        to_account_id,
        amount,
        nonce,
        asset_id: None,
        memo: None,
        chain_id: None,
        network_id: None,
        tx_version: None,
        tx_type: None,
        valid_until_unix_ms: None,
        max_fee: None,
        fee_asset_id: None,
        application_payload_hash: None,
        client_request_id: None,
        public_key,
        signature: String::new(),
    };
    let action = Action::TransferMainToken {
        from_account_id: request.from_account_id.clone(),
        to_account_id: request.to_account_id.clone(),
        amount: request.amount,
        nonce: request.nonce,
        asset_id: request.asset_id.clone(),
        memo: request.memo.clone(),
        chain_id: request.chain_id.clone(),
        network_id: request.network_id.clone(),
        tx_version: request.tx_version,
        tx_type: request.tx_type.clone(),
        valid_until_unix_ms: request.valid_until_unix_ms,
        max_fee: request.max_fee,
        fee_asset_id: request.fee_asset_id.clone(),
        application_payload_hash: request.application_payload_hash.clone(),
        client_request_id: request.client_request_id.clone(),
    };
    request.signature = sign_main_token_runtime_action_auth(
        &action,
        request.from_account_id.as_str(),
        request.public_key.as_str(),
        private_key.as_str(),
    )
    .expect("sign transfer request")
    .signature
    .expect("single signer transfer proof signature");
    request
}

fn build_signed_transfer_request(
    seed: u8,
    to_seed: u8,
    amount: MainTokenWireAmount,
    nonce: u64,
) -> ChainTransferSubmitRequest {
    let (public_key, private_key) = transfer_test_signer(seed);
    let (to_public_key, _) = transfer_test_signer(to_seed);
    build_signed_transfer_request_with_accounts(
        main_token_account_id_from_node_public_key(public_key.as_str()),
        main_token_account_id_from_node_public_key(to_public_key.as_str()),
        amount,
        nonce,
        public_key,
        private_key,
    )
}

fn resign_transfer_request(request: &mut ChainTransferSubmitRequest, private_key: &str) {
    let action = Action::TransferMainToken {
        from_account_id: request.from_account_id.clone(),
        to_account_id: request.to_account_id.clone(),
        amount: request.amount,
        nonce: request.nonce,
        asset_id: request.asset_id.clone(),
        memo: request.memo.clone(),
        chain_id: request.chain_id.clone(),
        network_id: request.network_id.clone(),
        tx_version: request.tx_version,
        tx_type: request.tx_type.clone(),
        valid_until_unix_ms: request.valid_until_unix_ms,
        max_fee: request.max_fee,
        fee_asset_id: request.fee_asset_id.clone(),
        application_payload_hash: request.application_payload_hash.clone(),
        client_request_id: request.client_request_id.clone(),
    };
    request.signature = sign_main_token_runtime_action_auth(
        &action,
        request.from_account_id.as_str(),
        request.public_key.as_str(),
        private_key,
    )
    .expect("re-sign transfer request")
    .signature
    .expect("single signer transfer proof signature");
}

fn serialize_transfer_request(request: &ChainTransferSubmitRequest) -> Vec<u8> {
    serde_json::to_vec(request).expect("serialize transfer request")
}

#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn seed_world_for_explorer_p1(temp_dir: &Path) {
    let mut state = WorldState::default();
    state.main_token_config = MainTokenConfig {
        symbol: "OC".to_string(),
        decimals: 9,
        ..MainTokenConfig::default()
    };
    state.main_token_supply = MainTokenSupplyState {
        total_supply: 1_000_000,
        circulating_supply: 500_000,
        total_issued: 600_000,
        total_burned: 100_000,
    };
    state.main_token_balances.insert(
        "player:alice".to_string(),
        MainTokenAccountBalance {
            account_id: "player:alice".to_string(),
            liquid_balance: 1200,
            vested_balance: 300,
            restricted_starter_claim_balance: 125,
        },
    );
    state
        .main_token_transfer_nonces
        .insert("player:alice".to_string(), 7);
    state.economic_contracts.insert(
        "contract:alpha".to_string(),
        EconomicContractState {
            contract_id: "contract:alpha".to_string(),
            creator_agent_id: "player:alice".to_string(),
            counterparty_agent_id: "player:bob".to_string(),
            fulfillment_kind: EconomicContractFulfillmentKind::AtomicExchange,
            settlement_kind: ResourceKind::Electricity,
            settlement_amount: 88,
            reputation_stake: 5,
            expires_at: 1234,
            description: "power swap".to_string(),
            status: EconomicContractStatus::Accepted,
            accepted_at: Some(1000),
            settled_at: None,
            settlement_success: None,
            transfer_amount: 0,
            tax_amount: 0,
            settlement_notes: None,
        },
    );

    let world = oasis7_runtime_world_host::world::new_with_state(state);
    world
        .save_to_dir(temp_dir)
        .expect("save seeded world for explorer p1 tests");
}

#[test]
fn parse_transfer_submit_request_rejects_same_account() {
    let _guard = lock_transfer_test_state();
    let (public_key, private_key) = transfer_test_signer(7);
    let account_id = main_token_account_id_from_node_public_key(public_key.as_str());
    let request = build_signed_transfer_request_with_accounts(
        account_id.clone(),
        account_id,
        7,
        1,
        public_key,
        private_key,
    );
    let body = serialize_transfer_request(&request);
    let err = parse_transfer_submit_request(body.as_slice())
        .expect_err("same source and target must fail");
    assert!(err.contains("cannot be the same"));
}

#[test]
fn build_transfer_submit_action_payload_encodes_runtime_action() {
    let _guard = lock_transfer_test_state();
    let request = build_signed_transfer_request(7, 8, 7, 2);
    let body = serialize_transfer_request(&request);
    let request = parse_transfer_submit_request(body.as_slice()).expect("request should parse");
    let payload = build_transfer_submit_action_payload(&request).expect("payload");
    super::super::runtime_submission::check_canonical_submission(&payload, true);
    let decoded = decode_consensus_action_payload(payload.as_slice()).expect("decode payload");
    match decoded {
        ConsensusActionPayloadBody::RuntimeAction { action } => match action {
            Action::TransferMainToken {
                from_account_id,
                to_account_id,
                amount,
                nonce,
                asset_id,
                memo,
                chain_id,
                network_id,
                tx_version,
                tx_type,
                valid_until_unix_ms,
                max_fee,
                fee_asset_id,
                application_payload_hash,
                client_request_id,
            } => {
                let expected = build_signed_transfer_request(7, 8, 7, 2);
                assert_eq!(from_account_id, expected.from_account_id);
                assert_eq!(to_account_id, expected.to_account_id);
                assert_eq!(amount, 7);
                assert_eq!(nonce, 2);
                assert_eq!(asset_id, expected.asset_id);
                assert_eq!(memo, expected.memo);
                assert_eq!(chain_id, expected.chain_id);
                assert_eq!(network_id, expected.network_id);
                assert_eq!(tx_version, expected.tx_version);
                assert_eq!(tx_type, expected.tx_type);
                assert_eq!(valid_until_unix_ms, expected.valid_until_unix_ms);
                assert_eq!(max_fee, expected.max_fee);
                assert_eq!(fee_asset_id, expected.fee_asset_id);
                assert_eq!(application_payload_hash, expected.application_payload_hash);
                assert_eq!(client_request_id, expected.client_request_id);
            }
            other => panic!("expected TransferMainToken action, got {other:?}"),
        },
        other => panic!("expected runtime action payload, got {other:?}"),
    }
}

#[test]
fn build_transfer_submit_action_payload_carries_v2_context_fields() {
    let _guard = lock_transfer_test_state();
    let (public_key, private_key) = transfer_test_signer(17);
    let (to_public_key, _) = transfer_test_signer(18);
    let mut request = build_signed_transfer_request_with_accounts(
        main_token_account_id_from_node_public_key(public_key.as_str()),
        main_token_account_id_from_node_public_key(to_public_key.as_str()),
        9,
        4,
        public_key,
        private_key.clone(),
    );
    request.asset_id = Some("main_token".to_string());
    request.memo = Some("bridge:deposit:alpha".to_string());
    request.chain_id = Some("oasis7-main".to_string());
    request.network_id = Some("prod".to_string());
    request.tx_version = Some(2);
    request.tx_type = Some("asset_transfer".to_string());
    request.valid_until_unix_ms = Some(1_900_000_000_000);
    request.max_fee = Some(42);
    request.fee_asset_id = Some("main_token".to_string());
    request.application_payload_hash = Some("sha256:payload-alpha".to_string());
    request.client_request_id = Some("client-alpha".to_string());

    let action = Action::TransferMainToken {
        from_account_id: request.from_account_id.clone(),
        to_account_id: request.to_account_id.clone(),
        amount: request.amount,
        nonce: request.nonce,
        asset_id: request.asset_id.clone(),
        memo: request.memo.clone(),
        chain_id: request.chain_id.clone(),
        network_id: request.network_id.clone(),
        tx_version: request.tx_version,
        tx_type: request.tx_type.clone(),
        valid_until_unix_ms: request.valid_until_unix_ms,
        max_fee: request.max_fee,
        fee_asset_id: request.fee_asset_id.clone(),
        application_payload_hash: request.application_payload_hash.clone(),
        client_request_id: request.client_request_id.clone(),
    };
    request.signature = sign_main_token_runtime_action_auth(
        &action,
        request.from_account_id.as_str(),
        request.public_key.as_str(),
        private_key.as_str(),
    )
    .expect("sign v2 transfer request")
    .signature
    .expect("v2 signature");

    let body = serialize_transfer_request(&request);
    let parsed = parse_transfer_submit_request(body.as_slice()).expect("request should parse");
    let payload = build_transfer_submit_action_payload(&parsed).expect("payload");
    let decoded = decode_consensus_action_payload(payload.as_slice()).expect("decode payload");
    match decoded {
        ConsensusActionPayloadBody::RuntimeAction { action } => match action {
            Action::TransferMainToken {
                asset_id,
                memo,
                chain_id,
                network_id,
                tx_version,
                tx_type,
                valid_until_unix_ms,
                max_fee,
                fee_asset_id,
                application_payload_hash,
                client_request_id,
                ..
            } => {
                assert_eq!(asset_id.as_deref(), Some("main_token"));
                assert_eq!(memo.as_deref(), Some("bridge:deposit:alpha"));
                assert_eq!(chain_id.as_deref(), Some("oasis7-main"));
                assert_eq!(network_id.as_deref(), Some("prod"));
                assert_eq!(tx_version, Some(2));
                assert_eq!(tx_type.as_deref(), Some("asset_transfer"));
                assert_eq!(valid_until_unix_ms, Some(1_900_000_000_000));
                assert_eq!(max_fee, Some(42));
                assert_eq!(fee_asset_id.as_deref(), Some("main_token"));
                assert_eq!(
                    application_payload_hash.as_deref(),
                    Some("sha256:payload-alpha")
                );
                assert_eq!(client_request_id.as_deref(), Some("client-alpha"));
            }
            other => panic!("expected TransferMainToken action, got {other:?}"),
        },
        other => panic!("expected runtime action payload, got {other:?}"),
    }
    verify_transfer_submit_request_auth(&parsed).expect("v2 request auth should verify");
}

#[test]
fn verify_transfer_submit_request_auth_accepts_live_browser_captured_signature() {
    let _guard = lock_transfer_test_state();
    let request = ChainTransferSubmitRequest {
        from_account_id:
            "oc:pk:fded5085f1e8099257b7bfb2346eb6bd4194c3351d8f97686b18cfcc5969e0a3"
                .to_string(),
        to_account_id: "oc:pk:1111111111111111111111111111111111111111111111111111111111111111"
            .to_string(),
        amount: 1,
        nonce: 1,
        asset_id: None,
        memo: None,
        chain_id: None,
        network_id: None,
        tx_version: None,
        tx_type: None,
        valid_until_unix_ms: None,
        max_fee: None,
        fee_asset_id: None,
        application_payload_hash: None,
        client_request_id: None,
        public_key: "fded5085f1e8099257b7bfb2346eb6bd4194c3351d8f97686b18cfcc5969e0a3"
            .to_string(),
        signature:
            "octransferauth:v1:9200ab505c80b5d27fb1a4e79624a083f2047669404d8c7d562e7d6b7da9154fcf7b85e96ab4c02bd5f2910845e4a7ce791d87398e0e3b9004bb022749d6830b"
                .to_string(),
    };
    let body = serialize_transfer_request(&request);
    let parsed = parse_transfer_submit_request(body.as_slice()).expect("request should parse");
    let action = Action::TransferMainToken {
        from_account_id: parsed.from_account_id.clone(),
        to_account_id: parsed.to_account_id.clone(),
        amount: parsed.amount,
        nonce: parsed.nonce,
        asset_id: parsed.asset_id.clone(),
        memo: parsed.memo.clone(),
        chain_id: parsed.chain_id.clone(),
        network_id: parsed.network_id.clone(),
        tx_version: parsed.tx_version,
        tx_type: parsed.tx_type.clone(),
        valid_until_unix_ms: parsed.valid_until_unix_ms,
        max_fee: parsed.max_fee,
        fee_asset_id: parsed.fee_asset_id.clone(),
        application_payload_hash: parsed.application_payload_hash.clone(),
        client_request_id: parsed.client_request_id.clone(),
    };
    let expected_signature = sign_main_token_runtime_action_auth(
        &action,
        parsed.from_account_id.as_str(),
        parsed.public_key.as_str(),
        "c7a149783d4d97d4b36f6f97ae43eb71af7fe595b7f717d329c96be3e58fdc29",
    )
    .expect("runtime helper should sign")
    .signature
    .expect("runtime helper signature");
    assert_eq!(
        parsed.signature, expected_signature,
        "runtime helper signature drift"
    );
    verify_transfer_submit_request_auth(&parsed).expect("browser-captured signature should verify");
}

#[test]
fn preflight_transfer_rejects_expired_v2_request() {
    let _guard = lock_transfer_test_state();
    let temp_dir = make_temp_dir("transfer_preflight_expired_v2");
    seed_world_for_explorer_p1(temp_dir.as_path());
    let (public_key, private_key) = transfer_test_signer(19);
    let (to_public_key, _) = transfer_test_signer(20);
    let mut request = build_signed_transfer_request_with_accounts(
        main_token_account_id_from_node_public_key(public_key.as_str()),
        main_token_account_id_from_node_public_key(to_public_key.as_str()),
        5,
        2,
        public_key.clone(),
        private_key.clone(),
    );
    request.asset_id = Some("main_token".to_string());
    request.memo = Some("expiry-check".to_string());
    request.chain_id = Some("oasis7-main".to_string());
    request.tx_version = Some(2);
    request.tx_type = Some("asset_transfer".to_string());
    request.valid_until_unix_ms = Some(1);
    request.max_fee = Some(77);
    request.fee_asset_id = Some("main_token".to_string());
    request.application_payload_hash = Some("sha256:payload-expiry".to_string());
    request.client_request_id = Some("client-expiry".to_string());
    let action = Action::TransferMainToken {
        from_account_id: request.from_account_id.clone(),
        to_account_id: request.to_account_id.clone(),
        amount: request.amount,
        nonce: request.nonce,
        asset_id: request.asset_id.clone(),
        memo: request.memo.clone(),
        chain_id: request.chain_id.clone(),
        network_id: request.network_id.clone(),
        tx_version: request.tx_version,
        tx_type: request.tx_type.clone(),
        valid_until_unix_ms: request.valid_until_unix_ms,
        max_fee: request.max_fee,
        fee_asset_id: request.fee_asset_id.clone(),
        application_payload_hash: request.application_payload_hash.clone(),
        client_request_id: request.client_request_id.clone(),
    };
    request.signature = sign_main_token_runtime_action_auth(
        &action,
        request.from_account_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
    )
    .expect("sign expired request")
    .signature
    .expect("signature");

    let err = preflight_validate_transfer_request(temp_dir.as_path(), &request)
        .expect_err("expired request should fail");
    assert_eq!(err.0, "expired");
    assert!(err.1.contains("expired"));
    let _ = fs::remove_dir_all(temp_dir);
}

#[path = "transfer_submit_api_metrics_and_auth_tests.rs"]
mod transfer_submit_api_metrics_and_auth_tests;
