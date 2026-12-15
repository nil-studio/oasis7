//! Reward fields retain their canonical order and definite mint sequence length.
use super::tick_material_replay::PatchedRows;
use crate::{
    NodeRewardMintRecord, WorldState,
    world::{
        node_points_settlement_publication::{PreparedNodePointsSettlement, RewardRows},
        power_redemption_publication::PreparedPowerRedemptionEvent,
    },
};
use serde::{
    Serialize,
    ser::{SerializeSeq, SerializeStruct},
};
struct Mints<'a>(&'a [NodeRewardMintRecord], &'a RewardRows);
impl Serialize for Mints<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let len = self
            .1
            .mints
            .values()
            .try_fold(self.0.len(), |n, rows| n.checked_add(rows.len()))
            .ok_or_else(|| serde::ser::Error::custom("reward mint length"))?;
        let mut seq = serializer.serialize_seq(Some(len))?;
        for row in self.0.iter().chain(self.1.mints.values().flatten()) {
            seq.serialize_element(row)?;
        }
        seq.end()
    }
}
pub(super) fn serialize<S: SerializeStruct>(
    output: &mut S,
    state: &WorldState,
    rewards: Option<&RewardRows>,
    node_points_settlement_overlay: Option<&PreparedNodePointsSettlement>,
    power_redemption_overlay: Option<&PreparedPowerRedemptionEvent>,
) -> Result<(), S::Error> {
    output.serialize_field("reward_asset_config", &state.reward_asset_config)?;
    if let Some(rows) = rewards {
        output.serialize_field(
            "node_asset_balances",
            &PatchedRows {
                base: &state.node_asset_balances,
                changes: &rows.nodes,
            },
        )?;
        output.serialize_field(
            "protocol_power_reserve",
            rows.reserve
                .as_ref()
                .unwrap_or(&state.protocol_power_reserve),
        )?;
        output.serialize_field(
            "reward_mint_records",
            &Mints(&state.reward_mint_records, rows),
        )?;
        output.serialize_field(
            "node_redeem_nonces",
            &PatchedRows {
                base: &state.node_redeem_nonces,
                changes: &rows.nonces,
            },
        )?;
        return output.serialize_field(
            "system_order_pool_budgets",
            &PatchedRows {
                base: &state.system_order_pool_budgets,
                changes: &rows.budgets,
            },
        );
    }
    if let Some(overlay) = node_points_settlement_overlay {
        overlay.serialize_node_balances(state, output)?;
        output.serialize_field("protocol_power_reserve", &state.protocol_power_reserve)?;
    } else if let Some(overlay) = power_redemption_overlay {
        overlay.serialize_node_balances(state, output)?;
        overlay.serialize_reserve(state, output)?;
    } else {
        output.serialize_field("node_asset_balances", &state.node_asset_balances)?;
        output.serialize_field("protocol_power_reserve", &state.protocol_power_reserve)?;
    }
    if let Some(overlay) = node_points_settlement_overlay {
        overlay.serialize_reward_mints(output)?;
    } else {
        output.serialize_field("reward_mint_records", &state.reward_mint_records)?;
    }
    if let Some(overlay) = power_redemption_overlay {
        overlay.serialize_nonces(state, output)?;
    } else {
        output.serialize_field("node_redeem_nonces", &state.node_redeem_nonces)?;
    }
    if let Some(overlay) = node_points_settlement_overlay {
        overlay.serialize_budgets(state, output)?;
    } else {
        output.serialize_field(
            "system_order_pool_budgets",
            &state.system_order_pool_budgets,
        )?;
    }
    Ok(())
}
