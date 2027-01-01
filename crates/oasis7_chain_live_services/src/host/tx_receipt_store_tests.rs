use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use oasis7_client_api::{
    ChainTransferAccountsResponse, ChainTransferSubmitRequest, ChainTransferSubmitResponse,
    ChainTxReceiptResponse, TransferLifecycleStatus, compute_transfer_submit_tx_hash,
    derive_deterministic_transfer_action_id, encode_canonical_account_id_to_bech32,
    encode_transfer_submit_envelope_cbor,
};

use crate::explorer_p0_api::{ExplorerSearchResponse, ExplorerTxResponse, ExplorerTxsResponse};
use crate::oasis7_node::{
    NodeCommittedAction, NodeCommittedActionBatch, NodeConfig, NodeRole, NodeRuntime,
};
use crate::oasis7_runtime::{
    MainTokenAccountBalance, MainTokenBurnPolicy, MainTokenConfig, MainTokenSupplyState, WorldState,
};
use crate::oasis7_world_service::consensus_action_payload::sign_main_token_runtime_action_auth;
use crate::submit_api_test_support::{
    NoopExecutionHook, decode_http_json_response, tcp_stream_pair,
};
use crate::transfer_submit_api::explorer_p1_api::{
    ExplorerAddressResponse, ExplorerAssetsResponse,
};
use crate::transfer_submit_api::{
    ChainTransferHistoryResponse, ChainTransferStatusResponse, build_transfer_submit_action,
    build_transfer_submit_action_payload, maybe_handle_transfer_submit_request,
    with_transfer_tracker,
};

use super::*;

struct TempWorldDirGuard {
    path: PathBuf,
}

impl TempWorldDirGuard {
    fn new(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        // keep(raw_temp_dir): oasis7_chain_live_services does not depend on oasis7_test_support; RAII Drop removes directory.
        let path = std::env::temp_dir().join(format!(
            "oasis7_tx_receipt_store_{label}_{}_{stamp}_{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp world dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        self.path.as_path()
    }
}

impl Drop for TempWorldDirGuard {
    fn drop(&mut self) {
        crate::execution_persistence::invalidate_preflight_execution_world_cache(
            self.path.as_path(),
        );
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn lock_receipt_test_state() -> std::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let guard = TEST_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    with_transfer_tracker(|tracker| {
        tracker.by_action_id.clear();
        tracker.action_order.clear();
        tracker.tx_hash_by_action_id.clear();
    });
    crate::explorer_p0_api::reset_store_for_tests();
    super::reset_store_for_tests();
    guard
}

fn signer_from_seed(seed: u8) -> (String, String, String, String) {
    let sk_bytes = [seed; 32];
    let sk = SigningKey::from_bytes(&sk_bytes);
    let pk_hex = hex::encode(sk.verifying_key().to_bytes());
    let sk_hex = hex::encode(sk_bytes);
    let canonical = format!("oc:pk:{pk_hex}");
    let bech32 = encode_canonical_account_id_to_bech32(&canonical).expect("encode oc1");
    (pk_hex, sk_hex, canonical, bech32)
}

fn seed_hardened_world(dir: &Path, sender_canonical: &str, recipient_canonical: &str) {
    let mut state = WorldState::default();
    state.main_token_config = MainTokenConfig {
        symbol: "OC".to_string(),
        decimals: 9,
        tx_base_fee: Some(1_000_000),
        min_account_existential_deposit: Some(10_000_000),
        burn_policy: MainTokenBurnPolicy {
            gas_base_fee_burn_bps: 3_000,
            ..MainTokenBurnPolicy::default()
        },
        ..MainTokenConfig::default()
    };
    state.main_token_supply = MainTokenSupplyState {
        total_supply: 100_000_000_000,
        circulating_supply: 100_000_000_000,
        total_issued: 100_000_000_000,
        total_burned: 0,
    };
    state.main_token_balances.insert(
        sender_canonical.to_string(),
        MainTokenAccountBalance {
            account_id: sender_canonical.to_string(),
            liquid_balance: 50_000_000_000,
            vested_balance: 0,
            restricted_starter_claim_balance: 0,
        },
    );
    state.main_token_balances.insert(
        recipient_canonical.to_string(),
        MainTokenAccountBalance {
            account_id: recipient_canonical.to_string(),
            liquid_balance: 20_000_000,
            vested_balance: 0,
            restricted_starter_claim_balance: 0,
        },
    );
    let world = oasis7_runtime_world_host::world::new_with_state(state);
    world.save_to_dir(dir).expect("save seeded world");
}

fn build_signed_v2_request(
    from_canonical: &str,
    to_canonical: &str,
    pk_hex: &str,
    sk_hex: &str,
    amount: u128,
    nonce: u64,
    priority_tip: Option<u128>,
) -> ChainTransferSubmitRequest {
    let mut req = ChainTransferSubmitRequest::new_signed(
        from_canonical,
        to_canonical,
        amount,
        nonce,
        pk_hex,
        String::new(),
    );
    req.chain_id = Some("oasis7-main".to_string());
    req.asset_id = Some("main_token".to_string());
    req.tx_version = Some(2);
    req.tx_type = Some("asset_transfer".to_string());
    req.max_fee = Some(2_000_000);
    req.priority_tip = priority_tip;
    req.fee_asset_id = Some("main_token".to_string());
    let action = build_transfer_submit_action(&req);
    req.signature = sign_main_token_runtime_action_auth(&action, from_canonical, pk_hex, sk_hex)
        .expect("sign transfer")
        .signature
        .expect("ed25519 sig");
    req
}

fn send_http<T: serde::de::DeserializeOwned>(
    runtime: &Arc<Mutex<NodeRuntime>>,
    method: &str,
    path: &str,
    raw_http: &str,
    world_dir: &Path,
) -> (u16, T) {
    let (mut server, mut client) = tcp_stream_pair();
    let handled = maybe_handle_transfer_submit_request(
        &mut server,
        raw_http.as_bytes(),
        runtime,
        method,
        path,
        "node-receipt-test",
        "world-receipt-test",
        world_dir,
    )
    .expect("handle HTTP");
    assert!(handled, "expected {method} {path} to be handled");
    drop(server);
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let mut buf = Vec::new();
    client.read_to_end(&mut buf).expect("read response");
    decode_http_json_response(&buf)
}

fn http_get<T: serde::de::DeserializeOwned>(
    runtime: &Arc<Mutex<NodeRuntime>>,
    target: &str,
    world_dir: &Path,
) -> (u16, T) {
    let path = target.split('?').next().unwrap_or(target);
    let raw = format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:5121\r\n\r\n");
    send_http(runtime, "GET", path, &raw, world_dir)
}

fn http_post_json<B: serde::Serialize, T: serde::de::DeserializeOwned>(
    runtime: &Arc<Mutex<NodeRuntime>>,
    path: &str,
    payload: &B,
    world_dir: &Path,
) -> (u16, T) {
    let body = serde_json::to_string(payload).expect("json");
    let raw = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:5121\r\nContent-Length: {}\r\n\r\n{body}",
        body.len(),
    );
    send_http(runtime, "POST", path, &raw, world_dir)
}

#[test]
fn offline_tx_hash_oc1_bech32_submit_and_persistent_receipt_survive_cold_restart() {
    let _guard = lock_receipt_test_state();
    let temp = TempWorldDirGuard::new("restart_e2e");
    let (pk_a, sk_a, acct_a, oc1_a) = signer_from_seed(61);
    let (_, _, acct_b, oc1_b) = signer_from_seed(62);
    seed_hardened_world(temp.path(), &acct_a, &acct_b);

    let config = NodeConfig::new("node-receipt-test", "oasis7-main", NodeRole::Sequencer)
        .expect("config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick");
    let mut node = NodeRuntime::new(config)
        .with_bound_chain_id("oasis7-main")
        .with_execution_hook(NoopExecutionHook);
    node.start().expect("start node");
    let runtime = Arc::new(Mutex::new(node));

    // Client signs canonical identity and submits using oc1... Bech32 display addresses!
    let canonical_req =
        build_signed_v2_request(&acct_a, &acct_b, &pk_a, &sk_a, 25_000_000, 1, Some(250_000));
    let mut oc1_wire_req = canonical_req.clone();
    oc1_wire_req.from_account_id = oc1_a.clone();
    oc1_wire_req.to_account_id = oc1_b.clone();

    // Offline CBOR and tx_hash precomputed before contacting node
    let offline_cbor = encode_transfer_submit_envelope_cbor(&oc1_wire_req).expect("offline cbor");
    let server_cbor = build_transfer_submit_action_payload(&canonical_req).expect("server cbor");
    assert_eq!(offline_cbor, server_cbor);
    let offline_tx_hash = compute_transfer_submit_tx_hash(&oc1_wire_req).expect("offline tx_hash");

    let (status_code, submit_resp): (u16, ChainTransferSubmitResponse) = http_post_json(
        &runtime,
        "/v1/chain/transfer/submit",
        &oc1_wire_req,
        temp.path(),
    );
    assert_eq!(status_code, 200);
    assert!(submit_resp.ok, "{submit_resp:?}");
    assert_eq!(
        submit_resp.tx_hash.as_deref(),
        Some(offline_tx_hash.as_str())
    );
    assert_eq!(
        submit_resp.action_id,
        Some(derive_deterministic_transfer_action_id(&offline_cbor))
    );

    // Poll /v1/chain/transfer/receipt?tx_hash=<offline_tx_hash> until confirmed
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut confirmed_receipt = None;
    while Instant::now() < deadline {
        let (code, resp): (u16, ChainTxReceiptResponse) = http_get(
            &runtime,
            &format!("/v1/chain/transfer/receipt?tx_hash={offline_tx_hash}"),
            temp.path(),
        );
        assert_eq!(code, 200);
        if let Some(r) = resp.receipt
            && r.status == TransferLifecycleStatus::Confirmed
        {
            confirmed_receipt = Some(r);
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let receipt = confirmed_receipt.expect("receipt should confirm");
    assert_eq!(receipt.tx_hash, offline_tx_hash);
    assert!(receipt.block_height.expect("block_height") >= 1);
    assert_eq!(receipt.tx_index, Some(0));
    // base_fee (1_000_000) + priority_tip (250_000) = 1_250_000; 30% of base_fee burned = 300_000
    assert_eq!(receipt.fee_charged, 1_250_000);
    assert_eq!(receipt.events.len(), 2);
    assert_eq!(receipt.events[0].event_type, "main_token.transfer");
    assert_eq!(receipt.events[1].event_type, "main_token.fee_settled");
    assert_eq!(
        receipt.events[1]
            .attributes
            .get("burn_amount")
            .map(String::as_str),
        Some("300000")
    );
    assert_eq!(
        receipt.events[1]
            .attributes
            .get("treasury_amount")
            .map(String::as_str),
        Some("950000")
    );

    // Accounts endpoint exposes oc1... display_address, and Explorer P0/P1 accept oc1... filters
    let (_, accounts_resp): (u16, ChainTransferAccountsResponse) =
        http_get(&runtime, "/v1/chain/transfer/accounts", temp.path());
    let sender_entry = accounts_resp
        .accounts
        .iter()
        .find(|a| a.account_id == acct_a)
        .expect("sender entry");
    assert_eq!(
        sender_entry.display_address.as_deref(),
        Some(oc1_a.as_str())
    );

    let (_, addr_resp): (u16, ExplorerAddressResponse) = http_get(
        &runtime,
        &format!("/v1/chain/explorer/address?account_id={oc1_a}"),
        temp.path(),
    );
    assert!(addr_resp.ok);
    assert_eq!(addr_resp.account_id.as_deref(), Some(acct_a.as_str()));

    let (_, search_resp): (u16, ExplorerSearchResponse) = http_get(
        &runtime,
        &format!("/v1/chain/explorer/search?q={oc1_a}"),
        temp.path(),
    );
    assert!(search_resp.ok);
    assert!(search_resp.items.iter().any(|h| h.key == offline_tx_hash));

    // Stop node and simulate a FULL cold process restart (wipe TransferTracker + in-memory stores)
    runtime.lock().expect("lock").stop().expect("stop");
    with_transfer_tracker(|tracker| {
        tracker.by_action_id.clear();
        tracker.action_order.clear();
        tracker.tx_hash_by_action_id.clear();
    });
    crate::explorer_p0_api::reset_store_for_tests();
    super::simulate_cold_restart_for_tests(temp.path());

    let restarted_runtime = Arc::new(Mutex::new(
        NodeRuntime::new(
            NodeConfig::new("node-receipt-test", "oasis7-main", NodeRole::Sequencer)
                .expect("config"),
        )
        .with_bound_chain_id("oasis7-main"),
    ));

    // Querying by tx_hash after cold restart still returns the exact block_height, status, and fee_charged!
    let (code_after, receipt_after): (u16, ChainTxReceiptResponse) = http_get(
        &restarted_runtime,
        &format!("/v1/chain/transfer/receipt?tx_hash={offline_tx_hash}"),
        temp.path(),
    );
    assert_eq!(code_after, 200);
    assert_eq!(receipt_after.receipt, Some(receipt.clone()));

    let (status_http_code, status_after): (u16, ChainTransferStatusResponse) = http_get(
        &restarted_runtime,
        &format!("/v1/chain/transfer/status?tx_hash={offline_tx_hash}"),
        temp.path(),
    );
    assert_eq!(status_http_code, 200);
    assert!(status_after.ok);
    let rec_after = status_after.status.expect("persisted transfer record");
    assert_eq!(rec_after.tx_hash.as_deref(), Some(offline_tx_hash.as_str()));
    assert_eq!(rec_after.block_height, receipt.block_height);
    assert_eq!(rec_after.tx_index, Some(0));
    assert_eq!(rec_after.fee_charged, Some(1_250_000));
    assert_eq!(rec_after.status, TransferLifecycleStatus::Confirmed);
}

#[test]
fn persistent_receipt_index_retains_over_500_transactions_across_eviction_and_restart() {
    let _guard = lock_receipt_test_state();
    let temp = TempWorldDirGuard::new("over_500_txs");
    let (pk_a, sk_a, acct_a, _) = signer_from_seed(71);
    let (_, _, acct_b, _) = signer_from_seed(72);
    seed_hardened_world(temp.path(), &acct_a, &acct_b);

    crate::explorer_p0_api::configure_persistence_root(temp.path());
    super::configure_persistence_root(temp.path());

    let total_txs = 525usize;
    let mut expected_hashes = Vec::with_capacity(total_txs);
    let mut actions = Vec::with_capacity(total_txs);

    for i in 0..total_txs {
        let nonce = (i + 1) as u64;
        let req = build_signed_v2_request(
            &acct_a,
            &acct_b,
            &pk_a,
            &sk_a,
            10_000_000 + nonce as u128,
            nonce,
            Some(50_000),
        );
        let offline_hash = compute_transfer_submit_tx_hash(&req).expect("offline hash");
        let cbor = build_transfer_submit_action_payload(&req).expect("cbor");
        let action_id = derive_deterministic_transfer_action_id(&cbor);
        expected_hashes.push(offline_hash);
        actions.push(NodeCommittedAction {
            action_id,
            payload_cbor: cbor,
        });
    }

    let batch = NodeCommittedActionBatch {
        height: 88,
        slot: 88,
        epoch: 0,
        block_hash: "block-hash-88".to_string(),
        action_root: "action-root-88".to_string(),
        committed_at_unix_ms: 1_800_000_000_000,
        actions,
    };

    with_transfer_tracker(|tracker| {
        crate::transfer_submit_api::tracker::sync_tracker_from_batches_with_dir(
            vec![batch],
            tracker,
            Some(temp.path()),
        )
        .expect("ingest 525 txs");
        // Hot in-memory TransferTracker capped at 500
        assert_eq!(tracker.by_action_id.len(), 500);
    });

    // Simulate cold restart so only persistent disk index remains
    with_transfer_tracker(|tracker| {
        tracker.by_action_id.clear();
        tracker.action_order.clear();
        tracker.tx_hash_by_action_id.clear();
    });
    super::simulate_cold_restart_for_tests(temp.path());

    let runtime = Arc::new(Mutex::new(
        NodeRuntime::new(
            NodeConfig::new("node-receipt-525", "oasis7-main", NodeRole::Sequencer)
                .expect("config"),
        )
        .with_bound_chain_id("oasis7-main"),
    ));

    // Verify oldest evicted txs (0, 1, 24) and latest tx (524) are ALL preserved with exact tx_index & fee!
    for probe_idx in [0usize, 1, 24, 250, 524] {
        let hash = &expected_hashes[probe_idx];
        let (code, resp): (u16, ChainTxReceiptResponse) = http_get(
            &runtime,
            &format!("/v1/chain/transfer/receipt?tx_hash={hash}"),
            temp.path(),
        );
        assert_eq!(code, 200);
        let r = resp.receipt.expect("persisted receipt beyond 500");
        assert_eq!(r.tx_hash, *hash);
        assert_eq!(r.block_height, Some(88));
        assert_eq!(r.block_hash.as_deref(), Some("block-hash-88"));
        assert_eq!(r.tx_index, Some(probe_idx as u32));
        assert_eq!(r.status, TransferLifecycleStatus::Confirmed);
        assert_eq!(r.fee_charged, 1_050_000);
        assert_eq!(r.nonce, Some((probe_idx + 1) as u64));

        // Status fallback endpoint also serves evicted record #0 by tx_hash
        let (s_code, s_resp): (u16, ChainTransferStatusResponse) = http_get(
            &runtime,
            &format!("/v1/chain/transfer/status?tx_hash={hash}"),
            temp.path(),
        );
        assert_eq!(s_code, 200);
        assert!(s_resp.ok);
        assert_eq!(
            s_resp.status.expect("status record").tx_index,
            Some(probe_idx as u32)
        );
    }
}

#[test]
fn tampered_oc1_bech32_and_malformed_tx_hash_are_deterministically_rejected_across_rpc_routes() {
    let _guard = lock_receipt_test_state();
    let temp = TempWorldDirGuard::new("tampered_oc1");
    let (pk_a, sk_a, acct_a, oc1_a) = signer_from_seed(81);
    let (_, _, acct_b, oc1_b) = signer_from_seed(82);
    seed_hardened_world(temp.path(), &acct_a, &acct_b);

    let runtime = Arc::new(Mutex::new(
        NodeRuntime::new(
            NodeConfig::new("node-tamper", "oasis7-main", NodeRole::Sequencer).expect("config"),
        )
        .with_bound_chain_id("oasis7-main"),
    ));

    // Mutate 1 character in recipient oc1... address
    let mut bad_bytes = oc1_b.clone().into_bytes();
    bad_bytes[15] = if bad_bytes[15] == b'q' { b'p' } else { b'q' };
    let tampered_oc1 = String::from_utf8(bad_bytes).expect("ascii");

    let mut submit_req =
        build_signed_v2_request(&acct_a, &acct_b, &pk_a, &sk_a, 15_000_000, 1, None);
    submit_req.from_account_id = oc1_a;
    submit_req.to_account_id = tampered_oc1.clone();
    let (sub_code, sub_resp): (u16, ChainTransferSubmitResponse) = http_post_json(
        &runtime,
        "/v1/chain/transfer/submit",
        &submit_req,
        temp.path(),
    );
    assert_eq!(sub_code, 400);
    assert!(!sub_resp.ok);
    assert_eq!(sub_resp.error_code.as_deref(), Some("invalid_request"));

    // Query filters with tampered oc1 must also return 400 invalid_request
    let (hist_code, hist_resp): (u16, ChainTransferHistoryResponse) = http_get(
        &runtime,
        &format!("/v1/chain/transfer/history?account_id={tampered_oc1}"),
        temp.path(),
    );
    assert_eq!(hist_code, 400);
    assert!(!hist_resp.ok);

    let (txs_code, txs_resp): (u16, ExplorerTxsResponse) = http_get(
        &runtime,
        &format!("/v1/chain/explorer/txs?account_id={tampered_oc1}"),
        temp.path(),
    );
    assert_eq!(txs_code, 400);
    assert!(!txs_resp.ok);

    let (addr_code, addr_resp): (u16, ExplorerAddressResponse) = http_get(
        &runtime,
        &format!("/v1/chain/explorer/address?account_id={tampered_oc1}"),
        temp.path(),
    );
    assert_eq!(addr_code, 400);
    assert!(!addr_resp.ok);

    let (srch_code, srch_resp): (u16, ExplorerSearchResponse) = http_get(
        &runtime,
        &format!("/v1/chain/explorer/search?q={tampered_oc1}"),
        temp.path(),
    );
    assert_eq!(srch_code, 400);
    assert!(!srch_resp.ok);

    let (ok_assets_code, ok_assets_resp): (u16, ExplorerAssetsResponse) = http_get(
        &runtime,
        &format!("/v1/chain/explorer/assets?account_id={oc1_b}"),
        temp.path(),
    );
    assert_eq!(ok_assets_code, 200);
    assert!(ok_assets_resp.ok);
    assert_eq!(ok_assets_resp.holders.len(), 1);
    assert_eq!(ok_assets_resp.holders[0].account_id, acct_b);

    let (bad_assets_code, bad_assets_resp): (u16, ExplorerAssetsResponse) = http_get(
        &runtime,
        &format!("/v1/chain/explorer/assets?account_id={tampered_oc1}"),
        temp.path(),
    );
    assert_eq!(bad_assets_code, 400);
    assert!(!bad_assets_resp.ok);

    // Malformed tx_hash returns 400 invalid_request; unknown valid 64-hex tx_hash returns 200 not_found
    let (bad_rc, bad_r): (u16, ChainTxReceiptResponse) = http_get(
        &runtime,
        "/v1/chain/transfer/receipt?tx_hash=0x1234",
        temp.path(),
    );
    assert_eq!(bad_rc, 400);
    assert_eq!(bad_r.error_code.as_deref(), Some("invalid_request"));

    let missing_hash = format!("0x{}", "ff".repeat(32));
    let (miss_rc, miss_r): (u16, ChainTxReceiptResponse) = http_get(
        &runtime,
        &format!("/v1/chain/transfer/receipt?tx_hash={missing_hash}"),
        temp.path(),
    );
    assert_eq!(miss_rc, 200);
    assert!(!miss_r.ok);
    assert_eq!(miss_r.error_code.as_deref(), Some("not_found"));

    // Explorer tx endpoint also resolves by deterministic tx_hash when absent
    let (exp_rc, exp_r): (u16, ExplorerTxResponse) = http_get(
        &runtime,
        &format!("/v1/chain/explorer/tx?tx_hash={missing_hash}"),
        temp.path(),
    );
    assert_eq!(exp_rc, 200);
    assert!(!exp_r.ok);

    // Atomic persistence failure leaves zero .tmp files
    let collision_dir = temp.path().join(TX_RECEIPT_INDEX_FILE);
    std::fs::create_dir_all(&collision_dir).expect("create colliding dir");
    let colliding = TxReceiptStore {
        persistence_path: Some(collision_dir),
        loaded: true,
        ..TxReceiptStore::default()
    };
    assert!(colliding.persist().is_err());
    let leaked = std::fs::read_dir(temp.path())
        .expect("read_dir")
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .count();
    assert_eq!(leaked, 0);
}
