use crate::{
    Action, ActionId, AgentLocationAuthorityV1, CausedBy, DomainEvent,
    FactoryConstructionPowerMode, FactoryConstructionPowerProfileV1, FactoryProfileV1,
    FactorySiteAuthorityV1, LocationAnchorV1, MaterialLedgerId, RejectReason, World,
    WorldEventBody, WorldTime,
};
use oasis7_agent_api::conflict_logistics::*;
use oasis7_agent_api::spatial_beacon::*;
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_agent_api::world_geometry::{CHUNK_SIZE_X_CM, ChunkCoord};
use oasis7_agent_api::world_quote::progression_factory_spec;
use oasis7_wasm_abi::{
    FactoryModuleSpec, MaterialDefaultPriority, MaterialProfileV1, MaterialStack,
    MaterialTransportLossClass, ModuleStateUpdate, RecipeExecutionPlan,
};
use oasis7_world_state::state::PowerPlantTickSettlementOutcome;
fn chunk_pos(cx: i32, cy: i32) -> GeoPos {
    GeoPos {
        x_cm: (cx as i64) * CHUNK_SIZE_X_CM + 1_000,
        y_cm: (cy as i64) * CHUNK_SIZE_X_CM + 1_000,
        z_cm: 0,
    }
}

fn crisis_v2(
    id: &str,
    anchor: SpatialCrisisAnchor,
    ft: u64,
    lead: u64,
    af: u64,
    au: u64,
    m: CrisisRuleModifier,
) -> CrisisInstanceV2 {
    CrisisInstanceV2::new_checked(id, "solar_storm", 2, anchor, ft, lead, af, au, m, ft).unwrap()
}
fn mod_bps(rl_mult: u32, rl_km: u32, pwr_att: u32, wear: u32) -> CrisisRuleModifier {
    CrisisRuleModifier {
        route_loss_multiplier_bps: rl_mult,
        route_loss_surcharge_bps_per_km: rl_km,
        power_attenuation_bps: pwr_att,
        ambient_wear_multiplier_bps: wear,
    }
}
fn post_cmd(
    req: &str,
    bid: &str,
    site: &str,
    ledger: MaterialLedgerId,
    side: EscrowBeaconSide,
    kind: &str,
    qty: i64,
    cur: EscrowSettlementCurrency,
    price: i64,
    exp: u64,
) -> Action {
    encode_site_beacon_body_action(
        "maker",
        &SiteBeaconCommandV1::PostSiteBeacon {
            request_id: req.into(),
            beacon_id: bid.into(),
            site_id: site.into(),
            maker_material_ledger: ledger,
            side,
            material_kind: kind.into(),
            qty,
            settlement_currency: cur,
            unit_price_electricity_or_oc: price,
            expires_at_tick: exp,
        },
    )
    .unwrap()
}
fn fill_cmd(
    actor: &str,
    req: &str,
    site: &str,
    bid: &str,
    rev: u64,
    ledger: MaterialLedgerId,
) -> Action {
    fill_cmd(actor, req, site, bid, rev, ledger)
}

fn form_all(w: &mut World, prop: &str, id: &str, members: &[&str]) {
    w.submit_action(Action::FormAlliance {
        proposer_agent_id: prop.into(),
        alliance_id: id.into(),
        members: members.iter().map(|s| (*s).to_string()).collect(),
        charter: id.into(),
    });
}
fn decl_war(w: &mut World, init: &str, wid: &str, agg: &str, def: &str) {
    w.submit_action(Action::DeclareWar {
        initiator_agent_id: init.into(),
        war_id: wid.into(),
        aggressor_alliance_id: agg.into(),
        defender_alliance_id: def.into(),
        objective: "cp".into(),
        intensity: 1,
    });
}

fn mount_drone(
    reg: &mut oasis7_agent_api::capability_backpressure::CapabilityBackpressureRegistryV1,
    slot_id: &str,
    owner: &str,
    hk: &str,
    hid: &str,
    active: bool,
) {
    use oasis7_agent_api::capability_backpressure::{MountedCapabilityKind, MountedCapabilitySlot};
    reg.mounted_slots.insert(
        slot_id.into(),
        MountedCapabilitySlot {
            slot_id: slot_id.into(),
            owner_agent_id: owner.into(),
            host_kind: hk.into(),
            host_id: hid.into(),
            capability_kind: MountedCapabilityKind::LogisticsDrone,
            mounted_at_tick: 1,
            active,
        },
    );
}
fn reg_agents(world: &mut World, specs: &[(&str, i32, i32)]) {
    for &(id, cx, cy) in specs {
        world.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: chunk_pos(cx, cy),
        });
    }
    world.step().expect("register agents");
}
fn seed_mat(world: &mut World, ledger: MaterialLedgerId, kind: &str, amount: i64) {
    world
        .set_ledger_material_balance(ledger, kind, amount)
        .unwrap();
}
fn seed_res(world: &mut World, agent: &str, kind: ResourceKind, amount: i64) {
    world
        .set_agent_resource_balance(agent, kind, amount)
        .unwrap();
}
fn form_alliance(world: &mut World, proposer: &str, alliance_id: &str, members: &[&str]) {
    world.submit_action(Action::FormAlliance {
        proposer_agent_id: proposer.into(),
        alliance_id: alliance_id.into(),
        members: members.iter().map(|m| (*m).into()).collect(),
        charter: alliance_id.into(),
    });
}
fn declare_war(world: &mut World, (actor, war_id): (&str, &str), (agg, def): (&str, &str)) {
    world.submit_action(Action::DeclareWar {
        initiator_agent_id: actor.into(),
        war_id: war_id.into(),
        aggressor_alliance_id: agg.into(),
        defender_alliance_id: def.into(),
        objective: "cp".into(),
        intensity: 1,
    });
}
fn post_sell_beacon(
    world: &mut World,
    (maker, req_id, beacon_id): (&str, &str, &str),
    (site_id, kind): (&str, &str),
    (qty, price, expires_at_tick): (i64, i64, WorldTime),
) -> ActionId {
    world.submit_action(encode_site_beacon_body_action(
        maker,
        &SiteBeaconCommandV1::PostSiteBeacon {
            request_id: req_id.into(),
            beacon_id: beacon_id.into(),
            site_id: site_id.into(),
            maker_material_ledger: MaterialLedgerId::site(site_id),
            side: EscrowBeaconSide::SellMaterial,
            material_kind: kind.into(),
            qty,
            settlement_currency: EscrowSettlementCurrency::Electricity,
            unit_price_electricity_or_oc: price,
            expires_at_tick,
        },
    ))
}
fn fulfill_beacon(
    world: &mut World,
    (taker, req_id): (&str, &str),
    (site_id, beacon_id): (&str, &str),
    (expected_revision, fill_qty): (u64, i64),
) -> ActionId {
    world.submit_action(encode_site_beacon_body_action(
        taker,
        &SiteBeaconCommandV1::FulfillSiteBeacon {
            request_id: req_id.into(),
            site_id: site_id.into(),
            beacon_id: beacon_id.into(),
            taker_material_ledger: MaterialLedgerId::agent(taker),
            expected_revision,
            fill_qty,
        },
    ))
}
fn deliver_cp(
    world: &mut World,
    (war_id, cp_id, rcpt): (&str, &str, &str),
    agent: &str,
    (alloy, parts, elec): (i64, i64, i64),
    vendor: Option<&str>,
) -> Result<oasis7_world_state::CheckpointSupplyIngestOutcomeV1, crate::WorldError> {
    world.deliver_physical_supply_to_conflict_checkpoint(
        war_id,
        cp_id,
        rcpt,
        agent,
        &MaterialLedgerId::agent(agent),
        alloy,
        parts,
        elec,
        vendor.map(Into::into),
    )
}
fn seed_site(
    world: &mut World,
    (loc, site): (&str, &str),
    chunk: (i32, i32),
    material: FragmentMaterialKind,
    owner: &str,
    peers: &[&str],
) {
    world
        .set_location_anchor(LocationAnchorV1 {
            location_id: loc.into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        })
        .unwrap();
    for id in std::iter::once(&owner).chain(peers.iter()) {
        let rev = world
            .state()
            .agent_location_authorities
            .get(*id)
            .map_or(1, |a| a.authority_revision + 1);
        world
            .set_agent_location_authority(AgentLocationAuthorityV1 {
                agent_id: (*id).into(),
                location_id: loc.into(),
                active: true,
                authority_revision: rev,
                effective_at: 0,
            })
            .unwrap();
    }
    world
        .set_factory_site_authority(FactorySiteAuthorityV1 {
            site_id: site.into(),
            location_id: loc.into(),
            owner_agent_id: owner.into(),
            authorized_agent_ids: Vec::new(),
            chunk_ready: true,
            active: true,
            authority_revision: 1,
            registered_at: 0,
        })
        .unwrap();
    world
        .bind_site_fragment_environment(SiteFragmentEnvironmentBindingV1 {
            site_id: site.into(),
            location_id: loc.into(),
            chunk_coord: ChunkCoord {
                x: chunk.0,
                y: chunk.1,
                z: 0,
            },
            fragment_id: None,
            material,
            is_micro_depot: site.contains("depot"),
            manifest_version: 1,
        })
        .unwrap();
}
fn build_ready_factory(world: &mut World, builder: &str, site_id: &str, spec: FactoryModuleSpec) {
    let builder_ledger = MaterialLedgerId::agent(builder);
    for stack in &spec.build_cost {
        seed_mat(world, builder_ledger.clone(), &stack.kind, stack.amount);
    }
    let prev = world
        .agent_resource_balance(builder, ResourceKind::Electricity)
        .unwrap_or(0);
    seed_res(world, builder, ResourceKind::Electricity, prev + 30);
    world
        .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
            factory_id: spec.factory_id.clone(),
            factory_kind: spec.factory_id.clone(),
            source_module_id: None,
            electricity_amount: 10,
            mode: FactoryConstructionPowerMode::StartOnlySink,
            authority_revision: 1,
            active: true,
        })
        .unwrap();
    world
        .upsert_factory_profile(FactoryProfileV1 {
            factory_id: spec.factory_id.clone(),
            tier: spec.tier,
            recipe_slots: spec.recipe_slots,
            tags: spec.tags.clone(),
        })
        .unwrap();
    world.submit_action(Action::BuildFactory {
        builder_agent_id: builder.into(),
        site_id: site_id.into(),
        spec,
    });
    world.step().unwrap();
    world.step().unwrap();
}
#[test]
fn runtime_fragment_material_decay_and_spatial_crisis_forecast_zero_loss_vs_active_window() {
    let mut world = World::new();
    reg_agents(
        &mut world,
        &[("op-sil", 0, 0), ("op-met", 2, 0), ("obs-far", 12, 12)],
    );
    seed_site(
        &mut world,
        ("loc-sil", "site-sil"),
        (0, 0),
        FragmentMaterialKind::Silicate,
        "op-sil",
        &[],
    );
    seed_site(
        &mut world,
        ("loc-met", "site-met"),
        (2, 0),
        FragmentMaterialKind::Metal,
        "op-met",
        &[],
    );
    seed_site(
        &mut world,
        ("loc-far", "site-far"),
        (12, 12),
        FragmentMaterialKind::Carbon,
        "obs-far",
        &[],
    );
    let mut spec_sil = progression_factory_spec(
        oasis7_agent_api::world_quote::FACTORY_KIND_RADIATION_POWER_MK1,
        "plant-sil",
    )
    .unwrap();
    spec_sil.build_time_ticks = 1;
    spec_sil.recipe_slots = 2;
    spec_sil.maintenance_per_tick = 2;
    let mut spec_met = spec_sil.clone();
    spec_met.factory_id = "plant-met".into();
    build_ready_factory(&mut world, "op-sil", "site-sil", spec_sil);
    build_ready_factory(&mut world, "op-met", "site-met", spec_met);
    let iron_plan = RecipeExecutionPlan {
        accepted_batches: 1,
        consume: Vec::new(),
        produce: vec![MaterialStack::new("iron_ore", 10)],
        byproducts: Vec::new(),
        power_required: 2,
        duration_ticks: 1,
        reject_reason: None,
    };
    for (actor, fac) in [("op-sil", "plant-sil"), ("op-met", "plant-met")] {
        world.submit_action(Action::ScheduleRecipe {
            requester_agent_id: actor.into(),
            factory_id: fac.into(),
            recipe_id: "recipe.miner.extract_iron_ore".into(),
            plan: iron_plan.clone(),
            logistics_route_ids: Vec::new(),
            logistics_path_ids: Vec::new(),
        });
    }
    let barren_id = world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: "op-met".into(),
        factory_id: "plant-met".into(),
        recipe_id: "recipe.miner.extract_water_ice_fuel".into(),
        plan: RecipeExecutionPlan {
            produce: vec![MaterialStack::new("water_ice_fuel", 2)],
            ..iron_plan
        },
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().unwrap();
    assert!(world.journal().events.iter().any(|ev| {
        ev.caused_by == Some(CausedBy::Action(barren_id))
            && matches!(
                &ev.body,
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    reason: RejectReason::RuleDenied { .. },
                    ..
                })
            )
    }));
    world.step().unwrap();
    let sil_out = world.state().factories["plant-sil"].output_ledger.clone();
    let met_out = world.state().factories["plant-met"].output_ledger.clone();
    assert_eq!(world.ledger_material_balance(&sil_out, "iron_ore"), 7);
    assert_eq!(world.ledger_material_balance(&met_out, "iron_ore"), 15);
    let (dur_sil, dur_met) = (
        world.state().factories["plant-sil"].durability_ppm,
        world.state().factories["plant-met"].durability_ppm,
    );
    world.step().unwrap();
    assert_eq!(
        dur_sil - world.state().factories["plant-sil"].durability_ppm,
        2_000
    );
    assert_eq!(
        dur_met - world.state().factories["plant-met"].durability_ppm,
        6_000
    );
    world
        .upsert_material_profile(MaterialProfileV1 {
            kind: "hardware_part".into(),
            tier: 2,
            category: "component".into(),
            stack_limit: 500,
            transport_loss_class: MaterialTransportLossClass::Low,
            decay_bps_per_tick: 0,
            default_priority: MaterialDefaultPriority::Standard,
        })
        .unwrap();
    seed_mat(
        &mut world,
        MaterialLedgerId::site("site-met"),
        "hardware_part",
        200,
    );
    let now = world.state().time;
    let active_from = now + 3;
    let crisis = CrisisInstanceV2::new_checked(
        "crisis-rad-met",
        "radiation_flare",
        3,
        SpatialCrisisAnchor::Chunk(ChunkCoord { x: 2, y: 0, z: 0 }),
        now,
        3,
        active_from,
        active_from + 4,
        CrisisRuleModifier {
            route_loss_multiplier_bps: 30_000,
            route_loss_surcharge_bps_per_km: 40,
            power_attenuation_bps: 5_000,
            ambient_wear_multiplier_bps: 20_000,
        },
        now,
    )
    .unwrap();
    world.register_spatial_crisis_v2(crisis).unwrap();
    seed_mat(
        &mut world,
        MaterialLedgerId::agent("obs-far"),
        "sensor_pack",
        5,
    );
    assert_eq!(world.visible_spatial_crises_for_agent("op-met", 1).len(), 1);
    assert!(
        world
            .visible_spatial_crises_for_agent("obs-far", 1)
            .is_empty()
    );
    world
        .register_mounted_sensor_pack("slot-sensor-far", "obs-far", Some("site-far".into()))
        .unwrap();
    let far_forecast = world.visible_spatial_crises_for_agent("obs-far", 1);
    assert_eq!(
        far_forecast[0].visibility_source,
        CrisisForecastVisibilitySource::MountedSensorPack
    );
    assert!(!far_forecast[0].current_tick_inflicts_loss);
    let site_met = MaterialLedgerId::site("site-met");
    let obs_far = MaterialLedgerId::agent("obs-far");
    let fq = world
        .logistics_transfer_quote(
            "op-met",
            &site_met,
            &obs_far,
            "hardware_part",
            100,
            10,
            None,
        )
        .unwrap();
    assert_eq!(fq.loss_bps, 5);
    let dur = world.state().factories["plant-met"].durability_ppm;
    let PowerPlantTickSettlementOutcome::Credited(fc) = world
        .plan_power_plant_settlement_with_spatial_crises(
            "plant-met",
            dur,
            dur - 6_000,
            "depreciation_tick",
        )
    else {
        panic!("expected credited radiothermal preview");
    };
    assert_eq!(fc.electricity_credited, 12);
    while world.state().time < active_from {
        let prev = world.state().factories["plant-met"].durability_ppm;
        world.step().unwrap();
        let exp = if world.state().time < active_from {
            6_000
        } else {
            12_000
        };
        assert_eq!(
            prev - world.state().factories["plant-met"].durability_ppm,
            exp
        );
    }
    let aq = world
        .logistics_transfer_quote(
            "op-met",
            &site_met,
            &obs_far,
            "hardware_part",
            100,
            10,
            None,
        )
        .unwrap();
    assert_eq!(aq.loss_bps, 5 * 3 + 40);
    assert!(aq.expected_loss_amount > fq.expected_loss_amount);
    let dur = world.state().factories["plant-met"].durability_ppm;
    let PowerPlantTickSettlementOutcome::Credited(ac) = world
        .plan_power_plant_settlement_with_spatial_crises(
            "plant-met",
            dur,
            dur - 12_000,
            "depreciation_tick",
        )
    else {
        panic!("expected attenuated radiothermal preview");
    };
    assert_eq!(ac.electricity_credited, 6);
    world.submit_action(Action::TransferMaterial {
        requester_agent_id: "op-met".into(),
        from_ledger: site_met,
        to_ledger: obs_far.clone(),
        kind: "hardware_part".into(),
        amount: 100,
        distance_km: 10,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    world.step().unwrap();
    world.step().unwrap();
    assert_eq!(
        world.ledger_material_balance(&obs_far, "hardware_part"),
        aq.expected_received_amount
    );
}
#[test]
fn runtime_escrow_beacon_body_actions_enforce_lock_single_fill_cas_expiry_and_journal_replay() {
    let mut world = World::new();
    reg_agents(
        &mut world,
        &[
            ("maker", 1, 1),
            ("taker-a", 1, 1),
            ("taker-b", 1, 1),
            ("remote", 9, 9),
        ],
    );
    seed_site(
        &mut world,
        ("loc-depot", "site-micro-depot-alpha"),
        (1, 1),
        FragmentMaterialKind::Silicate,
        "maker",
        &["taker-a", "taker-b"],
    );
    seed_site(
        &mut world,
        ("loc-remote", "site-remote"),
        (9, 9),
        FragmentMaterialKind::Silicate,
        "remote",
        &[],
    );
    for id in ["maker", "taker-a", "taker-b", "remote"] {
        seed_res(&mut world, id, ResourceKind::Electricity, 100);
    }
    let depot = MaterialLedgerId::site("site-micro-depot-alpha");
    seed_mat(&mut world, depot.clone(), "hardware_part", 10);
    let baseline = world.snapshot();
    let exp = world.state().time + 5;
    post_sell_beacon(
        &mut world,
        ("maker", "req-post-1", "beacon-alpha-1"),
        ("site-micro-depot-alpha", "hardware_part"),
        (8, 5, exp),
    );
    world.step().unwrap();
    assert_eq!(world.ledger_material_balance(&depot, "hardware_part"), 2);
    let ds_id = world.submit_action(Action::TransferMaterial {
        requester_agent_id: "maker".into(),
        from_ledger: depot.clone(),
        to_ledger: MaterialLedgerId::site("site-remote"),
        kind: "hardware_part".into(),
        amount: 5,
        distance_km: 100,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    let rem_id = fulfill_beacon(
        &mut world,
        ("remote", "req-fill-remote"),
        ("site-micro-depot-alpha", "beacon-alpha-1"),
        (1, 5),
    );
    fulfill_beacon(
        &mut world,
        ("taker-a", "req-fill-a"),
        ("site-micro-depot-alpha", "beacon-alpha-1"),
        (1, 5),
    );
    let cas_id = fulfill_beacon(
        &mut world,
        ("taker-b", "req-fill-b-stale"),
        ("site-micro-depot-alpha", "beacon-alpha-1"),
        (1, 3),
    );
    world.step().unwrap();
    for rid in [ds_id, rem_id, cas_id] {
        assert!(world.journal().events.iter().any(|ev| {
            ev.caused_by == Some(CausedBy::Action(rid))
                && matches!(
                    ev.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                )
        }));
    }
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::agent("taker-a"), "hardware_part"),
        5
    );
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::agent("taker-b"), "hardware_part"),
        0
    );
    assert_eq!(
        world.agent_resource_balance("maker", ResourceKind::Electricity),
        Ok(125)
    );
    assert_eq!(
        world.agent_resource_balance("taker-a", ResourceKind::Electricity),
        Ok(75)
    );
    assert_eq!(
        world
            .site_beacon_fulfilled_receipts_for_party("maker")
            .len(),
        1
    );
    assert_eq!(
        world
            .site_beacon_fulfilled_receipts_for_party("taker-a")
            .len(),
        1
    );
    while world.state().time < exp {
        world.step().unwrap();
    }
    assert_eq!(world.ledger_material_balance(&depot, "hardware_part"), 5);
    assert!(
        world
            .readable_site_beacons_for_agent("taker-b", 1)
            .is_empty()
    );
    let replayed = World::from_snapshot(baseline, world.journal().clone()).unwrap();
    assert_eq!(
        replayed.state().spatial_beacon_registry().unwrap(),
        world.state().spatial_beacon_registry().unwrap()
    );
    assert_eq!(replayed.ledger_material_balance(&depot, "hardware_part"), 5);
}
#[test]
fn runtime_conflict_checkpoint_pool_enforces_starvation_tie_defender_holds_and_supplier_isolation()
{
    let mut lw = World::new();
    reg_agents(
        &mut lw,
        &[
            ("a1", 0, 0),
            ("a2", 1, 0),
            ("a3", 2, 0),
            ("a4", 3, 0),
            ("d1", 4, 0),
            ("d2", 5, 0),
        ],
    );
    assert_eq!(
        lw.active_conflict_settlement_profile(),
        ConflictSettlementProfileV1::LegacyCoreDefer
    );
    form_alliance(&mut lw, "a1", "alliance.red", &["a2", "a3", "a4"]);
    form_alliance(&mut lw, "d1", "alliance.blue", &["d2"]);
    lw.step().unwrap();
    seed_res(&mut lw, "a1", ResourceKind::Electricity, 100);
    seed_res(&mut lw, "a1", ResourceKind::Data, 100);
    declare_war(
        &mut lw,
        ("a1", "war.legacy"),
        ("alliance.red", "alliance.blue"),
    );
    lw.step().unwrap();
    while lw.state().wars["war.legacy"].active {
        lw.step().unwrap();
    }
    assert_eq!(
        lw.state().wars["war.legacy"].winner_alliance_id.as_deref(),
        Some("alliance.red")
    );
    let mut world = World::new();
    reg_agents(
        &mut world,
        &[
            ("a1", 0, 0),
            ("a2", 0, 0),
            ("a3", 0, 0),
            ("a4", 0, 0),
            ("d1", 0, 0),
            ("d2", 0, 0),
            ("vendor-solo", 0, 0),
        ],
    );
    seed_site(
        &mut world,
        ("loc-cp", "site-cp-1"),
        (0, 0),
        FragmentMaterialKind::Metal,
        "d1",
        &["a1", "a2", "a3", "a4", "d2", "vendor-solo"],
    );
    seed_site(
        &mut world,
        ("loc-cp", "site-vendor-depot"),
        (0, 0),
        FragmentMaterialKind::Metal,
        "vendor-solo",
        &["a1"],
    );
    seed_site(
        &mut world,
        ("loc-home-red", "site-red-warehouse"),
        (7, 7),
        FragmentMaterialKind::Silicate,
        "a2",
        &[],
    );
    for id in ["a1", "d1", "vendor-solo"] {
        let rev = world.state().agent_location_authorities[id].authority_revision + 1;
        world
            .set_agent_location_authority(AgentLocationAuthorityV1 {
                agent_id: id.into(),
                location_id: "loc-cp".into(),
                active: true,
                authority_revision: rev,
                effective_at: 0,
            })
            .unwrap();
        seed_res(&mut world, id, ResourceKind::Electricity, 150);
        seed_res(&mut world, id, ResourceKind::Data, 150);
    }
    seed_mat(
        &mut world,
        MaterialLedgerId::site("site-red-warehouse"),
        "alloy_plate",
        9_000,
    );
    seed_mat(
        &mut world,
        MaterialLedgerId::agent("a1"),
        "logistics_drone",
        50,
    );
    seed_mat(
        &mut world,
        MaterialLedgerId::site("site-vendor-depot"),
        "hardware_part",
        6,
    );
    let v_exp = world.state().time + 20;
    post_sell_beacon(
        &mut world,
        ("vendor-solo", "req-vendor-post", "beacon-vendor-1"),
        ("site-vendor-depot", "hardware_part"),
        (4, 3, v_exp),
    );
    world.step().unwrap();
    fulfill_beacon(
        &mut world,
        ("a1", "req-a1-buy"),
        ("site-vendor-depot", "beacon-vendor-1"),
        (1, 4),
    );
    world.step().unwrap();
    form_alliance(&mut world, "a1", "alliance.red", &["a2", "a3", "a4"]);
    form_alliance(&mut world, "d1", "alliance.blue", &["d2"]);
    world.step().unwrap();
    world
        .set_versioned_conflict_settlement_profile(
            ConflictSettlementProfileV1::CheckpointLogisticsV1,
        )
        .unwrap();
    declare_war(
        &mut world,
        ("a1", "war.starved"),
        ("alliance.red", "alliance.blue"),
    );
    world.step().unwrap();
    let inst = world
        .open_governed_conflict_for_war("war.starved", "branch-main", 2, &["site-cp-1".into()], 15)
        .unwrap();
    assert!(inst.is_isolated_non_participant("vendor-solo"));
    let vendor_elec = world
        .agent_resource_balance("vendor-solo", ResourceKind::Electricity)
        .unwrap();
    deliver_cp(
        &mut world,
        ("war.starved", "site-cp-1", "rcpt-starved-1"),
        "a1",
        (0, 2, 0),
        Some("vendor-solo"),
    )
    .unwrap();
    assert!(
        deliver_cp(
            &mut world,
            ("war.starved", "site-cp-1", "rcpt-starved-1"),
            "a1",
            (0, 2, 5),
            Some("vendor-solo"),
        )
        .is_err()
    );
    let win1 = world
        .advance_governed_conflict_checkpoint_window("war.starved")
        .unwrap();
    assert_eq!(
        win1["site-cp-1"],
        CheckpointWindowStatusV1::SupplyStarvedStreakBroken
    );
    seed_mat(&mut world, MaterialLedgerId::agent("a1"), "alloy_plate", 20);
    for r in ["rcpt-s-w2", "rcpt-s-w3"] {
        deliver_cp(
            &mut world,
            ("war.starved", "site-cp-1", r),
            "a1",
            (8, 0, 0),
            None,
        )
        .unwrap();
        let w = world
            .advance_governed_conflict_checkpoint_window("war.starved")
            .unwrap();
        assert_eq!(
            w["site-cp-1"],
            CheckpointWindowStatusV1::AttackerControlSustained
        );
    }
    while world.state().wars["war.starved"].active {
        world.step().unwrap();
    }
    let cs = &world.state().wars["war.starved"];
    assert_eq!(cs.winner_alliance_id.as_deref(), Some("alliance.blue"));
    assert!(
        cs.settlement_summary
            .as_deref()
            .unwrap_or_default()
            .contains("defender_holds_status_quo")
    );
    assert!(
        !cs.participant_outcomes
            .iter()
            .any(|o| o.agent_id == "vendor-solo")
    );
    assert_eq!(
        world.agent_resource_balance("vendor-solo", ResourceKind::Electricity),
        Ok(vendor_elec)
    );
    let ia = &world
        .state()
        .conflict_logistics_registry()
        .unwrap()
        .instances["war.starved"];
    assert_eq!(
        ia.resolution,
        Some(ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo)
    );
    assert!(!ia.tenure_transferred && ia.is_isolated_non_participant("vendor-solo"));
    world
        .append_event(
            WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                module_id: "m4.capability_backpressure.v1".into(),
                trace_id: "seed-mounted-drone-a1".into(),
                state: br#"{"mounted_slots":{"slot-drone-a1":{"owner_id":"a1","host_target":{"target_kind":"site","site_id":"site-cp-1"},"kind":"logistics_drone","status":{"state":"active"},"remaining_service_units":3},"slot-drone-remote":{"owner_id":"a1","host_target":{"target_kind":"site","site_id":"site-red-warehouse"},"kind":"logistics_drone","status":{"state":"active"},"remaining_service_units":3}}}"#.to_vec(),
            }),
            None,
        )
        .unwrap();
    seed_mat(&mut world, MaterialLedgerId::agent("a1"), "alloy_plate", 10);
    seed_mat(&mut world, MaterialLedgerId::agent("d1"), "alloy_plate", 10);
    seed_res(&mut world, "a1", ResourceKind::Electricity, 150);
    seed_res(&mut world, "a1", ResourceKind::Data, 150);
    declare_war(
        &mut world,
        ("a1", "war.tied"),
        ("alliance.red", "alliance.blue"),
    );
    world.step().unwrap();
    world
        .open_governed_conflict_for_war("war.tied", "branch-main", 1, &["site-cp-1".into()], 15)
        .unwrap();
    deliver_cp(
        &mut world,
        ("war.tied", "site-cp-1", "rcpt-tie-atk"),
        "a1",
        (6, 0, 2),
        None,
    )
    .unwrap();
    let dup = deliver_cp(
        &mut world,
        ("war.tied", "site-cp-1", "rcpt-tie-atk-drone-spam"),
        "a1",
        (0, 0, 0),
        None,
    )
    .unwrap();
    assert_eq!(
        dup,
        oasis7_world_state::CheckpointSupplyIngestOutcomeV1::ZeroEligiblePhysicalUnits
    );
    assert_eq!(
        world
            .state()
            .conflict_logistics_registry()
            .unwrap()
            .instances["war.tied"]
            .checkpoints["site-cp-1"]
            .attacker_delivered_units,
        32
    );
    deliver_cp(
        &mut world,
        ("war.tied", "site-cp-1", "rcpt-tie-def"),
        "d1",
        (8, 0, 0),
        None,
    )
    .unwrap();
    let tw = world
        .advance_governed_conflict_checkpoint_window("war.tied")
        .unwrap();
    assert_eq!(
        tw["site-cp-1"],
        CheckpointWindowStatusV1::DefenderHeldStreakBroken
    );
    while world.state().wars["war.tied"].active {
        world.step().unwrap();
    }
    assert_eq!(
        world.state().wars["war.tied"].winner_alliance_id.as_deref(),
        Some("alliance.blue")
    );
    assert_eq!(
        world
            .state()
            .conflict_logistics_registry()
            .unwrap()
            .instances["war.tied"]
            .resolution,
        Some(ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo)
    );
}
#[test]
fn runtime_escrow_beacon_expiry_runs_under_module_driven_gameplay_ticks() {
    use oasis7_wasm_abi::{
        ModuleCallFailure, ModuleCallRequest, ModuleManifest, ModuleOutput, ModuleRecord,
        ModuleRegistry, ModuleSandbox,
    };
    struct CompetingWarGameplaySandbox;
    impl ModuleSandbox for CompetingWarGameplaySandbox {
        fn call(&mut self, req: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
            let emits = if req.trace_id.starts_with("tick-") {
                vec![oasis7_wasm_abi::ModuleEmit {
                    kind: "gameplay.lifecycle.directives".into(),
                    payload: serde_json::from_str(r#"{"directives":[{"type":"war_conclude","war_id":"war.m5.gov","winner_alliance_id":"alliance.red","loser_alliance_id":"alliance.blue","aggressor_score":999,"defender_score":10,"summary":"legacy m5 override attempt","participant_outcomes":[]}]}"#).unwrap(),
                }]
            } else {
                Vec::new()
            };
            Ok(ModuleOutput {
                new_state: None,
                effects: Vec::new(),
                emits,
                tick_lifecycle: None,
                output_bytes: 0,
            })
        }
    }
    let mut world = World::new();
    reg_agents(&mut world, &[("maker-m5", 0, 0)]);
    seed_site(
        &mut world,
        ("loc-m5", "site-m5-depot"),
        (0, 0),
        FragmentMaterialKind::Silicate,
        "maker-m5",
        &[],
    );
    let depot = MaterialLedgerId::site("site-m5-depot");
    seed_mat(&mut world, depot.clone(), "hardware_part", 6);
    let bytes =
        hex::decode("0061736d0100000001040160000003020100070a010672656475636500000a040102000b")
            .unwrap();
    let hash = crate::util::sha256_hex(&bytes);
    world
        .register_module_artifact(hash.clone(), &bytes)
        .unwrap();
    let manifest: ModuleManifest = serde_json::from_value(serde_json::json!({
        "module_id":"m5.test.tick.noop","name":"Noop","version":"0.1.0","kind":"reducer","role":"gameplay",
        "wasm_hash":hash,"interface_version":"wasm-1",
        "abi_contract":{"abi_version":1,"input_schema":"gameplay.input@1","output_schema":"gameplay.output@1","gameplay":{"kind":"crisis","game_modes":["sandbox"],"min_players":1}},
        "exports":["reduce"],"subscriptions":[{"event_kinds":[],"action_kinds":[],"stage":"tick"}],
        "required_caps":[],"limits":{"max_mem_bytes":65536,"max_gas":10000,"max_call_rate":8,"max_output_bytes":1024,"max_effects":0,"max_emits":2}
    })).unwrap();
    world.module_registry.records.insert(
        ModuleRegistry::record_key("m5.test.tick.noop", "0.1.0"),
        ModuleRecord {
            manifest,
            registered_at: 0,
            registered_by: "maker-m5".into(),
            audit_event_id: None,
        },
    );
    world
        .module_registry
        .active
        .insert("m5.test.tick.noop".into(), "0.1.0".into());
    let mut sandbox = CompetingWarGameplaySandbox;
    let exp = world.state().time + 2;
    post_sell_beacon(
        &mut world,
        ("maker-m5", "req-m5-post", "beacon-m5-1"),
        ("site-m5-depot", "hardware_part"),
        (4, 5, exp),
    );
    world.step_with_modules(&mut sandbox).unwrap();
    assert_eq!(world.ledger_material_balance(&depot, "hardware_part"), 2);
    world.step_with_modules(&mut sandbox).unwrap();
    assert_eq!(world.ledger_material_balance(&depot, "hardware_part"), 6);
    for id in ["r1", "r2", "b1", "b2"] {
        world.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: chunk_pos(0, 0),
        });
    }
    world.step_with_modules(&mut sandbox).unwrap();
    form_alliance(&mut world, "r1", "alliance.red", &["r2"]);
    form_alliance(&mut world, "b1", "alliance.blue", &["b2"]);
    world.step_with_modules(&mut sandbox).unwrap();
    seed_res(&mut world, "r1", ResourceKind::Electricity, 100);
    seed_res(&mut world, "r1", ResourceKind::Data, 100);
    world
        .set_versioned_conflict_settlement_profile(
            ConflictSettlementProfileV1::CheckpointLogisticsV1,
        )
        .unwrap();
    declare_war(
        &mut world,
        ("r1", "war.m5.gov"),
        ("alliance.red", "alliance.blue"),
    );
    world.step_with_modules(&mut sandbox).unwrap();
    world
        .open_governed_conflict_for_war("war.m5.gov", "branch-m5", 1, &["site-m5-depot".into()], 15)
        .unwrap();
    while world.state().wars["war.m5.gov"].active {
        world.step_with_modules(&mut sandbox).unwrap();
    }
    assert_eq!(
        world.state().wars["war.m5.gov"]
            .winner_alliance_id
            .as_deref(),
        Some("alliance.blue")
    );
    assert_eq!(
        world
            .state()
            .conflict_logistics_registry()
            .unwrap()
            .instances["war.m5.gov"]
            .resolution,
        Some(ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo)
    );
}
