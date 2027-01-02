//! Shared `Action` construction helpers for main-token monetary and agent-claim requests.

pub use oasis7_agent_api::world_action::{
    Action, StarterSybilAttestationV1, claim_starter_oc_action,
    claim_starter_oc_action_with_attestation,
};

/// Optional envelope metadata fields for `Action::TransferMainToken`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MainTokenTransferActionMeta {
    pub asset_id: Option<String>,
    pub memo: Option<String>,
    pub chain_id: Option<String>,
    pub network_id: Option<String>,
    pub tx_version: Option<u8>,
    pub tx_type: Option<String>,
    pub valid_until_unix_ms: Option<i64>,
    pub max_fee: Option<u128>,
    pub fee_asset_id: Option<String>,
    pub application_payload_hash: Option<String>,
    pub client_request_id: Option<String>,
}

pub fn build_transfer_main_token_action(
    from_account_id: impl Into<String>,
    to_account_id: impl Into<String>,
    amount: u128,
    nonce: u64,
    meta: MainTokenTransferActionMeta,
) -> Action {
    build_transfer_main_token_action_with_priority_tip(
        from_account_id,
        to_account_id,
        amount,
        nonce,
        None,
        meta,
    )
}

pub fn build_transfer_main_token_action_with_priority_tip(
    from_account_id: impl Into<String>,
    to_account_id: impl Into<String>,
    amount: u128,
    nonce: u64,
    priority_tip: Option<u128>,
    meta: MainTokenTransferActionMeta,
) -> Action {
    Action::TransferMainToken {
        from_account_id: from_account_id.into(),
        to_account_id: to_account_id.into(),
        amount,
        nonce,
        asset_id: meta.asset_id,
        memo: meta.memo,
        chain_id: meta.chain_id,
        network_id: meta.network_id,
        tx_version: meta.tx_version,
        tx_type: meta.tx_type,
        valid_until_unix_ms: meta.valid_until_unix_ms,
        max_fee: meta.max_fee,
        fee_asset_id: meta.fee_asset_id,
        application_payload_hash: meta.application_payload_hash,
        client_request_id: meta.client_request_id,
        priority_tip,
    }
}

pub fn build_claim_main_token_vesting_action(
    bucket_id: impl Into<String>,
    beneficiary: impl Into<String>,
    nonce: u64,
) -> Action {
    build_claim_main_token_vesting_action_with_fee(bucket_id, beneficiary, nonce, None, None)
}

pub fn build_claim_main_token_vesting_action_with_fee(
    bucket_id: impl Into<String>,
    beneficiary: impl Into<String>,
    nonce: u64,
    priority_tip: Option<u128>,
    max_fee: Option<u128>,
) -> Action {
    Action::ClaimMainTokenVesting {
        bucket_id: bucket_id.into(),
        beneficiary: beneficiary.into(),
        nonce,
        priority_tip,
        max_fee,
    }
}

pub fn build_fund_main_token_treasury_action(
    funding_id: impl Into<String>,
    funder_account_id: impl Into<String>,
    target_bucket_id: impl Into<String>,
    amount: u128,
    nonce: u64,
    memo: Option<String>,
) -> Action {
    build_fund_main_token_treasury_action_with_fee(
        funding_id,
        funder_account_id,
        target_bucket_id,
        amount,
        nonce,
        memo,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_fund_main_token_treasury_action_with_fee(
    funding_id: impl Into<String>,
    funder_account_id: impl Into<String>,
    target_bucket_id: impl Into<String>,
    amount: u128,
    nonce: u64,
    memo: Option<String>,
    priority_tip: Option<u128>,
    max_fee: Option<u128>,
) -> Action {
    Action::FundMainTokenTreasury {
        funding_id: funding_id.into(),
        funder_account_id: funder_account_id.into(),
        target_bucket_id: target_bucket_id.into(),
        amount,
        nonce,
        memo,
        priority_tip,
        max_fee,
    }
}

pub fn build_claim_agent_signed_action(
    claimer_agent_id: impl Into<String>,
    target_agent_id: impl Into<String>,
    owner_account_id: String,
    chain_id: String,
    nonce: u64,
    public_key: String,
    signature: String,
) -> Action {
    build_claim_agent_signed_action_with_fee(
        claimer_agent_id,
        target_agent_id,
        owner_account_id,
        chain_id,
        nonce,
        public_key,
        signature,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_claim_agent_signed_action_with_fee(
    claimer_agent_id: impl Into<String>,
    target_agent_id: impl Into<String>,
    owner_account_id: String,
    chain_id: String,
    nonce: u64,
    public_key: String,
    signature: String,
    max_fee: Option<u128>,
) -> Action {
    build_claim_agent_signed_action_with_fee_and_attestation(
        claimer_agent_id,
        target_agent_id,
        owner_account_id,
        chain_id,
        nonce,
        public_key,
        signature,
        max_fee,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_claim_agent_signed_action_with_fee_and_attestation(
    claimer_agent_id: impl Into<String>,
    target_agent_id: impl Into<String>,
    owner_account_id: String,
    chain_id: String,
    nonce: u64,
    public_key: String,
    signature: String,
    max_fee: Option<u128>,
    sybil_attestation: Option<StarterSybilAttestationV1>,
) -> Action {
    Action::ClaimAgent {
        claimer_agent_id: claimer_agent_id.into(),
        target_agent_id: target_agent_id.into(),
        owner_account_id: Some(owner_account_id),
        chain_id: Some(chain_id),
        nonce: Some(nonce),
        public_key: Some(public_key),
        signature: Some(signature),
        max_fee,
        sybil_attestation,
    }
}
