use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;
use ed25519_dalek::{Signature, Signer, SigningKey};
use oasis7_distfs_feedback::{
    FeedbackCreateRequest, public_key_hex_from_signing_key_hex, sign_feedback_create_request,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};

#[path = "tests_action_payload_consensus_auth.rs"]
mod consensus_auth_tests;

const MAIN_TOKEN_TRANSFER_AUTH_SIGNATURE_V2_PREFIX: &str = "octransferauth:v2:";
const MAIN_TOKEN_CLAIM_AUTH_SIGNATURE_V1_PREFIX: &str = "occlaimauth:v1:";
const MAIN_TOKEN_GENESIS_AUTH_SIGNATURE_V1_PREFIX: &str = "ocgenesisauth:v1:";
const MAIN_TOKEN_TREASURY_AUTH_SIGNATURE_V1_PREFIX: &str = "octreasuryauth:v1:";
const MAIN_TOKEN_RESTRICTED_GRANT_ADMIN_REGISTRY_AUTH_SIGNATURE_V1_PREFIX: &str =
    "ocrestrictedgrantadminauth:v1:";
const DEFAULT_GENESIS_CONTROLLER_SLOT: &str = "msig.genesis.v1";
const DEFAULT_ECOSYSTEM_TREASURY_CONTROLLER_SLOT: &str = "msig.ecosystem_governance.v1";

#[derive(Clone)]
struct RecordingExecutionHook {
    calls: Arc<Mutex<Vec<NodeExecutionCommitContext>>>,
}

impl RecordingExecutionHook {
    fn new(calls: Arc<Mutex<Vec<NodeExecutionCommitContext>>>) -> Self {
        Self { calls }
    }
}

impl NodeExecutionHook for RecordingExecutionHook {
    fn on_commit(
        &mut self,
        context: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        self.calls
            .lock()
            .expect("lock execution calls")
            .push(context.clone());
        Ok(NodeExecutionCommitResult {
            execution_height: context.height,
            execution_block_hash: format!("exec-block-{:020}", context.height),
            execution_state_root: format!("exec-state-{:020}", context.height),
        })
    }
}

fn token_auth_test_signer(seed: u8) -> (String, String) {
    let private_key_hex = format!("{seed:02x}").repeat(32);
    let public_key_hex =
        public_key_hex_from_signing_key_hex(private_key_hex.as_str()).expect("derive pubkey");
    (public_key_hex, private_key_hex)
}

#[derive(Serialize)]
struct TestConsensusActionPayloadEnvelope {
    version: u8,
    auth: Option<TestConsensusActionAuthEnvelope>,
    body: TestConsensusActionPayloadBody,
}

#[derive(Serialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
enum TestConsensusActionAuthEnvelope {
    MainTokenAction(TestMainTokenActionAuthProof),
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum TestMainTokenActionAuthScheme {
    Ed25519,
    ThresholdEd25519,
}

#[derive(Serialize)]
struct TestMainTokenActionParticipantSignature {
    public_key: String,
    signature: String,
}

#[derive(Serialize)]
struct TestMainTokenActionAuthProof {
    scheme: TestMainTokenActionAuthScheme,
    account_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    chain_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    controller_nonce: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    public_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    signature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    threshold: Option<u16>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    participant_signatures: Vec<TestMainTokenActionParticipantSignature>,
}

#[derive(Serialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
enum TestConsensusActionPayloadBody {
    RuntimeAction { action: JsonValue },
}

#[derive(Serialize)]
struct TestMainTokenActionSigningEnvelope<'a> {
    version: u8,
    operation: &'static str,
    account_id: &'a str,
    public_key: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    chain_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    controller_nonce: Option<u64>,
    action: TestMainTokenActionSigningPayload<'a>,
}

#[derive(Serialize)]
#[serde(tag = "type", content = "data")]
enum TestMainTokenActionSigningPayload<'a> {
    TransferMainToken(TestTransferMainTokenSigningData<'a>),
    ClaimMainTokenVesting(TestClaimMainTokenVestingSigningData<'a>),
    InitializeMainTokenGenesis(TestInitializeMainTokenGenesisSigningData),
    DistributeMainTokenTreasury(TestDistributeMainTokenTreasurySigningData),
    UpdateRestrictedStarterClaimAdminRegistry(
        TestUpdateRestrictedStarterClaimAdminRegistrySigningData,
    ),
    FundMainTokenTreasury(TestFundMainTokenTreasurySigningData<'a>),
}

#[derive(Serialize)]
struct TestTransferMainTokenSigningData<'a> {
    from_account_id: &'a str,
    to_account_id: &'a str,
    amount: crate::node_runtime_core::LocalMainTokenWireAmount,
    nonce: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    chain_id: Option<&'a str>,
}

#[derive(Serialize)]
struct TestClaimMainTokenVestingSigningData<'a> {
    bucket_id: &'a str,
    beneficiary: &'a str,
    nonce: u64,
}

#[derive(Serialize)]
struct TestInitializeMainTokenGenesisSigningData {
    allocations: Vec<TestMainTokenGenesisAllocationPlan>,
}

#[derive(Serialize)]
struct TestDistributeMainTokenTreasurySigningData {
    proposal_id: u64,
    distribution_id: String,
    bucket_id: String,
    distributions: Vec<TestMainTokenTreasuryDistribution>,
}

#[derive(Serialize)]
struct TestUpdateRestrictedStarterClaimAdminRegistrySigningData {
    controller_account_id: String,
    next_admin_account_ids: Vec<String>,
}

#[derive(Serialize)]
struct TestFundMainTokenTreasurySigningData<'a> {
    funding_id: &'a str,
    funder_account_id: &'a str,
    target_bucket_id: &'a str,
    amount: crate::node_runtime_core::LocalMainTokenWireAmount,
    nonce: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    memo: Option<&'a str>,
}

#[derive(Serialize, Deserialize)]
struct TestMainTokenGenesisAllocationPlan {
    bucket_id: String,
    ratio_bps: u32,
    recipient: String,
    cliff_epochs: u64,
    linear_unlock_epochs: u64,
    start_epoch: u64,
}

#[derive(Serialize, Deserialize)]
struct TestMainTokenTreasuryDistribution {
    account_id: String,
    amount: crate::node_runtime_core::LocalMainTokenWireAmount,
}

fn test_main_token_action_signature_prefix(action_kind: &str) -> &'static str {
    match action_kind {
        "TransferMainToken" => MAIN_TOKEN_TRANSFER_AUTH_SIGNATURE_V2_PREFIX,
        "FundMainTokenTreasury" => "octreasuryfundauth:v1:",
        "ClaimMainTokenVesting" => MAIN_TOKEN_CLAIM_AUTH_SIGNATURE_V1_PREFIX,
        "InitializeMainTokenGenesis" => MAIN_TOKEN_GENESIS_AUTH_SIGNATURE_V1_PREFIX,
        "DistributeMainTokenTreasury" => MAIN_TOKEN_TREASURY_AUTH_SIGNATURE_V1_PREFIX,
        "UpdateRestrictedStarterClaimAdminRegistry" => {
            MAIN_TOKEN_RESTRICTED_GRANT_ADMIN_REGISTRY_AUTH_SIGNATURE_V1_PREFIX
        }
        other => panic!("unsupported test action kind {other}"),
    }
}

fn test_main_token_action_operation(action_kind: &str) -> &'static str {
    match action_kind {
        "TransferMainToken" => "transfer_main_token",
        "FundMainTokenTreasury" => "fund_main_token_treasury",
        "ClaimMainTokenVesting" => "claim_main_token_vesting",
        "InitializeMainTokenGenesis" => "initialize_main_token_genesis",
        "DistributeMainTokenTreasury" => "distribute_main_token_treasury",
        "UpdateRestrictedStarterClaimAdminRegistry" => {
            "update_restricted_starter_claim_admin_registry"
        }
        other => panic!("unsupported test action kind {other}"),
    }
}

fn main_token_account_id_from_public_key(public_key_hex: &str) -> String {
    format!("oc:pk:{}", public_key_hex.trim().to_ascii_lowercase())
}

fn test_main_token_signing_action(action: &JsonValue) -> TestMainTokenActionSigningPayload<'_> {
    let action_kind = action
        .get("type")
        .and_then(JsonValue::as_str)
        .expect("action kind");
    let data = action.get("data").expect("action data");
    match action_kind {
        "TransferMainToken" => {
            TestMainTokenActionSigningPayload::TransferMainToken(TestTransferMainTokenSigningData {
                from_account_id: data
                    .get("from_account_id")
                    .and_then(JsonValue::as_str)
                    .expect("transfer from_account_id"),
                to_account_id: data
                    .get("to_account_id")
                    .and_then(JsonValue::as_str)
                    .expect("transfer to_account_id"),
                amount: data
                    .get("amount")
                    .and_then(crate::node_runtime_core::LocalMainTokenWireAmount::from_json_value)
                    .expect("transfer amount"),
                nonce: data
                    .get("nonce")
                    .and_then(JsonValue::as_u64)
                    .expect("transfer nonce"),
                chain_id: data.get("chain_id").and_then(JsonValue::as_str),
            })
        }
        "FundMainTokenTreasury" => TestMainTokenActionSigningPayload::FundMainTokenTreasury(
            TestFundMainTokenTreasurySigningData {
                funding_id: data
                    .get("funding_id")
                    .and_then(JsonValue::as_str)
                    .expect("funding_id"),
                funder_account_id: data
                    .get("funder_account_id")
                    .and_then(JsonValue::as_str)
                    .expect("funder_account_id"),
                target_bucket_id: data
                    .get("target_bucket_id")
                    .and_then(JsonValue::as_str)
                    .expect("target_bucket_id"),
                amount: data
                    .get("amount")
                    .and_then(crate::node_runtime_core::LocalMainTokenWireAmount::from_json_value)
                    .expect("amount"),
                nonce: data
                    .get("nonce")
                    .and_then(JsonValue::as_u64)
                    .expect("nonce"),
                memo: data.get("memo").and_then(JsonValue::as_str),
            },
        ),
        "ClaimMainTokenVesting" => TestMainTokenActionSigningPayload::ClaimMainTokenVesting(
            TestClaimMainTokenVestingSigningData {
                bucket_id: data
                    .get("bucket_id")
                    .and_then(JsonValue::as_str)
                    .expect("claim bucket_id"),
                beneficiary: data
                    .get("beneficiary")
                    .and_then(JsonValue::as_str)
                    .expect("claim beneficiary"),
                nonce: data
                    .get("nonce")
                    .and_then(JsonValue::as_u64)
                    .expect("claim nonce"),
            },
        ),
        "InitializeMainTokenGenesis" => {
            TestMainTokenActionSigningPayload::InitializeMainTokenGenesis(
                TestInitializeMainTokenGenesisSigningData {
                    allocations: serde_json::from_value(
                        data.get("allocations")
                            .cloned()
                            .expect("genesis allocations"),
                    )
                    .expect("decode genesis allocations"),
                },
            )
        }
        "DistributeMainTokenTreasury" => {
            TestMainTokenActionSigningPayload::DistributeMainTokenTreasury(
                TestDistributeMainTokenTreasurySigningData {
                    proposal_id: data
                        .get("proposal_id")
                        .and_then(JsonValue::as_u64)
                        .expect("treasury proposal_id"),
                    distribution_id: data
                        .get("distribution_id")
                        .and_then(JsonValue::as_str)
                        .expect("treasury distribution_id")
                        .to_string(),
                    bucket_id: data
                        .get("bucket_id")
                        .and_then(JsonValue::as_str)
                        .expect("treasury bucket_id")
                        .to_string(),
                    distributions: serde_json::from_value(
                        data.get("distributions")
                            .cloned()
                            .expect("treasury distributions"),
                    )
                    .expect("decode treasury distributions"),
                },
            )
        }
        "UpdateRestrictedStarterClaimAdminRegistry" => {
            TestMainTokenActionSigningPayload::UpdateRestrictedStarterClaimAdminRegistry(
                TestUpdateRestrictedStarterClaimAdminRegistrySigningData {
                    controller_account_id: data
                        .get("controller_account_id")
                        .and_then(JsonValue::as_str)
                        .expect("restricted claim admin registry controller_account_id")
                        .to_string(),
                    next_admin_account_ids: serde_json::from_value(
                        data.get("next_admin_account_ids")
                            .cloned()
                            .expect("restricted claim admin registry next_admin_account_ids"),
                    )
                    .expect("decode restricted claim admin registry next_admin_account_ids"),
                },
            )
        }
        other => panic!("unsupported test action kind {other}"),
    }
}

fn test_controller_nonce_for_kind(action_kind: &str) -> Option<u64> {
    matches!(
        action_kind,
        "InitializeMainTokenGenesis"
            | "DistributeMainTokenTreasury"
            | "TopUpRestrictedStarterClaimLiveopsPool"
            | "UpdateRestrictedStarterClaimAdminRegistry"
    )
    .then_some(1)
}

fn encode_signed_main_token_runtime_payload(
    mut action: JsonValue,
    account_id: &str,
    chain_id: &str,
    seed: u8,
) -> Vec<u8> {
    let (public_key_hex, private_key_hex) = token_auth_test_signer(seed);
    let signing_key = SigningKey::from_bytes(
        &hex::decode(private_key_hex)
            .expect("decode private key")
            .try_into()
            .expect("32 bytes"),
    );
    let action_kind = action
        .get("type")
        .and_then(JsonValue::as_str)
        .expect("action kind")
        .to_string();
    if action_kind == "TransferMainToken"
        && let Some(data) = action.get_mut("data").and_then(JsonValue::as_object_mut)
        && !data.contains_key("chain_id")
    {
        data.insert(
            "chain_id".to_string(),
            JsonValue::String(chain_id.to_string()),
        );
    }
    let is_transfer = action_kind == "TransferMainToken";
    let controller_nonce = test_controller_nonce_for_kind(action_kind.as_str());
    let signing_payload = serde_json::to_vec(&TestMainTokenActionSigningEnvelope {
        version: 1,
        operation: test_main_token_action_operation(action_kind.as_str()),
        account_id,
        public_key: public_key_hex.as_str(),
        chain_id: (!is_transfer).then_some(chain_id),
        controller_nonce,
        action: test_main_token_signing_action(&action),
    })
    .expect("encode signing payload");
    let signature: Signature = signing_key.sign(signing_payload.as_slice());
    let proof = TestMainTokenActionAuthProof {
        scheme: TestMainTokenActionAuthScheme::Ed25519,
        account_id: account_id.to_string(),
        chain_id: Some(chain_id.to_string()),
        controller_nonce,
        public_key: Some(public_key_hex),
        signature: Some(format!(
            "{}{}",
            test_main_token_action_signature_prefix(action_kind.as_str()),
            hex::encode(signature.to_bytes())
        )),
        threshold: None,
        participant_signatures: Vec::new(),
    };
    serde_cbor::to_vec(&TestConsensusActionPayloadEnvelope {
        version: 1,
        auth: Some(TestConsensusActionAuthEnvelope::MainTokenAction(proof)),
        body: TestConsensusActionPayloadBody::RuntimeAction { action },
    })
    .expect("encode signed payload")
}

fn encode_threshold_signed_main_token_runtime_payload(
    action: JsonValue,
    account_id: &str,
    chain_id: &str,
    threshold: u16,
    seeds: &[u8],
) -> Vec<u8> {
    let action_kind = action
        .get("type")
        .and_then(JsonValue::as_str)
        .expect("action kind");
    let controller_nonce = test_controller_nonce_for_kind(action_kind);
    let mut participant_signatures = Vec::with_capacity(seeds.len());
    for seed in seeds {
        let (public_key_hex, private_key_hex) = token_auth_test_signer(*seed);
        let signing_key = SigningKey::from_bytes(
            &hex::decode(private_key_hex)
                .expect("decode private key")
                .try_into()
                .expect("32 bytes"),
        );
        let signing_payload = serde_json::to_vec(&TestMainTokenActionSigningEnvelope {
            version: 1,
            operation: test_main_token_action_operation(action_kind),
            account_id,
            public_key: public_key_hex.as_str(),
            chain_id: Some(chain_id),
            controller_nonce,
            action: test_main_token_signing_action(&action),
        })
        .expect("encode threshold signing payload");
        let signature: Signature = signing_key.sign(signing_payload.as_slice());
        participant_signatures.push(TestMainTokenActionParticipantSignature {
            public_key: public_key_hex,
            signature: format!(
                "{}{}",
                test_main_token_action_signature_prefix(action_kind),
                hex::encode(signature.to_bytes())
            ),
        });
    }
    serde_cbor::to_vec(&TestConsensusActionPayloadEnvelope {
        version: 1,
        auth: Some(TestConsensusActionAuthEnvelope::MainTokenAction(
            TestMainTokenActionAuthProof {
                scheme: TestMainTokenActionAuthScheme::ThresholdEd25519,
                account_id: account_id.to_string(),
                chain_id: Some(chain_id.to_string()),
                controller_nonce,
                public_key: None,
                signature: None,
                threshold: Some(threshold),
                participant_signatures,
            },
        )),
        body: TestConsensusActionPayloadBody::RuntimeAction { action },
    })
    .expect("encode threshold signed payload")
}

fn encode_unsigned_runtime_payload(action: JsonValue) -> Vec<u8> {
    serde_cbor::to_vec(&TestConsensusActionPayloadEnvelope {
        version: 1,
        auth: None,
        body: TestConsensusActionPayloadBody::RuntimeAction { action },
    })
    .expect("encode unsigned payload")
}

fn configured_controller_binding(
    genesis_threshold: u16,
    genesis_seeds: &[u8],
    ecosystem_threshold: u16,
    ecosystem_seeds: &[u8],
) -> NodeMainTokenControllerBindingConfig {
    let genesis_public_keys = genesis_seeds
        .iter()
        .map(|seed| token_auth_test_signer(*seed).0)
        .collect::<Vec<_>>();
    let ecosystem_public_keys = ecosystem_seeds
        .iter()
        .map(|seed| token_auth_test_signer(*seed).0)
        .collect::<Vec<_>>();
    NodeMainTokenControllerBindingConfig::default()
        .with_controller_signer_policy(
            DEFAULT_GENESIS_CONTROLLER_SLOT,
            genesis_threshold,
            genesis_public_keys,
        )
        .expect("genesis controller signer policy")
        .with_controller_signer_policy(
            DEFAULT_ECOSYSTEM_TREASURY_CONTROLLER_SLOT,
            ecosystem_threshold,
            ecosystem_public_keys,
        )
        .expect("ecosystem controller signer policy")
}

#[test]
fn runtime_execution_hook_receives_sorted_committed_actions() {
    let config = NodeConfig::new("node-action", "world-action", NodeRole::Sequencer)
        .expect("config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick interval");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let hook = RecordingExecutionHook::new(Arc::clone(&calls));
    let mut runtime = NodeRuntime::new(config).with_execution_hook(hook);

    let payload_b = serde_cbor::to_vec(&serde_json::json!({"kind": "b"})).expect("payload b");
    let payload_a = serde_cbor::to_vec(&serde_json::json!({"kind": "a"})).expect("payload a");
    runtime
        .submit_consensus_action_payload(2, payload_b)
        .expect("submit action b");
    runtime
        .submit_consensus_action_payload(1, payload_a)
        .expect("submit action a");

    runtime.start().expect("start");
    thread::sleep(Duration::from_millis(120));
    runtime.stop().expect("stop");

    let execution_calls = calls.lock().expect("lock calls");
    let with_actions = execution_calls
        .iter()
        .find(|call| !call.committed_actions.is_empty())
        .expect("at least one commit should carry actions");
    let ordered_ids: Vec<u64> = with_actions
        .committed_actions
        .iter()
        .map(|action| action.action_id)
        .collect();
    assert_eq!(ordered_ids, vec![1, 2]);
    let computed_root =
        compute_consensus_action_root(with_actions.committed_actions.as_slice()).expect("root");
    assert_eq!(computed_root, with_actions.action_root);
}

#[test]
fn runtime_dequeues_actions_with_engine_capacity_limit() {
    let config = NodeConfig::new("node-cap", "world-cap", NodeRole::Sequencer)
        .expect("config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("tick interval")
        .with_max_pending_consensus_actions(16)
        .expect("runtime pending limit")
        .with_max_engine_pending_consensus_actions(1)
        .expect("engine pending limit");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let hook = RecordingExecutionHook::new(Arc::clone(&calls));
    let mut runtime = NodeRuntime::new(config).with_execution_hook(hook);

    for action_id in 1..=3 {
        runtime
            .submit_consensus_action_payload(action_id, vec![action_id as u8])
            .expect("submit action");
    }

    runtime.start().expect("start");
    thread::sleep(Duration::from_millis(240));
    runtime.stop().expect("stop");

    let snapshot = runtime.snapshot();
    assert!(
        snapshot.last_error.is_none(),
        "engine should not saturate while runtime dequeues incrementally: {:?}",
        snapshot.last_error
    );

    let calls = calls.lock().expect("lock calls");
    let committed_ids = calls
        .iter()
        .flat_map(|call| call.committed_actions.iter().map(|action| action.action_id))
        .collect::<Vec<_>>();
    assert!(
        committed_ids.windows(2).all(|pair| pair[0] <= pair[1]),
        "committed action ids should remain monotonic: {committed_ids:?}"
    );
    assert!(
        committed_ids.iter().copied().eq([1, 2, 3]),
        "all queued actions should be eventually committed exactly once: {committed_ids:?}"
    );
}

#[test]
fn pos_engine_rejects_tick_when_engine_pending_limit_exceeded() {
    let config = NodeConfig::new(
        "node-engine-limit",
        "world-engine-limit",
        NodeRole::Observer,
    )
    .expect("config")
    .with_max_engine_pending_consensus_actions(1)
    .expect("engine pending limit");
    let mut engine = PosNodeEngine::new(&config).expect("engine");

    let action_1 = NodeConsensusAction::from_payload(1, config.player_id.clone(), vec![1_u8])
        .expect("action 1");
    let action_2 = NodeConsensusAction::from_payload(2, config.player_id.clone(), vec![2_u8])
        .expect("action 2");
    let err = engine
        .tick(
            &config.node_id,
            &config.world_id,
            1_000,
            None,
            None,
            None,
            None,
            vec![action_1, action_2],
            None,
        )
        .expect_err("engine should reject merged queue over capacity");
    assert!(matches!(err, NodeError::Consensus { .. }));
    assert!(
        err.to_string().contains("engine buffer saturated"),
        "unexpected error: {err}"
    );
}

#[test]
fn pos_engine_pending_capacity_reserves_rejected_proposal_actions() {
    let config = NodeConfig::new(
        "node-capacity-reserve",
        "world-capacity-reserve",
        NodeRole::Observer,
    )
    .expect("config")
    .with_max_engine_pending_consensus_actions(4)
    .expect("engine pending limit");
    let mut engine = PosNodeEngine::new(&config).expect("engine");

    let queued = NodeConsensusAction::from_payload(1, config.player_id.clone(), vec![1_u8])
        .expect("queued action");
    let reserved_a = NodeConsensusAction::from_payload(2, config.player_id.clone(), vec![2_u8])
        .expect("reserved action a");
    let reserved_b = NodeConsensusAction::from_payload(3, config.player_id.clone(), vec![3_u8])
        .expect("reserved action b");
    let action_root = compute_consensus_action_root(&[reserved_a.clone(), reserved_b.clone()])
        .expect("action root");

    engine
        .pending_consensus_actions
        .insert(queued.action_id, queued);
    engine.pending = Some(PendingProposal {
        height: 1,
        slot: 0,
        epoch: 0,
        opened_at_ms: 1,
        proposer_id: config.node_id.clone(),
        block_hash: "pending-block".to_string(),
        action_root,
        committed_actions: vec![reserved_a, reserved_b],
        attestations: BTreeMap::new(),
        approved_stake: 0,
        rejected_stake: 0,
        status: PosConsensusStatus::Pending,
    });

    assert_eq!(
        engine.pending_consensus_action_capacity(),
        1,
        "capacity should reserve space for requeueing actions from the pending proposal"
    );
}

#[path = "tests_action_payload_handoff_and_controller_tests.rs"]
mod tests_action_payload_handoff_and_controller_tests;
