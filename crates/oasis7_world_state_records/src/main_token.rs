use serde::{Deserialize, Serialize};

pub use super::main_token_account::*;
pub use super::main_token_fee::*;
pub use super::starter_sybil_attestation::*;

const DEFAULT_MAIN_TOKEN_SYMBOL: &str = "OC";
const DEFAULT_MAIN_TOKEN_DECIMALS: u8 = 9;
pub const FROZEN_MAIN_TOKEN_INITIAL_SUPPLY: u128 = 10_000_000_000_000_000_000;
pub const MAIN_TOKEN_BPS_DENOMINATOR: u32 = 10_000;
pub const MAIN_TOKEN_NODE_ACCOUNT_PREFIX: &str = "oc:pk:";
pub const MAIN_TOKEN_TREASURY_RECIPIENT_PREFIX: &str = "treasury:";
pub const MAIN_TOKEN_CONTROLLER_NONCE_KEY_PREFIX: &str = "mtctrl:";
pub const MAIN_TOKEN_CHAIN_ID_MAX_LEN: usize = 128;

pub const MAIN_TOKEN_TREASURY_BUCKET_STAKING_REWARD: &str = "staking_reward_pool";
pub const MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD: &str = "node_service_reward_pool";
pub const MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL: &str = "ecosystem_pool";
pub const MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL: &str =
    "restricted_starter_claim_liveops_pool";
pub const MAIN_TOKEN_TREASURY_BUCKET_SECURITY_RESERVE: &str = "security_reserve";
pub const MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE: &str = "gas_fee_treasury";
pub const MAIN_TOKEN_TREASURY_BUCKET_SLASH: &str = "slash_treasury";
pub const MAIN_TOKEN_TREASURY_BUCKET_MODULE_FEE: &str = "module_fee_treasury";
pub const RESTRICTED_STARTER_CLAIM_GRANT_SPEND_SCOPE_SLOT_1_ONLY: &str = "slot_1_claim_and_upkeep";

pub fn production_hardened_main_token_config() -> MainTokenConfig {
    MainTokenConfig {
        symbol: DEFAULT_MAIN_TOKEN_SYMBOL.to_string(),
        decimals: DEFAULT_MAIN_TOKEN_DECIMALS,
        initial_supply: FROZEN_MAIN_TOKEN_INITIAL_SUPPLY,
        tx_base_fee: Some(DEFAULT_HARDENED_MAIN_TOKEN_TX_BASE_FEE),
        min_account_existential_deposit: Some(
            DEFAULT_HARDENED_MAIN_TOKEN_MIN_ACCOUNT_EXISTENTIAL_DEPOSIT,
        ),
        ..MainTokenConfig::default()
    }
}

pub use oasis7_agent_api::world_action::MainTokenInflationPolicy;

pub use oasis7_agent_api::world_action::MainTokenIssuanceSplitPolicy;

pub use oasis7_agent_api::world_action::MainTokenBurnPolicy;

pub use oasis7_agent_api::world_action::MainTokenConfig;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MainTokenSupplyState {
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub total_supply: u128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub circulating_supply: u128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub total_issued: u128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub total_burned: u128,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MainTokenAccountBalance {
    pub account_id: String,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub liquid_balance: u128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub vested_balance: u128,
    #[serde(default, with = "oasis7_agent_api::decimal_u128_wire")]
    pub restricted_starter_claim_balance: u128,
    #[serde(default, with = "oasis7_agent_api::decimal_u128_wire")]
    pub restricted_fee_grant_balance: u128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RestrictedStarterClaimGrantStatus {
    #[default]
    Issued,
    Expired,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RestrictedStarterClaimGrantState {
    pub beneficiary_account_id: String,
    pub issuer_id: String,
    pub issuance_reason: String,
    pub spend_scope: String,
    pub source_treasury_bucket_id: String,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub issued_amount: u128,
    pub issued_at_epoch: u64,
    pub expires_at_epoch: u64,
    #[serde(default)]
    pub status: RestrictedStarterClaimGrantStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_updated_at_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RestrictedStarterClaimRefundSink {
    #[default]
    BeneficiaryRestrictedBalance,
    SourceTreasuryBucket,
}

pub use oasis7_agent_api::world_action::MainTokenGenesisAllocationPlan;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MainTokenGenesisAllocationBucketState {
    pub bucket_id: String,
    pub ratio_bps: u32,
    pub recipient: String,
    pub cliff_epochs: u64,
    pub linear_unlock_epochs: u64,
    pub start_epoch: u64,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub allocated_amount: u128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub claimed_amount: u128,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MainTokenEpochIssuanceRecord {
    pub epoch_index: u64,
    pub inflation_rate_bps: u32,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub issued_amount: u128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub staking_reward_amount: u128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub node_service_reward_amount: u128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub ecosystem_pool_amount: u128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub security_reserve_amount: u128,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MainTokenScheduledPolicyUpdate {
    pub proposal_id: u64,
    pub effective_epoch: u64,
    pub next_config: MainTokenConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MainTokenNodePointsBridgeDistribution {
    pub node_id: String,
    pub account_id: String,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub amount: u128,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MainTokenNodePointsBridgeEpochRecord {
    pub epoch_index: u64,
    pub settlement_hash: String,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub total_amount: u128,
    pub distributions: Vec<MainTokenNodePointsBridgeDistribution>,
}

pub use oasis7_agent_api::world_action::MainTokenTreasuryDistribution;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MainTokenTreasuryDistributionRecord {
    pub proposal_id: u64,
    pub distribution_id: String,
    pub bucket_id: String,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub total_amount: u128,
    pub distributions: Vec<MainTokenTreasuryDistribution>,
    pub distributed_epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RestrictedStarterClaimLiveopsPoolTopUpRecord {
    pub controller_account_id: String,
    pub top_up_id: String,
    pub source_treasury_bucket_id: String,
    pub target_treasury_bucket_id: String,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub amount: u128,
    pub topped_up_at_epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainTokenEconomyAuditThresholds {
    pub max_net_flow_bps_of_total_supply: u32,
    pub max_epoch_issued_bps_of_total_supply: u32,
    pub max_treasury_distribution_bps_of_total_supply: u32,
}

impl Default for MainTokenEconomyAuditThresholds {
    fn default() -> Self {
        Self {
            max_net_flow_bps_of_total_supply: 2_500,
            max_epoch_issued_bps_of_total_supply: 1_000,
            max_treasury_distribution_bps_of_total_supply: 1_200,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MainTokenEconomyAnomalyAlert {
    pub alert_id: String,
    pub metric: String,
    pub observed_bps: u32,
    pub threshold_bps: u32,
    pub exploit_signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MainTokenEconomyAuditReport {
    pub epoch_index: u64,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub mint_total: u128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub burn_total: u128,
    pub net_flow: i128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub issued_this_epoch: u128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub treasury_distributed_this_epoch: u128,
    pub net_flow_bps_of_total_supply: u32,
    pub epoch_issued_bps_of_total_supply: u32,
    pub treasury_distribution_bps_of_total_supply: u32,
    pub alerts: Vec<MainTokenEconomyAnomalyAlert>,
}

impl MainTokenEconomyAuditReport {
    pub fn gate_passed(&self) -> bool {
        self.alerts.is_empty()
    }
}

pub fn validate_main_token_config_bounds(config: &MainTokenConfig) -> Result<(), String> {
    if config.symbol.trim().is_empty() {
        return Err("main token symbol cannot be empty".to_string());
    }
    if config.decimals > 18 {
        return Err(format!(
            "main token decimals must be <= 18, got {}",
            config.decimals
        ));
    }
    if let Some(max_supply) = config.max_supply
        && max_supply < config.initial_supply
    {
        return Err(format!(
            "main token max_supply must be >= initial_supply: max={} initial={}",
            max_supply, config.initial_supply
        ));
    }

    let inflation = &config.inflation_policy;
    if inflation.min_rate_bps > inflation.max_rate_bps {
        return Err(format!(
            "main token inflation min_rate_bps > max_rate_bps: {} > {}",
            inflation.min_rate_bps, inflation.max_rate_bps
        ));
    }
    if inflation.base_rate_bps < inflation.min_rate_bps
        || inflation.base_rate_bps > inflation.max_rate_bps
    {
        return Err(format!(
            "main token inflation base_rate_bps must be within [{}, {}], got {}",
            inflation.min_rate_bps, inflation.max_rate_bps, inflation.base_rate_bps
        ));
    }
    if inflation.max_rate_bps > MAIN_TOKEN_BPS_DENOMINATOR {
        return Err(format!(
            "main token inflation max_rate_bps must be <= {}, got {}",
            MAIN_TOKEN_BPS_DENOMINATOR, inflation.max_rate_bps
        ));
    }
    if inflation.target_stake_ratio_bps > MAIN_TOKEN_BPS_DENOMINATOR {
        return Err(format!(
            "main token target_stake_ratio_bps must be <= {}, got {}",
            MAIN_TOKEN_BPS_DENOMINATOR, inflation.target_stake_ratio_bps
        ));
    }
    if inflation.stake_feedback_gain_bps > MAIN_TOKEN_BPS_DENOMINATOR {
        return Err(format!(
            "main token stake_feedback_gain_bps must be <= {}, got {}",
            MAIN_TOKEN_BPS_DENOMINATOR, inflation.stake_feedback_gain_bps
        ));
    }
    if inflation.epochs_per_year == 0 {
        return Err("main token inflation epochs_per_year must be > 0".to_string());
    }

    let split = &config.issuance_split;
    if split.staking_reward_bps > MAIN_TOKEN_BPS_DENOMINATOR
        || split.node_service_reward_bps > MAIN_TOKEN_BPS_DENOMINATOR
        || split.ecosystem_pool_bps > MAIN_TOKEN_BPS_DENOMINATOR
        || split.security_reserve_bps > MAIN_TOKEN_BPS_DENOMINATOR
    {
        return Err(format!(
            "main token issuance split bps must each be <= {}",
            MAIN_TOKEN_BPS_DENOMINATOR
        ));
    }
    let split_sum = split
        .staking_reward_bps
        .saturating_add(split.node_service_reward_bps)
        .saturating_add(split.ecosystem_pool_bps)
        .saturating_add(split.security_reserve_bps);
    if split_sum != MAIN_TOKEN_BPS_DENOMINATOR {
        return Err(format!(
            "main token issuance split sum must be {}, got {}",
            MAIN_TOKEN_BPS_DENOMINATOR, split_sum
        ));
    }

    let burn = &config.burn_policy;
    if burn.gas_base_fee_burn_bps > MAIN_TOKEN_BPS_DENOMINATOR
        || burn.slash_burn_bps > MAIN_TOKEN_BPS_DENOMINATOR
        || burn.module_fee_burn_bps > MAIN_TOKEN_BPS_DENOMINATOR
    {
        return Err(format!(
            "main token burn bps must each be <= {}",
            MAIN_TOKEN_BPS_DENOMINATOR
        ));
    }

    Ok(())
}

pub fn main_token_account_id_from_node_public_key(public_key_hex: &str) -> String {
    let normalized = public_key_hex.trim().to_ascii_lowercase();
    format!("{MAIN_TOKEN_NODE_ACCOUNT_PREFIX}{normalized}")
}

pub fn is_main_token_treasury_distribution_bucket(bucket_id: &str) -> bool {
    matches!(
        bucket_id,
        MAIN_TOKEN_TREASURY_BUCKET_STAKING_REWARD
            | MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL
            | MAIN_TOKEN_TREASURY_BUCKET_SECURITY_RESERVE
    )
}

pub fn is_main_token_genesis_direct_treasury_bucket(bucket_id: &str) -> bool {
    matches!(
        bucket_id,
        MAIN_TOKEN_TREASURY_BUCKET_STAKING_REWARD
            | MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD
            | MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL
            | MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL
            | MAIN_TOKEN_TREASURY_BUCKET_SECURITY_RESERVE
    )
}

pub fn parse_main_token_treasury_recipient(recipient: &str) -> Result<Option<&str>, String> {
    let trimmed = recipient.trim();
    let Some(raw_bucket) = trimmed.strip_prefix(MAIN_TOKEN_TREASURY_RECIPIENT_PREFIX) else {
        return Ok(None);
    };
    let bucket_id = raw_bucket.trim();
    if bucket_id.is_empty() {
        return Err("main token treasury recipient bucket_id cannot be empty".to_string());
    }
    if raw_bucket != bucket_id || trimmed != recipient {
        return Err(format!(
            "main token treasury recipient must be canonical `{MAIN_TOKEN_TREASURY_RECIPIENT_PREFIX}<bucket_id>`: {recipient}"
        ));
    }
    if !is_main_token_genesis_direct_treasury_bucket(bucket_id) {
        return Err(format!(
            "main token genesis direct treasury bucket is not allowed: {bucket_id}"
        ));
    }
    Ok(Some(bucket_id))
}

pub fn main_token_bucket_unlocked_amount(
    bucket: &MainTokenGenesisAllocationBucketState,
    current_epoch: u64,
) -> u128 {
    if bucket
        .recipient
        .trim()
        .starts_with(MAIN_TOKEN_TREASURY_RECIPIENT_PREFIX)
    {
        return 0;
    }
    let unlock_start_epoch = bucket.start_epoch.saturating_add(bucket.cliff_epochs);
    if current_epoch < unlock_start_epoch {
        return 0;
    }
    if bucket.linear_unlock_epochs == 0 {
        return bucket.allocated_amount;
    }
    let elapsed = current_epoch.saturating_sub(unlock_start_epoch);
    if elapsed >= bucket.linear_unlock_epochs {
        return bucket.allocated_amount;
    }
    bucket.allocated_amount.saturating_mul(u128::from(elapsed))
        / u128::from(bucket.linear_unlock_epochs)
}

pub fn is_allowed_main_token_protocol_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'-' | b'_' | b'.')
}

pub fn is_reserved_main_token_controller_nonce_key(account_id: &str) -> bool {
    let trimmed = account_id.trim();
    [
        MAIN_TOKEN_CONTROLLER_NONCE_KEY_PREFIX,
        MAIN_TOKEN_SYBIL_ATTESTATION_NONCE_KEY_PREFIX,
        MAIN_TOKEN_LIVEOPS_EPOCH_AUTO_GRANT_KEY_PREFIX,
    ]
    .into_iter()
    .any(|reserved| {
        trimmed
            .get(..reserved.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(reserved))
    })
}

pub fn main_token_controller_nonce_key(controller_account_id: &str) -> Result<String, String> {
    let trimmed = controller_account_id.trim();
    if trimmed.is_empty() {
        return Err("main token controller_account_id cannot be empty".to_string());
    }
    if is_reserved_main_token_controller_nonce_key(trimmed) {
        return Err(format!(
            "main token controller_account_id cannot start with reserved prefix `{MAIN_TOKEN_CONTROLLER_NONCE_KEY_PREFIX}`: {trimmed}"
        ));
    }
    Ok(format!("{MAIN_TOKEN_CONTROLLER_NONCE_KEY_PREFIX}{trimmed}"))
}

pub fn validate_main_token_chain_id_format(raw_chain_id: &str) -> Result<&str, String> {
    let chain_id = raw_chain_id.trim();
    if chain_id.is_empty() {
        return Err("main token chain_id cannot be empty".to_string());
    }
    if chain_id.eq_ignore_ascii_case("unbound") {
        return Err("main token chain_id cannot be `unbound`".to_string());
    }
    if chain_id.len() > MAIN_TOKEN_CHAIN_ID_MAX_LEN {
        return Err(format!(
            "main token chain_id exceeds max length {MAIN_TOKEN_CHAIN_ID_MAX_LEN}"
        ));
    }
    if !chain_id.bytes().all(is_allowed_main_token_protocol_byte) {
        return Err(
            "main token chain_id must only contain ASCII letters, digits, ':', '-', '_' or '.'"
                .to_string(),
        );
    }
    Ok(chain_id)
}

pub fn validate_main_token_chain_id_binding(
    expected_chain_id: Option<&str>,
    action_chain_id: Option<&str>,
) -> Result<(), String> {
    let raw = action_chain_id.ok_or_else(|| "main token chain_id is required".to_string())?;
    let actual = validate_main_token_chain_id_format(raw)?;
    if let Some(expected_raw) = expected_chain_id {
        let expected = expected_raw.trim();
        if !expected.is_empty() && !expected.eq_ignore_ascii_case("unbound") && actual != expected {
            return Err(format!(
                "main token chain_id mismatch: expected={expected} actual={actual}"
            ));
        }
    }
    Ok(())
}

pub fn validate_main_token_deterministic_expiry(
    committed_at_unix_ms: Option<i64>,
    valid_until_unix_ms: Option<i64>,
) -> Result<(), String> {
    let Some(valid_until) = valid_until_unix_ms else {
        return Ok(());
    };
    if valid_until <= 0 {
        return Err(format!(
            "main token valid_until_unix_ms must be > 0, got {valid_until}"
        ));
    }
    if let Some(committed_at) = committed_at_unix_ms
        && committed_at > 0
        && valid_until < committed_at
    {
        return Err(format!(
            "main token action expired at deterministic block time: valid_until_unix_ms={valid_until} committed_at_unix_ms={committed_at}"
        ));
    }
    Ok(())
}

pub fn validate_next_main_token_controller_nonce(
    last_nonce: Option<u64>,
    incoming_nonce: u64,
    controller_account_id: &str,
) -> Result<u64, String> {
    let controller = controller_account_id.trim();
    if controller.is_empty() {
        return Err("main token controller_account_id cannot be empty".to_string());
    }
    if incoming_nonce == 0 {
        return Err("main token controller_nonce must be > 0".to_string());
    }
    let last = last_nonce.unwrap_or(0);
    if incoming_nonce <= last {
        return Err(format!(
            "main token controller_nonce replay: controller_account_id={controller} nonce={incoming_nonce} last_nonce={last}"
        ));
    }
    Ok(incoming_nonce)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_main_token_treasury_recipient_validates_allowed_buckets_and_canonical_form() {
        assert_eq!(
            parse_main_token_treasury_recipient("protocol:ecosystem-governance"),
            Ok(None)
        );
        assert_eq!(
            parse_main_token_treasury_recipient("treasury:ecosystem_pool"),
            Ok(Some("ecosystem_pool"))
        );
        assert_eq!(
            parse_main_token_treasury_recipient("treasury:restricted_starter_claim_liveops_pool"),
            Ok(Some("restricted_starter_claim_liveops_pool"))
        );
        let empty_err = parse_main_token_treasury_recipient("treasury:").unwrap_err();
        assert!(empty_err.contains("cannot be empty"), "{empty_err}");
        let ws_err = parse_main_token_treasury_recipient("treasury: ecosystem_pool").unwrap_err();
        assert!(ws_err.contains("canonical"), "{ws_err}");
        let disallowed_err =
            parse_main_token_treasury_recipient("treasury:gas_fee_treasury").unwrap_err();
        assert!(disallowed_err.contains("not allowed"), "{disallowed_err}");
    }

    #[test]
    fn direct_treasury_bucket_never_reports_unlocked_personal_vesting() {
        let bucket = MainTokenGenesisAllocationBucketState {
            bucket_id: "ecosystem_boot".to_string(),
            ratio_bps: 1_500,
            recipient: "treasury:ecosystem_pool".to_string(),
            cliff_epochs: 0,
            linear_unlock_epochs: 0,
            start_epoch: 0,
            allocated_amount: 500_000_000,
            claimed_amount: 0,
        };
        assert_eq!(main_token_bucket_unlocked_amount(&bucket, 0), 0);
        assert_eq!(main_token_bucket_unlocked_amount(&bucket, 365), 0);
    }

    #[test]
    fn public_chain_id_expiry_and_controller_nonce_validators_enforce_domain_bounds() {
        assert!(validate_main_token_chain_id_binding(Some("oasis7-main"), None).is_err());
        assert!(validate_main_token_chain_id_binding(Some("oasis7-main"), Some("")).is_err());
        assert!(
            validate_main_token_chain_id_binding(Some("oasis7-main"), Some("unbound")).is_err()
        );
        assert!(
            validate_main_token_chain_id_binding(Some("oasis7-main"), Some("bad chain!")).is_err()
        );
        let mismatch =
            validate_main_token_chain_id_binding(Some("oasis7-main"), Some("oasis7-testnet"))
                .unwrap_err();
        assert!(mismatch.contains("mismatch"), "{mismatch}");
        assert_eq!(
            validate_main_token_chain_id_binding(Some("oasis7-main"), Some("oasis7-main")),
            Ok(())
        );
        assert_eq!(
            validate_main_token_chain_id_binding(Some("unbound"), Some("oasis7-devnet")),
            Ok(())
        );

        assert!(validate_main_token_deterministic_expiry(Some(1_000), Some(0)).is_err());
        assert!(validate_main_token_deterministic_expiry(Some(1_000), Some(999)).is_err());
        assert_eq!(
            validate_main_token_deterministic_expiry(Some(1_000), Some(1_000)),
            Ok(())
        );
        assert_eq!(
            validate_main_token_deterministic_expiry(Some(1_000), Some(1_001)),
            Ok(())
        );
        assert_eq!(
            validate_main_token_deterministic_expiry(None, Some(500)),
            Ok(())
        );

        assert_eq!(
            main_token_controller_nonce_key("msig.ecosystem.v1"),
            Ok("mtctrl:msig.ecosystem.v1".to_string())
        );
        assert!(is_reserved_main_token_controller_nonce_key(
            "mtctrl:msig.ecosystem.v1"
        ));
        assert!(is_reserved_main_token_controller_nonce_key(
            "mtsyb:starter:oc:pk:1111"
        ));
        assert!(is_reserved_main_token_controller_nonce_key(
            "mtliveops:epoch:lo:0"
        ));
        assert!(main_token_controller_nonce_key("mtctrl:nested").is_err());
        assert!(main_token_controller_nonce_key("mtsyb:nested").is_err());
        assert!(main_token_controller_nonce_key("mtliveops:nested").is_err());
        assert!(validate_next_main_token_controller_nonce(None, 0, "msig.genesis.v1").is_err());
        assert_eq!(
            validate_next_main_token_controller_nonce(None, 1, "msig.genesis.v1"),
            Ok(1)
        );
        assert!(validate_next_main_token_controller_nonce(Some(3), 3, "msig.genesis.v1").is_err());
        assert_eq!(
            validate_next_main_token_controller_nonce(Some(3), 4, "msig.genesis.v1"),
            Ok(4)
        );
    }
}
