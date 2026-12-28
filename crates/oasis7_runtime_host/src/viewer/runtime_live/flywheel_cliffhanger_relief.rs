use oasis7_agent_api::standing_policy::StandingPolicyV1;
use oasis7_world_gameplay_projection::cliffhanger_and_relief_echo::{
    AsyncReliefEchoInputV1, AsyncReliefKindV1, AsyncReliefSettlementRecordV1,
    NextDispatchCliffhangerInputV1, derive_async_relief_echoes, derive_next_dispatch_cliffhanger,
    serialize_async_relief_echo_sanitized,
};
use oasis7_world_state::WorldState;
use std::collections::{BTreeMap, BTreeSet};

#[allow(clippy::too_many_arguments)]
pub(super) fn build_cliffhanger_and_relief(
    runtime_state: &WorldState,
    evaluated_at_world_revision: u64,
    authoritative_live_owner_id: Option<Option<&str>>,
    caller_owner_id: Option<&str>,
    controlled_agent_id: Option<&str>,
    standing_policies: &[StandingPolicyV1],
    own: bool,
) -> (Option<serde_json::Value>, Vec<serde_json::Value>) {
    if !own {
        return (None, Vec::new());
    }
    (
        build_next_dispatch_cliffhanger(
            runtime_state,
            evaluated_at_world_revision,
            authoritative_live_owner_id,
            caller_owner_id,
            controlled_agent_id,
            standing_policies,
            own,
        ),
        build_async_relief_echoes(runtime_state, caller_owner_id, controlled_agent_id),
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_next_dispatch_cliffhanger(
    runtime_state: &WorldState,
    evaluated_at_world_revision: u64,
    authoritative_live_owner_id: Option<Option<&str>>,
    caller_owner_id: Option<&str>,
    controlled_agent_id: Option<&str>,
    standing_policies: &[StandingPolicyV1],
    own: bool,
) -> Option<serde_json::Value> {
    if !own {
        return None;
    }
    let view = derive_next_dispatch_cliffhanger(&NextDispatchCliffhangerInputV1 {
        state: runtime_state,
        evaluated_at_world_revision,
        current_tick: runtime_state.time,
        authoritative_live_owner_id,
        caller_owner_id,
        controlled_agent_id,
        standing_policies,
        configured_mining_milestones: &[],
    })?;
    serde_json::to_value(view).ok()
}

pub(super) fn build_async_relief_echoes(
    runtime_state: &WorldState,
    player_id: Option<&str>,
    agent_id: Option<&str>,
) -> Vec<serde_json::Value> {
    let Some(owner) = player_id.map(str::trim).filter(|id| !id.is_empty()) else {
        return Vec::new();
    };
    let Ok(registry) = runtime_state.spatial_beacon_registry() else {
        return Vec::new();
    };
    let mut seen_ids = BTreeSet::new();
    let mut settlements = Vec::new();
    let mut parties = vec![owner];
    if let Some(aid) = agent_id
        .map(str::trim)
        .filter(|id| !id.is_empty() && *id != owner)
    {
        parties.push(aid);
    }
    for party in parties {
        for receipt in runtime_state.site_beacon_fulfilled_receipts_for_party(party) {
            if receipt.maker_owner_id != owner || !seen_ids.insert(receipt.receipt_id.clone()) {
                continue;
            }
            let relief_kind = if registry
                .site_environments
                .get(&receipt.site_id)
                .is_some_and(|env| env.is_micro_depot)
            {
                AsyncReliefKindV1::MicroDepotResupplyServed
            } else {
                AsyncReliefKindV1::EscrowBeaconFulfilled
            };
            settlements.push(AsyncReliefSettlementRecordV1::from_site_beacon_fulfilled(
                &receipt,
                relief_kind,
            ));
        }
    }
    if settlements.is_empty() {
        return Vec::new();
    }
    let spatial_crises: Vec<_> = registry.spatial_crises_v2.values().cloned().collect();
    let mut site_anchor_labels = BTreeMap::new();
    for (site_id, env) in &registry.site_environments {
        let label = oasis7_agent_api::spatial_beacon::SpatialCrisisAnchor::Chunk(env.chunk_coord)
            .canonical_label();
        site_anchor_labels.insert(site_id.clone(), label.clone());
        let loc = env.location_id.trim();
        if !loc.is_empty() {
            site_anchor_labels.insert(loc.to_string(), label);
        }
    }
    derive_async_relief_echoes(&AsyncReliefEchoInputV1 {
        provider_owner_id: owner,
        settlements: &settlements,
        spatial_crises: &spatial_crises,
        site_anchor_labels: &site_anchor_labels,
    })
    .into_iter()
    .filter_map(|echo| serialize_async_relief_echo_sanitized(&echo).ok())
    .collect()
}
