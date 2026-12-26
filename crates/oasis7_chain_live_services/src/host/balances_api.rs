use std::path::Path;

use crate::oasis7_runtime::World as RuntimeWorld;

use super::execution_bridge;
use super::{DEFAULT_RECENT_MINT_RECORD_LIMIT, now_unix_ms};

#[derive(Debug, serde::Serialize)]
pub struct ChainBalancesResponse {
    pub ok: bool,
    pub observed_at_unix_ms: i64,
    pub node_id: String,
    pub world_id: String,
    pub execution_world_dir: String,
    pub load_error: Option<String>,
    pub node_asset_balance: Option<crate::oasis7_runtime::NodeAssetBalance>,
    pub node_power_credit_balance: u64,
    pub node_main_token_account: Option<String>,
    #[serde(with = "oasis7_client_api::decimal_u128_wire")]
    pub node_main_token_liquid_balance: u128,
    pub reward_mint_record_count: usize,
    pub recent_reward_mint_records: Vec<crate::oasis7_runtime::NodeRewardMintRecord>,
}

pub fn build_chain_balances_payload(
    node_id: &str,
    world_id: &str,
    execution_world_dir: &Path,
) -> ChainBalancesResponse {
    match execution_bridge::load_execution_world(execution_world_dir) {
        Ok(world) => {
            build_chain_balances_payload_from_world(node_id, world_id, execution_world_dir, &world)
        }
        Err(err) => ChainBalancesResponse {
            ok: true,
            observed_at_unix_ms: now_unix_ms(),
            node_id: node_id.to_string(),
            world_id: world_id.to_string(),
            execution_world_dir: execution_world_dir.display().to_string(),
            load_error: Some(err),
            node_asset_balance: None,
            node_power_credit_balance: 0,
            node_main_token_account: None,
            node_main_token_liquid_balance: 0,
            reward_mint_record_count: 0,
            recent_reward_mint_records: Vec::new(),
        },
    }
}

pub fn build_chain_balances_payload_from_world(
    node_id: &str,
    world_id: &str,
    execution_world_dir: &Path,
    world: &RuntimeWorld,
) -> ChainBalancesResponse {
    let node_asset_balance = world.node_asset_balance(node_id).cloned();
    let node_power_credit_balance = world.node_power_credit_balance(node_id);
    let node_main_token_account = world
        .node_main_token_account(node_id)
        .map(|value| value.to_string());
    let node_main_token_liquid_balance = node_main_token_account
        .as_deref()
        .map(|account_id| into_u128(world.main_token_liquid_balance(account_id)))
        .unwrap_or(0);

    let all_records = world.reward_mint_records();
    let record_count = all_records.len();
    let keep = record_count.min(DEFAULT_RECENT_MINT_RECORD_LIMIT);
    let recent_reward_mint_records = all_records
        .iter()
        .skip(record_count.saturating_sub(keep))
        .cloned()
        .collect::<Vec<_>>();

    ChainBalancesResponse {
        ok: true,
        observed_at_unix_ms: now_unix_ms(),
        node_id: node_id.to_string(),
        world_id: world_id.to_string(),
        execution_world_dir: execution_world_dir.display().to_string(),
        load_error: None,
        node_asset_balance,
        node_power_credit_balance,
        node_main_token_account,
        node_main_token_liquid_balance,
        reward_mint_record_count: record_count,
        recent_reward_mint_records,
    }
}

fn into_u128<T: Into<u128>>(value: T) -> u128 {
    value.into()
}
