//! Privacy-scoped peacetime sector supply index and corridor depot milestone plaques.
//!
//! Aggregates unexpired `EscrowBeaconSlot` liquidity by `(region_id, material_kind)`
//! and derives `MicroDepot` transit milestone plaques while stripping all owner IDs,
//! account balances, prices, timestamps, online windows, and route destinations.

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::spatial_beacon::{EscrowBeaconSide, EscrowBeaconSlot};
use serde::{Deserialize, Serialize};

/// Canonical distinct transit service tiers for `MicroDepot` corridor plaques.
pub const CORRIDOR_DEPOT_MILESTONE_TIERS: [u64; 3] = [10, 25, 50];

/// Keys forbidden from appearing in serialized sector supply index or plaque JSON.
pub const SECTOR_PULSE_FORBIDDEN_KEYS: &[&str] = &[
    "maker_owner_id",
    "taker_owner_id",
    "taker_agent_id",
    "owner_id",
    "consumer_owner_id",
    "account_balance",
    "locked_escrow_balance",
    "unit_price_electricity_or_oc",
    "created_at_tick",
    "expires_at_tick",
    "online_window",
    "route_destination",
];

/// Public, privacy-stripped aggregate liquidity entry for a `(region_id, material_kind)` pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectorSupplyIndexEntryV1 {
    pub region_id: String,
    pub material_kind: String,
    pub open_demand_qty: u64,
    pub open_supply_qty: u64,
    pub active_beacon_count: u32,
    pub has_active_storm_emergency: bool,
}

/// Public, privacy-stripped milestone plaque earned by a `MicroDepot` corridor node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorridorDepotMilestonePlaqueV1 {
    pub plaque_id: String,
    pub region_or_corridor_label: String,
    pub depot_site_id: String,
    pub milestone_tier: u64,
    pub achieved_at_tick: u64,
}

/// Internal input record representing one `MicroDepot` transit service event.
///
/// `consumer_owner_id` is used strictly in memory to count distinct counterparties
/// and is never copied into `CorridorDepotMilestonePlaqueV1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorridorDepotTransitEventV1 {
    pub depot_site_id: String,
    pub region_or_corridor_label: String,
    pub consumer_owner_id: String,
    pub served_at_tick: u64,
}

/// Deterministically aggregates unexpired `EscrowBeaconSlot` records into public
/// `SectorSupplyIndexEntryV1` rows ordered by `(region_id, material_kind)`.
pub fn aggregate_sector_supply_index_v1(
    beacons: &[EscrowBeaconSlot],
    current_tick: u64,
    site_to_region: &BTreeMap<String, String>,
    active_emergency_regions: &BTreeSet<String>,
) -> Vec<SectorSupplyIndexEntryV1> {
    let mut buckets: BTreeMap<(String, String), (u64, u64, u32)> = BTreeMap::new();

    for beacon in beacons {
        if !beacon.is_active() || current_tick >= beacon.expires_at_tick {
            continue;
        }
        let region_id = site_to_region
            .get(&beacon.site_id)
            .map(String::as_str)
            .unwrap_or(beacon.location_id.as_str())
            .trim();
        let material_kind = beacon.material_kind.trim();
        if region_id.is_empty() || material_kind.is_empty() {
            continue;
        }
        let qty = beacon.remaining_qty.max(0) as u64;
        let entry = buckets
            .entry((region_id.to_string(), material_kind.to_string()))
            .or_insert((0, 0, 0));
        match beacon.side {
            EscrowBeaconSide::BuyMaterial => entry.0 = entry.0.saturating_add(qty),
            EscrowBeaconSide::SellMaterial => entry.1 = entry.1.saturating_add(qty),
        }
        entry.2 = entry.2.saturating_add(1);
    }

    buckets
        .into_iter()
        .map(
            |(
                (region_id, material_kind),
                (open_demand_qty, open_supply_qty, active_beacon_count),
            )| {
                let has_active_storm_emergency = active_emergency_regions.contains(&region_id);
                SectorSupplyIndexEntryV1 {
                    region_id,
                    material_kind,
                    open_demand_qty,
                    open_supply_qty,
                    active_beacon_count,
                    has_active_storm_emergency,
                }
            },
        )
        .collect()
}

/// Deterministically derives `CorridorDepotMilestonePlaqueV1` achievements from cumulative
/// distinct `MicroDepot` transit service counts, stripping all private counterparty fields.
pub fn derive_corridor_depot_milestone_plaques_v1(
    events: &[CorridorDepotTransitEventV1],
) -> Vec<CorridorDepotMilestonePlaqueV1> {
    let mut sorted: Vec<&CorridorDepotTransitEventV1> = events.iter().collect();
    sorted.sort_by(|a, b| {
        a.served_at_tick
            .cmp(&b.served_at_tick)
            .then_with(|| a.depot_site_id.cmp(&b.depot_site_id))
            .then_with(|| a.region_or_corridor_label.cmp(&b.region_or_corridor_label))
            .then_with(|| a.consumer_owner_id.cmp(&b.consumer_owner_id))
    });

    let mut distinct_consumers: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    let mut plaques = Vec::new();

    for ev in sorted {
        let site = ev.depot_site_id.trim();
        let label = ev.region_or_corridor_label.trim();
        let consumer = ev.consumer_owner_id.trim();
        if site.is_empty() || label.is_empty() || consumer.is_empty() {
            continue;
        }
        let seen = distinct_consumers
            .entry((site.to_string(), label.to_string()))
            .or_default();
        if !seen.insert(consumer.to_string()) {
            continue;
        }
        let count = seen.len() as u64;
        if CORRIDOR_DEPOT_MILESTONE_TIERS.contains(&count) {
            plaques.push(CorridorDepotMilestonePlaqueV1 {
                plaque_id: format!("plaque:{site}:{count}"),
                region_or_corridor_label: label.to_string(),
                depot_site_id: site.to_string(),
                milestone_tier: count,
                achieved_at_tick: ev.served_at_tick,
            });
        }
    }

    plaques
}

#[cfg(test)]
#[path = "peacetime_sector_pulse_tests.rs"]
mod tests;
