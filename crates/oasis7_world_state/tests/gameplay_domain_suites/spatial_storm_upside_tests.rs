use oasis7_agent_api::spatial_beacon::{
    EscrowBeaconSlot, SpatialCrisisAnchor, SpatialCrisisStatusV2,
};
use oasis7_agent_api::world_geometry::ChunkCoord;
use std::collections::BTreeMap;

use oasis7_agent_api::spatial_beacon::{
    EscrowBeaconSide, EscrowBeaconStatus, EscrowSettlementCurrency,
};
use oasis7_agent_api::world_action::MaterialLedgerId;

use oasis7_world_state::spatial_storm_upside::*;

fn sample_mode() -> SpatialStormDirectorModeV1 {
    SpatialStormDirectorModeV1::SeededPeriodicV1 {
        epoch_period_ticks: 100,
        lead_ticks: 10,
        active_duration_ticks: 20,
        outcrop_ttl_ticks: 15,
    }
}

fn sample_chunk() -> ChunkCoord {
    ChunkCoord { x: 2, y: -1, z: 0 }
}

fn sample_beacon(locked_escrow_balance: i64) -> EscrowBeaconSlot {
    EscrowBeaconSlot {
        beacon_id: "beacon-1".to_string(),
        site_id: "site-a".to_string(),
        location_id: "loc-a".to_string(),
        is_micro_depot: false,
        maker_owner_id: "owner-1".to_string(),
        maker_material_ledger: MaterialLedgerId::site("site-a"),
        side: EscrowBeaconSide::BuyMaterial,
        material_kind: "iron_ore".to_string(),
        initial_qty: 10,
        remaining_qty: 10,
        settlement_currency: EscrowSettlementCurrency::Electricity,
        unit_price_electricity_or_oc: 5,
        locked_escrow_balance,
        created_at_tick: 0,
        expires_at_tick: 500,
        revision: 1,
        status: EscrowBeaconStatus::Active,
    }
}

#[test]
fn legacy_disabled_returns_none_for_zero_replay_drift() {
    let mode = SpatialStormDirectorModeV1::LegacyDisabled;
    assert_eq!(SpatialStormDirectorModeV1::default(), mode);
    assert!(
        derive_periodic_chunk_crisis_candidate_v1(b"seed-1", sample_chunk(), 0, 1, &mode).is_none()
    );
    assert!(
        derive_periodic_chunk_crisis_candidate_v1(b"seed-1", sample_chunk(), 42, 7, &mode)
            .is_none()
    );
}

#[test]
fn seeded_periodic_derivation_is_deterministic_and_bounded() {
    let mode = sample_mode();
    let a = derive_periodic_chunk_crisis_candidate_v1(b"world-seed", sample_chunk(), 1, 1, &mode)
        .expect("crisis candidate");
    let b = derive_periodic_chunk_crisis_candidate_v1(b"world-seed", sample_chunk(), 1, 1, &mode)
        .expect("crisis candidate");
    assert_eq!(a, b);
    assert_eq!(a.anchor, SpatialCrisisAnchor::Chunk(sample_chunk()));
    assert!(a.forecast_tick >= 100);
    assert_eq!(a.active_from_tick, a.forecast_tick + 10);
    assert_eq!(a.active_until_tick, a.active_from_tick + 20);
    assert!(a.modifier.power_attenuation_bps <= 10_000);
}

#[test]
fn anti_oracle_masks_pending_forecast_and_gates_forecast_by_sensor() {
    let mode = sample_mode();
    let crisis =
        derive_periodic_chunk_crisis_candidate_v1(b"world-seed", sample_chunk(), 2, 1, &mode)
            .expect("crisis candidate");

    // Strictly before forecast_tick: hidden even with sensor pack.
    let before = crisis.forecast_tick - 1;
    assert!(filter_spatial_crisis_for_observer_v1(&crisis, before, true).is_none());
    assert!(filter_spatial_crisis_for_observer_v1(&crisis, before, false).is_none());

    // During forecast window: gated by colocated / sensor pack in range.
    assert!(filter_spatial_crisis_for_observer_v1(&crisis, crisis.forecast_tick, false).is_none());
    let forecast_view = filter_spatial_crisis_for_observer_v1(&crisis, crisis.forecast_tick, true)
        .expect("visible with sensor pack");
    assert_eq!(forecast_view.status, SpatialCrisisStatusV2::Forecast);

    // During active window: visible to affected chunk observers.
    let active_view =
        filter_spatial_crisis_for_observer_v1(&crisis, crisis.active_from_tick, false)
            .expect("visible during active window");
    assert_eq!(active_view.status, SpatialCrisisStatusV2::Active);

    // Once expired: no longer visible.
    assert!(
        filter_spatial_crisis_for_observer_v1(&crisis, crisis.active_until_tick, true).is_none()
    );
}

#[test]
fn post_storm_outcrop_is_idempotent_expiring_and_single_claim() {
    let mode = sample_mode();
    let mut crisis =
        derive_periodic_chunk_crisis_candidate_v1(b"world-seed", sample_chunk(), 3, 1, &mode)
            .expect("crisis candidate");
    crisis.status = SpatialCrisisStatusV2::Resolved;

    let resolved_at = crisis.active_until_tick;
    let slot = derive_post_storm_outcrop_v1(b"world-seed", &crisis, "site-a", resolved_at, 15)
        .expect("outcrop slot");
    let dup = derive_post_storm_outcrop_v1(b"world-seed", &crisis, "site-a", resolved_at, 15)
        .expect("duplicate outcrop slot");
    assert_eq!(slot, dup);

    let mut slots = BTreeMap::new();
    assert!(register_post_storm_outcrop_idempotent_v1(
        &mut slots,
        slot.clone()
    ));
    assert!(!register_post_storm_outcrop_idempotent_v1(&mut slots, dup));
    assert_eq!(slots.len(), 1);

    // Claiming before availability fails.
    let mut pending = slot.clone();
    assert!(claim_post_storm_outcrop_v1(&mut pending, resolved_at - 1).is_err());

    // Claiming at or after expiry fails.
    let mut expired = slot.clone();
    assert!(claim_post_storm_outcrop_v1(&mut expired, resolved_at + 15).is_err());

    // Claiming inside window succeeds exactly once.
    let mut active = slot;
    let claimed_qty = claim_post_storm_outcrop_v1(&mut active, resolved_at + 5).expect("claim ok");
    assert_eq!(claimed_qty, active.bonus_qty);
    assert!(active.claimed);
    assert!(claim_post_storm_outcrop_v1(&mut active, resolved_at + 6).is_err());
}

#[test]
fn beacon_emergency_relief_window_boundaries_and_escrow_preserved() {
    let mode = sample_mode();
    let crisis =
        derive_periodic_chunk_crisis_candidate_v1(b"world-seed", sample_chunk(), 4, 1, &mode)
            .expect("crisis candidate");
    let beacon = sample_beacon(50);

    // Before active window: false.
    let before =
        check_beacon_emergency_relief_window_v1(&beacon, crisis.active_from_tick - 1, &crisis);
    assert!(!before.in_emergency_window);
    assert_eq!(before.locked_escrow_balance_unchanged, 50);

    // Start of active window (inclusive): true.
    let start = check_beacon_emergency_relief_window_v1(&beacon, crisis.active_from_tick, &crisis);
    assert!(start.in_emergency_window);
    assert_eq!(start.locked_escrow_balance_unchanged, 50);

    // Last tick inside active window: true.
    let last =
        check_beacon_emergency_relief_window_v1(&beacon, crisis.active_until_tick - 1, &crisis);
    assert!(last.in_emergency_window);
    assert_eq!(last.locked_escrow_balance_unchanged, 50);

    // At active_until_tick (exclusive): false, automatic exit back to normal market.
    let after = check_beacon_emergency_relief_window_v1(&beacon, crisis.active_until_tick, &crisis);
    assert!(!after.in_emergency_window);
    assert_eq!(after.locked_escrow_balance_unchanged, 50);
    assert_eq!(beacon.locked_escrow_balance, 50);
}
