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
    TransferLifecycleStatus, build_transfer_submit_action, build_transfer_submit_action_payload,
    maybe_handle_transfer_submit_request, parse_transfer_submit_request,
    verify_transfer_submit_request_auth,
};
use crate::transfer_submit_api::preflight_validate_transfer_request;
use ed25519_dalek::SigningKey;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_client_api::MainTokenWireAmount;
use oasis7_node::{NodeConfig, NodeRole, NodeRuntime};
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
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, fs};

#[path = "transfer_submit_api_explorer_tests.rs"]
mod explorer_tests;
#[path = "transfer_submit_api_status_history_tests.rs"]
mod status_history_tests;

use crate::submit_api_test_support::{
    NoopExecutionHook, decode_http_json_response, tcp_stream_pair,
};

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
    let mut request = ChainTransferSubmitRequest::new_signed(
        from_account_id,
        to_account_id,
        amount,
        nonce,
        public_key,
        String::new(),
    );
    request.asset_id = Some("main_token".to_string());
    request.chain_id = Some("oasis7-main".to_string());
    request.tx_version = Some(2);
    request.tx_type = Some("asset_transfer".to_string());
    request.max_fee = Some(1_000_000);
    request.fee_asset_id = Some("main_token".to_string());
    let action = build_transfer_submit_action(&request);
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
    let action = build_transfer_submit_action(request);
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
#[allow(clippy::needless_update)]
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
            ..Default::default()
        },
    );
    state
        .main_token_transfer_nonces
        .insert("player:alice".to_string(), 7);
    let (p1_alice_pk, _) = transfer_test_signer(51);
    let (p1_bob_pk, _) = transfer_test_signer(52);
    let p1_alice_acct = main_token_account_id_from_node_public_key(p1_alice_pk.as_str());
    let p1_bob_acct = main_token_account_id_from_node_public_key(p1_bob_pk.as_str());
    state.main_token_balances.insert(
        p1_alice_acct.clone(),
        MainTokenAccountBalance {
            account_id: p1_alice_acct.clone(),
            liquid_balance: 1200,
            vested_balance: 300,
            restricted_starter_claim_balance: 125,
            ..Default::default()
        },
    );
    state
        .main_token_transfer_nonces
        .insert(p1_alice_acct.clone(), 7);
    state.economic_contracts.insert(
        "contract:alpha".to_string(),
        EconomicContractState {
            contract_id: "contract:alpha".to_string(),
            creator_agent_id: p1_alice_acct,
            counterparty_agent_id: p1_bob_acct,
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
                ..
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

    let action = build_transfer_submit_action(&request);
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
fn verify_transfer_submit_request_auth_rejects_retired_v1_prefix_and_missing_chain_id() {
    let _guard = lock_transfer_test_state();
    let mut legacy_v1 = build_signed_transfer_request(21, 22, 1, 1);
    legacy_v1.signature =
        legacy_v1
            .signature
            .replacen("octransferauth:v2:", "octransferauth:v1:", 1);
    let (code, _) =
        verify_transfer_submit_request_auth(&legacy_v1).expect_err("retired v1 prefix must fail");
    assert_eq!(code, "invalid_signature");

    let mut missing_chain = build_signed_transfer_request(23, 24, 1, 1);
    missing_chain.chain_id = None;
    let (code, _) = verify_transfer_submit_request_auth(&missing_chain)
        .expect_err("missing chain_id must fail");
    assert_eq!(code, "invalid_request");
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
    let action = build_transfer_submit_action(&request);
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

#[test]
fn transfer_submission_keeps_signed_memo_in_paid_catalog() {
    use oasis7_runtime::main_token_account_id_from_node_public_key;
    use oasis7_world_service::consensus_action_payload::sign_main_token_runtime_action_auth;

    let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    let public = hex::encode(key.verifying_key().to_bytes());
    let recipient = ed25519_dalek::SigningKey::from_bytes(&[8; 32]);
    let mut request: ChainTransferSubmitRequest = serde_json::from_value(serde_json::json!({
        "from_account_id": main_token_account_id_from_node_public_key(&public),
        "to_account_id": main_token_account_id_from_node_public_key(&hex::encode(recipient.verifying_key().to_bytes())),
        "amount": 7, "nonce": 2, "memo": "transfer fixture", "chain_id": "oasis7-main",
        "public_key": public, "signature": ""
    }))
    .unwrap();
    request.signature = sign_main_token_runtime_action_auth(
        &build_transfer_submit_action(&request),
        &request.from_account_id,
        &request.public_key,
        &hex::encode(key.to_bytes()),
    )
    .unwrap()
    .signature
    .unwrap();
    let bytes = build_transfer_submit_action_payload(&request).unwrap();
    request.memo = Some("changed".into());
    assert!(verify_transfer_submit_request_auth(&request).is_err());
    super::super::runtime_submission::check_canonical_submission(&bytes, true);
}

#[path = "transfer_submit_api_metrics_and_auth_tests.rs"]
mod transfer_submit_api_metrics_and_auth_tests;

#[test]
fn preflight_cache_serves_1000_concurrent_requests_with_zero_disk_deserializations_and_refreshes_on_commit()
 {
    let _guard = lock_transfer_test_state();
    let temp_dir = make_temp_dir("preflight_zero_disk_io_1000");
    let (from_pk, from_sk) = transfer_test_signer(61);
    let (to_pk, _) = transfer_test_signer(62);
    let from_acct = main_token_account_id_from_node_public_key(from_pk.as_str());
    let to_acct = main_token_account_id_from_node_public_key(to_pk.as_str());

    let mut cfg = oasis7_runtime::production_hardened_main_token_config();
    cfg.tx_base_fee = Some(1_000_000);
    cfg.min_account_existential_deposit = Some(10_000_000);

    let mut world = oasis7_runtime_world_host::world::new_production_hardened();
    world.set_main_token_config(cfg);
    world.set_main_token_supply(MainTokenSupplyState {
        total_supply: 1_000_000_000,
        circulating_supply: 1_000_000_000,
        ..MainTokenSupplyState::default()
    });
    world
        .set_main_token_account_balance(from_acct.as_str(), 500_000_000, 0)
        .expect("seed sender");
    oasis7_chain_live_services::execution_persistence::persist_execution_world(
        temp_dir.as_path(),
        &world,
    )
    .expect("commit block 1 execution world");

    let mut valid_req = build_signed_transfer_request_with_accounts(
        from_acct.clone(),
        to_acct.clone(),
        20_000_000,
        1,
        from_pk.clone(),
        from_sk.clone(),
    );
    valid_req.max_fee = Some(1_500_000);
    valid_req.priority_tip = Some(250_000);
    resign_transfer_request(&mut valid_req, from_sk.as_str());
    verify_transfer_submit_request_auth(&valid_req).expect("priority_tip signed request verifies");

    // Remove underlying persistence files after commit to prove mathematically AND physically
    // that 1,000 concurrent preflight calls perform 0 disk reads and 0 snapshot deserializations.
    let _ = fs::remove_file(temp_dir.join("snapshot.json"));
    let _ = fs::remove_file(temp_dir.join("journal.json"));

    let disk_loads_before =
        oasis7_chain_live_services::execution_persistence::preflight_disk_deserialization_count_for_dir(temp_dir.as_path());
    let shared_dir = Arc::new(temp_dir.clone());
    let shared_req = Arc::new(valid_req.clone());
    let mut workers = Vec::with_capacity(8);
    for worker_idx in 0..8_usize {
        let dir = Arc::clone(&shared_dir);
        let req = Arc::clone(&shared_req);
        workers.push(std::thread::spawn(move || {
            for i in 0..125_usize {
                if (worker_idx + i) % 2 == 0 {
                    preflight_validate_transfer_request(dir.as_path(), &req)
                        .expect("cached transfer preflight");
                } else {
                    let claim_err =
                        oasis7_chain_live_services::agent_claim_api::preflight_agent_claim_action(
                            dir.as_path(),
                            oasis7_runtime::Action::ReleaseAgentClaim {
                                claimer_agent_id: "missing-claimer".to_string(),
                                target_agent_id: "missing-target".to_string(),
                                owner_account_id: None,
                                chain_id: None,
                                nonce: None,
                                public_key: None,
                                signature: None,
                            },
                        )
                        .expect_err("missing agent claim rejected cleanly from cached snapshot");
                    assert!(!claim_err.0.is_empty());
                }
            }
        }));
    }
    for worker in workers {
        worker.join().expect("preflight worker thread");
    }
    let disk_loads_after =
        oasis7_chain_live_services::execution_persistence::preflight_disk_deserialization_count_for_dir(temp_dir.as_path());
    assert_eq!(
        disk_loads_after - disk_loads_before,
        0,
        "1,000 concurrent preflight requests must perform 0 disk world snapshot deserializations"
    );

    // Dust new-account creation (< 10_000_000) and under-fee requests are rejected in preflight.
    let mut dust_req = (*shared_req).clone();
    dust_req.amount = 1;
    let (dust_code, _) = preflight_validate_transfer_request(temp_dir.as_path(), &dust_req)
        .expect_err("dust account creation must fail preflight");
    assert_eq!(dust_code, "below_existential_deposit");

    let mut low_fee_req = (*shared_req).clone();
    low_fee_req.max_fee = Some(1_000_000);
    low_fee_req.priority_tip = Some(250_000);
    let (fee_code, _) = preflight_validate_transfer_request(temp_dir.as_path(), &low_fee_req)
        .expect_err("max_fee below base_fee + priority_tip must fail preflight");
    assert_eq!(fee_code, "fee_below_required");

    // Next block commit atomically refreshes the cached snapshot view without disk reloads.
    world.submit_action(build_transfer_submit_action(&valid_req));
    world.step().expect("apply block 2 transfer");
    fs::create_dir_all(temp_dir.as_path()).expect("ensure world dir");
    oasis7_chain_live_services::execution_persistence::persist_execution_world(
        temp_dir.as_path(),
        &world,
    )
    .expect("commit block 2 execution world");
    let (replay_code, _) = preflight_validate_transfer_request(temp_dir.as_path(), &valid_req)
        .expect_err("committed nonce=1 must now fail preflight as nonce_replay");
    assert_eq!(replay_code, "nonce_replay");
    assert_eq!(
        oasis7_chain_live_services::execution_persistence::preflight_disk_deserialization_count_for_dir(temp_dir.as_path())
            - disk_loads_before,
        0
    );

    oasis7_chain_live_services::execution_persistence::invalidate_preflight_execution_world_cache(
        temp_dir.as_path(),
    );
    let _ = fs::remove_dir_all(temp_dir);
}
