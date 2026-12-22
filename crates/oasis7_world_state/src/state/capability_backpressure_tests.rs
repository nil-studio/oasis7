use oasis7_agent_api::world_action::{
    BackfillSlagSubgradeRequestV1, BackfillTargetV1, CapabilityHostTarget, CapabilityItemKind,
    ClearByproductToSinkRequestV1, DEFAULT_LOGISTICS_DRONE_SERVICE_UNITS,
    DEFAULT_SENSOR_PACK_BONUS_TTL_TICKS, DEFAULT_SOURCE_ASSESSMENT_BASE_TTL_TICKS, GeoPos,
    MICRO_DEPOT_DEFAULT_DATA_COST, MountedCapabilityStatus, OutputContainerSpec,
    commissioned_capability_sink_ledger, site_subgrade_sink_ledger, site_waste_sink_ledger,
};

use super::*;
use crate::world::pure_helpers::MATERIAL_TRANSFER_MAX_INFLIGHT;

const OWNER: &str = "agent-owner";
const DELEGATE: &str = "agent-delegate";
const INTRUDER: &str = "agent-intruder";
const LOC_STARTER: &str = "loc-starter";
const LOC_REMOTE: &str = "loc-remote";
const SITE_SMELTER: &str = "site-smelter";
const SITE_ASSEMBLER: &str = "site-assembler";
const SITE_REMOTE: &str = "site-remote";
const SMELTER_ID: &str = "factory.smelter.mk1";
const ASSEMBLER_ID: &str = "factory.assembler.mk1";

fn sample_factory_spec(factory_id: &str, tag: &str, structural_frame: i64) -> FactoryModuleSpec {
    FactoryModuleSpec {
        factory_id: factory_id.into(),
        display_name: factory_id.into(),
        tier: 1,
        tags: vec![tag.into()],
        build_cost: vec![
            MaterialStack::new("structural_frame", structural_frame),
            MaterialStack::new("iron_ingot", 10),
            MaterialStack::new("copper_wire", 8),
        ],
        build_time_ticks: 1,
        base_power_draw: 8,
        recipe_slots: 1,
        throughput_bps: 10_000,
        maintenance_per_tick: 1,
    }
}

fn fixture_world_state() -> WorldState {
    let mut state = WorldState {
        time: 20,
        ..WorldState::default()
    };
    for agent_id in [OWNER, DELEGATE, INTRUDER] {
        let mut agent_state = AgentState::new(agent_id, GeoPos::new(0, 0, 0));
        agent_state
            .resources
            .set(ResourceKind::Electricity, 50)
            .expect("set electricity");
        agent_state
            .resources
            .set(ResourceKind::Data, 20)
            .expect("set data");
        state
            .agents
            .insert(agent_id.into(), AgentCell::new(agent_state, 1));
    }
    for loc in [LOC_STARTER, LOC_REMOTE] {
        state.location_anchors.insert(
            loc.into(),
            LocationAnchorV1 {
                location_id: loc.into(),
                active: true,
                authority_revision: 1,
                effective_at: 0,
            },
        );
    }
    for (agent_id, loc) in [
        (OWNER, LOC_STARTER),
        (DELEGATE, LOC_STARTER),
        (INTRUDER, LOC_STARTER),
    ] {
        state.agent_location_authorities.insert(
            agent_id.into(),
            AgentLocationAuthorityV1 {
                agent_id: agent_id.into(),
                location_id: loc.into(),
                active: true,
                authority_revision: 1,
                effective_at: 0,
            },
        );
    }
    for (site_id, loc) in [
        (SITE_SMELTER, LOC_STARTER),
        (SITE_ASSEMBLER, LOC_STARTER),
        (SITE_REMOTE, LOC_REMOTE),
    ] {
        state.factory_site_authorities.insert(
            site_id.into(),
            FactorySiteAuthorityV1 {
                site_id: site_id.into(),
                location_id: loc.into(),
                owner_agent_id: OWNER.into(),
                authorized_agent_ids: vec![DELEGATE.into()],
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: 0,
            },
        );
    }
    for (factory_id, site_id, tag, frames) in [
        (SMELTER_ID, SITE_SMELTER, "smelter", 12),
        (ASSEMBLER_ID, SITE_ASSEMBLER, "assembler", 8),
    ] {
        state.factories.insert(
            factory_id.into(),
            FactoryState {
                factory_id: factory_id.into(),
                site_id: site_id.into(),
                builder_agent_id: OWNER.into(),
                spec: sample_factory_spec(factory_id, tag, frames),
                input_ledger: MaterialLedgerId::site(site_id),
                output_ledger: MaterialLedgerId::site(site_id),
                durability_ppm: 1_000_000,
                production: FactoryProductionState::default(),
                site_authority_revision: Some(1),
                site_location_id: Some(LOC_STARTER.into()),
                location_anchor_revision: Some(1),
                construction_power_profile_key: None,
                construction_power_profile_revision: None,
                built_at: 5,
            },
        );
    }
    state
}

fn total_material_across_all_ledgers(state: &WorldState, kind: &str) -> i64 {
    state
        .material_ledgers
        .iter()
        .map(|(ledger_id, row)| {
            if ledger_id == &MaterialLedgerId::World && row.is_empty() {
                state.materials.get(kind).copied().unwrap_or(0)
            } else {
                row.get(kind).copied().unwrap_or(0)
            }
        })
        .sum::<i64>()
        + if state
            .material_ledgers
            .contains_key(&MaterialLedgerId::World)
        {
            0
        } else {
            state.materials.get(kind).copied().unwrap_or(0)
        }
}

fn total_electricity_across_world(state: &WorldState) -> i64 {
    let treasury = state
        .resources
        .get(&ResourceKind::Electricity)
        .copied()
        .unwrap_or(0);
    let agents: i64 = state
        .agents
        .values()
        .map(|cell| cell.state.resources.get(ResourceKind::Electricity))
        .sum();
    treasury + agents
}

#[test]
fn unmounted_drones_give_zero_bonus_and_mounted_drone_retires_after_service_deliveries() {
    let mut state = fixture_world_state();
    let assembler_ledger = MaterialLedgerId::site(SITE_ASSEMBLER);
    state.material_ledgers.insert(
        assembler_ledger.clone(),
        BTreeMap::from([("logistics_drone".into(), 5)]),
    );

    // Criterion 1: Holding logistics_drone = 5 unmounted keeps global transit cap at 2.
    assert_eq!(
        state.effective_default_material_transit_cap(OWNER, &assembler_ledger, None),
        MATERIAL_TRANSFER_MAX_INFLIGHT
    );

    let initial_drones = total_material_across_all_ledgers(&state, "logistics_drone");
    assert_eq!(initial_drones, 5);

    // Commission 1 drone onto SITE_ASSEMBLER: ledger drops 5 -> 4, cap rises 2 -> 3.
    let (receipt, _event, _bytes) = state
        .execute_commission_capability(
            101,
            "req-commission-drone-1",
            OWNER,
            &assembler_ledger,
            &CapabilityHostTarget::Site {
                site_id: SITE_ASSEMBLER.into(),
            },
            CapabilityItemKind::LogisticsDrone,
            None,
            21,
        )
        .expect("commission logistics drone");
    assert_eq!(
        receipt.remaining_service_units,
        DEFAULT_LOGISTICS_DRONE_SERVICE_UNITS
    );
    assert_eq!(
        state.material_ledgers[&assembler_ledger]["logistics_drone"],
        4
    );
    assert_eq!(
        state.material_ledgers[&commissioned_capability_sink_ledger()]["logistics_drone"],
        1
    );
    assert_eq!(
        total_material_across_all_ledgers(&state, "logistics_drone"),
        initial_drones
    );
    assert_eq!(
        state.effective_default_material_transit_cap(OWNER, &assembler_ledger, None),
        3
    );

    // Complete 3 distance-bearing transits; replay of transit #1 must be idempotent.
    for idx in 0..DEFAULT_LOGISTICS_DRONE_SERVICE_UNITS {
        let job_id = 500 + u64::from(idx);
        let transit = MaterialTransitJobState {
            job_id,
            requester_agent_id: OWNER.into(),
            from_ledger: assembler_ledger.clone(),
            to_ledger: MaterialLedgerId::site(SITE_REMOTE),
            kind: "gear".into(),
            amount: 4,
            distance_km: 80,
            loss_bps: 10,
            priority: MaterialTransitPriority::Standard,
            route_id: None,
            path_id: None,
            route_ids: Vec::new(),
            tariff_electricity_total: 0,
            reroute_count: 0,
            ready_at: 25 + u64::from(idx),
        };
        let (wear, _) = state
            .consume_mounted_drone_service_unit_for_transit(&transit, 25 + u64::from(idx))
            .expect("wear update")
            .expect("active drone consumed");
        // Duplicate replay of same job_id must not double-decrement.
        let (replay_wear, _) = state
            .consume_mounted_drone_service_unit_for_transit(&transit, 25 + u64::from(idx))
            .expect("replay wear update")
            .expect("idempotent wear receipt");
        assert_eq!(wear, replay_wear);
    }

    // After 3 deliveries, slot is Retired and effective cap drops back to 2.
    assert_eq!(
        state.effective_default_material_transit_cap(OWNER, &assembler_ledger, None),
        MATERIAL_TRANSFER_MAX_INFLIGHT
    );
    let registry = state.capability_backpressure_registry().expect("registry");
    let slot = &registry.mounted_slots[&receipt.slot_id];
    assert_eq!(slot.remaining_service_units, 0);
    assert!(matches!(
        slot.status,
        MountedCapabilityStatus::Retired { .. }
    ));
}

#[test]
fn sensor_pack_module_rack_and_factory_core_enforce_explicit_mounting_and_colocation() {
    let mut state = fixture_world_state();
    let assembler_ledger = MaterialLedgerId::site(SITE_ASSEMBLER);
    let remote_ledger = MaterialLedgerId::site(SITE_REMOTE);
    state.material_ledgers.insert(
        assembler_ledger.clone(),
        BTreeMap::from([
            ("sensor_pack".into(), 3),
            ("module_rack".into(), 2),
            ("factory_core".into(), 1),
        ]),
    );
    state.material_ledgers.insert(
        remote_ledger.clone(),
        BTreeMap::from([("module_rack".into(), 2)]),
    );

    // Unmounted sensor_pack & module_rack produce zero passive bonus.
    let unmounted_freshness = state.evaluate_source_assessment_freshness(
        OWNER,
        LOC_STARTER,
        10,
        DEFAULT_SOURCE_ASSESSMENT_BASE_TTL_TICKS,
    );
    assert_eq!(unmounted_freshness.sensor_bonus_ttl_ticks, 0);
    assert_eq!(unmounted_freshness.fresh_until_tick, 22);
    assert!(!unmounted_freshness.hazard_forecast_eligible);
    assert!(!state.is_hazard_forecast_readable(OWNER, LOC_STARTER, false));
    assert_eq!(
        state.effective_factory_concurrent_job_slots(ASSEMBLER_ID),
        1
    );

    // Cross-location or unauthorized mounting is rejected with zero debit.
    assert_capability_backpressure_err(
        &state.execute_commission_capability(
            201,
            "req-cross-loc",
            OWNER,
            &remote_ledger,
            &CapabilityHostTarget::Factory {
                factory_id: ASSEMBLER_ID.into(),
            },
            CapabilityItemKind::ModuleRack,
            None,
            21,
        ),
        "state .execute_commission_capability( 201, \"req-cross-loc\", OWNER, ...",
    );
    assert_eq!(state.material_ledgers[&remote_ledger]["module_rack"], 2);
    assert_capability_backpressure_err(
        &state.execute_commission_capability(
            202,
            "req-intruder",
            INTRUDER,
            &assembler_ledger,
            &CapabilityHostTarget::Factory {
                factory_id: ASSEMBLER_ID.into(),
            },
            CapabilityItemKind::ModuleRack,
            None,
            21,
        ),
        "state .execute_commission_capability( 202, \"req-intruder\", INTRUDER...",
    );

    // Mount SensorPack onto OWNER agent -> extends TTL by +24 and unlocks forecast read.
    state
        .execute_commission_capability(
            203,
            "req-sensor-1",
            DELEGATE,
            &assembler_ledger,
            &CapabilityHostTarget::Site {
                site_id: SITE_ASSEMBLER.into(),
            },
            CapabilityItemKind::SensorPack,
            None,
            21,
        )
        .expect("delegate commissions sensor pack on site");
    let mounted_freshness = state.evaluate_source_assessment_freshness(
        OWNER,
        LOC_STARTER,
        10,
        DEFAULT_SOURCE_ASSESSMENT_BASE_TTL_TICKS,
    );
    assert_eq!(
        mounted_freshness.sensor_bonus_ttl_ticks,
        DEFAULT_SENSOR_PACK_BONUS_TTL_TICKS
    );
    assert_eq!(mounted_freshness.fresh_until_tick, 46);
    assert!(mounted_freshness.hazard_forecast_eligible);
    assert!(state.is_hazard_forecast_readable(OWNER, LOC_STARTER, false));

    // Mount ModuleRack onto ASSEMBLER_ID -> concurrent job slots expand 1 -> 2, max 1 rack per factory.
    state
        .execute_commission_capability(
            204,
            "req-rack-1",
            OWNER,
            &assembler_ledger,
            &CapabilityHostTarget::Factory {
                factory_id: ASSEMBLER_ID.into(),
            },
            CapabilityItemKind::ModuleRack,
            None,
            21,
        )
        .expect("commission module rack");
    assert_eq!(
        state.effective_factory_concurrent_job_slots(ASSEMBLER_ID),
        2
    );
    assert_capability_backpressure_err(
        &state.execute_commission_capability(
            205,
            "req-rack-2-overflow",
            OWNER,
            &assembler_ledger,
            &CapabilityHostTarget::Factory {
                factory_id: ASSEMBLER_ID.into(),
            },
            CapabilityItemKind::ModuleRack,
            None,
            21,
        ),
        "state .execute_commission_capability( 205, \"req-rack-2-overflow\", O...",
    );
    assert_eq!(state.material_ledgers[&assembler_ledger]["module_rack"], 1);

    // micro_depot deployment requires BOTH FactoryCore AND Data (never waiving Data or upkeep).
    assert_capability_backpressure_err(
        &state.execute_deploy_micro_depot_with_factory_core(
            206,
            "req-depot-waived-data",
            "depot-starter-1",
            OWNER,
            SITE_ASSEMBLER,
            &assembler_ledger,
            Some(0),
            22,
        ),
        "state .execute_deploy_micro_depot_with_factory_core( 206, \"req-depot...",
    );
    let data_before = state.agents[OWNER].state.resources.get(ResourceKind::Data);
    let (depot_receipt, _, _) = state
        .execute_deploy_micro_depot_with_factory_core(
            207,
            "req-depot-1",
            "depot-starter-1",
            OWNER,
            SITE_ASSEMBLER,
            &assembler_ledger,
            None,
            22,
        )
        .expect("deploy micro_depot with factory_core + Data");
    assert_eq!(depot_receipt.factory_core_consumed_from_ledger, 1);
    assert_eq!(depot_receipt.data_cost_paid, MICRO_DEPOT_DEFAULT_DATA_COST);
    assert!(depot_receipt.upkeep_required);
    assert_eq!(
        state.agents[OWNER].state.resources.get(ResourceKind::Data),
        data_before - MICRO_DEPOT_DEFAULT_DATA_COST
    );
    assert_eq!(
        state
            .material_ledgers
            .get(&assembler_ledger)
            .and_then(|m| m.get("factory_core"))
            .copied()
            .unwrap_or(0),
        0
    );
}

#[test]
fn output_container_backpressure_blocks_before_sink_and_dual_clearance_is_conserved_and_idempotent()
{
    let mut state = fixture_world_state();
    let smelter_ledger = MaterialLedgerId::site(SITE_SMELTER);
    let owner_ledger = MaterialLedgerId::agent(OWNER);

    // Seed raw ores (4 distinct feedstocks!) plus 10 settled slag on site-smelter,
    // and structural_frame = 7 on site-assembler.
    state.material_ledgers.insert(
        smelter_ledger.clone(),
        BTreeMap::from([
            ("iron_ore".into(), 200),
            ("carbon_fuel".into(), 80),
            ("copper_ore".into(), 60),
            ("silicate_ore".into(), 40),
            ("iron_ingot".into(), 12),
            ("slag".into(), 10),
        ]),
    );
    state.material_ledgers.insert(
        owner_ledger.clone(),
        BTreeMap::from([
            ("structural_frame".into(), 7),
            ("iron_ingot".into(), 10),
            ("copper_wire".into(), 8),
        ]),
    );

    // Unconfigured factory remains legacy-unbounded.
    assert!(
        state
            .check_factory_output_container_capacity(
                SMELTER_ID,
                &[MaterialStack::new("iron_ingot", 12)],
                &[MaterialStack::new("slag", 4)],
            )
            .is_ok()
    );

    // Install standard smelter OutputContainerSpec (slag cap = 12).
    state
        .set_factory_output_container_spec(SMELTER_ID, OutputContainerSpec::standard_smelter())
        .expect("configure smelter output container");

    // Add 1 pending recipe job reserving 2 slag in-flight -> total committed slag = 10 + 2 = 12 (full!).
    state.pending_recipe_jobs.insert(
        300,
        RecipeJobState {
            industrial_root_ref: None,
            emergency_power_world_binding: None,
            committed_recipe_origin: None,
            job_id: 300,
            requester_agent_id: OWNER.into(),
            factory_id: SMELTER_ID.into(),
            recipe_id: "recipe.smelter.iron_ingot".into(),
            accepted_batches: 2,
            consume: vec![
                MaterialStack::new("iron_ore", 8),
                MaterialStack::new("carbon_fuel", 2),
            ],
            produce: vec![MaterialStack::new("iron_ingot", 6)],
            byproducts: vec![MaterialStack::new("slag", 2)],
            power_required: 16,
            power_owner_agent_id: Some(OWNER.into()),
            duration_ticks: 1,
            consume_ledger: smelter_ledger.clone(),
            output_ledger: smelter_ledger.clone(),
            bottleneck_tags: Vec::new(),
            logistics_route_ids: Vec::new(),
            logistics_path_ids: Vec::new(),
            ready_at: 25,
        },
    );

    // Next 3-batch smelt (planned slag = 3) must fail precheck with OutputContainerFull (shortfall = 3).
    let full_err = state
        .check_factory_output_container_capacity(
            SMELTER_ID,
            &[MaterialStack::new("iron_ingot", 9)],
            &[MaterialStack::new("slag", 3)],
        )
        .expect_err("saturated slag container must reject new recipe");
    assert_eq!(full_err.blocking_kind, "slag");
    assert_eq!(full_err.current_output, 10);
    assert_eq!(full_err.in_flight_reserved_output, 2);
    assert_eq!(full_err.planned_output, 3);
    assert_eq!(full_err.capacity_limit, 12);
    assert_eq!(full_err.shortfall_capacity, 3);

    let initial_total_slag = total_material_across_all_ledgers(&state, "slag");
    let initial_total_elec = total_electricity_across_world(&state);

    // Path A: ClearByproductToSink clears 2 slag for 1 Electricity -> conserved across ledgers & treasury.
    let clear_req = ClearByproductToSinkRequestV1 {
        request_id: "req-clear-slag-1".into(),
        factory_id: SMELTER_ID.into(),
        kind: "slag".into(),
        amount: 2,
    };
    let (clear_receipt, _, _) = state
        .execute_clear_byproduct_to_sink(301, OWNER, &clear_req, 22)
        .expect("clear 2 slag to sink");
    assert_eq!(clear_receipt.cleared_amount, 2);
    assert_eq!(clear_receipt.electricity_cost, 1);
    assert_eq!(state.material_ledgers[&smelter_ledger]["slag"], 8);
    assert_eq!(
        state.material_ledgers[&site_waste_sink_ledger(SITE_SMELTER)]["slag"],
        2
    );
    assert_eq!(
        total_material_across_all_ledgers(&state, "slag"),
        initial_total_slag
    );
    assert_eq!(total_electricity_across_world(&state), initial_total_elec);

    // Path B: BackfillSlagSubgrade consumes 8 co-located slag (4:1) to offset 2 structural_frame on Assembler build.
    let backfill_req = BackfillSlagSubgradeRequestV1 {
        request_id: "req-backfill-assembler-1".into(),
        slag_ledger: smelter_ledger.clone(),
        consume_ledger: owner_ledger.clone(),
        target: BackfillTargetV1::BuildFactory {
            site_id: SITE_ASSEMBLER.into(),
            spec: sample_factory_spec("factory.assembler.mk1.second", "assembler", 8),
        },
        requested_structural_frame_offset: 2,
    };
    let (backfill_receipt, adjusted_spec, _, _) = state
        .execute_backfill_slag_subgrade(302, Some(302), OWNER, &backfill_req, 23)
        .expect("backfill 8 slag to offset 2 structural_frame");
    assert_eq!(backfill_receipt.slag_consumed, 8);
    assert_eq!(backfill_receipt.structural_frame_offset, 2);
    assert_eq!(backfill_receipt.net_structural_frame_consumed, 6);
    let adjusted_spec = adjusted_spec.expect("adjusted BuildFactory spec");
    assert_eq!(adjusted_spec.build_cost[0].kind, "structural_frame");
    assert_eq!(adjusted_spec.build_cost[0].amount, 6);
    assert_eq!(
        state
            .material_ledgers
            .get(&smelter_ledger)
            .and_then(|m| m.get("slag"))
            .copied()
            .unwrap_or(0),
        0
    );
    assert_eq!(
        state.material_ledgers[&site_subgrade_sink_ledger(SITE_ASSEMBLER)]["slag"],
        8
    );
    assert_eq!(
        total_material_across_all_ledgers(&state, "slag"),
        initial_total_slag
    );

    // Now container has only 2 in-flight slag reserved -> 3-batch smelt (3 slag) fits cleanly!
    assert!(
        state
            .check_factory_output_container_capacity(
                SMELTER_ID,
                &[MaterialStack::new("iron_ingot", 9)],
                &[MaterialStack::new("slag", 3)],
            )
            .is_ok()
    );

    // Snapshot serialize + restore + duplicate request replay idempotency check.
    let snapshot_bytes = serde_json::to_vec(&state).expect("serialize WorldState snapshot");
    let mut restored: WorldState =
        serde_json::from_slice(&snapshot_bytes).expect("restore WorldState snapshot");
    let (replay_clear, _, _) = restored
        .execute_clear_byproduct_to_sink(301, OWNER, &clear_req, 22)
        .expect("idempotent clear replay");
    assert_eq!(replay_clear, clear_receipt);
    let (replay_backfill, _, _, _) = restored
        .execute_backfill_slag_subgrade(302, Some(302), OWNER, &backfill_req, 23)
        .expect("idempotent backfill replay");
    assert_eq!(replay_backfill, backfill_receipt);
    assert_eq!(
        total_material_across_all_ledgers(&restored, "slag"),
        initial_total_slag
    );
    assert_eq!(
        total_electricity_across_world(&restored),
        initial_total_elec
    );
}

#[test]
fn midflight_shrunk_container_holds_tail_batch_in_buffer_and_releases_after_clearance() {
    let mut state = fixture_world_state();
    let smelter_ledger = MaterialLedgerId::site(SITE_SMELTER);
    state.material_ledgers.insert(
        smelter_ledger.clone(),
        BTreeMap::from([("slag".into(), 4), ("iron_ingot".into(), 6)]),
    );
    let mut tight_spec = OutputContainerSpec::standard_smelter();
    tight_spec.per_kind_capacity.insert("slag".into(), 4);
    state
        .set_factory_output_container_spec(SMELTER_ID, tight_spec)
        .expect("set tight container");

    // In-flight tail batch produces 2 slag that no longer fit -> placed in FactoryOutputBufferHeldV1.
    let (held, _) = state
        .hold_factory_output_in_buffer(
            410,
            SMELTER_ID,
            "recipe.smelter.iron_ingot",
            &smelter_ledger,
            vec![
                MaterialStack::new("iron_ingot", 6),
                MaterialStack::new("slag", 2),
            ],
            "container_shrunk_mid_flight",
            24,
        )
        .expect("hold tail batch in buffer");
    assert_eq!(held.job_id, 410);

    let view_before = state
        .project_factory_capability_backpressure_view(OWNER, SMELTER_ID)
        .expect("factory backpressure view");
    assert!(view_before.is_backpressured);
    assert_eq!(view_before.buffer_held.len(), 1);
    assert_eq!(view_before.clearance_comparisons.len(), 1);

    // Clear 2 settled slag via ClearByproductToSink, then release held output buffer.
    state
        .execute_clear_byproduct_to_sink(
            411,
            OWNER,
            &ClearByproductToSinkRequestV1 {
                request_id: "req-clear-for-buffer-release".into(),
                factory_id: SMELTER_ID.into(),
                kind: "slag".into(),
                amount: 2,
            },
            25,
        )
        .expect("clear 2 slag");
    let (released, _) = state
        .release_held_factory_outputs_if_capacity_freed(SMELTER_ID)
        .expect("release held outputs");
    assert_eq!(released.len(), 1);
    assert_eq!(state.material_ledgers[&smelter_ledger]["slag"], 4);
    assert_eq!(state.material_ledgers[&smelter_ledger]["iron_ingot"], 12);
    let view_after = state
        .project_factory_capability_backpressure_view(OWNER, SMELTER_ID)
        .expect("factory backpressure view after release");
    assert!(view_after.buffer_held.is_empty());
}

#[test]
fn revoked_factory_authority_denies_builder_and_backfill_retry_verifies_full_target_digest() {
    // Codex Finding 1: revoked/reassigned factory_site_authorities must deny former builder.
    let mut state = fixture_world_state();
    state.material_ledgers.insert(
        MaterialLedgerId::agent(OWNER),
        BTreeMap::from([("module_rack".into(), 1)]),
    );
    state
        .factory_site_authorities
        .get_mut(SITE_ASSEMBLER)
        .expect("site authority")
        .active = false;
    let err = state
        .execute_commission_capability(
            501,
            "req-revoked-site-rack",
            OWNER,
            &MaterialLedgerId::agent(OWNER),
            &CapabilityHostTarget::Factory {
                factory_id: ASSEMBLER_ID.into(),
            },
            CapabilityItemKind::ModuleRack,
            None,
            30,
        )
        .expect_err("inactive factory site authority must reject builder write");
    assert!(format!("{err:?}").contains("inactive") || format!("{err:?}").contains("authority"));

    // Codex Finding 3: BackfillSlagSubgrade request_id retry rejects altered spec or build_job_id.
    let mut state = fixture_world_state();
    let smelter_ledger = MaterialLedgerId::site(SITE_SMELTER);
    let builder_ledger = MaterialLedgerId::agent(OWNER);
    state.material_ledgers.insert(
        smelter_ledger.clone(),
        BTreeMap::from([("slag".into(), 16)]),
    );
    state.material_ledgers.insert(
        builder_ledger.clone(),
        BTreeMap::from([("structural_frame".into(), 10)]),
    );
    let orig_req = BackfillSlagSubgradeRequestV1 {
        request_id: "req-backfill-digest".into(),
        slag_ledger: smelter_ledger.clone(),
        consume_ledger: builder_ledger.clone(),
        target: BackfillTargetV1::BuildFactory {
            site_id: SITE_ASSEMBLER.into(),
            spec: sample_factory_spec("factory.new_assembler", "assembler", 8),
        },
        requested_structural_frame_offset: 2,
    };
    state
        .execute_backfill_slag_subgrade(502, Some(502), OWNER, &orig_req, 31)
        .expect("initial backfill succeeds");

    // Reusing request_id with altered FactoryModuleSpec must be rejected.
    let mut mutated_spec_req = orig_req.clone();
    mutated_spec_req.target = BackfillTargetV1::BuildFactory {
        site_id: SITE_ASSEMBLER.into(),
        spec: sample_factory_spec("factory.expensive_smelter", "smelter", 12),
    };
    assert_capability_backpressure_err(
        &state.execute_backfill_slag_subgrade(503, Some(502), OWNER, &mutated_spec_req, 32),
        "state .execute_backfill_slag_subgrade(503, Some(502), OWNER, &mutated...",
    );
    // Reusing request_id with altered build_job_id must also be rejected.
    assert_capability_backpressure_err(
        &state.execute_backfill_slag_subgrade(504, Some(999), OWNER, &orig_req, 32),
        "state .execute_backfill_slag_subgrade(504, Some(999), OWNER, &orig_re...",
    );
}

#[test]
fn multi_batch_held_outputs_drain_without_deadlock_and_preserve_legacy_world_ledger_balances() {
    // Codex Finding 2 & 4: two held batches exceeding total capacity together must still drain
    // individually as capacity frees, and legacy `WorldState::materials` balances must be preserved
    // when `material_ledgers[World]` starts unpopulated.
    let mut state = fixture_world_state();
    state.materials.insert("slag".into(), 2);
    state.materials.insert("iron_ingot".into(), 5);
    assert!(
        state
            .material_ledgers
            .get(&MaterialLedgerId::World)
            .is_none_or(|m| m.is_empty())
    );
    state
        .factories
        .get_mut(SMELTER_ID)
        .expect("smelter")
        .output_ledger = MaterialLedgerId::World;

    let mut spec = OutputContainerSpec::standard_smelter();
    spec.per_kind_capacity.insert("slag".into(), 5);
    state
        .set_factory_output_container_spec(SMELTER_ID, spec)
        .expect("set smelter spec");

    // Hold two batches of 3 slag each (2 settled + 3 + 3 > 5 together, 2 settled + 3 <= 5 for batch 1).
    for (job_id, ingots) in [(610, 4), (611, 6)] {
        state
            .hold_factory_output_in_buffer(
                job_id,
                SMELTER_ID,
                "recipe.smelter.iron_ingot",
                &MaterialLedgerId::World,
                vec![
                    MaterialStack::new("iron_ingot", ingots),
                    MaterialStack::new("slag", 3),
                ],
                "container_shrunk_mid_flight",
                35,
            )
            .expect("hold batch");
    }

    // Batch 610 (3 slag) fits into remaining capacity (5 - 2 = 3) even while batch 611 is also held!
    let (released_first, _) = state
        .release_held_factory_outputs_if_capacity_freed(SMELTER_ID)
        .expect("release first fitting batch");
    assert_eq!(released_first.len(), 1);
    assert_eq!(released_first[0].job_id, 610);
    // Legacy World balances (2 slag, 5 iron_ingot) were preserved and incremented to (5, 9)!
    assert_eq!(state.materials["slag"], 5);
    assert_eq!(state.materials["iron_ingot"], 9);
    assert_eq!(state.material_ledgers[&MaterialLedgerId::World]["slag"], 5);
    assert_eq!(
        state.material_ledgers[&MaterialLedgerId::World]["iron_ingot"],
        9
    );

    // Clear 3 slag via ClearByproductToSink, freeing capacity for the second held batch (611).
    state
        .execute_clear_byproduct_to_sink(
            612,
            OWNER,
            &ClearByproductToSinkRequestV1 {
                request_id: "req-clear-world-slag".into(),
                factory_id: SMELTER_ID.into(),
                kind: "slag".into(),
                amount: 3,
            },
            36,
        )
        .expect("clear 3 slag from World output ledger");
    let (released_second, _) = state
        .release_held_factory_outputs_if_capacity_freed(SMELTER_ID)
        .expect("release second held batch");
    assert_eq!(released_second.len(), 1);
    assert_eq!(released_second[0].job_id, 611);
    assert_eq!(state.materials["slag"], 5);
    assert_eq!(state.materials["iron_ingot"], 15);
}

#[test]
fn distinct_slot_limit_tracks_unlisted_settled_products_and_held_release_preserves_overflow() {
    let mut state = fixture_world_state();
    let assembler_ledger = MaterialLedgerId::site(SITE_ASSEMBLER);
    // Shared site ledger holds upstream feedstocks (copper_wire, polymer_resin) + 1 settled gear.
    state.material_ledgers.insert(
        assembler_ledger.clone(),
        BTreeMap::from([
            ("copper_wire".into(), 8),
            ("polymer_resin".into(), 4),
            ("gear".into(), 1),
        ]),
    );
    state
        .set_factory_output_container_spec(
            ASSEMBLER_ID,
            OutputContainerSpec {
                max_distinct_slots: 1,
                per_kind_capacity: BTreeMap::new(),
            },
        )
        .expect("configure 1-slot container without explicit per-kind limits");

    // Planning more gear fits in the single occupied gear slot, while control_chip exceeds max_distinct_slots=1.
    assert!(
        state
            .check_factory_output_container_capacity(
                ASSEMBLER_ID,
                &[MaterialStack::new("gear", 2)],
                &[],
            )
            .is_ok()
    );
    let slot_err = state
        .check_factory_output_container_capacity(
            ASSEMBLER_ID,
            &[MaterialStack::new("control_chip", 1)],
            &[],
        )
        .expect_err("settled gear must occupy the single distinct slot");
    assert!(slot_err.slot_limit_exceeded);
    assert_eq!(slot_err.blocking_kind, "control_chip");
    let view = state
        .project_factory_capability_backpressure_view(OWNER, ASSEMBLER_ID)
        .expect("assembler backpressure view");
    assert_eq!(view.distinct_slots_used, 1);
    assert!(view.is_backpressured);

    // Held output release must leave batch held rather than truncating if destination balance would overflow i64::MAX.
    let smelter_ledger = MaterialLedgerId::site(SITE_SMELTER);
    state.material_ledgers.insert(
        smelter_ledger.clone(),
        BTreeMap::from([("iron_ingot".into(), i64::MAX - 1)]),
    );
    state
        .hold_factory_output_in_buffer(
            701,
            SMELTER_ID,
            "recipe.smelter.iron_ingot",
            &smelter_ledger,
            vec![MaterialStack::new("iron_ingot", 3)],
            "overflow_guard_check",
            40,
        )
        .expect("hold batch");
    let (released, _) = state
        .release_held_factory_outputs_if_capacity_freed(SMELTER_ID)
        .expect("attempt release on near-max ledger");
    assert!(released.is_empty());
    assert_eq!(
        state.material_ledgers[&smelter_ledger]["iron_ingot"],
        i64::MAX - 1
    );
    assert_eq!(
        state
            .capability_backpressure_registry()
            .expect("registry")
            .buffer_held_outputs
            .len(),
        1
    );

    // Near-i64::MAX byproduct clearance computes exact ceiling Electricity without overflow or zero-cost bypass.
    state
        .material_ledgers
        .insert(smelter_ledger, BTreeMap::from([("slag".into(), i64::MAX)]));
    let max_quote = state.quote_clear_byproduct_to_sink(OWNER, SMELTER_ID, "slag", i64::MAX);
    assert!(max_quote.electricity_cost > 0);
    assert!(!max_quote.can_execute);
}

fn assert_capability_backpressure_err<T, E: std::fmt::Debug>(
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
