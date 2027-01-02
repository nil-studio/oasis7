use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ed25519_dalek::SigningKey;
use oasis7_client_api::{
    ChainTransferAccountsResponse, ChainTransferSubmitRequest, ChainTransferSubmitResponse,
    ChainTxReceipt, ChainTxReceiptResponse, TransferLifecycleStatus,
    compute_transfer_submit_tx_hash, derive_deterministic_transfer_action_id,
    encode_canonical_account_id_to_bech32, encode_transfer_submit_envelope_cbor,
};
use serde::de::DeserializeOwned;

use crate::explorer_p0_api::{ExplorerSearchResponse, ExplorerTxResponse};
use crate::oasis7_node::{
    NodeCommittedActionBatch, NodeConfig, NodeConsensusAction, NodeExecutionCommitContext,
    NodeExecutionCommitResult, NodeExecutionHook, NodeRole, NodeRuntime,
};
use crate::oasis7_runtime::{
    Action, ChainResourceDerivationContext, GovernanceExecutionPolicy, MainTokenAccountBalance,
    MainTokenBurnPolicy, MainTokenConfig, MainTokenScheduledPolicyUpdate, MainTokenSupplyState,
    RuntimeCommittedTickContext, WorldState,
};
use crate::oasis7_world_service::consensus_action_payload::{
    ConsensusActionPayloadBody, ConsensusActionPayloadEnvelope,
    decode_consensus_action_payload_envelope, encode_consensus_action_payload,
    sign_main_token_runtime_action_auth,
};
use crate::submit_api_test_support::{decode_http_json_response, tcp_stream_pair};
use crate::transfer_submit_api::explorer_p1_api::{
    ExplorerAddressResponse, ExplorerAssetsResponse,
};
use crate::transfer_submit_api::{
    ChainTransferRecord, ChainTransferStatusResponse, build_transfer_submit_action,
    build_transfer_submit_action_payload, maybe_handle_transfer_submit_request,
    parse_transfer_submit_request, with_transfer_tracker,
};

use super::*;

type TestRuntime = Arc<Mutex<NodeRuntime>>;

struct TempWorldDirGuard {
    dir: oasis7_test_support::TestTempDir,
}

impl TempWorldDirGuard {
    fn new(label: &str) -> Self {
        Self {
            dir: oasis7_test_support::TestTempDir::new(&format!("oasis7_tx_receipt_store_{label}")),
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }
}

impl Drop for TempWorldDirGuard {
    fn drop(&mut self) {
        crate::execution_persistence::invalidate_preflight_execution_world_cache(self.dir.path());
    }
}

struct NoopModuleSandbox;

impl oasis7_wasm_abi::ModuleSandbox for NoopModuleSandbox {
    fn call(
        &mut self,
        _: &oasis7_wasm_abi::ModuleCallRequest,
    ) -> Result<oasis7_wasm_abi::ModuleOutput, oasis7_wasm_abi::ModuleCallFailure> {
        Ok(oasis7_wasm_abi::ModuleOutput {
            new_state: None,
            effects: Vec::new(),
            emits: Vec::new(),
            tick_lifecycle: None,
            output_bytes: 0,
        })
    }
}

fn step_payloads_into_world_dir<'a>(
    world_dir: &Path,
    (height, slot, epoch, committed_at_unix_ms): (u64, u64, u64, i64),
    node_block_hash: &str,
    action_root: &str,
    authority_node_id: &str,
    payloads: impl IntoIterator<Item = &'a [u8]>,
) -> Result<String, String> {
    let mut world = crate::execution_persistence::load_execution_world(world_dir)?;
    for cbor in payloads {
        if let Ok(env) = decode_consensus_action_payload_envelope(cbor)
            && let ConsensusActionPayloadBody::RuntimeAction { action } = env.body
            && !matches!(action, Action::WorldServiceIntent { .. })
        {
            world.submit_action(action);
        }
    }
    let tick_ctx = RuntimeCommittedTickContext {
        height,
        slot,
        epoch,
        node_block_hash: node_block_hash.to_owned(),
        action_root: action_root.to_string(),
        authority_node_id: authority_node_id.to_string(),
        committed_at_unix_ms,
    };
    let mut sandbox = NoopModuleSandbox;
    world
        .step_with_modules_for_committed_context(&mut sandbox, &tick_ctx)
        .map_err(|err| format!("step failed: {err:?}"))?;
    crate::execution_persistence::persist_execution_world(world_dir, &world)?;
    world
        .latest_tick_consensus_record()
        .map(|r| r.block.header.state_root.clone())
        .ok_or_else(|| "missing tick consensus record".to_string())
}

#[derive(Debug)]
struct WorldSteppingExecutionHook {
    world_dir: PathBuf,
}

impl NodeExecutionHook for WorldSteppingExecutionHook {
    fn on_commit(
        &mut self,
        ctx: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        let h = ctx.height;
        let (execution_block_hash, execution_state_root) = if ctx.committed_actions.is_empty() {
            (format!("idle-block-{h}"), format!("idle-root-{h}"))
        } else {
            let payloads = ctx
                .committed_actions
                .iter()
                .map(|a| a.payload_cbor.as_slice());
            let root = step_payloads_into_world_dir(
                &self.world_dir,
                (h, ctx.slot, ctx.epoch, ctx.committed_at_unix_ms),
                &ctx.node_block_hash,
                &ctx.action_root,
                &ctx.node_id,
                payloads,
            )?;
            (format!("exec-block-{h}"), root)
        };
        Ok(NodeExecutionCommitResult {
            execution_height: h,
            execution_block_hash,
            execution_state_root,
        })
    }
}

fn execute_batch_into_world_dir(world_dir: &Path, b: &NodeCommittedActionBatch) {
    // Synthetic batches also cover old worlds without retained node hashes.
    execute_batch_with_hash(world_dir, b, "");
}

fn execute_batch_with_hash(world_dir: &Path, b: &NodeCommittedActionBatch, hash: &str) {
    step_payloads_into_world_dir(
        world_dir,
        (b.height, b.slot, b.epoch, b.committed_at_unix_ms),
        hash,
        &b.action_root,
        "node-receipt-batch",
        b.actions.iter().map(|a| a.payload_cbor.as_slice()),
    )
    .expect("execute batch into world dir");
}

fn sync_batches_into_tracker(batches: Vec<NodeCommittedActionBatch>, dir: &Path) -> usize {
    let mut retained = 0;
    with_transfer_tracker(|tracker| {
        crate::transfer_submit_api::tracker::sync_tracker_from_batches_with_dir(
            batches,
            tracker,
            Some(dir),
        )
        .expect("sync batches");
        retained = tracker.by_action_id.len();
    });
    retained
}

fn make_readonly_runtime(node_id: &str) -> TestRuntime {
    let cfg = NodeConfig::new(node_id, "oasis7-main", NodeRole::Sequencer).expect("cfg");
    Arc::new(Mutex::new(
        NodeRuntime::new(cfg).with_bound_chain_id("oasis7-main"),
    ))
}

fn clear_tracker_state() {
    with_transfer_tracker(|tracker| {
        tracker.by_action_id.clear();
        tracker.action_order.clear();
        tracker.tx_hash_by_action_id.clear();
    });
}

fn simulate_restart(dir: &Path) -> TestRuntime {
    clear_tracker_state();
    crate::explorer_p0_api::reset_store_for_tests();
    super::simulate_cold_restart_for_tests(dir);
    make_readonly_runtime("node-receipt-restarted")
}

fn lock_receipt_test_state() -> std::sync::MutexGuard<'static, ()> {
    static TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let guard = TEST_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    clear_tracker_state();
    crate::explorer_p0_api::reset_store_for_tests();
    super::reset_store_for_tests();
    guard
}

struct TestActors {
    pk_a: String,
    sk_a: String,
    acct_a: String,
    oc1_a: String,
    acct_b: String,
    oc1_b: String,
}

impl TestActors {
    fn seeded(
        seed_a: u8,
        seed_b: u8,
        dir: &Path,
        sender_liquid: u128,
        epoch1_base_fee: Option<u128>,
    ) -> Self {
        let keypair = |seed: u8| {
            let sk_bytes = [seed; 32];
            let sk = SigningKey::from_bytes(&sk_bytes);
            let pk_hex = hex::encode(sk.verifying_key().to_bytes());
            let acct = format!("oc:pk:{pk_hex}");
            let oc1 = encode_canonical_account_id_to_bech32(&acct).expect("encode oc1");
            (pk_hex, hex::encode(sk_bytes), acct, oc1)
        };
        let (pk_a, sk_a, acct_a, oc1_a) = keypair(seed_a);
        let (_, _, acct_b, oc1_b) = keypair(seed_b);
        let mut state = WorldState::default();
        let base_cfg = MainTokenConfig {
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
        if let Some(next_fee) = epoch1_base_fee {
            let mut next_config = base_cfg.clone();
            next_config.tx_base_fee = Some(next_fee);
            state.main_token_scheduled_policy_updates.insert(
                1,
                MainTokenScheduledPolicyUpdate {
                    proposal_id: 1,
                    effective_epoch: 1,
                    next_config,
                },
            );
        }
        state.main_token_config = base_cfg;
        let sup = 100_000_000_000;
        state.main_token_supply = MainTokenSupplyState {
            total_supply: sup,
            circulating_supply: sup,
            total_issued: sup,
            total_burned: 0,
        };
        for (acct, bal) in [(&acct_a, sender_liquid), (&acct_b, 20_000_000)] {
            state.main_token_balances.insert(
                acct.clone(),
                MainTokenAccountBalance {
                    account_id: acct.clone(),
                    liquid_balance: bal,
                    ..MainTokenAccountBalance::default()
                },
            );
        }
        let mut world = oasis7_runtime_world_host::world::new_with_state(state);
        world
            .set_governance_execution_policy(GovernanceExecutionPolicy {
                epoch_length_ticks: 2,
                ..GovernanceExecutionPolicy::default()
            })
            .expect("set epoch_length_ticks");
        crate::execution_persistence::persist_execution_world_with_chain_resource_context(
            dir,
            &world,
            ChainResourceDerivationContext {
                world_id: "world-receipt-test",
                chain_id: "oasis7-main",
                genesis_ref: None,
                created_at_height: 0,
                manifest_height: 0,
                commit_block_hash: None,
                tick: 0,
            },
            hex::encode([0x11u8; 32]),
            hex::encode([0x22u8; 32]),
        )
        .expect("save world");
        crate::execution_persistence::invalidate_preflight_execution_world_cache(dir);
        Self {
            pk_a,
            sk_a,
            acct_a,
            oc1_a,
            acct_b,
            oc1_b,
        }
    }

    fn sign_v2(
        &self,
        amount: u128,
        nonce: u64,
        max_fee: u128,
        priority_tip: Option<u128>,
    ) -> ChainTransferSubmitRequest {
        let mut req = ChainTransferSubmitRequest::new_signed(
            &self.acct_a,
            &self.acct_b,
            amount,
            nonce,
            &self.pk_a,
            String::new(),
        );
        req.chain_id = Some("oasis7-main".to_string());
        req.asset_id = Some("main_token".to_string());
        req.tx_version = Some(2);
        req.tx_type = Some("asset_transfer".to_string());
        req.max_fee = Some(max_fee);
        req.priority_tip = priority_tip;
        req.fee_asset_id = Some("main_token".to_string());
        let action = build_transfer_submit_action(&req);
        req.signature =
            sign_main_token_runtime_action_auth(&action, &self.acct_a, &self.pk_a, &self.sk_a)
                .expect("sign transfer")
                .signature
                .expect("ed25519 sig");
        req
    }
}

fn make_batch(
    height: u64,
    epoch: u64,
    committed_at_unix_ms: i64,
    requests: &[ChainTransferSubmitRequest],
) -> (Vec<String>, NodeCommittedActionBatch) {
    let mut hashes = Vec::with_capacity(requests.len());
    let mut actions = Vec::with_capacity(requests.len());
    for req in requests {
        hashes.push(compute_transfer_submit_tx_hash(req).expect("offline hash"));
        let cbor = build_transfer_submit_action_payload(req).expect("cbor");
        let aid = derive_deterministic_transfer_action_id(&cbor);
        actions.push(NodeConsensusAction::from_payload(aid, "node-a", cbor).expect("action"));
    }
    let batch = NodeCommittedActionBatch {
        height,
        slot: height,
        epoch,
        block_hash: format!("block-hash-{height}"),
        action_root: format!("action-root-{height}"),
        committed_at_unix_ms,
        actions,
    };
    (hashes, batch)
}

fn send_http<T: DeserializeOwned>(
    rt: &TestRuntime,
    method: &str,
    target: &str,
    body: Option<&str>,
    dir: &Path,
) -> (u16, T) {
    let path = target.split('?').next().unwrap_or(target);
    let raw = match body {
        Some(b) => format!(
            "{method} {target} HTTP/1.1\r\nHost: 127.0.0.1:5121\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None => format!("{method} {target} HTTP/1.1\r\nHost: 127.0.0.1:5121\r\n\r\n"),
    };
    let (mut server, mut client) = tcp_stream_pair();
    let handled = maybe_handle_transfer_submit_request(
        &mut server,
        raw.as_bytes(),
        rt,
        method,
        path,
        "node-receipt-test",
        "world-receipt-test",
        dir,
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

fn post_submit(
    rt: &TestRuntime,
    req: &ChainTransferSubmitRequest,
    dir: &Path,
) -> (u16, ChainTransferSubmitResponse) {
    let body = serde_json::to_string(req).expect("json");
    send_http(rt, "POST", "/v1/chain/transfer/submit", Some(&body), dir)
}

fn get_ok<T: DeserializeOwned>(rt: &TestRuntime, target: &str, dir: &Path) -> T {
    let (code, resp) = send_http(rt, "GET", target, None, dir);
    assert_eq!(code, 200, "GET {target}");
    resp
}

fn fetch_receipt(rt: &TestRuntime, tx_hash: &str, dir: &Path) -> ChainTxReceipt {
    let url = format!("/v1/chain/transfer/receipt?tx_hash={tx_hash}");
    get_ok::<ChainTxReceiptResponse>(rt, &url, dir)
        .receipt
        .expect("receipt")
}

fn fetch_status(rt: &TestRuntime, tx_hash: &str, dir: &Path) -> ChainTransferRecord {
    let url = format!("/v1/chain/transfer/status?tx_hash={tx_hash}");
    let resp: ChainTransferStatusResponse = get_ok(rt, &url, dir);
    assert!(resp.ok);
    resp.status.expect("status record")
}

fn wait_confirmed_receipt(rt: &TestRuntime, tx_hash: &str, dir: &Path) -> ChainTxReceipt {
    let url = format!("/v1/chain/transfer/receipt?tx_hash={tx_hash}");
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Some(r) = get_ok::<ChainTxReceiptResponse>(rt, &url, dir).receipt
            && r.status == TransferLifecycleStatus::Confirmed
        {
            return r;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    panic!("receipt {tx_hash} should confirm before timeout");
}

#[test]
fn offline_tx_hash_oc1_bech32_submit_and_persistent_receipt_survive_cold_restart() {
    let _guard = lock_receipt_test_state();
    let temp = TempWorldDirGuard::new("restart_e2e");
    let actors = TestActors::seeded(61, 62, temp.path(), 50_000_000_000, None);

    let cfg = NodeConfig::new("node-receipt-test", "oasis7-main", NodeRole::Sequencer)
        .expect("config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick");
    let hook = WorldSteppingExecutionHook {
        world_dir: temp.path().to_path_buf(),
    };
    let mut node = NodeRuntime::new(cfg)
        .with_bound_chain_id("oasis7-main")
        .with_execution_hook(hook);
    node.start().expect("start node");
    let rt = Arc::new(Mutex::new(node));

    let mut canonical_req = actors.sign_v2(25_000_000, 1, 2_000_000, None);
    canonical_req.application_payload_hash = Some("  blake3:raw-payload-hash  ".to_string());
    let re_action = build_transfer_submit_action(&canonical_req);
    canonical_req.signature =
        sign_main_token_runtime_action_auth(&re_action, &actors.acct_a, &actors.pk_a, &actors.sk_a)
            .expect("resign transfer with application_payload_hash")
            .signature
            .expect("ed25519 sig");

    let mut oc1_wire_req = canonical_req.clone();
    oc1_wire_req.from_account_id.clone_from(&actors.oc1_a);
    oc1_wire_req.to_account_id.clone_from(&actors.oc1_b);

    let offline_cbor = encode_transfer_submit_envelope_cbor(&oc1_wire_req).expect("offline cbor");
    let parsed_server_req = parse_transfer_submit_request(
        serde_json::to_vec(&oc1_wire_req)
            .expect("wire json")
            .as_slice(),
    )
    .expect("parse transfer submit request");
    let server_cbor =
        build_transfer_submit_action_payload(&parsed_server_req).expect("server cbor");
    assert_eq!(offline_cbor, server_cbor);
    let h = compute_transfer_submit_tx_hash(&oc1_wire_req).expect("offline tx_hash");

    let (code, submit_resp) = post_submit(&rt, &oc1_wire_req, temp.path());
    assert_eq!(code, 200, "{submit_resp:?}");
    assert!(submit_resp.ok, "{submit_resp:?}");
    assert_eq!(submit_resp.tx_hash.as_deref(), Some(h.as_str()));
    let expected_aid = derive_deterministic_transfer_action_id(&offline_cbor);
    assert_eq!(submit_resp.action_id, Some(expected_aid));

    let receipt = wait_confirmed_receipt(&rt, &h, temp.path());
    assert_eq!(receipt.tx_hash, h);
    assert!(receipt.block_height.expect("block_height") >= 1);
    assert_eq!(receipt.tx_index, Some(0));
    assert_eq!(receipt.fee_charged, 1_000_000);
    assert_eq!(receipt.events.len(), 2);
    assert_eq!(receipt.events[0].event_type, "main_token.transfer");
    assert_eq!(receipt.events[1].event_type, "main_token.fee_settled");
    assert_eq!(receipt.events[1].attributes["burn_amount"], "300000");
    assert_eq!(receipt.events[1].attributes["treasury_amount"], "700000");

    let accounts_resp: ChainTransferAccountsResponse =
        get_ok(&rt, "/v1/chain/transfer/accounts", temp.path());
    let sender = accounts_resp
        .accounts
        .iter()
        .find(|a| a.account_id == actors.acct_a)
        .expect("sender entry");
    assert_eq!(
        sender.display_address.as_deref(),
        Some(actors.oc1_a.as_str())
    );

    let addr_url = format!("/v1/chain/explorer/address?account_id={}", actors.oc1_a);
    let addr_resp: ExplorerAddressResponse = get_ok(&rt, &addr_url, temp.path());
    assert!(addr_resp.ok);
    assert_eq!(
        addr_resp.account_id.as_deref(),
        Some(actors.acct_a.as_str())
    );

    let search_url = format!("/v1/chain/explorer/search?q={}", actors.oc1_a);
    let search_resp: ExplorerSearchResponse = get_ok(&rt, &search_url, temp.path());
    assert!(search_resp.ok);
    assert!(search_resp.items.iter().any(|item| item.key == h));

    rt.lock().expect("lock").stop().expect("stop");
    let disk = crate::execution_persistence::load_execution_world(temp.path()).unwrap();
    let header = &disk.latest_tick_consensus_record().unwrap().block.header;
    assert_eq!(header.chain_height, receipt.block_height);
    assert!(header.node_block_hash.is_some());
    assert_eq!(header.node_block_hash, receipt.block_hash);
    let restarted = simulate_restart(temp.path());
    assert_eq!(fetch_receipt(&restarted, &h, temp.path()), receipt);
    let rec_after = fetch_status(&restarted, &h, temp.path());
    assert_eq!(rec_after.tx_hash.as_deref(), Some(h.as_str()));
    assert_eq!(rec_after.block_height, receipt.block_height);
    assert_eq!(rec_after.tx_index, Some(0));
    assert_eq!(rec_after.fee_charged, Some(1_000_000));
    assert_eq!(rec_after.status, TransferLifecycleStatus::Confirmed);
}

#[test]
fn receipt_block_identity_across_world_read_batch_sync_and_restart() {
    let _guard = lock_receipt_test_state();
    for retain in [true, false] {
        clear_tracker_state();
        super::reset_store_for_tests();
        crate::explorer_p0_api::reset_store_for_tests();
        let temp = TempWorldDirGuard::new("receipt_block_identity");
        let dir = temp.path();
        let actors = TestActors::seeded(51, 52, dir, 50_000_000_000, None);
        super::configure_persistence_root(dir);
        let req = actors.sign_v2(12_000_000, 1, 2_000_000, None);
        let (hashes, mut batch) = make_batch(9, 0, 1_800_000_010_000, std::slice::from_ref(&req));
        batch.block_hash = "ab".repeat(32);
        let h = &hashes[0];
        let aid = batch.actions[0].action_id;
        super::record_transfer_accepted(h.clone(), aid, &req, 1_800_000_009_000);
        let node_hash = retain.then_some(batch.block_hash.as_str());
        execute_batch_with_hash(dir, &batch, node_hash.unwrap_or_default());
        let disk = crate::execution_persistence::load_execution_world(dir).unwrap();
        let record = disk.latest_tick_consensus_record().unwrap();
        assert_eq!(record.block.header.node_block_hash.as_deref(), node_hash);

        // Read the persisted world before delivering any node batch.
        super::reconcile_persisted_execution_world(dir);
        let rt = make_readonly_runtime("node-receipt-world");
        let first = fetch_receipt(&rt, h, dir);
        assert_eq!(first.status, TransferLifecycleStatus::Confirmed);
        assert_eq!(first.block_height, Some(batch.height));
        assert_eq!(first.action_id, aid);
        assert_eq!(first.fee_charged, 1_000_000);
        let execution_hash = record.block.block_hash();
        let before = node_hash.unwrap_or(&execution_hash);
        assert_eq!(first.block_hash.as_deref(), Some(before));

        let mut expected = first.clone();
        if !retain {
            // Characterize legacy reconciliation only. The live path must
            // preserve the complete first receipt without any adjustment.
            expected.block_hash = Some(batch.block_hash.clone());
        }
        for _ in 0..2 {
            super::ingest_committed_batches(std::slice::from_ref(&batch), Some(dir)).unwrap();
            assert_eq!(fetch_receipt(&rt, h, dir), expected);
        }
        let cold = simulate_restart(dir);
        assert_eq!(fetch_receipt(&cold, h, dir), expected);
    }
}

#[test]
fn persistent_receipt_index_retains_over_500_transactions_across_eviction_and_restart() {
    let _guard = lock_receipt_test_state();
    let temp = TempWorldDirGuard::new("over_500_txs");
    let actors = TestActors::seeded(71, 72, temp.path(), 50_000_000_000, None);

    crate::explorer_p0_api::configure_persistence_root(temp.path());
    super::configure_persistence_root(temp.path());

    let reqs = (1..=525u64)
        .map(|n| actors.sign_v2(10_000_000 + u128::from(n), n, 2_000_000, Some(50_000)))
        .collect::<Vec<_>>();
    let (expected_hashes, batch) = make_batch(88, 0, 1_800_000_000_000, &reqs);
    execute_batch_into_world_dir(temp.path(), &batch);
    assert_eq!(sync_batches_into_tracker(vec![batch], temp.path()), 500);

    let rt = simulate_restart(temp.path());

    for idx in [0usize, 1, 24, 250, 524] {
        let hash = &expected_hashes[idx];
        let r = fetch_receipt(&rt, hash, temp.path());
        assert_eq!(r.tx_hash, *hash);
        assert_eq!(r.block_height, Some(88));
        assert_eq!(r.block_hash.as_deref(), Some("block-hash-88"));
        assert_eq!(r.tx_index, Some(idx as u32));
        assert_eq!(r.status, TransferLifecycleStatus::Confirmed, "{r:?}");
        assert_eq!(r.fee_charged, 1_050_000);
        assert_eq!(r.nonce, Some((idx + 1) as u64));
        assert_eq!(
            fetch_status(&rt, hash, temp.path()).tx_index,
            Some(idx as u32)
        );
    }
}

#[test]
fn execution_rejection_and_historical_fee_epoch_outcomes_are_recorded_faithfully() {
    let _guard = lock_receipt_test_state();
    let temp = TempWorldDirGuard::new("exec_outcome_and_epoch_fee");
    let actors = TestActors::seeded(91, 92, temp.path(), 35_000_000, Some(5_000_000));

    let req_ok = actors.sign_v2(18_000_000, 1, 2_000_000, None);
    let req_rej = actors.sign_v2(18_000_000, 2, 2_000_000, None);
    let (b1_hashes, mut batch_1) = make_batch(1, 0, 1_800_000_001_000, &[req_ok, req_rej]);
    let raw_act = |aid: u64, act: Action| {
        let env = ConsensusActionPayloadEnvelope::from_runtime_action(act);
        let cbor = encode_consensus_action_payload(&env).expect("cbor");
        NodeConsensusAction::from_payload(aid, "node-a", cbor).expect("action")
    };
    let obs = Action::QueryObservation {
        agent_id: "ghost".into(),
    };
    let intent = Action::WorldServiceIntent {
        request: serde_json::json!({"op": "noop"}),
    };
    batch_1
        .actions
        .splice(0..0, [raw_act(9001, obs), raw_act(9002, intent)]);
    execute_batch_into_world_dir(temp.path(), &batch_1);

    let req_b2 = actors.sign_v2(1_000_000, 2, 6_000_000, None);
    let (b2_hashes, batch_2) = make_batch(2, 1, 1_800_000_002_000, &[req_b2]);
    execute_batch_into_world_dir(temp.path(), &batch_2);

    sync_batches_into_tracker(vec![batch_1, batch_2], temp.path());
    let runtime = make_readonly_runtime("node-outcome");

    let rec1 = fetch_receipt(&runtime, &b1_hashes[0], temp.path());
    assert_eq!(rec1.status, TransferLifecycleStatus::Confirmed, "{rec1:?}");
    assert_eq!(rec1.fee_charged, 1_000_000);
    assert_eq!(rec1.tx_index, Some(2));

    let rec_rej = fetch_receipt(&runtime, &b1_hashes[1], temp.path());
    assert_eq!(rec_rej.status, TransferLifecycleStatus::Failed);
    assert_eq!(rec_rej.fee_charged, 0);
    assert_eq!(rec_rej.tx_index, Some(3));
    assert_eq!(rec_rej.events[0].event_type, "tx.rejected");

    let st_rec = fetch_status(&runtime, &b1_hashes[1], temp.path());
    assert_eq!(st_rec.status, TransferLifecycleStatus::Failed);
    assert_eq!(st_rec.fee_charged, Some(0));

    let rec2 = fetch_receipt(&runtime, &b2_hashes[0], temp.path());
    assert_eq!(rec2.status, TransferLifecycleStatus::Confirmed);
    assert_eq!(rec2.fee_charged, 5_000_000);
}

fn assert_invalid_request_get(rt: &TestRuntime, target: &str, dir: &Path) {
    let (code, body): (u16, serde_json::Value) = send_http(rt, "GET", target, None, dir);
    assert_eq!(code, 400, "expected 400 for {target}");
    assert_eq!(body["ok"], serde_json::Value::Bool(false), "{target}");
    assert_eq!(
        body["error_code"].as_str(),
        Some("invalid_request"),
        "{target}"
    );
}

#[test]
fn tampered_oc1_bech32_malformed_tx_hash_and_unreadable_index_preserve_safety() {
    let _guard = lock_receipt_test_state();
    let temp = TempWorldDirGuard::new("tampered_oc1");
    let actors = TestActors::seeded(81, 82, temp.path(), 50_000_000_000, None);
    let runtime = make_readonly_runtime("node-tamper");

    let mut bad_bytes = actors.oc1_b.clone().into_bytes();
    bad_bytes[15] = if bad_bytes[15] == b'q' { b'p' } else { b'q' };
    let tampered_oc1 = String::from_utf8(bad_bytes).expect("ascii");

    let mut submit_req = actors.sign_v2(15_000_000, 1, 2_000_000, None);
    submit_req.from_account_id = actors.oc1_a.clone();
    submit_req.to_account_id = tampered_oc1.clone();
    let (sub_code, sub_resp) = post_submit(&runtime, &submit_req, temp.path());
    assert_eq!(sub_code, 400);
    assert!(!sub_resp.ok);
    assert_eq!(sub_resp.error_code.as_deref(), Some("invalid_request"));

    for target in [
        format!("/v1/chain/transfer/history?account_id={tampered_oc1}"),
        format!("/v1/chain/explorer/txs?account_id={tampered_oc1}"),
        format!("/v1/chain/explorer/address?account_id={tampered_oc1}"),
        format!("/v1/chain/explorer/search?q={tampered_oc1}"),
        format!("/v1/chain/explorer/assets?account_id={tampered_oc1}"),
        "/v1/chain/transfer/receipt?tx_hash=0x1234".to_string(),
    ] {
        assert_invalid_request_get(&runtime, &target, temp.path());
    }

    let assets_url = format!("/v1/chain/explorer/assets?account_id={}", actors.oc1_b);
    let ok_assets: ExplorerAssetsResponse = get_ok(&runtime, &assets_url, temp.path());
    assert_eq!(ok_assets.holders.len(), 1);
    assert_eq!(ok_assets.holders[0].account_id, actors.acct_b);

    let missing_hash = format!("0x{}", "ff".repeat(32));
    let miss_url = format!("/v1/chain/transfer/receipt?tx_hash={missing_hash}");
    let miss_r: ChainTxReceiptResponse = get_ok(&runtime, &miss_url, temp.path());
    assert_eq!(miss_r.error_code.as_deref(), Some("not_found"));

    let exp_url = format!("/v1/chain/explorer/tx?tx_hash={missing_hash}");
    let exp_r: ExplorerTxResponse = get_ok(&runtime, &exp_url, temp.path());
    assert!(!exp_r.ok);

    for raw_existing in [
        &br#"{"version":99,"entries":[{"sentinel":"do-not-clobber"}]}"#[..],
        &b"{malformed-json-do-not-clobber"[..],
    ] {
        let dir = TempWorldDirGuard::new("preserve_existing_index");
        let path = dir.path().join(TX_RECEIPT_INDEX_FILE);
        std::fs::write(&path, raw_existing).expect("write existing index");
        super::simulate_cold_restart_for_tests(dir.path());
        let valid_req = actors.sign_v2(1_000_000, 1, 2_000_000, None);
        let valid_hash = compute_transfer_submit_tx_hash(&valid_req).expect("hash");
        super::record_transfer_accepted(valid_hash, 42, &valid_req, 1_800_000_000_000);
        assert_eq!(std::fs::read(&path).expect("preserved"), raw_existing);
    }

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

#[test]
fn unpolled_commit_recovery_dirty_retry_and_mismatched_key_rejection() {
    let _guard = lock_receipt_test_state();
    let temp = TempWorldDirGuard::new("unpolled_and_dual_key");
    let actors = TestActors::seeded(51, 52, temp.path(), 50_000_000_000, None);

    let cfg = NodeConfig::new("node-unpolled", "oasis7-main", NodeRole::Sequencer)
        .expect("config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick");
    let hook = WorldSteppingExecutionHook {
        world_dir: temp.path().to_path_buf(),
    };
    let mut node = NodeRuntime::new(cfg)
        .with_bound_chain_id("oasis7-main")
        .with_execution_hook(hook);
    node.start().expect("start node");
    let rt = Arc::new(Mutex::new(node));

    let req1 = actors.sign_v2(12_000_000, 1, 2_000_000, None);
    let (code1, resp1) = post_submit(&rt, &req1, temp.path());
    assert_eq!(code1, 200, "{resp1:?}");
    let h1 = resp1.tx_hash.expect("h1");
    let aid1 = resp1.action_id.expect("aid1");

    let deadline = Instant::now() + Duration::from_secs(3);
    while crate::execution_persistence::load_execution_world(temp.path())
        .expect("load execution world")
        .state()
        .time
        < 1
    {
        assert!(
            Instant::now() < deadline,
            "committed world did not advance before timeout"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    rt.lock().expect("lock").stop().expect("stop");
    let restarted = simulate_restart(temp.path());
    let r1 = fetch_receipt(&restarted, &h1, temp.path());
    assert_eq!(r1.status, TransferLifecycleStatus::Confirmed, "{r1:?}");
    assert_eq!(r1.fee_charged, 1_000_000);
    assert_eq!(r1.tx_index, Some(0));

    let req2 = actors.sign_v2(14_000_000, 2, 2_000_000, None);
    let (b2_hashes, batch2) = make_batch(99, 0, 1_800_000_010_000, std::slice::from_ref(&req2));
    let h2 = b2_hashes[0].clone();
    let aid2 = batch2.actions[0].action_id;
    assert_ne!(aid1, aid2);

    super::record_transfer_accepted(h2.clone(), aid2, &req2, 1_800_000_009_000);
    let index_path = temp.path().join(TX_RECEIPT_INDEX_FILE);
    let accepted_only_bytes = std::fs::read(&index_path).expect("accepted index snapshot");
    execute_batch_into_world_dir(temp.path(), &batch2);
    std::fs::write(&index_path, &accepted_only_bytes).expect("simulate pre-flush crash");

    let recovered = simulate_restart(temp.path());
    let r2 = fetch_receipt(&recovered, &h2, temp.path());
    assert_eq!(r2.status, TransferLifecycleStatus::Confirmed, "{r2:?}");
    assert_eq!(r2.block_height, Some(99));
    assert_eq!(r2.fee_charged, 1_000_000);

    assert_eq!(sync_batches_into_tracker(vec![batch2], temp.path()), 1);
    for target in [
        format!("/v1/chain/transfer/status?tx_hash={h1}&action_id={aid2}"),
        format!("/v1/chain/transfer/receipt?tx_hash={h1}&action_id={aid2}"),
        format!("/v1/chain/explorer/tx?tx_hash={h1}&action_id={aid2}"),
        format!("/v1/chain/transfer/status?tx_hash={h2}&action_id=0"),
        format!("/v1/chain/transfer/receipt?tx_hash={h2}&action_id=abc"),
        format!("/v1/chain/explorer/tx?tx_hash={h2}&action_id=0"),
    ] {
        assert_invalid_request_get(&recovered, &target, temp.path());
    }
    let st_ok: ChainTransferStatusResponse = get_ok(
        &recovered,
        &format!("/v1/chain/transfer/status?tx_hash={h2}&action_id={aid2}"),
        temp.path(),
    );
    assert!(st_ok.ok);
    assert_eq!(st_ok.action_id, aid2);

    let retry_dir = TempWorldDirGuard::new("dirty_retry");
    let retry_actors = TestActors::seeded(53, 54, retry_dir.path(), 50_000_000_000, None);
    super::reset_store_for_tests();
    let req_r = retry_actors.sign_v2(11_000_000, 1, 2_000_000, None);
    let (r_hashes, batch_r) = make_batch(7, 0, 1_800_000_020_000, &[req_r]);
    execute_batch_into_world_dir(retry_dir.path(), &batch_r);
    super::configure_persistence_root(retry_dir.path());

    let retry_idx = retry_dir.path().join(TX_RECEIPT_INDEX_FILE);
    std::fs::create_dir_all(&retry_idx).expect("create transient blocking dir");
    assert!(super::ingest_committed_batches(&[batch_r], Some(retry_dir.path())).is_err());
    assert!(super::lock_receipt_store().dirty_unpersisted);

    std::fs::remove_dir_all(&retry_idx).expect("clear transient blocking dir");
    super::ingest_committed_batches(&[], Some(retry_dir.path())).expect("retry dirty flush");
    assert!(!super::lock_receipt_store().dirty_unpersisted);

    let after_retry = simulate_restart(retry_dir.path());
    let persisted_r = fetch_receipt(&after_retry, &r_hashes[0], retry_dir.path());
    assert_eq!(persisted_r.status, TransferLifecycleStatus::Confirmed);
    assert_eq!(persisted_r.block_height, Some(7));
}
