use oasis7_agent_api::world_action::{
    BackfillSlagSubgradeRequestV1, BackfillTargetV1, CapabilityBackpressureCommandV1,
    CapabilityHostTarget, CapabilityItemKind, ClearByproductToSinkRequestV1,
    DEFAULT_SOURCE_ASSESSMENT_BASE_TTL_TICKS, MICRO_DEPOT_DEFAULT_DATA_COST,
    MountedCapabilityStatus, OutputContainerFull, OutputContainerSpec, ResourceKind,
    commissioned_capability_sink_ledger, encode_capability_backpressure_body_action,
    site_subgrade_sink_ledger, site_waste_sink_ledger,
};
use oasis7_agent_api::{FactoryModuleSpec, MaterialStack};

use super::pos;
use crate::gameplay_state::StarterOcClaimState;
use crate::{
    Action, AgentDelegationGrantV1, AgentLocationAuthorityV1, DomainEvent,
    FactoryConstructionPowerMode, FactoryConstructionPowerProfileV1, FactoryProfileV1,
    FactorySiteAuthorityV1, LocationAnchorV1, MaterialLedgerId, RejectReason, World,
    WorldEventBody, builtin_recipe_plan,
};

const OPERATOR: &str = "operator";
const INTRUDER: &str = "intruder";
const LOC_STARTER: &str = "loc-starter";
const LOC_REMOTE: &str = "loc-remote";
const SITE_SMELTER: &str = "site-smelter";
const SITE_ASSEMBLER: &str = "site-assembler";
const SITE_REMOTE: &str = "site-remote";
const SMELTER_ID: &str = "factory.smelter.cap1";
const ASSEMBLER_ID: &str = "factory.assembler.cap1";

fn factory_spec(factory_id: &str, tag: &str, structural_frame: i64) -> FactoryModuleSpec {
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
        maintenance_per_tick: 0,
    }
}

fn register_and_build_factory(
    world: &mut World,
    site_id: &str,
    factory_id: &str,
    tag: &str,
    frames: i64,
) {
    let spec = factory_spec(factory_id, tag, frames);
    world
        .upsert_factory_profile(FactoryProfileV1 {
            factory_id: factory_id.into(),
            tier: 1,
            recipe_slots: 1,
            tags: vec![tag.into()],
        })
        .expect("upsert factory profile");
    world
        .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
            factory_id: factory_id.into(),
            factory_kind: tag.into(),
            source_module_id: None,
            electricity_amount: 5,
            mode: FactoryConstructionPowerMode::StartOnlySink,
            authority_revision: 1,
            active: true,
        })
        .expect("set construction power profile");
    let builder_ledger = MaterialLedgerId::agent(OPERATOR);
    for stack in &spec.build_cost {
        let cur = world.ledger_material_balance(&builder_ledger, &stack.kind);
        world
            .set_ledger_material_balance(builder_ledger.clone(), &stack.kind, cur + stack.amount)
            .expect("seed build BOM");
    }
    world.submit_action(Action::BuildFactory {
        builder_agent_id: OPERATOR.into(),
        site_id: site_id.into(),
        spec,
    });
    world.step().expect("start factory build");
    world.step().expect("complete factory build");
    assert!(
        world.state().factories.contains_key(factory_id),
        "expected built factory {factory_id}"
    );
}

fn setup_runtime_industrial_world() -> World {
    let mut world = World::new();
    for agent_id in [OPERATOR, INTRUDER] {
        world.submit_action(Action::RegisterAgent {
            agent_id: agent_id.into(),
            pos: pos(0, 0),
        });
    }
    world.step().expect("register agents");

    for loc in [LOC_STARTER, LOC_REMOTE] {
        world
            .set_location_anchor(LocationAnchorV1 {
                location_id: loc.into(),
                active: true,
                authority_revision: 1,
                effective_at: 0,
            })
            .expect("set location anchor");
    }
    for agent_id in [OPERATOR, INTRUDER] {
        world
            .set_agent_location_authority(AgentLocationAuthorityV1 {
                agent_id: agent_id.into(),
                location_id: LOC_STARTER.into(),
                active: true,
                authority_revision: 1,
                effective_at: 0,
            })
            .expect("set agent location");
    }
    for (site_id, loc) in [
        (SITE_SMELTER, LOC_STARTER),
        (SITE_ASSEMBLER, LOC_STARTER),
        (SITE_REMOTE, LOC_REMOTE),
    ] {
        world
            .set_factory_site_authority(FactorySiteAuthorityV1 {
                site_id: site_id.into(),
                location_id: loc.into(),
                owner_agent_id: OPERATOR.into(),
                authorized_agent_ids: Vec::new(),
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: 0,
            })
            .expect("set site authority");
    }

    world
        .set_agent_resource_balance(OPERATOR, ResourceKind::Electricity, 200)
        .expect("seed operator electricity");
    world
        .set_agent_resource_balance(OPERATOR, ResourceKind::Data, 20)
        .expect("seed operator data");

    register_and_build_factory(&mut world, SITE_SMELTER, SMELTER_ID, "smelter", 12);
    register_and_build_factory(&mut world, SITE_ASSEMBLER, ASSEMBLER_ID, "assembler", 8);
    world
        .upsert_factory_profile(FactoryProfileV1 {
            factory_id: "factory.assembler.2".into(),
            tier: 1,
            recipe_slots: 1,
            tags: vec!["assembler".into()],
        })
        .expect("upsert factory.assembler.2 profile");
    world
        .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
            factory_id: "factory.assembler.2".into(),
            factory_kind: "assembler".into(),
            source_module_id: None,
            electricity_amount: 5,
            mode: FactoryConstructionPowerMode::StartOnlySink,
            authority_revision: 1,
            active: true,
        })
        .expect("set factory.assembler.2 construction power");

    world
}

fn install_smelter_quote_delegation(world: &mut World) {
    world.state.starter_oc_claims.insert(
        OPERATOR.into(),
        StarterOcClaimState {
            agent_id: OPERATOR.into(),
            player_id: "player-1".into(),
            public_key: None,
            amount: 1,
            claimed_at: 0,
            source_treasury_bucket_id: None,
        },
    );
    world
        .bind_cognition_runtime("world-runtime-hardening", "main", 0, None, "pending", 0)
        .expect("bind cognition runtime");
    world
        .install_agent_delegation_grant(AgentDelegationGrantV1 {
            grant_id: "grant-smelter-recipe".into(),
            source_id: format!("starter_claim:{OPERATOR}:0"),
            issuer_id: "player-1".into(),
            owner_id: "player-1".into(),
            organization_id: None,
            agent_id: OPERATOR.into(),
            object_id: SMELTER_ID.into(),
            action_kinds: vec!["ScheduleRecipe".into()],
            revision: 1,
            period_id: "p1".into(),
            valid_from_tick: 0,
            valid_until_tick: 500,
            limit_units: 200,
            resource_kind: "electricity".into(),
            revoked: false,
        })
        .expect("install smelter recipe grant");
}

fn total_material_across_world(world: &World, kind: &str) -> i64 {
    let state = world.state();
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
}

fn total_resource_across_world(world: &World, kind: ResourceKind) -> i64 {
    let state = world.state();
    let treasury = state.resources.get(&kind).copied().unwrap_or(0);
    let agents: i64 = state
        .agents
        .values()
        .map(|cell| cell.state.resources.get(kind))
        .sum();
    treasury + agents
}

#[test]
fn unmounted_inventory_grants_zero_bonus_until_commissioned_and_drone_wears_out_on_transit_completion()
 {
    let mut world = setup_runtime_industrial_world();
    let assembler_site = MaterialLedgerId::site(SITE_ASSEMBLER);
    let remote_site = MaterialLedgerId::site(SITE_REMOTE);

    // Seed unmounted capability items + raw materials.
    for (kind, amount) in [
        ("logistics_drone", 5),
        ("module_rack", 2),
        ("sensor_pack", 2),
        ("factory_core", 2),
        ("iron_ingot", 40),
    ] {
        world
            .set_ledger_material_balance(assembler_site.clone(), kind, amount)
            .expect("seed assembler site");
    }

    // 1. Unmounted inventory integers yield zero passive bonus.
    let quote_unmounted = world
        .logistics_transfer_quote(
            OPERATOR,
            &assembler_site,
            &remote_site,
            "iron_ingot",
            2,
            200,
            None,
        )
        .expect("unmounted transfer quote");
    assert_eq!(quote_unmounted.inflight_capacity, 2);

    let freshness_unmounted = world.source_assessment_freshness_view(
        OPERATOR,
        SITE_ASSEMBLER,
        world.state().time,
        DEFAULT_SOURCE_ASSESSMENT_BASE_TTL_TICKS,
    );
    assert_eq!(freshness_unmounted.sensor_bonus_ttl_ticks, 0);
    assert!(!freshness_unmounted.hazard_forecast_eligible);

    // Schedule 2 concurrent gear jobs before mounting ModuleRack -> 2nd job rejected as FactoryBusy(slots=1).
    let mut slow_gear_plan = builtin_recipe_plan("recipe.assembler.gear", 1).expect("gear plan");
    slow_gear_plan.duration_ticks = 5;
    for _ in 0..2 {
        world.submit_action(Action::ScheduleRecipe {
            requester_agent_id: OPERATOR.into(),
            factory_id: ASSEMBLER_ID.into(),
            recipe_id: "recipe.assembler.gear".into(),
            plan: slow_gear_plan.clone(),
            logistics_route_ids: Vec::new(),
            logistics_path_ids: Vec::new(),
        });
    }
    world
        .step()
        .expect("attempt 2 concurrent jobs without rack");
    assert!(world.journal().events.iter().any(|e| matches!(
        &e.body,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            reason: RejectReason::FactoryBusy {
                factory_id,
                recipe_slots: 1,
                ..
            },
            ..
        }) if factory_id == ASSEMBLER_ID
    )));

    // Saturate 2/2 base transits; 3rd concurrent transit is rejected with max_in_flight=2.
    for _ in 0..3 {
        world.submit_action(Action::TransferMaterial {
            requester_agent_id: OPERATOR.into(),
            from_ledger: assembler_site.clone(),
            to_ledger: remote_site.clone(),
            kind: "iron_ingot".into(),
            amount: 2,
            distance_km: 300,
            priority: None,
            route_id: None,
            route_ids: Vec::new(),
            auto_reroute: false,
        });
    }
    world
        .step()
        .expect("submit 3 transits without mounted drone");
    assert_eq!(world.pending_material_transits_len(), 2);
    assert!(world.journal().events.iter().any(|e| matches!(
        &e.body,
        WorldEventBody::Domain(DomainEvent::ActionRejected {
            reason: RejectReason::MaterialTransitCapacityExceeded {
                in_flight: 2,
                max_in_flight: 2,
            },
            ..
        })
    )));

    // 2. Commission LogisticsDrone (2 service units), ModuleRack, SensorPack, and micro_depot (FactoryCore + Data).
    let initial_drones = total_material_across_world(&world, "logistics_drone");
    let initial_cores = total_material_across_world(&world, "factory_core");
    let initial_data = total_resource_across_world(&world, ResourceKind::Data);

    for cmd in [
        CapabilityBackpressureCommandV1::CommissionCapability {
            request_id: "req-mount-drone".into(),
            consume_ledger: assembler_site.clone(),
            host_target: CapabilityHostTarget::Site {
                site_id: SITE_ASSEMBLER.into(),
            },
            kind: CapabilityItemKind::LogisticsDrone,
            service_units_override: Some(2),
        },
        CapabilityBackpressureCommandV1::CommissionCapability {
            request_id: "req-mount-rack".into(),
            consume_ledger: assembler_site.clone(),
            host_target: CapabilityHostTarget::Factory {
                factory_id: ASSEMBLER_ID.into(),
            },
            kind: CapabilityItemKind::ModuleRack,
            service_units_override: None,
        },
        CapabilityBackpressureCommandV1::CommissionCapability {
            request_id: "req-mount-sensor".into(),
            consume_ledger: assembler_site.clone(),
            host_target: CapabilityHostTarget::Site {
                site_id: SITE_ASSEMBLER.into(),
            },
            kind: CapabilityItemKind::SensorPack,
            service_units_override: None,
        },
        CapabilityBackpressureCommandV1::DeployMicroDepotWithFactoryCore {
            request_id: "req-deploy-depot".into(),
            facility_id: "depot.starter.1".into(),
            site_id: SITE_ASSEMBLER.into(),
            consume_ledger: assembler_site.clone(),
            data_cost_override: None,
        },
    ] {
        world.submit_action(encode_capability_backpressure_body_action(OPERATOR, &cmd));
    }
    world.step().expect("commission capabilities");

    assert_eq!(
        world.ledger_material_balance(&assembler_site, "logistics_drone"),
        4
    );
    assert_eq!(
        world.ledger_material_balance(&commissioned_capability_sink_ledger(), "logistics_drone"),
        1
    );
    assert_eq!(
        total_material_across_world(&world, "logistics_drone"),
        initial_drones
    );
    assert_eq!(
        total_material_across_world(&world, "factory_core"),
        initial_cores
    );
    assert_eq!(
        total_resource_across_world(&world, ResourceKind::Data),
        initial_data
    );
    assert_eq!(
        world
            .agent_resource_balance(OPERATOR, ResourceKind::Data)
            .expect("operator data"),
        20 - MICRO_DEPOT_DEFAULT_DATA_COST
    );

    let quote_mounted = world
        .logistics_transfer_quote(
            OPERATOR,
            &assembler_site,
            &remote_site,
            "iron_ingot",
            2,
            300,
            None,
        )
        .expect("mounted transfer quote");
    assert_eq!(quote_mounted.inflight_capacity, 3);
    assert!(quote_mounted.submission_feasible);

    let freshness_mounted = world.source_assessment_freshness_view(
        OPERATOR,
        SITE_ASSEMBLER,
        world.state().time,
        DEFAULT_SOURCE_ASSESSMENT_BASE_TTL_TICKS,
    );
    assert!(freshness_mounted.sensor_bonus_ttl_ticks > 0);
    assert!(freshness_mounted.hazard_forecast_eligible);

    // Submit 3rd concurrent transit (now admitted because inflight_capacity == 3) and 2nd concurrent gear job (slots == 2)!
    world.submit_action(Action::TransferMaterial {
        requester_agent_id: OPERATOR.into(),
        from_ledger: assembler_site.clone(),
        to_ledger: remote_site.clone(),
        kind: "iron_ingot".into(),
        amount: 2,
        distance_km: 100,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: OPERATOR.into(),
        factory_id: ASSEMBLER_ID.into(),
        recipe_id: "recipe.assembler.gear".into(),
        plan: builtin_recipe_plan("recipe.assembler.gear", 1).expect("gear plan"),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world
        .step()
        .expect("admit 3rd transit and 2nd concurrent recipe");
    let active_assembler_jobs = world
        .state()
        .pending_recipe_jobs
        .values()
        .filter(|j| j.factory_id == ASSEMBLER_ID)
        .count();
    assert_eq!(active_assembler_jobs, 2);

    // Advance ticks until distance-bearing transits complete, wearing out the 2-unit LogisticsDrone -> Retired.
    for _ in 0..4 {
        world.step().expect("advance transit completion ticks");
    }
    let reg = world
        .state()
        .capability_backpressure_registry()
        .expect("decode registry");
    let drone_slot = reg
        .mounted_slots
        .values()
        .find(|s| s.kind == CapabilityItemKind::LogisticsDrone)
        .expect("mounted drone slot");
    assert_eq!(drone_slot.remaining_service_units, 0);
    assert!(matches!(
        drone_slot.status,
        MountedCapabilityStatus::Retired { .. }
    ));

    let quote_retired = world
        .logistics_transfer_quote(
            OPERATOR,
            &assembler_site,
            &remote_site,
            "iron_ingot",
            2,
            200,
            None,
        )
        .expect("post-retirement transfer quote");
    assert_eq!(quote_retired.inflight_capacity, 2);
}

#[test]
fn output_container_backpressure_zero_sink_rejection_shrunk_buffer_dual_clearance_and_snapshot_replay()
 {
    let mut world = setup_runtime_industrial_world();
    let smelter_site = MaterialLedgerId::site(SITE_SMELTER);
    let builder_ledger = MaterialLedgerId::agent(OPERATOR);

    for (kind, amount) in [("iron_ore", 40), ("carbon_fuel", 20), ("slag", 3)] {
        world
            .set_ledger_material_balance(smelter_site.clone(), kind, amount)
            .expect("seed smelter site");
    }
    for (kind, amount) in [
        ("structural_frame", 6),
        ("iron_ingot", 10),
        ("copper_wire", 8),
    ] {
        world
            .set_ledger_material_balance(builder_ledger.clone(), kind, amount)
            .expect("seed builder ledger for slag-offset factory build");
    }

    // Intruder cannot configure operator's factory container.
    let mut container_spec = OutputContainerSpec::standard_smelter();
    container_spec.per_kind_capacity.insert("slag".into(), 4);
    world.submit_action(encode_capability_backpressure_body_action(
        INTRUDER,
        &CapabilityBackpressureCommandV1::ConfigureFactoryOutputContainer {
            factory_id: SMELTER_ID.into(),
            spec: container_spec.clone(),
        },
    ));
    world.step().expect("reject intruder container config");
    assert!(!world.state().has_factory_output_container_spec(SMELTER_ID));

    // Operator configures slag cap = 4 and starts a 1-batch smelt (duration 3 ticks, reserving 1 slag in-flight -> 3 + 1 = 4 full!).
    world.submit_action(encode_capability_backpressure_body_action(
        OPERATOR,
        &CapabilityBackpressureCommandV1::ConfigureFactoryOutputContainer {
            factory_id: SMELTER_ID.into(),
            spec: container_spec,
        },
    ));
    world.step().expect("configure smelter container");

    let mut running_plan =
        builtin_recipe_plan("recipe.smelter.iron_ingot", 1).expect("iron_ingot plan");
    running_plan.duration_ticks = 3;
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: OPERATOR.into(),
        factory_id: SMELTER_ID.into(),
        recipe_id: "recipe.smelter.iron_ingot".into(),
        plan: running_plan,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    // Expand slots with ModuleRack so the next rejection is strictly OutputContainerFull, NOT FactoryBusy!
    world
        .set_ledger_material_balance(smelter_site.clone(), "module_rack", 1)
        .expect("seed 1 module_rack");
    world.submit_action(encode_capability_backpressure_body_action(
        OPERATOR,
        &CapabilityBackpressureCommandV1::CommissionCapability {
            request_id: "req-smelter-rack".into(),
            consume_ledger: smelter_site.clone(),
            host_target: CapabilityHostTarget::Factory {
                factory_id: SMELTER_ID.into(),
            },
            kind: CapabilityItemKind::ModuleRack,
            service_units_override: None,
        },
    ));
    world
        .step()
        .expect("start first smelt + mount smelter ModuleRack");
    let result =
        world.builtin_recipe_liquidity_quote(OPERATOR, SMELTER_ID, "recipe.smelter.iron_ingot");
    if cfg!(any(feature = "wasmtime", feature = "readonly-quote-wasm")) {
        let liq = result.expect("liquidity quote reflects mounted ModuleRack");
        assert_eq!(liq.unlocked_concurrent_job_slots, 2);
        assert_eq!(liq.effective_concurrent_job_slots, 2);
    } else {
        assert!(result.is_err());
    }

    // 1. Both builtin_recipe_quote and ScheduleRecipe must reject with OutputContainerFull BEFORE any input/Electricity sink!
    let ore_before_reject = world.ledger_material_balance(&smelter_site, "iron_ore");
    let elec_before_reject = world
        .agent_resource_balance(OPERATOR, ResourceKind::Electricity)
        .expect("electricity");
    let mut quote_world = world.clone();
    install_smelter_quote_delegation(&mut quote_world);
    let quote = quote_world
        .builtin_recipe_quote(OPERATOR, SMELTER_ID, "recipe.smelter.iron_ingot", 2)
        .expect("quote saturated smelter");
    let Some(RejectReason::RuleDenied { notes }) = &quote.rejection else {
        panic!(
            "expected OutputContainerFull RuleDenied on quote, got {:?}",
            quote.rejection
        );
    };
    let decoded_full = OutputContainerFull::decode_rule_note(&notes[0])
        .expect("decode structured OutputContainerFull");
    assert_eq!(decoded_full.blocking_kind, "slag");
    assert_eq!(decoded_full.current_output, 3);
    assert_eq!(decoded_full.in_flight_reserved_output, 1);
    assert_eq!(decoded_full.planned_output, 2);
    assert_eq!(decoded_full.capacity_limit, 4);
    assert_eq!(decoded_full.shortfall_capacity, 2);

    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: OPERATOR.into(),
        factory_id: SMELTER_ID.into(),
        recipe_id: "recipe.smelter.iron_ingot".into(),
        plan: builtin_recipe_plan("recipe.smelter.iron_ingot", 2).expect("2-batch plan"),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().expect("reject saturated ScheduleRecipe");
    assert_eq!(
        world.ledger_material_balance(&smelter_site, "iron_ore"),
        ore_before_reject
    );
    assert_eq!(
        world
            .agent_resource_balance(OPERATOR, ResourceKind::Electricity)
            .expect("electricity unchanged"),
        elec_before_reject
    );

    // 2. Shrink container mid-flight to slag cap = 3 so completing in-flight batch (1 slag) parks in FactoryOutputBufferHeldV1!
    let mut shrunk_spec = OutputContainerSpec::standard_smelter();
    shrunk_spec.per_kind_capacity.insert("slag".into(), 3);
    world.submit_action(encode_capability_backpressure_body_action(
        OPERATOR,
        &CapabilityBackpressureCommandV1::ConfigureFactoryOutputContainer {
            factory_id: SMELTER_ID.into(),
            spec: shrunk_spec,
        },
    ));
    world.step().expect("shrink container mid-flight");
    world
        .step()
        .expect("complete in-flight smelt into held buffer");

    let view_held = world
        .factory_capability_backpressure_view(OPERATOR, SMELTER_ID)
        .expect("smelter view");
    assert!(view_held.is_backpressured);
    assert_eq!(view_held.buffer_held.len(), 1);
    assert_eq!(world.ledger_material_balance(&smelter_site, "slag"), 3);

    // Ordinary TransferMaterial / transfer quotes must never withdraw from internal output-buffer ledgers.
    let buffer_ledger = crate::WorldState::factory_output_buffer_ledger(SMELTER_ID);
    assert_capability_backpressure_err(
        &world.logistics_transfer_quote(
            INTRUDER,
            &buffer_ledger,
            &MaterialLedgerId::agent(INTRUDER),
            "iron_ingot",
            1,
            0,
            None,
        ),
        "world .logistics_transfer_quote( INTRUDER, &buffer_ledger, &MaterialL...",
    );
    for distance_km in [0, 100] {
        world.submit_action(Action::TransferMaterial {
            requester_agent_id: INTRUDER.into(),
            from_ledger: buffer_ledger.clone(),
            to_ledger: MaterialLedgerId::agent(INTRUDER),
            kind: "iron_ingot".into(),
            amount: 1,
            distance_km,
            priority: None,
            route_id: None,
            route_ids: Vec::new(),
            auto_reroute: false,
        });
    }
    world
        .step()
        .expect("reject unauthorized withdrawals from output-buffer ledger");
    assert_eq!(
        world.ledger_material_balance(&buffer_ledger, "iron_ingot"),
        3
    );
    assert_eq!(world.ledger_material_balance(&buffer_ledger, "slag"), 1);

    // Capture mid-run snapshot before dual clearance + factory build + replay test!
    let mid_snapshot = world.snapshot();
    let total_slag_before = total_material_across_world(&world, "slag");
    let total_elec_before = total_resource_across_world(&world, ResourceKind::Electricity);

    // 3. Path A: ClearByproductToSink clears 2 slag -> frees space so held batch (3 iron_ingot + 1 slag) auto-releases into smelter_site!
    let clear_cmd =
        CapabilityBackpressureCommandV1::ClearByproductToSink(ClearByproductToSinkRequestV1 {
            request_id: "req-runtime-clear-2".into(),
            factory_id: SMELTER_ID.into(),
            kind: "slag".into(),
            amount: 2,
        });
    world.submit_action(encode_capability_backpressure_body_action(
        OPERATOR, &clear_cmd,
    ));
    world
        .step()
        .expect("clear 2 slag and auto-release held buffer");

    let view_released = world
        .factory_capability_backpressure_view(OPERATOR, SMELTER_ID)
        .expect("smelter view after release");
    assert!(view_released.buffer_held.is_empty());
    // 3 - 2 + 1 released = 2 settled slag in smelter_site, 2 in waste-sink:site-smelter!
    assert_eq!(world.ledger_material_balance(&smelter_site, "slag"), 2);
    assert_eq!(
        world.ledger_material_balance(&site_waste_sink_ledger(SITE_SMELTER), "slag"),
        2
    );
    assert_eq!(
        world.ledger_material_balance(&smelter_site, "iron_ingot"),
        3
    );
    // ClearByproductToSink debits owner Electricity into treasury (0 net world Electricity loss).
    assert_eq!(
        total_resource_across_world(&world, ResourceKind::Electricity),
        total_elec_before
    );

    // Produce 6 more slag cleanly by expanding slag cap to 12 and running a 6-batch smelt, keeping tail journal 100% event-driven!
    let mut expanded_spec = OutputContainerSpec::standard_smelter();
    expanded_spec.per_kind_capacity.insert("slag".into(), 12);
    world.submit_action(encode_capability_backpressure_body_action(
        OPERATOR,
        &CapabilityBackpressureCommandV1::ConfigureFactoryOutputContainer {
            factory_id: SMELTER_ID.into(),
            spec: expanded_spec,
        },
    ));
    world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: OPERATOR.into(),
        factory_id: SMELTER_ID.into(),
        recipe_id: "recipe.smelter.iron_ingot".into(),
        plan: builtin_recipe_plan("recipe.smelter.iron_ingot", 6).expect("6-batch smelt"),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world
        .step()
        .expect("expand container and start 6-batch smelt");
    world
        .step()
        .expect("complete 6-batch smelt -> 8 settled slag");
    assert_eq!(world.ledger_material_balance(&smelter_site, "slag"), 8);

    // Failed BuildFactory target (missing profile) must reject atomically with zero slag deducted!
    world.submit_action(encode_capability_backpressure_body_action(
        OPERATOR,
        &CapabilityBackpressureCommandV1::BackfillSlagSubgrade(BackfillSlagSubgradeRequestV1 {
            request_id: "req-runtime-backfill-atomic-abort".into(),
            slag_ledger: smelter_site.clone(),
            consume_ledger: builder_ledger.clone(),
            target: BackfillTargetV1::BuildFactory {
                site_id: SITE_ASSEMBLER.into(),
                spec: factory_spec("factory.unregistered.99", "assembler", 8),
            },
            requested_structural_frame_offset: 2,
        }),
    ));
    world
        .step()
        .expect("atomic abort on invalid BuildFactory target");
    assert_eq!(world.ledger_material_balance(&smelter_site, "slag"), 8);

    // 4. Path B: BackfillSlagSubgrade consumes 8 slag -> subgrade-sink:site-smelter, offsetting 2 structural_frame (8 -> 6) on BuildFactory!
    let backfill_cmd =
        CapabilityBackpressureCommandV1::BackfillSlagSubgrade(BackfillSlagSubgradeRequestV1 {
            request_id: "req-runtime-backfill-build".into(),
            slag_ledger: smelter_site.clone(),
            consume_ledger: builder_ledger.clone(),
            target: BackfillTargetV1::BuildFactory {
                site_id: SITE_ASSEMBLER.into(),
                spec: factory_spec("factory.assembler.2", "assembler", 8),
            },
            requested_structural_frame_offset: 2,
        });
    world.submit_action(encode_capability_backpressure_body_action(
        OPERATOR,
        &backfill_cmd,
    ));
    world
        .step()
        .expect("execute slag subgrade backfill + FactoryBuildStarted");
    world.step().expect("complete factory.assembler.2 build");

    assert!(world.state().factories.contains_key("factory.assembler.2"));
    assert_eq!(world.ledger_material_balance(&smelter_site, "slag"), 0);
    assert_eq!(
        world.ledger_material_balance(&site_subgrade_sink_ledger(SITE_ASSEMBLER), "slag"),
        8
    );
    assert_eq!(
        world.ledger_material_balance(&builder_ledger, "structural_frame"),
        0
    );
    // Total slag (initial 4 + 6 newly smelted = 10: 2 in waste-sink + 8 in subgrade-sink) is 100% conserved,
    // and world Electricity decreased strictly by the 6-batch smelt sink (48) + StartOnlySink build (5) = 53!
    const SIX_BATCH_SMELT_PLUS_BUILD_SINK: i64 = 48 + 5;
    assert_eq!(
        total_material_across_world(&world, "slag"),
        total_slag_before + 6
    );
    assert_eq!(
        total_resource_across_world(&world, ResourceKind::Electricity),
        total_elec_before - SIX_BATCH_SMELT_PLUS_BUILD_SINK
    );

    // 5. Snapshot restore + tail journal replay produces bit-for-bit identical WorldState, and duplicate request_id retry is idempotent with zero ActionRejected events!
    let mut replayed =
        World::from_snapshot(mid_snapshot, world.journal().clone()).expect("replay tail");
    assert_eq!(replayed.state(), world.state());

    let retry_event_start = replayed.journal().events.len();
    replayed.submit_action(encode_capability_backpressure_body_action(
        OPERATOR, &clear_cmd,
    ));
    replayed.submit_action(encode_capability_backpressure_body_action(
        OPERATOR,
        &backfill_cmd,
    ));
    replayed
        .step()
        .expect("idempotent duplicate request_id retries after snapshot restore");
    assert!(
        !replayed.journal().events[retry_event_start..]
            .iter()
            .any(|e| matches!(
                e.body,
                WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
            )),
        "expected idempotent duplicate request_id retries to succeed without ActionRejected"
    );
    assert_eq!(
        total_material_across_world(&replayed, "slag"),
        total_slag_before + 6
    );
    assert_eq!(
        total_resource_across_world(&replayed, ResourceKind::Electricity),
        total_elec_before - SIX_BATCH_SMELT_PLUS_BUILD_SINK
    );
}

#[test]
fn concurrent_module_rack_completions_after_container_shrink_auto_drain_fitting_batch() {
    let mut world = setup_runtime_industrial_world();
    let smelter_site = MaterialLedgerId::site(SITE_SMELTER);

    for (kind, amount) in [("iron_ore", 20), ("carbon_fuel", 10), ("module_rack", 1)] {
        world
            .set_ledger_material_balance(smelter_site.clone(), kind, amount)
            .expect("seed smelter site");
    }

    let mut initial_spec = OutputContainerSpec::standard_smelter();
    initial_spec.per_kind_capacity.insert("slag".into(), 2);
    world.submit_action(encode_capability_backpressure_body_action(
        OPERATOR,
        &CapabilityBackpressureCommandV1::ConfigureFactoryOutputContainer {
            factory_id: SMELTER_ID.into(),
            spec: initial_spec,
        },
    ));
    world.submit_action(encode_capability_backpressure_body_action(
        OPERATOR,
        &CapabilityBackpressureCommandV1::CommissionCapability {
            request_id: "req-smelter-rack-concurrent".into(),
            consume_ledger: smelter_site.clone(),
            host_target: CapabilityHostTarget::Factory {
                factory_id: SMELTER_ID.into(),
            },
            kind: CapabilityItemKind::ModuleRack,
            service_units_override: None,
        },
    ));
    world.step().expect("configure container + mount rack");

    let mut concurrent_plan =
        builtin_recipe_plan("recipe.smelter.iron_ingot", 1).expect("1-batch smelt");
    concurrent_plan.duration_ticks = 2;
    for _ in 0..2 {
        world.submit_action(Action::ScheduleRecipe {
            requester_agent_id: OPERATOR.into(),
            factory_id: SMELTER_ID.into(),
            recipe_id: "recipe.smelter.iron_ingot".into(),
            plan: concurrent_plan.clone(),
            logistics_route_ids: Vec::new(),
            logistics_path_ids: Vec::new(),
        });
    }
    world.step().expect("start 2 concurrent smelt jobs");
    assert_eq!(world.state().pending_recipe_jobs.len(), 2);

    // Shrink slag capacity 2 -> 1 mid-flight while both jobs are running.
    let mut shrunk_spec = OutputContainerSpec::standard_smelter();
    shrunk_spec.per_kind_capacity.insert("slag".into(), 1);
    world.submit_action(encode_capability_backpressure_body_action(
        OPERATOR,
        &CapabilityBackpressureCommandV1::ConfigureFactoryOutputContainer {
            factory_id: SMELTER_ID.into(),
            spec: shrunk_spec,
        },
    ));
    world.step().expect("shrink slag cap 2 -> 1");
    world.step().expect("complete both concurrent jobs");

    // One fitting batch must auto-drain into smelter_site (slag = 1, iron_ingot = 3), while the 2nd remains safely parked!
    let view = world
        .factory_capability_backpressure_view(OPERATOR, SMELTER_ID)
        .expect("smelter view");
    assert_eq!(view.buffer_held.len(), 1);
    assert_eq!(world.ledger_material_balance(&smelter_site, "slag"), 1);
    assert_eq!(
        world.ledger_material_balance(&smelter_site, "iron_ingot"),
        3
    );

    // Freeing space via ordinary TransferMaterial also auto-drains the remaining held batch!
    world.submit_action(Action::TransferMaterial {
        requester_agent_id: OPERATOR.into(),
        from_ledger: smelter_site.clone(),
        to_ledger: MaterialLedgerId::agent(OPERATOR),
        kind: "slag".into(),
        amount: 1,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    world
        .step()
        .expect("ordinary transfer frees space and drains 2nd held batch");
    let view_after_transfer = world
        .factory_capability_backpressure_view(OPERATOR, SMELTER_ID)
        .expect("smelter view after transfer drain");
    assert!(view_after_transfer.buffer_held.is_empty());
    assert_eq!(world.ledger_material_balance(&smelter_site, "slag"), 1);
    assert_eq!(
        world.ledger_material_balance(&smelter_site, "iron_ingot"),
        6
    );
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
