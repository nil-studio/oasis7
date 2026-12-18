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
use oasis7_agent_api::world_quote::{FACTORY_KIND_RADIATION_POWER_MK1, progression_factory_spec};
use oasis7_wasm_abi::{
    FactoryModuleSpec, MaterialProfileV1, MaterialStack, ModuleStateUpdate, RecipeExecutionPlan,
};
use oasis7_world_state::state::PowerPlantTickSettlementOutcome;

fn cpos(cx: i32, cy: i32) -> GeoPos {
    GeoPos::new(
        (cx as i64) * CHUNK_SIZE_X_CM + 1_000,
        (cy as i64) * CHUNK_SIZE_X_CM + 1_000,
        0,
    )
}
fn reg(w: &mut World, specs: &[(&str, i32, i32)]) {
    for &(id, x, y) in specs {
        w.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: cpos(x, y),
        });
    }
    w.step().unwrap();
}
fn mat(w: &mut World, l: MaterialLedgerId, k: &str, v: i64) {
    w.set_ledger_material_balance(l, k, v).unwrap();
}
fn res(w: &mut World, a: &str, k: ResourceKind, v: i64) {
    w.set_agent_resource_balance(a, k, v).unwrap();
}
fn form(w: &mut World, p: &str, id: &str, m: &[&str]) {
    let members = m.iter().map(|s| (*s).into()).collect();
    w.submit_action(Action::FormAlliance {
        proposer_agent_id: p.into(),
        alliance_id: id.into(),
        members,
        charter: id.into(),
    });
}
fn war(w: &mut World, a: &str, wid: &str, agg: &str, def: &str) {
    w.submit_action(Action::DeclareWar {
        initiator_agent_id: a.into(),
        war_id: wid.into(),
        aggressor_alliance_id: agg.into(),
        defender_alliance_id: def.into(),
        objective: "cp".into(),
        intensity: 1,
    });
}
fn post(
    w: &mut World,
    m: &str,
    req: &str,
    bid: &str,
    site: &str,
    qty: i64,
    price: i64,
    exp: WorldTime,
) -> ActionId {
    let cmd = SiteBeaconCommandV1::PostSiteBeacon {
        request_id: req.into(),
        beacon_id: bid.into(),
        site_id: site.into(),
        maker_material_ledger: MaterialLedgerId::site(site),
        side: EscrowBeaconSide::SellMaterial,
        material_kind: "hardware_part".into(),
        qty,
        settlement_currency: EscrowSettlementCurrency::Electricity,
        unit_price_electricity_or_oc: price,
        expires_at_tick: exp,
    };
    w.submit_action(encode_site_beacon_body_action(m, &cmd))
}
fn fill(w: &mut World, t: &str, req: &str, site: &str, bid: &str, rev: u64, qty: i64) -> ActionId {
    let cmd = SiteBeaconCommandV1::FulfillSiteBeacon {
        request_id: req.into(),
        site_id: site.into(),
        beacon_id: bid.into(),
        taker_material_ledger: MaterialLedgerId::agent(t),
        expected_revision: rev,
        fill_qty: qty,
    };
    w.submit_action(encode_site_beacon_body_action(t, &cmd))
}
fn xfer(
    w: &mut World,
    a: &str,
    from: MaterialLedgerId,
    to: MaterialLedgerId,
    amt: i64,
    km: i64,
) -> ActionId {
    w.submit_action(Action::TransferMaterial {
        requester_agent_id: a.into(),
        from_ledger: from,
        to_ledger: to,
        kind: "hardware_part".into(),
        amount: amt,
        distance_km: km,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    })
}
fn sched(w: &mut World, a: &str, f: &str, r: &str, k: &str, amt: i64) -> ActionId {
    let plan = RecipeExecutionPlan {
        accepted_batches: 1,
        consume: Vec::new(),
        produce: vec![MaterialStack::new(k, amt)],
        byproducts: Vec::new(),
        power_required: 2,
        duration_ticks: 1,
        reject_reason: None,
    };
    w.submit_action(Action::ScheduleRecipe {
        requester_agent_id: a.into(),
        factory_id: f.into(),
        recipe_id: r.into(),
        plan,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    })
}
fn deliv(
    w: &mut World,
    wid: &str,
    rcpt: &str,
    a: &str,
    (al, hp, el): (i64, i64, i64),
    sup: Option<&str>,
) -> Result<oasis7_world_state::CheckpointSupplyIngestOutcomeV1, crate::WorldError> {
    w.deliver_physical_supply_to_conflict_checkpoint(
        wid,
        "site-cp-1",
        rcpt,
        a,
        &MaterialLedgerId::agent(a),
        al,
        hp,
        el,
        sup.map(Into::into),
    )
}
fn site(
    w: &mut World,
    loc: &str,
    s: &str,
    (cx, cy): (i32, i32),
    m: FragmentMaterialKind,
    owner: &str,
    peers: &[&str],
) {
    w.set_location_anchor(LocationAnchorV1 {
        location_id: loc.into(),
        active: true,
        authority_revision: 1,
        effective_at: 0,
    })
    .unwrap();
    for id in std::iter::once(&owner).chain(peers.iter()) {
        let rev = w
            .state()
            .agent_location_authorities
            .get(*id)
            .map_or(1, |a| a.authority_revision + 1);
        w.set_agent_location_authority(AgentLocationAuthorityV1 {
            agent_id: (*id).into(),
            location_id: loc.into(),
            active: true,
            authority_revision: rev,
            effective_at: 0,
        })
        .unwrap();
    }
    w.set_factory_site_authority(FactorySiteAuthorityV1 {
        site_id: s.into(),
        location_id: loc.into(),
        owner_agent_id: owner.into(),
        authorized_agent_ids: Vec::new(),
        chunk_ready: true,
        active: true,
        authority_revision: 1,
        registered_at: 0,
    })
    .unwrap();
    w.bind_site_fragment_environment(SiteFragmentEnvironmentBindingV1 {
        site_id: s.into(),
        location_id: loc.into(),
        chunk_coord: ChunkCoord { x: cx, y: cy, z: 0 },
        fragment_id: None,
        material: m,
        is_micro_depot: s.contains("depot"),
        manifest_version: 1,
    })
    .unwrap();
}
fn build_fac(w: &mut World, b: &str, s: &str, spec: FactoryModuleSpec) {
    for st in &spec.build_cost {
        mat(w, MaterialLedgerId::agent(b), &st.kind, st.amount);
    }
    let prev = w
        .agent_resource_balance(b, ResourceKind::Electricity)
        .unwrap_or(0);
    res(w, b, ResourceKind::Electricity, prev + 30);
    w.set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
        factory_id: spec.factory_id.clone(),
        factory_kind: spec.factory_id.clone(),
        source_module_id: None,
        electricity_amount: 10,
        mode: FactoryConstructionPowerMode::StartOnlySink,
        authority_revision: 1,
        active: true,
    })
    .unwrap();
    w.upsert_factory_profile(FactoryProfileV1 {
        factory_id: spec.factory_id.clone(),
        tier: spec.tier,
        recipe_slots: spec.recipe_slots,
        tags: spec.tags.clone(),
    })
    .unwrap();
    w.submit_action(Action::BuildFactory {
        builder_agent_id: b.into(),
        site_id: s.into(),
        spec,
    });
    w.step().unwrap();
    w.step().unwrap();
}
fn rejected(w: &World, aid: ActionId) -> bool {
    w.journal().events.iter().any(|e| {
        e.caused_by == Some(CausedBy::Action(aid))
            && matches!(
                e.body,
                WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
            )
    })
}

#[test]
fn runtime_fragment_material_decay_and_spatial_crisis_forecast_zero_loss_vs_active_window() {
    let mut w = World::new();
    reg(
        &mut w,
        &[("op-sil", 0, 0), ("op-met", 2, 0), ("obs-far", 12, 12)],
    );
    site(
        &mut w,
        "loc-sil",
        "site-sil",
        (0, 0),
        FragmentMaterialKind::Silicate,
        "op-sil",
        &[],
    );
    site(
        &mut w,
        "loc-met",
        "site-met",
        (2, 0),
        FragmentMaterialKind::Metal,
        "op-met",
        &[],
    );
    site(
        &mut w,
        "loc-far",
        "site-far",
        (12, 12),
        FragmentMaterialKind::Carbon,
        "obs-far",
        &[],
    );
    let mut s_sil =
        progression_factory_spec(FACTORY_KIND_RADIATION_POWER_MK1, "plant-sil").unwrap();
    (
        s_sil.build_time_ticks,
        s_sil.recipe_slots,
        s_sil.maintenance_per_tick,
    ) = (1, 2, 2);
    let mut s_met = s_sil.clone();
    s_met.factory_id = "plant-met".into();
    build_fac(&mut w, "op-sil", "site-sil", s_sil);
    build_fac(&mut w, "op-met", "site-met", s_met);
    sched(
        &mut w,
        "op-sil",
        "plant-sil",
        "recipe.miner.extract_iron_ore",
        "iron_ore",
        10,
    );
    sched(
        &mut w,
        "op-met",
        "plant-met",
        "recipe.miner.extract_iron_ore",
        "iron_ore",
        10,
    );
    let barren = sched(
        &mut w,
        "op-met",
        "plant-met",
        "recipe.miner.extract_water_ice_fuel",
        "water_ice_fuel",
        2,
    );
    w.step().unwrap();
    assert!(
        w.journal()
            .events
            .iter()
            .any(|e| e.caused_by == Some(CausedBy::Action(barren))
                && matches!(
                    &e.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected {
                        reason: RejectReason::RuleDenied { .. },
                        ..
                    })
                ))
    );
    w.step().unwrap();
    let (sil_out, met_out) = (
        w.state().factories["plant-sil"].output_ledger.clone(),
        w.state().factories["plant-met"].output_ledger.clone(),
    );
    assert_eq!(
        (
            w.ledger_material_balance(&sil_out, "iron_ore"),
            w.ledger_material_balance(&met_out, "iron_ore")
        ),
        (7, 15)
    );
    let (d_sil, d_met) = (
        w.state().factories["plant-sil"].durability_ppm,
        w.state().factories["plant-met"].durability_ppm,
    );
    w.step().unwrap();
    assert_eq!(
        (
            d_sil - w.state().factories["plant-sil"].durability_ppm,
            d_met - w.state().factories["plant-met"].durability_ppm
        ),
        (2_000, 6_000)
    );
    let prof: MaterialProfileV1 = serde_json::from_str(r#"{"kind":"hardware_part","tier":2,"category":"component","stack_limit":500,"transport_loss_class":"low","decay_bps_per_tick":0,"default_priority":"standard"}"#).unwrap();
    w.upsert_material_profile(prof).unwrap();
    let (site_met, obs_far) = (
        MaterialLedgerId::site("site-met"),
        MaterialLedgerId::agent("obs-far"),
    );
    mat(&mut w, site_met.clone(), "hardware_part", 200);
    let (now, af) = (w.state().time, w.state().time + 3);
    let modif: CrisisRuleModifier = serde_json::from_str(r#"{"route_loss_multiplier_bps":30000,"route_loss_surcharge_bps_per_km":40,"power_attenuation_bps":5000,"ambient_wear_multiplier_bps":20000}"#).unwrap();
    let anchor = SpatialCrisisAnchor::Chunk(ChunkCoord { x: 2, y: 0, z: 0 });
    w.register_spatial_crisis_v2(
        CrisisInstanceV2::new_checked(
            "crisis-rad-met",
            "radiation_flare",
            3,
            anchor,
            now,
            3,
            af,
            af + 4,
            modif,
            now,
        )
        .unwrap(),
    )
    .unwrap();
    mat(&mut w, obs_far.clone(), "sensor_pack", 5);
    assert_eq!(w.visible_spatial_crises_for_agent("op-met", 1).len(), 1);
    assert!(w.visible_spatial_crises_for_agent("obs-far", 1).is_empty());
    w.register_mounted_sensor_pack("slot-sensor-far", "obs-far", Some("site-far".into()))
        .unwrap();
    let ff = w.visible_spatial_crises_for_agent("obs-far", 1);
    assert_eq!(
        (ff[0].visibility_source, ff[0].current_tick_inflicts_loss),
        (CrisisForecastVisibilitySource::MountedSensorPack, false)
    );
    let fq = w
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
    let dur = w.state().factories["plant-met"].durability_ppm;
    assert!(
        matches!(w.plan_power_plant_settlement_with_spatial_crises("plant-met", dur, dur - 6_000, "depreciation_tick"), PowerPlantTickSettlementOutcome::Credited(c) if c.electricity_credited == 12)
    );
    while w.state().time < af {
        let prev = w.state().factories["plant-met"].durability_ppm;
        w.step().unwrap();
        assert_eq!(
            prev - w.state().factories["plant-met"].durability_ppm,
            if w.state().time < af { 6_000 } else { 12_000 }
        );
    }
    let aq = w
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
    assert_eq!(aq.loss_bps, 55);
    assert!(aq.expected_loss_amount > fq.expected_loss_amount);
    let dur = w.state().factories["plant-met"].durability_ppm;
    assert!(
        matches!(w.plan_power_plant_settlement_with_spatial_crises("plant-met", dur, dur - 12_000, "depreciation_tick"), PowerPlantTickSettlementOutcome::Credited(c) if c.electricity_credited == 6)
    );
    xfer(&mut w, "op-met", site_met, obs_far.clone(), 100, 10);
    w.step().unwrap();
    w.step().unwrap();
    assert_eq!(
        w.ledger_material_balance(&obs_far, "hardware_part"),
        aq.expected_received_amount
    );
}

#[test]
fn runtime_escrow_beacon_body_actions_enforce_lock_single_fill_cas_expiry_and_journal_replay() {
    let mut w = World::new();
    reg(
        &mut w,
        &[
            ("maker", 1, 1),
            ("taker-a", 1, 1),
            ("taker-b", 1, 1),
            ("remote", 9, 9),
        ],
    );
    site(
        &mut w,
        "loc-depot",
        "site-micro-depot-alpha",
        (1, 1),
        FragmentMaterialKind::Silicate,
        "maker",
        &["taker-a", "taker-b"],
    );
    site(
        &mut w,
        "loc-remote",
        "site-remote",
        (9, 9),
        FragmentMaterialKind::Silicate,
        "remote",
        &[],
    );
    for id in ["maker", "taker-a", "taker-b", "remote"] {
        res(&mut w, id, ResourceKind::Electricity, 100);
    }
    let depot = MaterialLedgerId::site("site-micro-depot-alpha");
    mat(&mut w, depot.clone(), "hardware_part", 10);
    let (baseline, exp) = (w.snapshot(), w.state().time + 5);
    post(
        &mut w,
        "maker",
        "req-p1",
        "beacon-1",
        "site-micro-depot-alpha",
        8,
        5,
        exp,
    );
    w.step().unwrap();
    assert_eq!(w.ledger_material_balance(&depot, "hardware_part"), 2);
    let ds_id = xfer(
        &mut w,
        "maker",
        depot.clone(),
        MaterialLedgerId::site("site-remote"),
        5,
        100,
    );
    let rem_id = fill(
        &mut w,
        "remote",
        "req-rem",
        "site-micro-depot-alpha",
        "beacon-1",
        1,
        5,
    );
    fill(
        &mut w,
        "taker-a",
        "req-a",
        "site-micro-depot-alpha",
        "beacon-1",
        1,
        5,
    );
    let cas_id = fill(
        &mut w,
        "taker-b",
        "req-b",
        "site-micro-depot-alpha",
        "beacon-1",
        1,
        3,
    );
    w.step().unwrap();
    for rid in [ds_id, rem_id, cas_id] {
        assert!(rejected(&w, rid));
    }
    assert_eq!(
        (
            w.ledger_material_balance(&MaterialLedgerId::agent("taker-a"), "hardware_part"),
            w.ledger_material_balance(&MaterialLedgerId::agent("taker-b"), "hardware_part")
        ),
        (5, 0)
    );
    assert_eq!(
        (
            w.agent_resource_balance("maker", ResourceKind::Electricity),
            w.agent_resource_balance("taker-a", ResourceKind::Electricity)
        ),
        (Ok(125), Ok(75))
    );
    assert_eq!(
        (
            w.site_beacon_fulfilled_receipts_for_party("maker").len(),
            w.site_beacon_fulfilled_receipts_for_party("taker-a").len()
        ),
        (1, 1)
    );
    while w.state().time < exp {
        w.step().unwrap();
    }
    assert_eq!(w.ledger_material_balance(&depot, "hardware_part"), 5);
    assert!(w.readable_site_beacons_for_agent("taker-b", 1).is_empty());
    let replayed = World::from_snapshot(baseline, w.journal().clone()).unwrap();
    assert_eq!(
        replayed.state().spatial_beacon_registry().unwrap(),
        w.state().spatial_beacon_registry().unwrap()
    );
    assert_eq!(replayed.ledger_material_balance(&depot, "hardware_part"), 5);
}

#[test]
fn runtime_conflict_checkpoint_pool_enforces_starvation_tie_defender_holds_and_supplier_isolation()
{
    let mut lw = World::new();
    reg(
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
    form(&mut lw, "a1", "alliance.red", &["a2", "a3", "a4"]);
    form(&mut lw, "d1", "alliance.blue", &["d2"]);
    lw.step().unwrap();
    res(&mut lw, "a1", ResourceKind::Electricity, 100);
    res(&mut lw, "a1", ResourceKind::Data, 100);
    war(&mut lw, "a1", "war.legacy", "alliance.red", "alliance.blue");
    lw.step().unwrap();
    while lw.state().wars["war.legacy"].active {
        lw.step().unwrap();
    }
    assert_eq!(
        lw.state().wars["war.legacy"].winner_alliance_id.as_deref(),
        Some("alliance.red")
    );

    let mut w = World::new();
    reg(
        &mut w,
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
    site(
        &mut w,
        "loc-cp",
        "site-cp-1",
        (0, 0),
        FragmentMaterialKind::Metal,
        "d1",
        &["a1", "a2", "a3", "a4", "d2", "vendor-solo"],
    );
    site(
        &mut w,
        "loc-cp",
        "site-vendor-depot",
        (0, 0),
        FragmentMaterialKind::Metal,
        "vendor-solo",
        &["a1"],
    );
    site(
        &mut w,
        "loc-home-red",
        "site-red-warehouse",
        (7, 7),
        FragmentMaterialKind::Silicate,
        "a2",
        &[],
    );
    for id in ["a1", "d1", "vendor-solo"] {
        res(&mut w, id, ResourceKind::Electricity, 150);
        res(&mut w, id, ResourceKind::Data, 150);
    }
    mat(
        &mut w,
        MaterialLedgerId::site("site-red-warehouse"),
        "alloy_plate",
        9_000,
    );
    mat(&mut w, MaterialLedgerId::agent("a1"), "logistics_drone", 50);
    mat(
        &mut w,
        MaterialLedgerId::site("site-vendor-depot"),
        "hardware_part",
        6,
    );
    let v_exp = w.state().time + 20;
    post(
        &mut w,
        "vendor-solo",
        "req-vp",
        "beacon-v1",
        "site-vendor-depot",
        4,
        3,
        v_exp,
    );
    w.step().unwrap();
    fill(
        &mut w,
        "a1",
        "req-vb",
        "site-vendor-depot",
        "beacon-v1",
        1,
        4,
    );
    w.step().unwrap();
    form(&mut w, "a1", "alliance.red", &["a2", "a3", "a4"]);
    form(&mut w, "d1", "alliance.blue", &["d2"]);
    w.step().unwrap();
    w.set_versioned_conflict_settlement_profile(ConflictSettlementProfileV1::CheckpointLogisticsV1)
        .unwrap();
    war(&mut w, "a1", "war.starved", "alliance.red", "alliance.blue");
    w.step().unwrap();
    let inst = w
        .open_governed_conflict_for_war("war.starved", "branch-main", 2, &["site-cp-1".into()], 15)
        .unwrap();
    assert!(inst.is_isolated_non_participant("vendor-solo"));
    let v_el = w
        .agent_resource_balance("vendor-solo", ResourceKind::Electricity)
        .unwrap();
    deliv(
        &mut w,
        "war.starved",
        "rcpt-s1",
        "a1",
        (0, 2, 0),
        Some("vendor-solo"),
    )
    .unwrap();
    assert!(
        deliv(
            &mut w,
            "war.starved",
            "rcpt-s1",
            "a1",
            (0, 2, 5),
            Some("vendor-solo")
        )
        .is_err()
    );
    assert_eq!(
        w.advance_governed_conflict_checkpoint_window("war.starved")
            .unwrap()["site-cp-1"],
        CheckpointWindowStatusV1::SupplyStarvedStreakBroken
    );
    mat(&mut w, MaterialLedgerId::agent("a1"), "alloy_plate", 20);
    for r in ["rcpt-w2", "rcpt-w3"] {
        deliv(&mut w, "war.starved", r, "a1", (8, 0, 0), None).unwrap();
        assert_eq!(
            w.advance_governed_conflict_checkpoint_window("war.starved")
                .unwrap()["site-cp-1"],
            CheckpointWindowStatusV1::AttackerControlSustained
        );
    }
    while w.state().wars["war.starved"].active {
        w.step().unwrap();
    }
    let cs = &w.state().wars["war.starved"];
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
        w.agent_resource_balance("vendor-solo", ResourceKind::Electricity),
        Ok(v_el)
    );
    let ia = &w.state().conflict_logistics_registry().unwrap().instances["war.starved"];
    assert_eq!(
        ia.resolution,
        Some(ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo)
    );
    assert!(!ia.tenure_transferred && ia.is_isolated_non_participant("vendor-solo"));

    let drone_json = br#"{"mounted_slots":{"slot-drone-a1":{"owner_id":"a1","host_target":{"target_kind":"site","site_id":"site-cp-1"},"kind":"logistics_drone","status":{"state":"active"},"remaining_service_units":3},"slot-drone-remote":{"owner_id":"a1","host_target":{"target_kind":"site","site_id":"site-red-warehouse"},"kind":"logistics_drone","status":{"state":"active"},"remaining_service_units":3}}}"#.to_vec();
    w.append_event(
        WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
            module_id: "m4.capability_backpressure.v1".into(),
            trace_id: "seed-drone".into(),
            state: drone_json,
        }),
        None,
    )
    .unwrap();
    mat(&mut w, MaterialLedgerId::agent("a1"), "alloy_plate", 10);
    mat(&mut w, MaterialLedgerId::agent("d1"), "alloy_plate", 10);
    res(&mut w, "a1", ResourceKind::Electricity, 150);
    res(&mut w, "a1", ResourceKind::Data, 150);
    war(&mut w, "a1", "war.tied", "alliance.red", "alliance.blue");
    w.step().unwrap();
    w.open_governed_conflict_for_war("war.tied", "branch-main", 1, &["site-cp-1".into()], 15)
        .unwrap();
    deliv(&mut w, "war.tied", "rcpt-tie-a", "a1", (6, 0, 2), None).unwrap();
    assert_eq!(
        deliv(&mut w, "war.tied", "rcpt-dup", "a1", (0, 0, 0), None).unwrap(),
        oasis7_world_state::CheckpointSupplyIngestOutcomeV1::ZeroEligiblePhysicalUnits
    );
    assert_eq!(w.state().conflict_logistics_registry().unwrap().instances["war.tied"].checkpoints["site-cp-1"].attacker_delivered_units, 32);
    deliv(&mut w, "war.tied", "rcpt-tie-d", "d1", (8, 0, 0), None).unwrap();
    assert_eq!(
        w.advance_governed_conflict_checkpoint_window("war.tied")
            .unwrap()["site-cp-1"],
        CheckpointWindowStatusV1::DefenderHeldStreakBroken
    );
    while w.state().wars["war.tied"].active {
        w.step().unwrap();
    }
    assert_eq!(
        w.state().wars["war.tied"].winner_alliance_id.as_deref(),
        Some("alliance.blue")
    );
    assert_eq!(
        w.state().conflict_logistics_registry().unwrap().instances["war.tied"].resolution,
        Some(ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo)
    );
}

#[test]
fn runtime_escrow_beacon_expiry_runs_under_module_driven_gameplay_ticks() {
    use oasis7_wasm_abi::{
        ModuleCallFailure, ModuleCallRequest, ModuleManifest, ModuleOutput, ModuleRecord,
        ModuleRegistry, ModuleSandbox,
    };
    struct CompetingSandbox;
    impl ModuleSandbox for CompetingSandbox {
        fn call(&mut self, req: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
            let emits = if req.trace_id.starts_with("tick-") {
                vec![oasis7_wasm_abi::ModuleEmit {
                    kind: "gameplay.lifecycle.directives".into(),
                    payload: serde_json::from_str(r#"{"directives":[{"type":"war_conclude","war_id":"war.m5.gov","winner_alliance_id":"alliance.red","loser_alliance_id":"alliance.blue","aggressor_score":999,"defender_score":10,"summary":"override","participant_outcomes":[]}]}"#).unwrap(),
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
    let mut w = World::new();
    reg(
        &mut w,
        &[
            ("maker-m5", 0, 0),
            ("r1", 0, 0),
            ("r2", 0, 0),
            ("b1", 0, 0),
            ("b2", 0, 0),
        ],
    );
    site(
        &mut w,
        "loc-m5",
        "site-m5-depot",
        (0, 0),
        FragmentMaterialKind::Silicate,
        "maker-m5",
        &[],
    );
    let depot = MaterialLedgerId::site("site-m5-depot");
    mat(&mut w, depot.clone(), "hardware_part", 6);
    let bytes =
        hex::decode("0061736d0100000001040160000003020100070a010672656475636500000a040102000b")
            .unwrap();
    let hash = crate::util::sha256_hex(&bytes);
    w.register_module_artifact(hash.clone(), &bytes).unwrap();
    let manifest: ModuleManifest = serde_json::from_value(serde_json::json!({
        "module_id":"m5.test.tick.noop","name":"Noop","version":"0.1.0","kind":"reducer","role":"gameplay","wasm_hash":hash,"interface_version":"wasm-1",
        "abi_contract":{"abi_version":1,"input_schema":"gameplay.input@1","output_schema":"gameplay.output@1","gameplay":{"kind":"crisis","game_modes":["sandbox"],"min_players":1}},
        "exports":["reduce"],"subscriptions":[{"event_kinds":[],"action_kinds":[],"stage":"tick"}],
        "required_caps":[],"limits":{"max_mem_bytes":65536,"max_gas":10000,"max_call_rate":8,"max_output_bytes":1024,"max_effects":0,"max_emits":2}
    })).unwrap();
    w.module_registry.records.insert(
        ModuleRegistry::record_key("m5.test.tick.noop", "0.1.0"),
        ModuleRecord {
            manifest,
            registered_at: 0,
            registered_by: "maker-m5".into(),
            audit_event_id: None,
        },
    );
    w.module_registry
        .active
        .insert("m5.test.tick.noop".into(), "0.1.0".into());
    let (mut sb, exp) = (CompetingSandbox, w.state().time + 2);
    post(
        &mut w,
        "maker-m5",
        "req-m5",
        "beacon-m5-1",
        "site-m5-depot",
        4,
        5,
        exp,
    );
    w.step_with_modules(&mut sb).unwrap();
    assert_eq!(w.ledger_material_balance(&depot, "hardware_part"), 2);
    w.step_with_modules(&mut sb).unwrap();
    assert_eq!(w.ledger_material_balance(&depot, "hardware_part"), 6);
    form(&mut w, "r1", "alliance.red", &["r2"]);
    form(&mut w, "b1", "alliance.blue", &["b2"]);
    w.step_with_modules(&mut sb).unwrap();
    res(&mut w, "r1", ResourceKind::Electricity, 100);
    res(&mut w, "r1", ResourceKind::Data, 100);
    w.set_versioned_conflict_settlement_profile(ConflictSettlementProfileV1::CheckpointLogisticsV1)
        .unwrap();
    war(&mut w, "r1", "war.m5.gov", "alliance.red", "alliance.blue");
    w.step_with_modules(&mut sb).unwrap();
    w.open_governed_conflict_for_war("war.m5.gov", "branch-m5", 1, &["site-m5-depot".into()], 15)
        .unwrap();
    while w.state().wars["war.m5.gov"].active {
        w.step_with_modules(&mut sb).unwrap();
    }
    assert_eq!(
        w.state().wars["war.m5.gov"].winner_alliance_id.as_deref(),
        Some("alliance.blue")
    );
    assert_eq!(
        w.state().conflict_logistics_registry().unwrap().instances["war.m5.gov"].resolution,
        Some(ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo)
    );
}
