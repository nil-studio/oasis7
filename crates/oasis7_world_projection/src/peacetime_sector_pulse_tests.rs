use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::spatial_beacon::{
    EscrowBeaconSide, EscrowBeaconSlot, EscrowBeaconStatus, EscrowSettlementCurrency,
};
use oasis7_agent_api::world_action::MaterialLedgerId;

use super::*;

fn beacon(
    id: &str,
    site_id: &str,
    location_id: &str,
    maker_owner_id: &str,
    side: EscrowBeaconSide,
    material_kind: &str,
    remaining_qty: i64,
    expires_at_tick: u64,
    status: EscrowBeaconStatus,
) -> EscrowBeaconSlot {
    EscrowBeaconSlot {
        beacon_id: id.to_string(),
        site_id: site_id.to_string(),
        location_id: location_id.to_string(),
        is_micro_depot: true,
        maker_owner_id: maker_owner_id.to_string(),
        maker_material_ledger: MaterialLedgerId::site(site_id),
        side,
        material_kind: material_kind.to_string(),
        initial_qty: remaining_qty,
        remaining_qty,
        settlement_currency: EscrowSettlementCurrency::Electricity,
        unit_price_electricity_or_oc: 42,
        locked_escrow_balance: 999,
        created_at_tick: 123,
        expires_at_tick,
        revision: 1,
        status,
    }
}

fn assert_no_forbidden_keys_or_secrets(json: &serde_json::Value, secret_values: &[&str]) {
    let serialized = serde_json::to_string(json).expect("serialize json");
    for key in SECTOR_PULSE_FORBIDDEN_KEYS {
        assert!(
            !serialized.contains(&format!("\"{key}\"")),
            "forbidden key `{key}` leaked in {serialized}"
        );
    }
    for secret in secret_values {
        assert!(
            !serialized.contains(secret),
            "secret value `{secret}` leaked in {serialized}"
        );
    }
}

#[test]
fn sector_supply_index_aggregates_unexpired_beacons_and_redacts_secrets() {
    let beacons = vec![
        beacon(
            "b1",
            "site-1",
            "loc-1",
            "secret-maker-alpha",
            EscrowBeaconSide::BuyMaterial,
            "iron_ore",
            30,
            200,
            EscrowBeaconStatus::Active,
        ),
        beacon(
            "b2",
            "site-2",
            "loc-2",
            "secret-maker-beta",
            EscrowBeaconSide::SellMaterial,
            "iron_ore",
            15,
            200,
            EscrowBeaconStatus::Active,
        ),
        // Expired at current_tick == 100 -> must be excluded.
        beacon(
            "b3",
            "site-1",
            "loc-1",
            "secret-maker-gamma",
            EscrowBeaconSide::BuyMaterial,
            "iron_ore",
            500,
            100,
            EscrowBeaconStatus::Active,
        ),
        // Cancelled -> must be excluded.
        beacon(
            "b4",
            "site-1",
            "loc-1",
            "secret-maker-delta",
            EscrowBeaconSide::SellMaterial,
            "iron_ore",
            700,
            300,
            EscrowBeaconStatus::Cancelled,
        ),
    ];

    let mut site_to_region = BTreeMap::new();
    site_to_region.insert("site-1".to_string(), "region-north".to_string());
    site_to_region.insert("site-2".to_string(), "region-north".to_string());
    let mut emergency = BTreeSet::new();
    emergency.insert("region-north".to_string());

    let index = aggregate_sector_supply_index_v1(&beacons, 100, &site_to_region, &emergency);
    assert_eq!(index.len(), 1);
    assert_eq!(index[0].region_id, "region-north");
    assert_eq!(index[0].material_kind, "iron_ore");
    assert_eq!(index[0].open_demand_qty, 30);
    assert_eq!(index[0].open_supply_qty, 15);
    assert_eq!(index[0].active_beacon_count, 2);
    assert!(index[0].has_active_storm_emergency);

    let json = serde_json::to_value(&index).expect("to_value");
    assert_no_forbidden_keys_or_secrets(
        &json,
        &[
            "secret-maker-alpha",
            "secret-maker-beta",
            "secret-maker-gamma",
            "secret-maker-delta",
            "999",
            "123",
        ],
    );
}

#[test]
fn corridor_depot_plaques_track_distinct_consumers_and_redact_identities() {
    let mut events = Vec::new();
    // 25 distinct consumers, with duplicate entries that must not double-count.
    for i in 0..25u64 {
        let consumer = format!("private-owner-{i:02}");
        events.push(CorridorDepotTransitEventV1 {
            depot_site_id: "depot-7".to_string(),
            region_or_corridor_label: "rim-corridor-west".to_string(),
            consumer_owner_id: consumer.clone(),
            served_at_tick: 100 + i,
        });
        events.push(CorridorDepotTransitEventV1 {
            depot_site_id: "depot-7".to_string(),
            region_or_corridor_label: "rim-corridor-west".to_string(),
            consumer_owner_id: consumer,
            served_at_tick: 200 + i,
        });
    }

    let plaques = derive_corridor_depot_milestone_plaques_v1(&events);
    assert_eq!(CORRIDOR_DEPOT_MILESTONE_TIERS, [10, 25, 50]);
    assert_eq!(plaques.len(), 2);
    assert_eq!(plaques[0].milestone_tier, 10);
    assert_eq!(plaques[0].achieved_at_tick, 109);
    assert_eq!(plaques[0].plaque_id, "plaque:depot-7:10");
    assert_eq!(plaques[1].milestone_tier, 25);
    assert_eq!(plaques[1].achieved_at_tick, 124);
    assert_eq!(plaques[1].plaque_id, "plaque:depot-7:25");

    let json = serde_json::to_value(&plaques).expect("to_value");
    assert_no_forbidden_keys_or_secrets(
        &json,
        &["private-owner-00", "private-owner-09", "private-owner-24"],
    );
}
