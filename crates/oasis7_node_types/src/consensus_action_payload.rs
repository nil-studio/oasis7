//! Pure consensus action CBOR payload envelopes, main-token Ed25519/threshold signing verification,
//! gameplay origin checks, cleanup v2 catalog decoding, and governance ingress validation.

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::{
    NodeConfig, NodeConsensusAction, NodeError, NodeExecutionHook,
    NodeMainTokenControllerBindingConfig,
};

#[path = "node_runtime_gameplay_origin.rs"]
pub mod gameplay_origin;

#[path = "node_runtime_cleanup_v2_catalog.rs"]
pub mod cleanup_v2_catalog;
pub use cleanup_v2_catalog::decode_local_consensus_action_payload_envelope;

#[path = "node_runtime_main_token_policy.rs"]
pub mod main_token_policy;
pub use main_token_policy::{
    enforce_local_controller_signer_policy, validate_local_main_token_action_account_binding,
    validate_paid_controller_policy,
};

#[path = "node_runtime_governance_auth.rs"]
pub mod governance_auth;

pub const CONSENSUS_ACTION_PAYLOAD_ENVELOPE_VERSION: u8 = 1;
const MAIN_TOKEN_ACTION_AUTH_PAYLOAD_VERSION: u8 = 1;
const MAIN_TOKEN_SIGNING_CHAIN_ID_MAX_LEN: usize = 128;
const MAIN_TOKEN_TRANSFER_AUTH_SIGNATURE_V2_PREFIX: &str = "octransferauth:v2:";
const MAIN_TOKEN_CLAIM_AUTH_SIGNATURE_V1_PREFIX: &str = "occlaimauth:v1:";
const MAIN_TOKEN_GENESIS_AUTH_SIGNATURE_V1_PREFIX: &str = "ocgenesisauth:v1:";
const MAIN_TOKEN_TREASURY_AUTH_SIGNATURE_V1_PREFIX: &str = "octreasuryauth:v1:";
const MAIN_TOKEN_TREASURY_FUND_AUTH_SIGNATURE_V1_PREFIX: &str = "octreasuryfundauth:v1:";
const MAIN_TOKEN_RESTRICTED_CLAIM_LIVEOPS_POOL_TOP_UP_AUTH_SIGNATURE_V1_PREFIX: &str =
    "ocrestrictedclaimliveopspoolauth:v1:";
const MAIN_TOKEN_RESTRICTED_GRANT_ADMIN_REGISTRY_AUTH_SIGNATURE_V1_PREFIX: &str =
    "ocrestrictedgrantadminauth:v1:";
const MAIN_TOKEN_AGENT_CLAIM_AUTH_SIGNATURE_V1_PREFIX: &str = "ocagentclaimauth:v1:";
const MAIN_TOKEN_AGENT_CLAIM_RELEASE_AUTH_SIGNATURE_V1_PREFIX: &str = "ocagentclaimreleaseauth:v1:";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalConsensusActionPayloadEnvelope {
    pub version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gameplay_submission_origin:
        Option<oasis7_proto::gameplay_submission_origin::GameplaySubmissionOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<LocalConsensusActionAuthEnvelope>,
    pub body: LocalConsensusActionPayloadBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum LocalConsensusActionAuthEnvelope {
    MainTokenAction(LocalMainTokenActionAuthProof),
    GovernanceAction(JsonValue),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalMainTokenActionAuthScheme {
    Ed25519,
    ThresholdEd25519,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalMainTokenActionParticipantSignature {
    pub public_key: String,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalMainTokenActionAuthProof {
    pub scheme: LocalMainTokenActionAuthScheme,
    pub account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller_nonce: Option<u64>,
    #[serde(default)]
    pub public_key: Option<String>,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub threshold: Option<u16>,
    #[serde(default)]
    pub participant_signatures: Vec<LocalMainTokenActionParticipantSignature>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum LocalConsensusActionPayloadBody {
    WorldCleanupV2 {
        request: Box<oasis7_client_api::world_service::task_cleanup_v2::TaskCleanupSubmitV2>,
    },
    RuntimeAction {
        action: JsonValue,
    },
    SimulatorAction {
        action: JsonValue,
        #[serde(default)]
        submitter: JsonValue,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct LocalMainTokenActionSigningEnvelope<'a> {
    version: u8,
    operation: &'static str,
    account_id: &'a str,
    public_key: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    chain_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    controller_nonce: Option<u64>,
    action: LocalMainTokenActionSigningPayload<'a>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", content = "data")]
enum LocalMainTokenActionSigningPayload<'a> {
    TransferMainToken(LocalTransferMainTokenSigningData<'a>),
    ClaimMainTokenVesting(LocalClaimMainTokenVestingSigningData<'a>),
    InitializeMainTokenGenesis(LocalInitializeMainTokenGenesisSigningData),
    DistributeMainTokenTreasury(LocalDistributeMainTokenTreasurySigningData),
    TopUpRestrictedStarterClaimLiveopsPool(
        LocalTopUpRestrictedStarterClaimLiveopsPoolSigningData<'a>,
    ),
    UpdateRestrictedStarterClaimAdminRegistry(
        LocalUpdateRestrictedStarterClaimAdminRegistrySigningData,
    ),
    FundMainTokenTreasury(LocalFundMainTokenTreasurySigningData<'a>),
    ClaimAgent(LocalClaimAgentSigningData<'a>),
    ReleaseAgentClaim(LocalReleaseAgentClaimSigningData<'a>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalMainTokenWireAmount {
    JsonNumber(u64),
    DecimalString(u128),
}

impl LocalMainTokenWireAmount {
    pub fn from_json_value(value: &JsonValue) -> Option<Self> {
        if let Some(n) = value.as_u64() {
            return Some(Self::JsonNumber(n));
        }
        let text = value.as_str()?;
        oasis7_proto::budgeted_cbor::parse_canonical_decimal_u128(text)
            .ok()
            .map(Self::DecimalString)
    }
}

impl Serialize for LocalMainTokenWireAmount {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match *self {
            Self::JsonNumber(n) => serializer.serialize_u64(n),
            Self::DecimalString(v) => {
                let mut digits = [0_u8; 39];
                let mut start = digits.len();
                let mut cur = v;
                loop {
                    start -= 1;
                    digits[start] = b'0' + (cur % 10) as u8;
                    cur /= 10;
                    if cur == 0 {
                        break;
                    }
                }
                let text = std::str::from_utf8(&digits[start..]).expect("decimal u128 digits");
                serializer.serialize_str(text)
            }
        }
    }
}

impl<'de> Deserialize<'de> for LocalMainTokenWireAmount {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = JsonValue::deserialize(deserializer)?;
        Self::from_json_value(&value).ok_or_else(|| {
            serde::de::Error::custom("expected u64 JSON integer or canonical decimal u128 string")
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct LocalTransferMainTokenSigningData<'a> {
    from_account_id: &'a str,
    to_account_id: &'a str,
    amount: LocalMainTokenWireAmount,
    nonce: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    asset_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memo: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chain_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    network_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tx_version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tx_type: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_until_unix_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_fee: Option<LocalMainTokenWireAmount>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fee_asset_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    application_payload_hash: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_request_id: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct LocalClaimMainTokenVestingSigningData<'a> {
    bucket_id: &'a str,
    beneficiary: &'a str,
    nonce: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct LocalInitializeMainTokenGenesisSigningData {
    allocations: Vec<LocalMainTokenGenesisAllocationPlan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct LocalDistributeMainTokenTreasurySigningData {
    proposal_id: u64,
    distribution_id: String,
    bucket_id: String,
    distributions: Vec<LocalMainTokenTreasuryDistribution>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct LocalTopUpRestrictedStarterClaimLiveopsPoolSigningData<'a> {
    controller_account_id: &'a str,
    top_up_id: &'a str,
    amount: LocalMainTokenWireAmount,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct LocalUpdateRestrictedStarterClaimAdminRegistrySigningData {
    controller_account_id: String,
    next_admin_account_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct LocalFundMainTokenTreasurySigningData<'a> {
    funding_id: &'a str,
    funder_account_id: &'a str,
    target_bucket_id: &'a str,
    amount: LocalMainTokenWireAmount,
    nonce: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    memo: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct LocalClaimAgentSigningData<'a> {
    claimer_agent_id: &'a str,
    target_agent_id: &'a str,
    owner_account_id: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct LocalReleaseAgentClaimSigningData<'a> {
    claimer_agent_id: &'a str,
    target_agent_id: &'a str,
    owner_account_id: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LocalMainTokenGenesisAllocationPlan {
    bucket_id: String,
    ratio_bps: u32,
    recipient: String,
    cliff_epochs: u64,
    linear_unlock_epochs: u64,
    start_epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LocalMainTokenTreasuryDistribution {
    account_id: String,
    amount: LocalMainTokenWireAmount,
}

pub fn local_main_token_action_auth_required(action: &JsonValue) -> bool {
    matches!(
        local_runtime_action_kind(action),
        Some("TransferMainToken")
            | Some("FundMainTokenTreasury")
            | Some("ClaimMainTokenVesting")
            | Some("InitializeMainTokenGenesis")
            | Some("DistributeMainTokenTreasury")
            | Some("TopUpRestrictedStarterClaimLiveopsPool")
            | Some("UpdateRestrictedStarterClaimAdminRegistry")
            | Some("ClaimAgent")
            | Some("ReleaseAgentClaim")
    )
}

pub fn local_runtime_action_kind(action: &JsonValue) -> Option<&str> {
    action.get("type").and_then(JsonValue::as_str)
}

pub fn local_runtime_action_data(
    action: &JsonValue,
) -> Result<&serde_json::Map<String, JsonValue>, String> {
    action
        .get("data")
        .and_then(JsonValue::as_object)
        .ok_or_else(|| "runtime action missing object data".to_string())
}

pub fn local_main_token_controller_nonce_required(action: &JsonValue) -> bool {
    matches!(
        local_runtime_action_kind(action),
        Some(
            "InitializeMainTokenGenesis"
                | "DistributeMainTokenTreasury"
                | "TopUpRestrictedStarterClaimLiveopsPool"
                | "UpdateRestrictedStarterClaimAdminRegistry"
                | "ClaimAgent"
                | "ReleaseAgentClaim"
        )
    )
}

fn validate_local_signing_chain_id(chain_id: Option<&str>) -> Result<&str, String> {
    let raw = chain_id.ok_or_else(|| "main token signing chain_id is required".to_string())?;
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() != raw.len()
        || trimmed.len() > MAIN_TOKEN_SIGNING_CHAIN_ID_MAX_LEN
    {
        return Err(
            "main token signing chain_id is empty, padded, or exceeds max length".to_string(),
        );
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err("main token signing chain_id contains unsupported characters".to_string());
    }
    Ok(trimmed)
}

pub fn extract_local_inline_agent_claim_auth_proof(
    action: &JsonValue,
) -> Result<Option<LocalMainTokenActionAuthProof>, String> {
    if !matches!(
        local_runtime_action_kind(action),
        Some("ClaimAgent" | "ReleaseAgentClaim")
    ) {
        return Ok(None);
    }
    let data = local_runtime_action_data(action)?;
    let owner_opt = data.get("owner_account_id").and_then(JsonValue::as_str);
    let chain_opt = data.get("chain_id").and_then(JsonValue::as_str);
    let nonce_opt = data.get("nonce").and_then(JsonValue::as_u64);
    let pk_opt = data.get("public_key").and_then(JsonValue::as_str);
    let sig_opt = data.get("signature").and_then(JsonValue::as_str);
    let any_present = [
        data.get("owner_account_id"),
        data.get("chain_id"),
        data.get("nonce"),
        data.get("public_key"),
        data.get("signature"),
    ]
    .into_iter()
    .any(|v| v.is_some_and(|val| !val.is_null()));
    if !any_present {
        return Ok(None);
    }
    Ok(Some(LocalMainTokenActionAuthProof {
        scheme: LocalMainTokenActionAuthScheme::Ed25519,
        account_id: owner_opt
            .ok_or_else(|| "agent claim owner_account_id is required".to_string())?
            .to_string(),
        chain_id: Some(
            chain_opt
                .ok_or_else(|| "agent claim chain_id is required".to_string())?
                .to_string(),
        ),
        controller_nonce: Some(
            nonce_opt.ok_or_else(|| "agent claim nonce is required".to_string())?,
        ),
        public_key: Some(
            pk_opt
                .ok_or_else(|| "agent claim public_key is required".to_string())?
                .to_string(),
        ),
        signature: Some(
            sig_opt
                .ok_or_else(|| "agent claim signature is required".to_string())?
                .to_string(),
        ),
        threshold: None,
        participant_signatures: Vec::new(),
    }))
}

fn validate_local_main_token_action_context<'a>(
    action: &'a JsonValue,
    proof: &'a LocalMainTokenActionAuthProof,
    expected_chain_id: &str,
) -> Result<(Option<&'a str>, Option<u64>), String> {
    let expected = validate_local_signing_chain_id(Some(expected_chain_id))?;
    if local_runtime_action_kind(action) == Some("TransferMainToken") {
        if proof.scheme != LocalMainTokenActionAuthScheme::Ed25519
            || proof.controller_nonce.is_some()
        {
            return Err(
                "main token transfer requires ed25519 proof without controller_nonce".to_string(),
            );
        }
        let actual = validate_local_signing_chain_id(
            local_runtime_action_data(action)?
                .get("chain_id")
                .and_then(JsonValue::as_str),
        )?;
        if actual != expected {
            return Err(
                "main token transfer chain_id does not match expected chain_id".to_string(),
            );
        }
        if let Some(p_cid) = proof.chain_id.as_deref()
            && validate_local_signing_chain_id(Some(p_cid))? != expected
        {
            return Err(
                "main token transfer proof chain_id does not match transfer chain_id".to_string(),
            );
        }
        return Ok((None, None));
    }
    let proof_chain_id = validate_local_signing_chain_id(proof.chain_id.as_deref())?;
    if proof_chain_id != expected {
        return Err("main token auth chain_id does not match expected chain_id".to_string());
    }
    match (
        local_main_token_controller_nonce_required(action),
        proof.controller_nonce,
    ) {
        (true, Some(0) | None) => {
            return Err("main token auth controller_nonce > 0 is required".to_string());
        }
        (false, Some(_)) => {
            return Err(
                "main token auth controller_nonce is only valid for controller actions".to_string(),
            );
        }
        _ => {}
    }
    if matches!(
        local_runtime_action_kind(action),
        Some("ClaimAgent" | "ReleaseAgentClaim")
    ) {
        if proof.scheme != LocalMainTokenActionAuthScheme::Ed25519 {
            return Err("agent claim auth requires single-signer ed25519 scheme".to_string());
        }
        let data = local_runtime_action_data(action)?;
        if let Some(inline_cid) = data.get("chain_id").and_then(JsonValue::as_str)
            && validate_local_signing_chain_id(Some(inline_cid))? != proof_chain_id
        {
            return Err("agent claim inline chain_id does not match proof chain_id".to_string());
        }
        if let Some(inline_nonce) = data.get("nonce").and_then(JsonValue::as_u64)
            && Some(inline_nonce) != proof.controller_nonce
        {
            return Err("agent claim inline nonce does not match proof nonce".to_string());
        }
        if let (Some(inline_sig), Some(proof_sig)) = (
            data.get("signature").and_then(JsonValue::as_str),
            proof.signature.as_deref(),
        ) && inline_sig != proof_sig
        {
            return Err("agent claim inline signature does not match proof signature".to_string());
        }
    }
    Ok((Some(proof_chain_id), proof.controller_nonce))
}

pub fn verify_local_main_token_action_auth(
    action: &JsonValue,
    proof: &LocalMainTokenActionAuthProof,
    expected_chain_id: &str,
    controller_binding: &NodeMainTokenControllerBindingConfig,
) -> Result<(), String> {
    let (envelope_chain_id, envelope_controller_nonce) =
        validate_local_main_token_action_context(action, proof, expected_chain_id)?;
    let account_id =
        normalize_required_field(proof.account_id.as_str(), "main token auth account_id")?;
    match proof.scheme {
        LocalMainTokenActionAuthScheme::Ed25519 => {
            let public_key = normalize_public_key_field(
                proof.public_key.as_deref().ok_or_else(|| {
                    "main token auth public_key is required for ed25519".to_string()
                })?,
                "main token auth public key",
            )?;
            let payload = build_local_main_token_action_signing_payload(
                action,
                account_id.as_str(),
                public_key.as_str(),
                envelope_chain_id,
                envelope_controller_nonce,
            )?;
            validate_local_main_token_action_account_binding(
                action,
                account_id.as_str(),
                Some(public_key.as_str()),
                controller_binding,
            )?;
            enforce_local_controller_signer_policy(
                action,
                account_id.as_str(),
                controller_binding,
                1,
                &[public_key.as_str()],
            )?;
            verify_local_main_token_action_signature(
                action,
                public_key.as_str(),
                proof.signature.as_deref().ok_or_else(|| {
                    "main token auth signature is required for ed25519".to_string()
                })?,
                payload.as_slice(),
            )
        }
        LocalMainTokenActionAuthScheme::ThresholdEd25519 => {
            let threshold = proof.threshold.ok_or_else(|| {
                "main token auth threshold is required for threshold_ed25519".to_string()
            })?;
            if threshold == 0 {
                return Err("main token auth threshold must be > 0".to_string());
            }
            validate_local_main_token_action_account_binding(
                action,
                account_id.as_str(),
                None,
                controller_binding,
            )?;
            if proof.participant_signatures.len() < threshold as usize {
                return Err(format!(
                    "main token auth participant count below threshold: participants={} threshold={threshold}",
                    proof.participant_signatures.len()
                ));
            }
            let mut signer_public_keys = Vec::with_capacity(proof.participant_signatures.len());
            let mut seen = std::collections::BTreeSet::new();
            for participant in &proof.participant_signatures {
                let public_key = normalize_public_key_field(
                    participant.public_key.as_str(),
                    "main token auth participant public key",
                )?;
                if !seen.insert(public_key.clone()) {
                    return Err(format!(
                        "duplicate main token auth participant public key: {public_key}"
                    ));
                }
                let payload = build_local_main_token_action_signing_payload(
                    action,
                    account_id.as_str(),
                    public_key.as_str(),
                    envelope_chain_id,
                    envelope_controller_nonce,
                )?;
                verify_local_main_token_action_signature(
                    action,
                    public_key.as_str(),
                    participant.signature.as_str(),
                    payload.as_slice(),
                )?;
                signer_public_keys.push(public_key);
            }
            let signer_refs = signer_public_keys
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>();
            enforce_local_controller_signer_policy(
                action,
                account_id.as_str(),
                controller_binding,
                threshold,
                signer_refs.as_slice(),
            )
        }
    }
}

fn build_local_main_token_action_signing_payload(
    action: &JsonValue,
    account_id: &str,
    public_key: &str,
    chain_id: Option<&str>,
    controller_nonce: Option<u64>,
) -> Result<Vec<u8>, String> {
    let envelope = LocalMainTokenActionSigningEnvelope {
        version: MAIN_TOKEN_ACTION_AUTH_PAYLOAD_VERSION,
        operation: local_main_token_action_operation(action)?,
        account_id,
        public_key,
        chain_id,
        controller_nonce,
        action: build_local_main_token_action_signing_action(action)?,
    };
    serde_json::to_vec(&envelope)
        .map_err(|err| format!("encode main token auth signing payload failed: {err}"))
}

fn build_local_main_token_action_signing_action(
    action: &JsonValue,
) -> Result<LocalMainTokenActionSigningPayload<'_>, String> {
    let action_kind = local_runtime_action_kind(action)
        .ok_or_else(|| "runtime action missing type".to_string())?;
    let data = local_runtime_action_data(action)?;
    match action_kind {
        "TransferMainToken" => Ok(LocalMainTokenActionSigningPayload::TransferMainToken(
            LocalTransferMainTokenSigningData {
                from_account_id: data
                    .get("from_account_id")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| "transfer action missing from_account_id".to_string())?,
                to_account_id: data
                    .get("to_account_id")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| "transfer action missing to_account_id".to_string())?,
                amount: data
                    .get("amount")
                    .and_then(LocalMainTokenWireAmount::from_json_value)
                    .ok_or_else(|| "transfer action missing amount".to_string())?,
                nonce: data
                    .get("nonce")
                    .and_then(JsonValue::as_u64)
                    .ok_or_else(|| "transfer action missing nonce".to_string())?,
                asset_id: data.get("asset_id").and_then(JsonValue::as_str),
                memo: data.get("memo").and_then(JsonValue::as_str),
                chain_id: data.get("chain_id").and_then(JsonValue::as_str),
                network_id: data.get("network_id").and_then(JsonValue::as_str),
                tx_version: data.get("tx_version").and_then(JsonValue::as_u64),
                tx_type: data.get("tx_type").and_then(JsonValue::as_str),
                valid_until_unix_ms: data.get("valid_until_unix_ms").and_then(JsonValue::as_i64),
                max_fee: match data.get("max_fee") {
                    None | Some(JsonValue::Null) => None,
                    Some(raw) => Some(
                        LocalMainTokenWireAmount::from_json_value(raw)
                            .ok_or_else(|| "transfer action invalid max_fee".to_string())?,
                    ),
                },
                fee_asset_id: data.get("fee_asset_id").and_then(JsonValue::as_str),
                application_payload_hash: data
                    .get("application_payload_hash")
                    .and_then(JsonValue::as_str),
                client_request_id: data.get("client_request_id").and_then(JsonValue::as_str),
            },
        )),
        "FundMainTokenTreasury" => Ok(LocalMainTokenActionSigningPayload::FundMainTokenTreasury(
            LocalFundMainTokenTreasurySigningData {
                funding_id: data
                    .get("funding_id")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| "treasury funding action missing funding_id".to_string())?,
                funder_account_id: data
                    .get("funder_account_id")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| "treasury funding action missing funder_account_id".to_string())?,
                target_bucket_id: data
                    .get("target_bucket_id")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| "treasury funding action missing target_bucket_id".to_string())?,
                amount: data
                    .get("amount")
                    .and_then(LocalMainTokenWireAmount::from_json_value)
                    .ok_or_else(|| "treasury funding action missing amount".to_string())?,
                nonce: data
                    .get("nonce")
                    .and_then(JsonValue::as_u64)
                    .ok_or_else(|| "treasury funding action missing nonce".to_string())?,
                memo: data.get("memo").and_then(JsonValue::as_str),
            },
        )),
        "ClaimMainTokenVesting" => Ok(LocalMainTokenActionSigningPayload::ClaimMainTokenVesting(
            LocalClaimMainTokenVestingSigningData {
                bucket_id: data
                    .get("bucket_id")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| "claim action missing bucket_id".to_string())?,
                beneficiary: data
                    .get("beneficiary")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| "claim action missing beneficiary".to_string())?,
                nonce: data
                    .get("nonce")
                    .and_then(JsonValue::as_u64)
                    .ok_or_else(|| "claim action missing nonce".to_string())?,
            },
        )),
        "InitializeMainTokenGenesis" => Ok(
            LocalMainTokenActionSigningPayload::InitializeMainTokenGenesis(
                LocalInitializeMainTokenGenesisSigningData {
                    allocations: serde_json::from_value(
                        data.get("allocations")
                            .cloned()
                            .ok_or_else(|| "genesis action missing allocations".to_string())?,
                    )
                    .map_err(|err| format!("genesis action allocations decode failed: {err}"))?,
                },
            ),
        ),
        "DistributeMainTokenTreasury" => Ok(
            LocalMainTokenActionSigningPayload::DistributeMainTokenTreasury(
                LocalDistributeMainTokenTreasurySigningData {
                    proposal_id: data
                        .get("proposal_id")
                        .and_then(JsonValue::as_u64)
                        .ok_or_else(|| "treasury action missing proposal_id".to_string())?,
                    distribution_id: data
                        .get("distribution_id")
                        .and_then(JsonValue::as_str)
                        .ok_or_else(|| "treasury action missing distribution_id".to_string())?
                        .to_string(),
                    bucket_id: data
                        .get("bucket_id")
                        .and_then(JsonValue::as_str)
                        .ok_or_else(|| "treasury action missing bucket_id".to_string())?
                        .to_string(),
                    distributions: serde_json::from_value(
                        data.get("distributions")
                            .cloned()
                            .ok_or_else(|| "treasury action missing distributions".to_string())?,
                    )
                    .map_err(|err| format!("treasury action distributions decode failed: {err}"))?,
                },
            ),
        ),
        "TopUpRestrictedStarterClaimLiveopsPool" => Ok(
            LocalMainTokenActionSigningPayload::TopUpRestrictedStarterClaimLiveopsPool(
                LocalTopUpRestrictedStarterClaimLiveopsPoolSigningData {
                    controller_account_id: data
                        .get("controller_account_id")
                        .and_then(JsonValue::as_str)
                        .ok_or_else(|| {
                            "restricted claim liveops pool top-up action missing controller_account_id"
                                .to_string()
                        })?,
                    top_up_id: data
                        .get("top_up_id")
                        .and_then(JsonValue::as_str)
                        .ok_or_else(|| {
                            "restricted claim liveops pool top-up action missing top_up_id"
                                .to_string()
                        })?,
                    amount: data
                        .get("amount")
                        .and_then(LocalMainTokenWireAmount::from_json_value)
                        .ok_or_else(|| {
                            "restricted claim liveops pool top-up action missing amount"
                                .to_string()
                        })?,
                },
            ),
        ),
        "UpdateRestrictedStarterClaimAdminRegistry" => Ok(
            LocalMainTokenActionSigningPayload::UpdateRestrictedStarterClaimAdminRegistry(
                LocalUpdateRestrictedStarterClaimAdminRegistrySigningData {
                    controller_account_id: data
                        .get("controller_account_id")
                        .and_then(JsonValue::as_str)
                        .ok_or_else(|| {
                            "restricted claim admin registry action missing controller_account_id"
                                .to_string()
                        })?
                        .to_string(),
                    next_admin_account_ids: serde_json::from_value(
                        data.get("next_admin_account_ids")
                            .cloned()
                            .ok_or_else(|| {
                                "restricted claim admin registry action missing next_admin_account_ids"
                                    .to_string()
                            })?,
                    )
                    .map_err(|err| {
                        format!(
                            "restricted claim admin registry next_admin_account_ids decode failed: {err}"
                        )
                    })?,
                },
            ),
        ),
        "ClaimAgent" => Ok(LocalMainTokenActionSigningPayload::ClaimAgent(
            LocalClaimAgentSigningData {
                claimer_agent_id: data
                    .get("claimer_agent_id")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| "agent claim missing claimer_agent_id".to_string())?,
                target_agent_id: data
                    .get("target_agent_id")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| "agent claim missing target_agent_id".to_string())?,
                owner_account_id: data
                    .get("owner_account_id")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| "agent claim missing owner_account_id".to_string())?,
            },
        )),
        "ReleaseAgentClaim" => Ok(LocalMainTokenActionSigningPayload::ReleaseAgentClaim(
            LocalReleaseAgentClaimSigningData {
                claimer_agent_id: data
                    .get("claimer_agent_id")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| "agent claim release missing claimer_agent_id".to_string())?,
                target_agent_id: data
                    .get("target_agent_id")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| "agent claim release missing target_agent_id".to_string())?,
                owner_account_id: data
                    .get("owner_account_id")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| "agent claim release missing owner_account_id".to_string())?,
            },
        )),
        other => Err(format!(
            "main token auth is not supported for action {other}"
        )),
    }
}

fn verify_local_main_token_action_signature(
    action: &JsonValue,
    public_key_hex: &str,
    signature: &str,
    signing_payload: &[u8],
) -> Result<(), String> {
    let public_key_bytes = decode_hex_array::<32>(public_key_hex, "main token auth public key")?;
    let prefix = local_main_token_action_signature_prefix(action)?;
    let signature_hex = signature
        .strip_prefix(prefix)
        .ok_or_else(|| format!("main token auth signature is not {prefix}"))?;
    let signature_bytes = decode_hex_array::<64>(signature_hex, "main token auth signature")?;
    let verifying_key = VerifyingKey::from_bytes(&public_key_bytes)
        .map_err(|err| format!("parse main token auth public key failed: {err}"))?;
    if verifying_key.is_weak() {
        return Err("main token auth public key is weak".to_string());
    }
    verifying_key
        .verify_strict(signing_payload, &Signature::from_bytes(&signature_bytes))
        .map_err(|err| format!("verify main token auth signature failed: {err}"))
}

fn local_main_token_action_operation(action: &JsonValue) -> Result<&'static str, String> {
    match local_runtime_action_kind(action) {
        Some("TransferMainToken") => Ok("transfer_main_token"),
        Some("FundMainTokenTreasury") => Ok("fund_main_token_treasury"),
        Some("ClaimMainTokenVesting") => Ok("claim_main_token_vesting"),
        Some("InitializeMainTokenGenesis") => Ok("initialize_main_token_genesis"),
        Some("DistributeMainTokenTreasury") => Ok("distribute_main_token_treasury"),
        Some("TopUpRestrictedStarterClaimLiveopsPool") => {
            Ok("top_up_restricted_starter_claim_liveops_pool")
        }
        Some("UpdateRestrictedStarterClaimAdminRegistry") => {
            Ok("update_restricted_starter_claim_admin_registry")
        }
        Some("ClaimAgent") => Ok("claim_agent"),
        Some("ReleaseAgentClaim") => Ok("release_agent_claim"),
        Some(other) => Err(format!(
            "main token auth is not supported for action {other}"
        )),
        None => Err("runtime action missing type".to_string()),
    }
}

fn local_main_token_action_signature_prefix(action: &JsonValue) -> Result<&'static str, String> {
    match local_runtime_action_kind(action) {
        Some("TransferMainToken") => Ok(MAIN_TOKEN_TRANSFER_AUTH_SIGNATURE_V2_PREFIX),
        Some("FundMainTokenTreasury") => Ok(MAIN_TOKEN_TREASURY_FUND_AUTH_SIGNATURE_V1_PREFIX),
        Some("ClaimMainTokenVesting") => Ok(MAIN_TOKEN_CLAIM_AUTH_SIGNATURE_V1_PREFIX),
        Some("InitializeMainTokenGenesis") => Ok(MAIN_TOKEN_GENESIS_AUTH_SIGNATURE_V1_PREFIX),
        Some("DistributeMainTokenTreasury") => Ok(MAIN_TOKEN_TREASURY_AUTH_SIGNATURE_V1_PREFIX),
        Some("TopUpRestrictedStarterClaimLiveopsPool") => {
            Ok(MAIN_TOKEN_RESTRICTED_CLAIM_LIVEOPS_POOL_TOP_UP_AUTH_SIGNATURE_V1_PREFIX)
        }
        Some("UpdateRestrictedStarterClaimAdminRegistry") => {
            Ok(MAIN_TOKEN_RESTRICTED_GRANT_ADMIN_REGISTRY_AUTH_SIGNATURE_V1_PREFIX)
        }
        Some("ClaimAgent") => Ok(MAIN_TOKEN_AGENT_CLAIM_AUTH_SIGNATURE_V1_PREFIX),
        Some("ReleaseAgentClaim") => Ok(MAIN_TOKEN_AGENT_CLAIM_RELEASE_AUTH_SIGNATURE_V1_PREFIX),
        Some(other) => Err(format!(
            "main token auth is not supported for action {other}"
        )),
        None => Err("runtime action missing type".to_string()),
    }
}

fn normalize_required_field(raw: &str, label: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty() {
        return Err(format!("{label} is empty"));
    }
    Ok(value.to_string())
}

fn normalize_public_key_field(raw: &str, label: &str) -> Result<String, String> {
    let normalized = normalize_required_field(raw, label)?;
    let bytes = decode_hex_array::<32>(normalized.as_str(), label)?;
    Ok(hex::encode(bytes))
}

fn decode_hex_array<const N: usize>(raw: &str, label: &str) -> Result<[u8; N], String> {
    oasis7_proto::decode_hex_array(raw, label)
}

pub fn main_token_account_id_from_public_key(public_key_hex: &str) -> String {
    format!("oc:pk:{}", public_key_hex.trim().to_ascii_lowercase())
}
