use oasis7_agent_api::conflict_logistics::*;
use oasis7_agent_api::spatial_beacon::*;
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_agent_api::world_geometry::{CHUNK_SIZE_X_CM, ChunkCoord};
use oasis7_agent_api::world_quote::progression_factory_spec;
use oasis7_wasm_abi::{
    FactoryModuleSpec, MaterialDefaultPriority, MaterialProfileV1, MaterialStack,
    MaterialTransportLossClass,
};
use oasis7_world_state::state::PowerPlantTickSettlementOutcome;

use crate::{
    Action, AgentLocationAuthorityV1, CausedBy, DomainEvent, FactoryConstructionPowerMode,
    FactoryConstructionPowerProfileV1, FactoryProfileV1, FactorySiteAuthorityV1, LocationAnchorV1,
    MaterialLedgerId, World, WorldEventBody,
};

fn chunk_pos(cx: i32, cy: i32) -> GeoPos {
    GeoPos {
        x_cm: (cx as i64) * CHUNK_SIZE_X_CM + 1_000,
        y_cm: (cy as i64) * CHUNK_SIZE_X_CM + 1_000,
        z_cm: 0,
    }
}

fn seed_site_and_agents(
    world: &mut World,
    location_id: &str,
    site_id: &str,
    chunk: ChunkCoord,
    material: FragmentMaterialKind,
    owner: &str,
    colocated_peers: &[&str],
) {
    world
        .set_location_anchor(LocationAnchorV1 {
            location_id: location_id.to_string(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        })
        .expect("location anchor");
    for agent_id in std::iter::once(&owner).chain(colocated_peers.iter()) {
        let rev = world
            .state()
            .agent_location_authorities
            .get(*agent_id)
            .map_or(1, |a| a.authority_revision + 1);
        world
            .set_agent_location_authority(AgentLocationAuthorityV1 {
                agent_id: (*agent_id).to_string(),
                location_id: location_id.to_string(),
                active: true,
                authority_revision: rev,
                effective_at: 0,
            })
            .expect("agent location authority");
    }
    world
        .set_factory_site_authority(FactorySiteAuthorityV1 {
            site_id: site_id.to_string(),
            location_id: location_id.to_string(),
            owner_agent_id: owner.to_string(),
            authorized_agent_ids: Vec::new(),
            chunk_ready: true,
            active: true,
            authority_revision: 1,
            registered_at: 0,
        })
        .expect("factory site authority");
    world
        .bind_site_fragment_environment(SiteFragmentEnvironmentBindingV1 {
            site_id: site_id.to_string(),
            location_id: location_id.to_string(),
            chunk_coord: chunk,
            fragment_id: None,
            material,
            is_micro_depot: site_id.contains("depot"),
            manifest_version: 1,
        })
        .expect("bind site fragment environment");
}

fn build_ready_factory(world: &mut World, builder: &str, site_id: &str, spec: FactoryModuleSpec) {
    let builder_ledger = MaterialLedgerId::agent(builder);
    for stack in &spec.build_cost {
        world
            .set_ledger_material_balance(builder_ledger.clone(), &stack.kind, stack.amount)
            .expect("seed build material");
    }
    let prev_elec = world
        .agent_resource_balance(builder, ResourceKind::Electricity)
        .unwrap_or(0);
    world
        .set_agent_resource_balance(builder, ResourceKind::Electricity, prev_elec + 30)
        .expect("seed build electricity");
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
        .expect("construction power profile");
    world
        .upsert_factory_profile(FactoryProfileV1 {
            factory_id: spec.factory_id.clone(),
            tier: spec.tier,
            recipe_slots: spec.recipe_slots,
            tags: spec.tags.clone(),
        })
        .expect("factory profile");
    world.submit_action(Action::BuildFactory {
        builder_agent_id: builder.to_string(),
        site_id: site_id.to_string(),
        spec,
    });
    world.step().expect("start build");
    world.step().expect("complete build");
}

#[test]
fn runtime_fragment_material_decay_and_spatial_crisis_forecast_zero_loss_vs_active_window() {
    let mut world = World::new();
    for (id, (cx, cy)) in [
        ("op-sil", (0, 0)),
        ("op-met", (2, 0)),
        ("obs-far", (12, 12)),
    ] {
        world.submit_action(Action::RegisterAgent {
            agent_id: id.to_string(),
            pos: chunk_pos(cx, cy),
        });
    }
    world.step().expect("register agents");

    let chunk_sil = ChunkCoord { x: 0, y: 0, z: 0 };
    let chunk_met = ChunkCoord { x: 2, y: 0, z: 0 };
    let chunk_far = ChunkCoord { x: 12, y: 12, z: 0 };
    seed_site_and_agents(
        &mut world,
        "loc-sil",
        "site-sil",
        chunk_sil,
        FragmentMaterialKind::Silicate,
        "op-sil",
        &[],
    );
    seed_site_and_agents(
        &mut world,
        "loc-met",
        "site-met",
        chunk_met,
        FragmentMaterialKind::Metal,
        "op-met",
        &[],
    );
    seed_site_and_agents(
        &mut world,
        "loc-far",
        "site-far",
        chunk_far,
        FragmentMaterialKind::Carbon,
        "obs-far",
        &[],
    );

    // Mining output yield differs deterministically between Metal and Silicate sites.
    let nominal = vec![MaterialStack::new("iron_ore", 10)];
    let sil_out = world.evaluate_site_mining_recipe_output(
        "site-sil",
        "recipe.miner.extract_iron_ore",
        &nominal,
    );
    let met_out = world.evaluate_site_mining_recipe_output(
        "site-met",
        "recipe.miner.extract_iron_ore",
        &nominal,
    );
    assert!(met_out[0].amount > sil_out[0].amount);

    // Build identical radiothermal power plants (maintenance_per_tick > 0) on Silicate vs Metal sites.
    let mut spec_sil = progression_factory_spec(
        oasis7_agent_api::world_quote::FACTORY_KIND_RADIATION_POWER_MK1,
        "plant-sil",
    )
    .expect("radiothermal spec");
    spec_sil.build_time_ticks = 1;
    spec_sil.maintenance_per_tick = 2;
    let mut spec_met = spec_sil.clone();
    spec_met.factory_id = "plant-met".to_string();
    build_ready_factory(&mut world, "op-sil", "site-sil", spec_sil);
    build_ready_factory(&mut world, "op-met", "site-met", spec_met);

    // Advance one tick with no crisis: Metal (M=3) decays 3x faster than Silicate (M=1).
    let dur_sil_before = world.state().factories["plant-sil"].durability_ppm;
    let dur_met_before = world.state().factories["plant-met"].durability_ppm;
    world.step().expect("baseline radiation depreciation tick");
    let sil_decay = dur_sil_before - world.state().factories["plant-sil"].durability_ppm;
    let met_decay = dur_met_before - world.state().factories["plant-met"].durability_ppm;
    assert_eq!(sil_decay, 2_000);
    assert_eq!(met_decay, 6_000);

    // Configure material profile for cross-site transfer loss verification.
    world
        .upsert_material_profile(MaterialProfileV1 {
            kind: "hardware_part".to_string(),
            tier: 2,
            category: "component".to_string(),
            stack_limit: 500,
            transport_loss_class: MaterialTransportLossClass::Low,
            decay_bps_per_tick: 0,
            default_priority: MaterialDefaultPriority::Standard,
        })
        .expect("material profile");
    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-met"), "hardware_part", 200)
        .expect("seed site-met hardware_part");

    // Register CrisisInstanceV2 anchored on chunk_met with min_lead_ticks = 3.
    let now = world.state().time;
    let active_from = now + 3;
    let active_until = active_from + 4;
    let crisis = CrisisInstanceV2::new_checked(
        "crisis-rad-met",
        "radiation_flare",
        3,
        SpatialCrisisAnchor::Chunk(chunk_met),
        now,
        3,
        active_from,
        active_until,
        CrisisRuleModifier {
            route_loss_multiplier_bps: 30_000,
            route_loss_surcharge_bps_per_km: 40,
            power_attenuation_bps: 5_000,
            ambient_wear_multiplier_bps: 20_000,
        },
        now,
    )
    .expect("valid crisis");
    world
        .register_spatial_crisis_v2(crisis)
        .expect("register spatial crisis");

    // Visibility gating: co-located op-met sees forecast via base radius; distant obs-far does not
    // even if carrying unmounted sensor_pack in inventory, until mounted SensorPack is registered.
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("obs-far"), "sensor_pack", 5)
        .expect("unmounted sensor_pack inventory");
    assert_eq!(world.visible_spatial_crises_for_agent("op-met", 1).len(), 1);
    assert!(
        world
            .visible_spatial_crises_for_agent("obs-far", 1)
            .is_empty()
    );
    world
        .register_mounted_sensor_pack("slot-sensor-far", "obs-far", Some("site-far".into()))
        .expect("mount sensor pack");
    let far_forecast = world.visible_spatial_crises_for_agent("obs-far", 1);
    assert_eq!(far_forecast.len(), 1);
    assert_eq!(
        far_forecast[0].visibility_source,
        CrisisForecastVisibilitySource::MountedSensorPack
    );
    assert!(!far_forecast[0].current_tick_inflicts_loss);

    // Forecast window [forecast_tick, active_from_tick): ZERO extra route loss, ZERO power attenuation, ZERO extra wear.
    let forecast_quote = world
        .logistics_transfer_quote(
            "op-met",
            &MaterialLedgerId::site("site-met"),
            &MaterialLedgerId::agent("obs-far"),
            "hardware_part",
            100,
            10,
            None,
        )
        .expect("forecast transfer quote");
    assert_eq!(forecast_quote.loss_bps, 5);
    if let PowerPlantTickSettlementOutcome::Credited(credit) = world
        .plan_power_plant_settlement_with_spatial_crises(
            "plant-met",
            world.state().factories["plant-met"].durability_ppm,
            world.state().factories["plant-met"].durability_ppm - 6_000,
            "depreciation_tick",
        )
    {
        assert_eq!(credit.electricity_credited, 12);
    } else {
        panic!("expected credited radiothermal preview during forecast");
    }

    // Step through remaining forecast ticks until active_from_tick.
    while world.state().time < active_from {
        let prev = world.state().factories["plant-met"].durability_ppm;
        world.step().expect("advance forecast tick");
        if world.state().time < active_from {
            assert_eq!(
                prev - world.state().factories["plant-met"].durability_ppm,
                6_000
            );
        } else {
            // At active_from_tick, active 2x ambient wear applies on top of Metal M=3 (12_000 ppm).
            assert_eq!(
                prev - world.state().factories["plant-met"].durability_ppm,
                12_000
            );
        }
    }

    // Active window [active_from_tick, active_until_tick): route loss & power attenuation are active!
    let active_quote = world
        .logistics_transfer_quote(
            "op-met",
            &MaterialLedgerId::site("site-met"),
            &MaterialLedgerId::agent("obs-far"),
            "hardware_part",
            100,
            10,
            None,
        )
        .expect("active crisis transfer quote");
    assert_eq!(active_quote.loss_bps, 5 * 3 + 40);
    assert!(active_quote.expected_loss_amount > forecast_quote.expected_loss_amount);

    if let PowerPlantTickSettlementOutcome::Credited(credit) = world
        .plan_power_plant_settlement_with_spatial_crises(
            "plant-met",
            world.state().factories["plant-met"].durability_ppm,
            world.state().factories["plant-met"].durability_ppm - 12_000,
            "depreciation_tick",
        )
    {
        assert_eq!(credit.electricity_credited, 6);
    } else {
        panic!("expected attenuated radiothermal preview during active crisis");
    }

    // Submit real TransferMaterial during active crisis and confirm arrival loss matches active_quote.
    world.submit_action(Action::TransferMaterial {
        requester_agent_id: "op-met".to_string(),
        from_ledger: MaterialLedgerId::site("site-met"),
        to_ledger: MaterialLedgerId::agent("obs-far"),
        kind: "hardware_part".to_string(),
        amount: 100,
        distance_km: 10,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    world.step().expect("start active crisis transit");
    world.step().expect("complete active crisis transit");
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::agent("obs-far"), "hardware_part"),
        active_quote.expected_received_amount
    );
}

#[test]
fn runtime_escrow_beacon_body_actions_enforce_lock_single_fill_cas_expiry_and_journal_replay() {
    let mut world = World::new();
    for (id, (cx, cy)) in [
        ("maker", (1, 1)),
        ("taker-a", (1, 1)),
        ("taker-b", (1, 1)),
        ("remote", (9, 9)),
    ] {
        world.submit_action(Action::RegisterAgent {
            agent_id: id.to_string(),
            pos: chunk_pos(cx, cy),
        });
    }
    world.step().expect("register agents");

    seed_site_and_agents(
        &mut world,
        "loc-depot",
        "site-micro-depot-alpha",
        ChunkCoord { x: 1, y: 1, z: 0 },
        FragmentMaterialKind::Silicate,
        "maker",
        &["taker-a", "taker-b"],
    );
    seed_site_and_agents(
        &mut world,
        "loc-remote",
        "site-remote",
        ChunkCoord { x: 9, y: 9, z: 0 },
        FragmentMaterialKind::Silicate,
        "remote",
        &[],
    );
    for id in ["maker", "taker-a", "taker-b", "remote"] {
        world
            .set_agent_resource_balance(id, ResourceKind::Electricity, 100)
            .expect("seed electricity");
    }
    let depot_ledger = MaterialLedgerId::site("site-micro-depot-alpha");
    world
        .set_ledger_material_balance(depot_ledger.clone(), "hardware_part", 10)
        .expect("seed depot hardware_part");

    let baseline_snapshot = world.snapshot();

    // Post sell beacon locking 8 of 10 hardware_part at unit price 5 Electricity, expiring at tick + 4.
    let expires_at = world.state().time + 5;
    world.submit_action(encode_site_beacon_body_action(
        "maker",
        &SiteBeaconCommandV1::PostSiteBeacon {
            request_id: "req-post-1".to_string(),
            beacon_id: "beacon-alpha-1".to_string(),
            site_id: "site-micro-depot-alpha".to_string(),
            maker_material_ledger: depot_ledger.clone(),
            side: EscrowBeaconSide::SellMaterial,
            material_kind: "hardware_part".to_string(),
            qty: 8,
            settlement_currency: EscrowSettlementCurrency::Electricity,
            unit_price_electricity_or_oc: 5,
            expires_at_tick: expires_at,
        },
    ));
    world.step().expect("post site escrow beacon");
    assert_eq!(
        world.ledger_material_balance(&depot_ledger, "hardware_part"),
        2
    );

    // Double-spend attempt: maker tries to transfer 5 hardware_part from depot_ledger -> rejected!
    let double_spend_id = world.submit_action(Action::TransferMaterial {
        requester_agent_id: "maker".to_string(),
        from_ledger: depot_ledger.clone(),
        to_ledger: MaterialLedgerId::site("site-remote"),
        kind: "hardware_part".to_string(),
        amount: 5,
        distance_km: 100,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    // Remote non-colocated taker attempt + two concurrent co-located CAS fills at expected_revision=1!
    let remote_fill_id = world.submit_action(encode_site_beacon_body_action(
        "remote",
        &SiteBeaconCommandV1::FulfillSiteBeacon {
            request_id: "req-fill-remote".to_string(),
            site_id: "site-micro-depot-alpha".to_string(),
            beacon_id: "beacon-alpha-1".to_string(),
            taker_material_ledger: MaterialLedgerId::agent("remote"),
            expected_revision: 1,
            fill_qty: 5,
        },
    ));
    world.submit_action(encode_site_beacon_body_action(
        "taker-a",
        &SiteBeaconCommandV1::FulfillSiteBeacon {
            request_id: "req-fill-a".to_string(),
            site_id: "site-micro-depot-alpha".to_string(),
            beacon_id: "beacon-alpha-1".to_string(),
            taker_material_ledger: MaterialLedgerId::agent("taker-a"),
            expected_revision: 1,
            fill_qty: 5,
        },
    ));
    let loser_cas_id = world.submit_action(encode_site_beacon_body_action(
        "taker-b",
        &SiteBeaconCommandV1::FulfillSiteBeacon {
            request_id: "req-fill-b-stale".to_string(),
            site_id: "site-micro-depot-alpha".to_string(),
            beacon_id: "beacon-alpha-1".to_string(),
            taker_material_ledger: MaterialLedgerId::agent("taker-b"),
            expected_revision: 1,
            fill_qty: 3,
        },
    ));
    world.step().expect("execute concurrent beacon actions");

    for rejected_id in [double_spend_id, remote_fill_id, loser_cas_id] {
        assert!(world.journal().events.iter().any(|ev| {
            ev.caused_by == Some(CausedBy::Action(rejected_id))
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

    // Advance past expires_at_tick: remaining 3 locked hardware_part auto-release back to maker's depot!
    while world.state().time < expires_at {
        world.step().expect("step toward beacon expiry");
    }
    assert_eq!(
        world.ledger_material_balance(&depot_ledger, "hardware_part"),
        5
    );
    assert!(
        world
            .readable_site_beacons_for_agent("taker-b", 1)
            .is_empty()
    );

    // Conservation & full snapshot+journal replay check.
    assert_eq!(
        world.ledger_material_balance(&depot_ledger, "hardware_part")
            + world.ledger_material_balance(&MaterialLedgerId::agent("taker-a"), "hardware_part"),
        10
    );
    let replayed = World::from_snapshot(baseline_snapshot, world.journal().clone())
        .expect("replay journal tail");
    assert_eq!(
        replayed.state().spatial_beacon_registry().unwrap(),
        world.state().spatial_beacon_registry().unwrap()
    );
    assert_eq!(
        replayed.ledger_material_balance(&depot_ledger, "hardware_part"),
        5
    );
}

#[test]
fn runtime_conflict_checkpoint_pool_enforces_starvation_tie_defender_holds_and_supplier_isolation()
{
    // 1. Verify default War=Defer keeps core_fallback untouched (4 attackers beat 2 defenders).
    let mut legacy_world = World::new();
    for (idx, id) in ["a1", "a2", "a3", "a4", "d1", "d2"].iter().enumerate() {
        legacy_world.submit_action(Action::RegisterAgent {
            agent_id: (*id).to_string(),
            pos: chunk_pos(idx as i32, 0),
        });
    }
    legacy_world.step().expect("register legacy agents");
    assert_eq!(
        legacy_world.active_conflict_settlement_profile(),
        ConflictSettlementProfileV1::LegacyCoreDefer
    );
    legacy_world.submit_action(Action::FormAlliance {
        proposer_agent_id: "a1".to_string(),
        alliance_id: "alliance.red".to_string(),
        members: vec!["a2".to_string(), "a3".to_string(), "a4".to_string()],
        charter: "red".to_string(),
    });
    legacy_world.submit_action(Action::FormAlliance {
        proposer_agent_id: "d1".to_string(),
        alliance_id: "alliance.blue".to_string(),
        members: vec!["d2".to_string()],
        charter: "blue".to_string(),
    });
    legacy_world.step().expect("form alliances");
    legacy_world
        .set_agent_resource_balance("a1", ResourceKind::Electricity, 100)
        .unwrap();
    legacy_world
        .set_agent_resource_balance("a1", ResourceKind::Data, 100)
        .unwrap();
    legacy_world.submit_action(Action::DeclareWar {
        initiator_agent_id: "a1".to_string(),
        war_id: "war.legacy".to_string(),
        aggressor_alliance_id: "alliance.red".to_string(),
        defender_alliance_id: "alliance.blue".to_string(),
        objective: "sector".to_string(),
        intensity: 1,
    });
    legacy_world.step().expect("declare legacy war");
    while legacy_world.state().wars["war.legacy"].active {
        legacy_world.step().expect("advance legacy war");
    }
    assert_eq!(
        legacy_world.state().wars["war.legacy"]
            .winner_alliance_id
            .as_deref(),
        Some("alliance.red")
    );

    // 2. Under explicit CheckpointLogisticsV1: 4 attackers vs 2 defenders + 1 non-participant beacon vendor.
    let mut world = World::new();
    for id in ["a1", "a2", "a3", "a4", "d1", "d2", "vendor-solo"] {
        world.submit_action(Action::RegisterAgent {
            agent_id: id.to_string(),
            pos: chunk_pos(0, 0),
        });
    }
    world.step().expect("register governed agents");
    seed_site_and_agents(
        &mut world,
        "loc-cp",
        "site-cp-1",
        ChunkCoord { x: 0, y: 0, z: 0 },
        FragmentMaterialKind::Metal,
        "d1",
        &["a1", "a2", "a3", "a4", "d2", "vendor-solo"],
    );
    seed_site_and_agents(
        &mut world,
        "loc-cp",
        "site-vendor-depot",
        ChunkCoord { x: 0, y: 0, z: 0 },
        FragmentMaterialKind::Metal,
        "vendor-solo",
        &["a1"],
    );
    seed_site_and_agents(
        &mut world,
        "loc-home-red",
        "site-red-warehouse",
        ChunkCoord { x: 7, y: 7, z: 0 },
        FragmentMaterialKind::Silicate,
        "a2",
        &[],
    );
    // Re-colocate a1 & d1 at loc-cp for physical checkpoint delivery.
    for id in ["a1", "d1", "vendor-solo"] {
        let rev = world.state().agent_location_authorities[id].authority_revision + 1;
        world
            .set_agent_location_authority(AgentLocationAuthorityV1 {
                agent_id: id.to_string(),
                location_id: "loc-cp".to_string(),
                active: true,
                authority_revision: rev,
                effective_at: 0,
            })
            .unwrap();
        world
            .set_agent_resource_balance(id, ResourceKind::Electricity, 150)
            .unwrap();
        world
            .set_agent_resource_balance(id, ResourceKind::Data, 150)
            .unwrap();
    }
    // Huge remote undelivered stock + unmounted inventory logistics_drone must contribute 0!
    world
        .set_ledger_material_balance(
            MaterialLedgerId::site("site-red-warehouse"),
            "alloy_plate",
            9_000,
        )
        .unwrap();
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("a1"), "logistics_drone", 50)
        .unwrap();

    // Non-participant vendor sells hardware_part via public site escrow beacon to attacker a1.
    world
        .set_ledger_material_balance(
            MaterialLedgerId::site("site-vendor-depot"),
            "hardware_part",
            6,
        )
        .unwrap();
    world.submit_action(encode_site_beacon_body_action(
        "vendor-solo",
        &SiteBeaconCommandV1::PostSiteBeacon {
            request_id: "req-vendor-post".to_string(),
            beacon_id: "beacon-vendor-1".to_string(),
            site_id: "site-vendor-depot".to_string(),
            maker_material_ledger: MaterialLedgerId::site("site-vendor-depot"),
            side: EscrowBeaconSide::SellMaterial,
            material_kind: "hardware_part".to_string(),
            qty: 4,
            settlement_currency: EscrowSettlementCurrency::Electricity,
            unit_price_electricity_or_oc: 3,
            expires_at_tick: world.state().time + 20,
        },
    ));
    world.step().expect("vendor posts beacon");
    world.submit_action(encode_site_beacon_body_action(
        "a1",
        &SiteBeaconCommandV1::FulfillSiteBeacon {
            request_id: "req-a1-buy".to_string(),
            site_id: "site-vendor-depot".to_string(),
            beacon_id: "beacon-vendor-1".to_string(),
            taker_material_ledger: MaterialLedgerId::agent("a1"),
            expected_revision: 1,
            fill_qty: 4,
        },
    ));
    world
        .step()
        .expect("attacker buys from non-participant beacon");

    world.submit_action(Action::FormAlliance {
        proposer_agent_id: "a1".to_string(),
        alliance_id: "alliance.red".to_string(),
        members: vec!["a2".to_string(), "a3".to_string(), "a4".to_string()],
        charter: "red".to_string(),
    });
    world.submit_action(Action::FormAlliance {
        proposer_agent_id: "d1".to_string(),
        alliance_id: "alliance.blue".to_string(),
        members: vec!["d2".to_string()],
        charter: "blue".to_string(),
    });
    world.step().expect("form alliances");

    world
        .set_versioned_conflict_settlement_profile(
            ConflictSettlementProfileV1::CheckpointLogisticsV1,
        )
        .expect("activate CheckpointLogisticsV1");

    // War 1: Outnumbering attacker (4 vs 2) is supply-starved -> DefenderHoldsStatusQuo!
    world.submit_action(Action::DeclareWar {
        initiator_agent_id: "a1".to_string(),
        war_id: "war.starved".to_string(),
        aggressor_alliance_id: "alliance.red".to_string(),
        defender_alliance_id: "alliance.blue".to_string(),
        objective: "checkpoint-1".to_string(),
        intensity: 1,
    });
    world.step().expect("declare war.starved");
    let inst = world
        .open_governed_conflict_for_war(
            "war.starved",
            "branch-main",
            2,
            &["site-cp-1".to_string()],
            15,
        )
        .expect("open governed conflict");
    assert!(inst.is_isolated_non_participant("vendor-solo"));

    // Attacker delivers only 2 hardware_part (8 units < required_offensive_upkeep 20), attributing vendor-solo.
    let vendor_elec_before = world
        .agent_resource_balance("vendor-solo", ResourceKind::Electricity)
        .unwrap();
    world
        .deliver_physical_supply_to_conflict_checkpoint(
            "war.starved",
            "site-cp-1",
            "rcpt-starved-1",
            "a1",
            &MaterialLedgerId::agent("a1"),
            0,
            2,
            0,
            Some("vendor-solo".to_string()),
        )
        .expect("insufficient physical delivery");
    // Replaying the same receipt ID with an added electricity leg must fail closed without crediting unpaid supply.
    assert!(
        world
            .deliver_physical_supply_to_conflict_checkpoint(
                "war.starved",
                "site-cp-1",
                "rcpt-starved-1",
                "a1",
                &MaterialLedgerId::agent("a1"),
                0,
                2,
                5,
                Some("vendor-solo".to_string()),
            )
            .is_err()
    );
    let win1 = world
        .advance_governed_conflict_checkpoint_window("war.starved")
        .expect("window 1");
    assert_eq!(
        win1["site-cp-1"],
        CheckpointWindowStatusV1::SupplyStarvedStreakBroken
    );

    while world.state().wars["war.starved"].active {
        world.step().expect("advance war.starved to conclusion");
    }
    let concluded_starved = &world.state().wars["war.starved"];
    assert_eq!(
        concluded_starved.winner_alliance_id.as_deref(),
        Some("alliance.blue")
    );
    assert!(
        concluded_starved
            .settlement_summary
            .as_deref()
            .unwrap_or_default()
            .contains("defender_holds_status_quo")
    );
    assert!(
        !concluded_starved
            .participant_outcomes
            .iter()
            .any(|o| o.agent_id == "vendor-solo")
    );
    assert_eq!(
        world.agent_resource_balance("vendor-solo", ResourceKind::Electricity),
        Ok(vendor_elec_before)
    );
    let inst_after = &world
        .state()
        .conflict_logistics_registry()
        .unwrap()
        .instances["war.starved"];
    assert_eq!(
        inst_after.resolution,
        Some(ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo)
    );
    assert!(!inst_after.tenure_transferred);
    assert!(inst_after.is_isolated_non_participant("vendor-solo"));

    // War 2: Exact supply tie (attacker == defender >= required_upkeep) -> DefenderHoldsStatusQuo!
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("a1"), "alloy_plate", 10)
        .unwrap();
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("d1"), "alloy_plate", 10)
        .unwrap();
    world
        .set_agent_resource_balance("a1", ResourceKind::Electricity, 150)
        .unwrap();
    world
        .set_agent_resource_balance("a1", ResourceKind::Data, 150)
        .unwrap();
    world.submit_action(Action::DeclareWar {
        initiator_agent_id: "a1".to_string(),
        war_id: "war.tied".to_string(),
        aggressor_alliance_id: "alliance.red".to_string(),
        defender_alliance_id: "alliance.blue".to_string(),
        objective: "checkpoint-1".to_string(),
        intensity: 1,
    });
    world.step().expect("declare war.tied");
    world
        .open_governed_conflict_for_war(
            "war.tied",
            "branch-main",
            1,
            &["site-cp-1".to_string()],
            15,
        )
        .expect("open tied governed conflict");
    world
        .deliver_physical_supply_to_conflict_checkpoint(
            "war.tied",
            "site-cp-1",
            "rcpt-tie-atk",
            "a1",
            &MaterialLedgerId::agent("a1"),
            8,
            0,
            0,
            None,
        )
        .expect("attacker tie delivery (24 units >= 20)");
    world
        .deliver_physical_supply_to_conflict_checkpoint(
            "war.tied",
            "site-cp-1",
            "rcpt-tie-def",
            "d1",
            &MaterialLedgerId::agent("d1"),
            8,
            0,
            0,
            None,
        )
        .expect("defender tie delivery (24 units)");
    let tie_win = world
        .advance_governed_conflict_checkpoint_window("war.tied")
        .expect("tie window");
    assert_eq!(
        tie_win["site-cp-1"],
        CheckpointWindowStatusV1::DefenderHeldStreakBroken
    );
    while world.state().wars["war.tied"].active {
        world.step().expect("advance war.tied to conclusion");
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
        GameplayContract, GameplayModuleKind, ModuleAbiContract, ModuleCallFailure,
        ModuleCallRequest, ModuleKind, ModuleLimits, ModuleManifest, ModuleOutput, ModuleRecord,
        ModuleRegistry, ModuleRole, ModuleSandbox, ModuleSubscription, ModuleSubscriptionStage,
    };

    struct CompetingWarGameplaySandbox;
    impl ModuleSandbox for CompetingWarGameplaySandbox {
        fn call(&mut self, req: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
            let emits = if req.trace_id.starts_with("tick-") {
                vec![oasis7_wasm_abi::ModuleEmit {
                    kind: "gameplay.lifecycle.directives".into(),
                    payload: serde_json::json!({
                        "directives": [{
                            "type": "war_conclude",
                            "war_id": "war.m5.gov",
                            "winner_alliance_id": "alliance.red",
                            "loser_alliance_id": "alliance.blue",
                            "aggressor_score": 999,
                            "defender_score": 10,
                            "summary": "legacy m5 score override attempt",
                            "participant_outcomes": []
                        }]
                    }),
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
    world.submit_action(Action::RegisterAgent {
        agent_id: "maker-m5".to_string(),
        pos: chunk_pos(0, 0),
    });
    world.step().expect("register maker-m5");
    seed_site_and_agents(
        &mut world,
        "loc-m5",
        "site-m5-depot",
        ChunkCoord { x: 0, y: 0, z: 0 },
        FragmentMaterialKind::Silicate,
        "maker-m5",
        &[],
    );
    let depot = MaterialLedgerId::site("site-m5-depot");
    world
        .set_ledger_material_balance(depot.clone(), "hardware_part", 6)
        .expect("seed depot");

    // Activate a Gameplay Tick module so has_active_gameplay_tick_modules() is true.
    let bytes =
        hex::decode("0061736d0100000001040160000003020100070a010672656475636500000a040102000b")
            .expect("minimal reduce wasm");
    let hash = crate::util::sha256_hex(&bytes);
    world
        .register_module_artifact(hash.clone(), &bytes)
        .expect("register module artifact");
    let manifest = ModuleManifest {
        module_id: "m5.test.tick.noop".into(),
        name: "Noop Gameplay Tick".into(),
        version: "0.1.0".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Gameplay,
        wasm_hash: hash,
        interface_version: "wasm-1".into(),
        artifact_identity: None,
        abi_contract: ModuleAbiContract {
            abi_version: Some(1),
            input_schema: Some("gameplay.input@1".into()),
            output_schema: Some("gameplay.output@1".into()),
            gameplay: Some(GameplayContract {
                kind: GameplayModuleKind::Crisis,
                game_modes: vec!["sandbox".into()],
                min_players: 1,
                max_players: None,
            }),
            ..Default::default()
        },
        exports: vec!["reduce".into()],
        subscriptions: vec![ModuleSubscription {
            event_kinds: Vec::new(),
            action_kinds: Vec::new(),
            stage: Some(ModuleSubscriptionStage::Tick),
            filters: None,
        }],
        required_caps: Vec::new(),
        limits: ModuleLimits {
            max_mem_bytes: 64 * 1024,
            max_gas: 10_000,
            max_call_rate: 8,
            max_output_bytes: 1024,
            max_effects: 0,
            max_emits: 2,
        },
    };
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
    let expires_at = world.state().time + 2;
    world.submit_action(encode_site_beacon_body_action(
        "maker-m5",
        &SiteBeaconCommandV1::PostSiteBeacon {
            request_id: "req-m5-post".to_string(),
            beacon_id: "beacon-m5-1".to_string(),
            site_id: "site-m5-depot".to_string(),
            maker_material_ledger: depot.clone(),
            side: EscrowBeaconSide::SellMaterial,
            material_kind: "hardware_part".to_string(),
            qty: 4,
            settlement_currency: EscrowSettlementCurrency::Electricity,
            unit_price_electricity_or_oc: 5,
            expires_at_tick: expires_at,
        },
    ));
    world
        .step_with_modules(&mut sandbox)
        .expect("post beacon under gameplay tick module");
    assert_eq!(world.ledger_material_balance(&depot, "hardware_part"), 2);

    world
        .step_with_modules(&mut sandbox)
        .expect("expire beacon under gameplay tick module");
    assert_eq!(world.ledger_material_balance(&depot, "hardware_part"), 6);

    // Also verify a due governed war settles as DefenderHoldsStatusQuo even when an active M5 tick module emits WarConclude for the aggressor.
    for id in ["r1", "r2", "b1", "b2"] {
        world.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: chunk_pos(0, 0),
        });
    }
    world.step_with_modules(&mut sandbox).unwrap();
    world.submit_action(Action::FormAlliance {
        proposer_agent_id: "r1".into(),
        alliance_id: "alliance.red".into(),
        members: vec!["r2".into()],
        charter: "red".into(),
    });
    world.submit_action(Action::FormAlliance {
        proposer_agent_id: "b1".into(),
        alliance_id: "alliance.blue".into(),
        members: vec!["b2".into()],
        charter: "blue".into(),
    });
    world.step_with_modules(&mut sandbox).unwrap();
    world
        .set_agent_resource_balance("r1", ResourceKind::Electricity, 100)
        .unwrap();
    world
        .set_agent_resource_balance("r1", ResourceKind::Data, 100)
        .unwrap();
    world
        .set_versioned_conflict_settlement_profile(
            ConflictSettlementProfileV1::CheckpointLogisticsV1,
        )
        .unwrap();
    world.submit_action(Action::DeclareWar {
        initiator_agent_id: "r1".into(),
        war_id: "war.m5.gov".into(),
        aggressor_alliance_id: "alliance.red".into(),
        defender_alliance_id: "alliance.blue".into(),
        objective: "depot".into(),
        intensity: 1,
    });
    world.step_with_modules(&mut sandbox).unwrap();
    world
        .open_governed_conflict_for_war(
            "war.m5.gov",
            "branch-m5",
            1,
            &["site-m5-depot".to_string()],
            15,
        )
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
