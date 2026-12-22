use std::collections::BTreeSet;

use oasis7_agent_api::conflict_logistics::*;
use oasis7_agent_api::spatial_beacon::*;
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_agent_api::world_geometry::{CHUNK_SIZE_X_CM, ChunkCoord};

use super::*;
use crate::events::{DomainEvent, MaterialTransitPriority};
use crate::main_token::MainTokenAccountBalance;
use crate::state::{
    AgentLocationAuthorityV1, FactorySiteAuthorityV1, LocationAnchorV1, LogisticsRouteV1,
    WorldState,
};
use crate::types::{ActionId, MaterialLedgerId, WorldTime};

fn seed_location_and_site(
    state: &mut WorldState,
    location_id: &str,
    site_id: &str,
    owner_agent_id: &str,
    chunk: ChunkCoord,
    material: FragmentMaterialKind,
) {
    state.location_anchors.insert(
        location_id.to_string(),
        LocationAnchorV1 {
            location_id: location_id.to_string(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        },
    );
    state.factory_site_authorities.insert(
        site_id.to_string(),
        FactorySiteAuthorityV1 {
            site_id: site_id.to_string(),
            location_id: location_id.to_string(),
            owner_agent_id: owner_agent_id.to_string(),
            authorized_agent_ids: Vec::new(),
            active: true,
            chunk_ready: true,
            authority_revision: 1,
            registered_at: 0,
        },
    );
    state
        .bind_site_fragment_environment(SiteFragmentEnvironmentBindingV1 {
            site_id: site_id.to_string(),
            location_id: location_id.to_string(),
            fragment_id: Some(format!("frag-{site_id}")),
            material,
            chunk_coord: chunk,
            is_micro_depot: site_id.contains("depot"),
            manifest_version: FRAGMENT_MATERIAL_TABLE_MANIFEST_VERSION,
        })
        .expect("bind site environment");
}

fn seed_agent_at_location(
    state: &mut WorldState,
    agent_id: &str,
    location_id: &str,
    chunk: ChunkCoord,
    electricity: i64,
) {
    let pos = GeoPos {
        x_cm: i64::from(chunk.x) * CHUNK_SIZE_X_CM + 10_000,
        y_cm: i64::from(chunk.y) * CHUNK_SIZE_X_CM + 10_000,
        z_cm: 0,
    };
    state
        .apply_domain_event(
            &DomainEvent::AgentRegistered {
                registration_contract_version: 0,
                agent_id: agent_id.to_string(),
                pos,
            },
            0,
        )
        .expect("register agent");
    state
        .agents
        .get_mut(agent_id)
        .expect("agent exists")
        .state
        .resources
        .set(ResourceKind::Electricity, electricity)
        .expect("seed electricity");
    state.agent_location_authorities.insert(
        agent_id.to_string(),
        AgentLocationAuthorityV1 {
            agent_id: agent_id.to_string(),
            location_id: location_id.to_string(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        },
    );
}

#[expect(clippy::too_many_arguments, reason = "Compact test fixture helper.")]
fn try_post(
    state: &mut WorldState,
    action_id: ActionId,
    req_id: &str,
    maker: &str,
    beacon_id: &str,
    site_id: &str,
    side: EscrowBeaconSide,
    kind: &str,
    qty: i64,
    currency: EscrowSettlementCurrency,
    price: i64,
    expires_at: WorldTime,
    now: WorldTime,
) -> Result<SiteBeaconPostedReceiptV1, crate::error::WorldError> {
    state
        .execute_post_site_beacon(
            action_id,
            req_id,
            maker,
            beacon_id,
            site_id,
            &MaterialLedgerId::site(site_id),
            side,
            kind,
            qty,
            currency,
            price,
            expires_at,
            now,
        )
        .map(|(r, _, _)| r)
}

#[expect(clippy::too_many_arguments, reason = "Compact test fixture helper.")]
fn try_fulfill(
    state: &mut WorldState,
    action_id: ActionId,
    req_id: &str,
    taker: &str,
    site_id: &str,
    beacon_id: &str,
    expected_rev: u64,
    fill_qty: i64,
    now: WorldTime,
) -> Result<SiteBeaconFulfilledReceiptV1, crate::error::WorldError> {
    state
        .execute_fulfill_site_beacon(
            action_id,
            req_id,
            taker,
            site_id,
            beacon_id,
            &MaterialLedgerId::agent(taker),
            expected_rev,
            fill_qty,
            now,
        )
        .map(|(r, _, _)| r)
}

#[test]
fn fragment_material_yield_and_radiation_decay_table_is_deterministic_across_five_kinds() {
    let total_weight: u32 = FragmentMaterialKind::ALL
        .into_iter()
        .map(FragmentMaterialKind::default_sampling_weight_pct)
        .sum();
    assert_eq!(total_weight, 100);
    let metal = fragment_material_industrial_profile(FragmentMaterialKind::Metal);
    let silicate = fragment_material_industrial_profile(FragmentMaterialKind::Silicate);
    let ice = fragment_material_industrial_profile(FragmentMaterialKind::Ice);
    let carbon = fragment_material_industrial_profile(FragmentMaterialKind::Carbon);
    let composite = fragment_material_industrial_profile(FragmentMaterialKind::Composite);
    assert!(metal.ambient_decay_multiplier_m > 1);
    assert_eq!(silicate.ambient_decay_multiplier_m, 1);
    assert_eq!(metal.base_periodic_decay_ppm, 3_000);
    assert_eq!(silicate.base_periodic_decay_ppm, 1_000);
    for other in [&silicate, &ice, &carbon, &composite] {
        assert!(metal.ore_yield_bps_by_kind["iron_ore"] > other.ore_yield_bps_by_kind["iron_ore"]);
        assert!(
            metal.ore_yield_bps_by_kind["copper_ore"] > other.ore_yield_bps_by_kind["copper_ore"]
        );
    }
    assert!(
        ice.ore_yield_bps_by_kind["water_ice_fuel"] > metal.ore_yield_bps_by_kind["water_ice_fuel"]
    );
    assert!(
        carbon.ore_yield_bps_by_kind["carbon_fuel"] > silicate.ore_yield_bps_by_kind["carbon_fuel"]
    );
    assert!(
        carbon.ore_yield_bps_by_kind["resin_precursor"]
            > silicate.ore_yield_bps_by_kind["resin_precursor"]
    );
    assert!(
        composite.ore_yield_bps_by_kind["resin_precursor"]
            > silicate.ore_yield_bps_by_kind["resin_precursor"]
    );
    assert_eq!(scale_mining_yield_amount(10, 15_000), 15);
    assert_eq!(scale_mining_yield_amount(10, 7_000), 7);
}

#[test]
fn crisis_instance_v2_enforces_lead_ticks_zero_forecast_loss_and_sensor_pack_visibility() {
    let mut state = WorldState {
        time: 10,
        ..Default::default()
    };
    let (c_near, c_far) = (
        ChunkCoord { x: 2, y: 2, z: 0 },
        ChunkCoord { x: 18, y: 18, z: 0 },
    );
    for (loc, site, ag, c, mat) in [
        (
            "loc-near",
            "site-near",
            "agent-near",
            c_near,
            FragmentMaterialKind::Metal,
        ),
        (
            "loc-far",
            "site-far",
            "agent-far",
            c_far,
            FragmentMaterialKind::Silicate,
        ),
    ] {
        seed_location_and_site(&mut state, loc, site, ag, c, mat);
        seed_agent_at_location(&mut state, ag, loc, c, 40);
    }
    state
        .material_ledgers
        .entry(MaterialLedgerId::agent("agent-far"))
        .or_default()
        .insert("sensor_pack".to_string(), 5);
    let modifier = CrisisRuleModifier {
        route_loss_multiplier_bps: 20_000,
        route_loss_surcharge_bps_per_km: 150,
        power_attenuation_bps: 4_000,
        ambient_wear_multiplier_bps: 20_000,
    };
    assert_beacon_conflict_state_err(
        &CrisisInstanceV2::new_checked(
            "c-bad",
            "radiation_storm",
            3,
            SpatialCrisisAnchor::Chunk(c_near),
            10,
            4,
            13,
            20,
            modifier,
            10,
        ),
        "CrisisInstanceV2::new_checked( \"c-bad\", \"radiation_storm\", 3, Spa...",
    );
    let crisis = CrisisInstanceV2::new_checked(
        "crisis-storm-1",
        "radiation_storm",
        3,
        SpatialCrisisAnchor::Chunk(c_near),
        10,
        4,
        14,
        20,
        modifier,
        10,
    )
    .expect("valid crisis");
    state
        .register_spatial_crisis_v2(crisis, 10)
        .expect("register crisis");
    for t in 10..14 {
        assert_eq!(
            state.effective_transit_loss_bps_with_spatial_crises(300, 5, &[], &[c_near], t),
            300
        );
        assert_eq!(
            state.effective_power_output_with_spatial_crises("site-near", 20, t),
            20
        );
        assert_eq!(state.site_periodic_ambient_decay_ppm("site-near", t), 3_000);
    }
    let near_views = state.project_visible_spatial_crises_for_agent("agent-near", 11, 1);
    assert_eq!(near_views.len(), 1);
    assert_eq!(near_views[0].remaining_lead_ticks, 3);
    assert!(!near_views[0].current_tick_inflicts_loss);
    assert_eq!(
        near_views[0].visibility_source,
        CrisisForecastVisibilitySource::BaseObservationRadius
    );
    assert!(
        state
            .project_visible_spatial_crises_for_agent("agent-far", 11, 1)
            .is_empty()
    );
    state
        .register_mounted_sensor_pack("sensor-slot-1", "agent-far", Some("site-far".into()), 11)
        .expect("mount sensor pack");
    let far_views = state.project_visible_spatial_crises_for_agent("agent-far", 11, 1);
    assert_eq!(far_views.len(), 1);
    assert_eq!(
        far_views[0].visibility_source,
        CrisisForecastVisibilitySource::MountedSensorPack
    );
    assert_eq!(
        state.effective_transit_loss_bps_with_spatial_crises(300, 5, &[], &[c_near], 15),
        300 * 2 + 5 * 150
    );
    assert_eq!(
        state.effective_power_output_with_spatial_crises("site-near", 20, 15),
        12
    );
    assert_eq!(
        state.site_periodic_ambient_decay_ppm("site-near", 15),
        6_000
    );
    assert_eq!(
        state.effective_power_output_with_spatial_crises("site-near", 20, 20),
        20
    );
}

#[test]
fn escrow_beacon_prevents_double_spend_enforces_colocation_cas_single_fill_and_releases_cleanly() {
    let mut state = WorldState {
        time: 5,
        ..Default::default()
    };
    let (chunk_a, chunk_b) = (
        ChunkCoord { x: 1, y: 1, z: 0 },
        ChunkCoord { x: 8, y: 8, z: 0 },
    );
    seed_location_and_site(
        &mut state,
        "loc-depot",
        "site-micro-depot-1",
        "maker",
        chunk_a,
        FragmentMaterialKind::Silicate,
    );
    seed_location_and_site(
        &mut state,
        "loc-remote",
        "site-remote",
        "remote-taker",
        chunk_b,
        FragmentMaterialKind::Silicate,
    );
    for (ag, loc, c, el) in [
        ("maker", "loc-depot", chunk_a, 50),
        ("taker-1", "loc-depot", chunk_a, 100),
        ("taker-2", "loc-depot", chunk_a, 100),
        ("remote-taker", "loc-remote", chunk_b, 100),
    ] {
        seed_agent_at_location(&mut state, ag, loc, c, el);
    }
    let maker_site_ledger = MaterialLedgerId::site("site-micro-depot-1");
    state
        .material_ledgers
        .entry(maker_site_ledger.clone())
        .or_default()
        .insert("hardware_part".to_string(), 10);
    let cmd = SiteBeaconCommandV1::PostSiteBeacon {
        request_id: "req-post-1".into(),
        beacon_id: "beacon-1".into(),
        site_id: "site-micro-depot-1".into(),
        maker_material_ledger: maker_site_ledger.clone(),
        side: EscrowBeaconSide::SellMaterial,
        material_kind: "hardware_part".into(),
        qty: 6,
        settlement_currency: EscrowSettlementCurrency::Electricity,
        unit_price_electricity_or_oc: 5,
        expires_at_tick: 25,
    };
    let encoded_action = encode_site_beacon_body_action("maker", &cmd);
    let (decoded_actor, decoded_cmd) =
        decode_site_beacon_body_action(&encoded_action).expect("decode body action");
    assert_eq!(decoded_actor, "maker");
    assert_eq!(decoded_cmd.expect("valid payload"), cmd);
    let (SiteBeaconExecutionOutcomeV1::Posted(posted), _, _) = state
        .execute_site_beacon_command(101, "maker", &cmd, 5)
        .expect("post sell beacon")
    else {
        panic!("expected posted outcome");
    };
    assert_eq!(posted.locked_escrow_balance, 6);
    assert_eq!(posted.revision, 1);
    let (SiteBeaconExecutionOutcomeV1::Posted(replayed_post), replay_events, _) = state
        .execute_site_beacon_command(102, "maker", &cmd, 5)
        .expect("idempotent post replay")
    else {
        panic!("expected posted replay");
    };
    assert_eq!(replayed_post, posted);
    assert!(replay_events.is_empty());
    assert_eq!(
        ledger_material_balance(&state, &maker_site_ledger, "hardware_part"),
        4
    );
    assert_beacon_conflict_state_err(
        &state.apply_domain_event(
            &DomainEvent::MaterialTransferred {
                transfer_id: Some(999),
                requester_agent_id: "maker".into(),
                from_ledger: maker_site_ledger.clone(),
                to_ledger: MaterialLedgerId::agent("maker"),
                kind: "hardware_part".into(),
                amount: 5,
                distance_km: 0,
                priority: MaterialTransitPriority::Standard,
                route_id: None,
            },
            5,
        ),
        "state .apply_domain_event( &DomainEvent::MaterialTransferred { transf...",
    );
    assert_beacon_conflict_state_err(
        &try_fulfill(
            &mut state,
            103,
            "req-fill-remote",
            "remote-taker",
            "site-micro-depot-1",
            "beacon-1",
            1,
            4,
            6,
        ),
        "try_fulfill( &mut state, 103, \"req-fill-remote\", \"remote-taker\", ...",
    );
    let fill1 = try_fulfill(
        &mut state,
        104,
        "req-fill-1",
        "taker-1",
        "site-micro-depot-1",
        "beacon-1",
        1,
        4,
        6,
    )
    .expect("taker-1 CAS fill succeeds");
    assert_eq!(fill1.new_revision, 2);
    assert_eq!(fill1.remaining_qty_after, 2);
    assert_eq!(fill1.total_payment_settled, 20);
    assert!(!fill1.conflict_exposure_enrolled);
    let (fill1_replay, replay_events, _) = state
        .execute_fulfill_site_beacon(
            104,
            "req-fill-1",
            "taker-1",
            "site-micro-depot-1",
            "beacon-1",
            &MaterialLedgerId::agent("taker-1"),
            1,
            4,
            6,
        )
        .expect("exact fulfill replay returns cached receipt");
    assert_eq!(fill1_replay, fill1);
    assert!(replay_events.is_empty());
    assert_beacon_conflict_state_err(
        &state.execute_fulfill_site_beacon(
            104,
            "req-fill-1",
            "taker-1",
            "site-micro-depot-1",
            "beacon-1",
            &maker_site_ledger,
            1,
            4,
            6,
        ),
        "state .execute_fulfill_site_beacon( 104, \"req-fill-1\", \"taker-1\",...",
    );
    assert_beacon_conflict_state_err(
        &try_fulfill(
            &mut state,
            105,
            "req-fill-stale",
            "taker-2",
            "site-micro-depot-1",
            "beacon-1",
            1,
            2,
            6,
        ),
        "try_fulfill( &mut state, 105, \"req-fill-stale\", \"taker-2\", \"site...",
    );
    assert_eq!(
        state
            .site_beacon_fulfilled_receipts_for_party("maker")
            .len(),
        1
    );
    assert_eq!(
        state
            .site_beacon_fulfilled_receipts_for_party("taker-1")
            .len(),
        1
    );
    assert_eq!(
        state
            .project_readable_site_beacons_for_agent("taker-2", 6, 1)
            .len(),
        1
    );
    let (released, _, _) = state
        .execute_cancel_site_beacon(
            106,
            "req-cancel-1",
            "maker",
            "site-micro-depot-1",
            "beacon-1",
            2,
            7,
        )
        .expect("cancel remaining beacon");
    assert_eq!(released.released_escrow_balance, 2);
    assert_eq!(released.terminal_status, EscrowBeaconStatus::Cancelled);
    assert_eq!(
        ledger_material_balance(&state, &maker_site_ledger, "hardware_part")
            + ledger_material_balance(&state, &MaterialLedgerId::agent("taker-1"), "hardware_part"),
        10
    );
    assert_eq!(
        state.agents["maker"]
            .state
            .resources
            .get(ResourceKind::Electricity),
        70
    );
    assert_eq!(
        state.agents["taker-1"]
            .state
            .resources
            .get(ResourceKind::Electricity),
        80
    );
}

#[test]
fn escrow_beacon_enforces_four_slot_cap_buy_side_oc_conservation_and_expiry_release() {
    let mut state = WorldState {
        time: 2,
        ..Default::default()
    };
    let chunk = ChunkCoord { x: 0, y: 0, z: 0 };
    seed_location_and_site(
        &mut state,
        "loc-hub",
        "site-hub",
        "maker",
        chunk,
        FragmentMaterialKind::Composite,
    );
    seed_agent_at_location(&mut state, "maker", "loc-hub", chunk, 200);
    seed_agent_at_location(&mut state, "seller", "loc-hub", chunk, 20);
    state.main_token_balances.insert(
        "maker".to_string(),
        MainTokenAccountBalance {
            account_id: "maker".to_string(),
            liquid_balance: 500,
            ..Default::default()
        },
    );
    state
        .material_ledgers
        .entry(MaterialLedgerId::agent("seller"))
        .or_default()
        .insert("alloy_plate".to_string(), 10);
    try_post(
        &mut state,
        201,
        "req-buy-oc",
        "maker",
        "b-oc",
        "site-hub",
        EscrowBeaconSide::BuyMaterial,
        "alloy_plate",
        5,
        EscrowSettlementCurrency::MainTokenOc,
        20,
        10,
        2,
    )
    .expect("post buy OC beacon");
    assert_eq!(state.main_token_balances["maker"].liquid_balance, 400);
    for idx in 1..=3 {
        try_post(
            &mut state,
            201 + idx,
            &format!("req-b-{idx}"),
            "maker",
            &format!("b-e-{idx}"),
            "site-hub",
            EscrowBeaconSide::BuyMaterial,
            "iron_ingot",
            2,
            EscrowSettlementCurrency::Electricity,
            10,
            8,
            2,
        )
        .expect("post buy electricity beacon");
    }
    assert_beacon_conflict_state_err(
        &try_post(
            &mut state,
            210,
            "req-b-5",
            "maker",
            "b-e-5",
            "site-hub",
            EscrowBeaconSide::BuyMaterial,
            "iron_ingot",
            1,
            EscrowSettlementCurrency::Electricity,
            5,
            15,
            2,
        ),
        "try_post( &mut state, 210, \"req-b-5\", \"maker\", \"b-e-5\", \"site-...",
    );
    let filled = try_fulfill(
        &mut state,
        211,
        "req-fill-oc",
        "seller",
        "site-hub",
        "b-oc",
        1,
        3,
        4,
    )
    .expect("fulfill buy OC beacon");
    assert_eq!(filled.total_payment_settled, 60);
    assert_eq!(filled.locked_escrow_balance_after, 40);
    assert_eq!(state.main_token_balances["seller"].liquid_balance, 60);
    assert_eq!(
        ledger_material_balance(&state, &MaterialLedgerId::site("site-hub"), "alloy_plate"),
        3
    );
    state.time = 10;
    assert_beacon_conflict_state_err(
        &try_fulfill(
            &mut state, 212, "req-exp", "seller", "site-hub", "b-oc", 2, 2, 10,
        ),
        "try_fulfill( &mut state, 212, \"req-exp\", \"seller\", \"site-hub\", ...",
    );
    let (expired_receipts, _, _) = state
        .expire_due_site_beacons(300, 10)
        .expect("expire due beacons");
    assert_eq!(expired_receipts.len(), 4);
    try_post(
        &mut state,
        310,
        "req-rb-1",
        "maker",
        "b-rb-1",
        "site-hub",
        EscrowBeaconSide::BuyMaterial,
        "iron_ingot",
        1,
        EscrowSettlementCurrency::Electricity,
        10,
        12,
        10,
    )
    .expect("rb1");
    try_post(
        &mut state,
        311,
        "req-rb-2",
        "maker",
        "b-rb-2",
        "site-hub",
        EscrowBeaconSide::BuyMaterial,
        "iron_ingot",
        1,
        EscrowSettlementCurrency::Electricity,
        10,
        12,
        10,
    )
    .expect("rb2");
    state
        .agents
        .get_mut("maker")
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, i64::MAX - 5)
        .unwrap();
    let before_rb = state.clone();
    assert_beacon_conflict_state_err(
        &state.expire_due_site_beacons(320, 12),
        "state.expire_due_site_beacons(320, 12)",
    );
    assert_eq!(state, before_rb);
    state
        .agents
        .get_mut("maker")
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 180)
        .unwrap();
    state
        .expire_due_site_beacons(321, 12)
        .expect("atomic batch succeeds once overflow cleared");
    assert_eq!(state.main_token_balances["maker"].liquid_balance, 440);
    assert_eq!(
        state.agents["maker"]
            .state
            .resources
            .get(ResourceKind::Electricity),
        200
    );
}

#[test]
fn conflict_checkpoint_pool_enforces_war_defer_default_physical_sustainment_contractor_isolation_and_128kib_budget()
 {
    let mut state = WorldState {
        time: 20,
        ..Default::default()
    };
    assert_eq!(
        state.active_conflict_settlement_profile(),
        ConflictSettlementProfileV1::LegacyCoreDefer
    );
    let participants: BTreeSet<String> = ["atk-1", "atk-2", "def-1", "def-2"]
        .into_iter()
        .map(str::to_string)
        .collect();
    assert_beacon_conflict_state_err(
        &state.open_governed_conflict_instance(
            "conflict-1",
            "branch-main",
            "alliance.red",
            "alliance.blue",
            4,
            2,
            participants.clone(),
            &["cp-alpha".to_string()],
            20,
        ),
        "state .open_governed_conflict_instance( \"conflict-1\", \"branch-main...",
    );
    state
        .set_versioned_conflict_settlement_profile(
            ConflictSettlementProfileV1::CheckpointLogisticsV1,
        )
        .expect("enable versioned conflict profile");
    let max_participants: BTreeSet<String> =
        (0..16).map(|i| format!("participant-{i:02}")).collect();
    let max_checkpoints: Vec<String> = (0..16).map(|i| format!("checkpoint-{i:02}")).collect();
    let (max_instance, _) = state
        .open_governed_conflict_instance(
            "conflict-budget-max",
            "branch-main",
            "alliance.red",
            "alliance.blue",
            5,
            2,
            max_participants,
            &max_checkpoints,
            20,
        )
        .expect("open 16-checkpoint conflict instance");
    let (pool_bytes, instance_bytes) = max_instance
        .validate_byte_budgets()
        .expect("validate budgets");
    assert!(pool_bytes <= MAX_CHECKPOINT_POOL_TOTAL_BYTES);
    assert!(instance_bytes <= MAX_GOVERNED_CONFLICT_INSTANCE_BYTES);
    let mut worst = max_instance.clone();
    worst.checkpoints.clear();
    for i in 0..16 {
        let long_id = format!("cp-{i:02}-{}", "x".repeat(MAX_CHECKPOINT_ID_BYTES - 6));
        let mut p = ConflictCheckpointSupplyPool::new(&long_id, 10, u64::MAX);
        p.window_index = u32::MAX;
        p.attacker_delivered_units = u64::MAX;
        p.defender_delivered_units = u64::MAX;
        p.consecutive_attacker_windows = u32::MAX;
        p.consumed_delivery_count = u32::MAX;
        p.last_consumed_delivery_root = *blake3::hash(long_id.as_bytes()).as_bytes();
        assert!(p.encoded_cbor_len() <= MAX_CHECKPOINT_POOL_SLOT_BYTES);
        worst.checkpoints.insert(long_id, p);
    }
    assert!(worst.validate_byte_budgets().is_ok());
    let (conflict, _) = state
        .open_governed_conflict_instance(
            "conflict-belt",
            "branch-main",
            "alliance.red",
            "alliance.blue",
            3,
            2,
            participants,
            &["cp-belt".to_string()],
            20,
        )
        .expect("open belt conflict");
    assert!(conflict.is_isolated_non_participant("solo-smith"));
    for (tag, zero_payload) in [
        (
            "headcount",
            CheckpointSupplyPayloadV1::NominalMemberOrRemoteStock {
                nominal_member_count: 50,
                remote_stock_units: 10_000,
            },
        ),
        (
            "in-transit",
            CheckpointSupplyPayloadV1::SettledMaterialArrival {
                material_kind: "alloy_plate".into(),
                amount: 100,
                destination_checkpoint_id: "cp-belt".into(),
                in_transit_unarrived: true,
                remote_undelivered_stock: false,
            },
        ),
        (
            "unmounted-drone",
            CheckpointSupplyPayloadV1::MountedLogisticsDroneCapacity {
                slot_id: "unmounted-inv".into(),
                host_checkpoint_id: "cp-belt".into(),
                active_mounted: false,
                service_units: 10,
            },
        ),
    ] {
        let (outcome, _) = state
            .ingest_checkpoint_supply_delivery(
                "conflict-belt",
                "cp-belt",
                &CheckpointSupplyDeliveryEvidenceV1 {
                    delivery_receipt_id: format!("zero-{tag}"),
                    world_branch_id: "branch-main".into(),
                    side: ConflictSideV1::Attacker,
                    delivering_participant_id: "atk-1".into(),
                    upstream_commercial_supplier_id: None,
                    payload: zero_payload,
                },
            )
            .expect("zero payload evaluated");
        assert_eq!(
            outcome,
            CheckpointSupplyIngestOutcomeV1::ZeroEligiblePhysicalUnits
        );
    }
    let atk_w1 = CheckpointSupplyDeliveryEvidenceV1 {
        delivery_receipt_id: "rcpt-atk-w1".into(),
        world_branch_id: "branch-main".into(),
        side: ConflictSideV1::Attacker,
        delivering_participant_id: "atk-1".into(),
        upstream_commercial_supplier_id: None,
        payload: CheckpointSupplyPayloadV1::SettledMaterialArrival {
            material_kind: "alloy_plate".into(),
            amount: 10,
            destination_checkpoint_id: "cp-belt".into(),
            in_transit_unarrived: false,
            remote_undelivered_stock: false,
        },
    };
    let (credited, _) = state
        .ingest_checkpoint_supply_delivery("conflict-belt", "cp-belt", &atk_w1)
        .expect("credit attacker w1");
    assert!(matches!(
        credited,
        CheckpointSupplyIngestOutcomeV1::Credited {
            credited_units: 40,
            ..
        }
    ));
    let (dedup, _) = state
        .ingest_checkpoint_supply_delivery("conflict-belt", "cp-belt", &atk_w1)
        .expect("replay delivery");
    assert!(matches!(
        dedup,
        CheckpointSupplyIngestOutcomeV1::DeduplicatedReplay { .. }
    ));
    let (w1_status, _) = state
        .record_checkpoint_control_window("conflict-belt")
        .expect("record window 1");
    assert_eq!(
        w1_status["cp-belt"],
        CheckpointWindowStatusV1::AttackerControlSustained
    );
    for (rcpt, side, actor, supplier, kind, amount) in [
        (
            "rcpt-atk-w2",
            ConflictSideV1::Attacker,
            "atk-1",
            None,
            "alloy_plate",
            10,
        ),
        (
            "rcpt-def-w2-beacon",
            ConflictSideV1::Defender,
            "def-1",
            Some("solo-smith".to_string()),
            "hardware_part",
            8,
        ),
    ] {
        state
            .ingest_checkpoint_supply_delivery(
                "conflict-belt",
                "cp-belt",
                &CheckpointSupplyDeliveryEvidenceV1 {
                    delivery_receipt_id: rcpt.into(),
                    world_branch_id: "branch-main".into(),
                    side,
                    delivering_participant_id: actor.into(),
                    upstream_commercial_supplier_id: supplier,
                    payload: CheckpointSupplyPayloadV1::SettledMaterialArrival {
                        material_kind: kind.into(),
                        amount,
                        destination_checkpoint_id: "cp-belt".into(),
                        in_transit_unarrived: false,
                        remote_undelivered_stock: false,
                    },
                },
            )
            .expect("credit window 2");
    }
    let (w2_status, _) = state
        .record_checkpoint_control_window("conflict-belt")
        .expect("record window 2");
    assert_eq!(
        w2_status["cp-belt"],
        CheckpointWindowStatusV1::DefenderHeldStreakBroken
    );
    let (resolution, _) = state
        .conclude_governed_conflict_instance("conflict-belt")
        .expect("conclude conflict");
    assert_eq!(
        resolution,
        ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo
    );
    let reg = state.conflict_logistics_registry().expect("read registry");
    let final_inst = &reg.instances["conflict-belt"];
    assert!(!final_inst.tenure_transferred);
    assert!(final_inst.is_isolated_non_participant("solo-smith"));
    state.logistics_routes.insert(
        "edge-red-front".into(),
        LogisticsRouteV1 {
            route_id: "edge-red-front".into(),
            owner_agent_id: "atk-1".into(),
            from_ledger: MaterialLedgerId::agent("atk-1"),
            to_ledger: MaterialLedgerId::site("cp-belt"),
            kind: "alloy_plate".into(),
            distance_km: 10,
            priority: MaterialTransitPriority::Standard,
            available: true,
            capacity_units: 50,
            reserved_capacity_units: 0,
            tariff_electricity_per_unit: 1,
        },
    );
    for (aid, leader, m1, m2) in [
        ("alliance.red", "atk-1", "atk-1", "atk-2"),
        ("alliance.blue", "def-1", "def-1", "def-2"),
    ] {
        state.alliances.insert(
            aid.into(),
            crate::gameplay_state::AllianceState {
                alliance_id: aid.into(),
                members: vec![m1.into(), m2.into()],
                charter: aid.into(),
                formed_by_agent_id: leader.into(),
                formed_at: 1,
            },
        );
    }
    let quote_ext = state
        .project_conflict_logistics_quote_extension("alliance.red", "alliance.blue", 3, 20)
        .expect("quote extension available under CheckpointLogisticsV1");
    assert_eq!(
        quote_ext.defender_hold_threshold,
        DEFAULT_DEFENDER_HOLD_THRESHOLD_UNITS
    );
    assert!(quote_ext.route_loss_sensitivity_bps >= 1_000);
    assert_eq!(
        quote_ext.tie_or_starvation_outcome,
        ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo
    );
}

fn assert_beacon_conflict_state_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
