//! Pure committed-action to persistent receipt derivation helpers (`#11204`).

use std::collections::BTreeMap;
use std::path::Path;

use oasis7_client_api::{ChainTxReceipt, ChainTxReceiptEvent, TransferLifecycleStatus};

use crate::oasis7_runtime::Action;

use super::{PersistedTxReceiptEntry, is_ephemeral_placeholder_world_dir};

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ActiveFeePolicy {
    pub has_world_state: bool,
    pub tx_base_fee: u128,
    pub gas_base_fee_burn_bps: u32,
}

pub(super) fn resolve_active_fee_policy(world_dir: Option<&Path>) -> ActiveFeePolicy {
    let Some(dir) = world_dir.filter(|d| !is_ephemeral_placeholder_world_dir(d)) else {
        return ActiveFeePolicy::default();
    };
    if !dir.join("snapshot.json").is_file() {
        return ActiveFeePolicy::default();
    }
    let Ok(view) = crate::execution_persistence::load_cached_execution_world_for_preflight(dir)
    else {
        return ActiveFeePolicy::default();
    };
    let effective = oasis7_world_state::state::apply_domain_event_main_token::helpers::resolve_main_token_effective_config_for_epoch(
        view.state(),
        view.policy_epoch(),
    );
    ActiveFeePolicy {
        has_world_state: true,
        tx_base_fee: effective.effective_tx_base_fee(),
        gas_base_fee_burn_bps: effective.burn_policy.gas_base_fee_burn_bps,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Explicit committed block context keeps receipt derivation pure and auditable."
)]
pub(super) fn build_committed_receipt_entry(
    tx_hash: String,
    action_id: u64,
    action: &Action,
    auth_account: Option<&str>,
    block_height: u64,
    block_hash: &str,
    tx_index: u32,
    committed_at_unix_ms: i64,
    fee_policy: ActiveFeePolicy,
) -> Option<PersistedTxReceiptEntry> {
    match action {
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
            priority_tip,
        } => {
            let (status, fee_charged, events, error_code, error) = if valid_until_unix_ms
                .is_some_and(|until| committed_at_unix_ms > until)
            {
                (
                    TransferLifecycleStatus::Failed,
                    0,
                    vec![ChainTxReceiptEvent {
                        event_type: "tx.rejected".to_string(),
                        attributes: BTreeMap::from([("reason".to_string(), "expired".to_string())]),
                    }],
                    Some("expired".to_string()),
                    Some("transaction expired before committed block timestamp".into()),
                )
            } else {
                settle_fee_and_events(
                    fee_policy,
                    from_account_id.as_str(),
                    *priority_tip,
                    *max_fee,
                    "main_token.transfer",
                    BTreeMap::from([
                        ("from".to_string(), from_account_id.clone()),
                        ("to".to_string(), to_account_id.clone()),
                        ("amount".to_string(), amount.to_string()),
                        ("nonce".to_string(), nonce.to_string()),
                        (
                            "asset_id".to_string(),
                            asset_id.clone().unwrap_or_else(|| "main_token".to_string()),
                        ),
                    ]),
                )
            };

            Some(PersistedTxReceiptEntry {
                receipt: ChainTxReceipt {
                    tx_hash,
                    action_id,
                    tx_type: tx_type
                        .clone()
                        .unwrap_or_else(|| "asset_transfer".to_string()),
                    from_account_id: from_account_id.clone(),
                    to_account_id: Some(to_account_id.clone()),
                    amount: Some(*amount),
                    nonce: Some(*nonce),
                    status,
                    block_height: Some(block_height),
                    block_hash: Some(block_hash.to_string()),
                    tx_index: Some(tx_index),
                    fee_charged,
                    events,
                    submitted_at_unix_ms: committed_at_unix_ms,
                    updated_at_unix_ms: committed_at_unix_ms,
                    error_code,
                    error,
                },
                asset_id: asset_id.clone(),
                memo: memo.clone(),
                chain_id: chain_id.clone(),
                network_id: network_id.clone(),
                tx_version: *tx_version,
                valid_until_unix_ms: *valid_until_unix_ms,
                max_fee: *max_fee,
                priority_tip: *priority_tip,
                fee_asset_id: fee_asset_id.clone(),
                application_payload_hash: application_payload_hash.clone(),
                client_request_id: client_request_id.clone(),
            })
        }
        Action::ClaimMainTokenVesting {
            bucket_id,
            beneficiary,
            nonce,
            max_fee,
            priority_tip,
        } => {
            let (status, fee_charged, events, error_code, error) = settle_fee_and_events(
                fee_policy,
                beneficiary.as_str(),
                *priority_tip,
                *max_fee,
                "main_token.vesting_claimed",
                BTreeMap::from([
                    ("bucket_id".to_string(), bucket_id.clone()),
                    ("beneficiary".to_string(), beneficiary.clone()),
                    ("nonce".to_string(), nonce.to_string()),
                ]),
            );
            Some(simple_receipt_entry(
                tx_hash,
                action_id,
                "claim_main_token_vesting",
                beneficiary.clone(),
                None,
                None,
                Some(*nonce),
                status,
                block_height,
                block_hash,
                tx_index,
                fee_charged,
                events,
                committed_at_unix_ms,
                error_code,
                error,
            ))
        }
        Action::FundMainTokenTreasury {
            from_account_id,
            bucket,
            amount,
            nonce,
            max_fee,
            priority_tip,
            ..
        } => {
            let (status, fee_charged, events, error_code, error) = settle_fee_and_events(
                fee_policy,
                from_account_id.as_str(),
                *priority_tip,
                *max_fee,
                "main_token.treasury_funded",
                BTreeMap::from([
                    ("from".to_string(), from_account_id.clone()),
                    ("bucket".to_string(), bucket.clone()),
                    ("amount".to_string(), amount.to_string()),
                    ("nonce".to_string(), nonce.to_string()),
                ]),
            );
            Some(simple_receipt_entry(
                tx_hash,
                action_id,
                "fund_main_token_treasury",
                from_account_id.clone(),
                Some(format!("treasury:{bucket}")),
                Some(*amount),
                Some(*nonce),
                status,
                block_height,
                block_hash,
                tx_index,
                fee_charged,
                events,
                committed_at_unix_ms,
                error_code,
                error,
            ))
        }
        Action::ClaimAgent {
            owner_account_id,
            target_agent_id,
            nonce,
            max_fee,
            ..
        } => {
            let payer = owner_account_id
                .as_deref()
                .or(auth_account)
                .unwrap_or("unknown")
                .to_string();
            let (status, fee_charged, events, error_code, error) = settle_fee_and_events(
                fee_policy,
                payer.as_str(),
                None,
                *max_fee,
                "agent_claim.claimed",
                BTreeMap::from([
                    ("owner_account_id".to_string(), payer.clone()),
                    ("target_agent_id".to_string(), target_agent_id.clone()),
                ]),
            );
            Some(simple_receipt_entry(
                tx_hash,
                action_id,
                "claim_agent",
                payer,
                Some(target_agent_id.clone()),
                None,
                *nonce,
                status,
                block_height,
                block_hash,
                tx_index,
                fee_charged,
                events,
                committed_at_unix_ms,
                error_code,
                error,
            ))
        }
        Action::ReleaseAgentClaim {
            owner_account_id,
            target_agent_id,
            nonce,
            ..
        } => {
            let owner = owner_account_id
                .as_deref()
                .or(auth_account)
                .unwrap_or("unknown")
                .to_string();
            let events = vec![ChainTxReceiptEvent {
                event_type: "agent_claim.released".to_string(),
                attributes: BTreeMap::from([
                    ("owner_account_id".to_string(), owner.clone()),
                    ("target_agent_id".to_string(), target_agent_id.clone()),
                ]),
            }];
            Some(simple_receipt_entry(
                tx_hash,
                action_id,
                "release_agent_claim",
                owner,
                Some(target_agent_id.clone()),
                None,
                *nonce,
                TransferLifecycleStatus::Confirmed,
                block_height,
                block_hash,
                tx_index,
                0,
                events,
                committed_at_unix_ms,
                None,
                None,
            ))
        }
        _ => None,
    }
}

fn settle_fee_and_events(
    fee_policy: ActiveFeePolicy,
    payer_account_id: &str,
    priority_tip: Option<u128>,
    max_fee: Option<u128>,
    primary_event_type: &str,
    primary_attributes: BTreeMap<String, String>,
) -> (
    TransferLifecycleStatus,
    u128,
    Vec<ChainTxReceiptEvent>,
    Option<String>,
    Option<String>,
) {
    if !fee_policy.has_world_state {
        return (
            TransferLifecycleStatus::Confirmed,
            0,
            vec![ChainTxReceiptEvent {
                event_type: primary_event_type.to_string(),
                attributes: primary_attributes,
            }],
            None,
            None,
        );
    }

    match oasis7_world_state::quote_main_token_tx_fee(
        fee_policy.tx_base_fee,
        priority_tip,
        max_fee,
        fee_policy.gas_base_fee_burn_bps,
    ) {
        Ok(quote) => {
            let mut events = vec![ChainTxReceiptEvent {
                event_type: primary_event_type.to_string(),
                attributes: primary_attributes,
            }];
            if quote.required_fee > 0 {
                events.push(ChainTxReceiptEvent {
                    event_type: "main_token.fee_settled".to_string(),
                    attributes: BTreeMap::from([
                        ("payer".to_string(), payer_account_id.to_string()),
                        ("fee_charged".to_string(), quote.required_fee.to_string()),
                        ("base_fee".to_string(), quote.base_fee.to_string()),
                        ("priority_tip".to_string(), quote.priority_tip.to_string()),
                        ("burn_amount".to_string(), quote.burn_amount.to_string()),
                        (
                            "treasury_amount".to_string(),
                            quote.treasury_amount.to_string(),
                        ),
                    ]),
                });
            }
            (
                TransferLifecycleStatus::Confirmed,
                quote.required_fee,
                events,
                None,
                None,
            )
        }
        Err(reason) => (
            TransferLifecycleStatus::Failed,
            0,
            vec![ChainTxReceiptEvent {
                event_type: "tx.rejected".to_string(),
                attributes: BTreeMap::from([
                    ("reason".to_string(), "fee_below_required".to_string()),
                    ("detail".to_string(), reason.clone()),
                ]),
            }],
            Some("fee_below_required".to_string()),
            Some(reason),
        ),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal receipt constructor maps validated committed fields without intermediate tuple packing."
)]
fn simple_receipt_entry(
    tx_hash: String,
    action_id: u64,
    tx_type: &str,
    from_account_id: String,
    to_account_id: Option<String>,
    amount: Option<u128>,
    nonce: Option<u64>,
    status: TransferLifecycleStatus,
    block_height: u64,
    block_hash: &str,
    tx_index: u32,
    fee_charged: u128,
    events: Vec<ChainTxReceiptEvent>,
    committed_at_unix_ms: i64,
    error_code: Option<String>,
    error: Option<String>,
) -> PersistedTxReceiptEntry {
    PersistedTxReceiptEntry {
        receipt: ChainTxReceipt {
            tx_hash,
            action_id,
            tx_type: tx_type.to_string(),
            from_account_id,
            to_account_id,
            amount,
            nonce,
            status,
            block_height: Some(block_height),
            block_hash: Some(block_hash.to_string()),
            tx_index: Some(tx_index),
            fee_charged,
            events,
            submitted_at_unix_ms: committed_at_unix_ms,
            updated_at_unix_ms: committed_at_unix_ms,
            error_code,
            error,
        },
        asset_id: None,
        memo: None,
        chain_id: None,
        network_id: None,
        tx_version: None,
        valid_until_unix_ms: None,
        max_fee: None,
        priority_tip: None,
        fee_asset_id: None,
        application_payload_hash: None,
        client_request_id: None,
    }
}
