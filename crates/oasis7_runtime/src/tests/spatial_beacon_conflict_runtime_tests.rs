use crate::{
    Action, ActionId, CausedBy, DomainEvent, MaterialLedgerId, RejectReason, World, WorldEventBody,
    WorldTime,
};
use oasis7_agent_api::conflict_logistics::{CheckpointWindowStatusV1 as Win, *};
use oasis7_agent_api::spatial_beacon::*;
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_agent_api::world_geometry::{CHUNK_SIZE_X_CM, ChunkCoord};
use oasis7_agent_api::world_quote::{FACTORY_KIND_RADIATION_POWER_MK1, progression_factory_spec};
use oasis7_wasm_abi::{
    FactoryModuleSpec, ModuleCallFailure, ModuleCallRequest, ModuleManifest, ModuleOutput,
    ModuleRecord, ModuleRegistry, ModuleSandbox, ModuleStateUpdate,
};
use oasis7_world_state::state::PowerPlantTickSettlementOutcome as PwrOut;
use serde::de::DeserializeOwned;

fn js<T: DeserializeOwned>(s: impl AsRef<str>) -> T {
    serde_json::from_str(s.as_ref()).unwrap()
}
fn ag(id: &str) -> MaterialLedgerId {
    MaterialLedgerId::agent(id)
}
fn st(id: &str) -> MaterialLedgerId {
    MaterialLedgerId::site(id)
}
fn p4(s: &str) -> (&str, &str, &str, &str) {
    let v: Vec<&str> = s.split(':').collect();
    (v[0], v[1], v[2], v[3])
}
fn reg(w: &mut World, csv: &str) {
    for row in csv.split(',') {
        let v: Vec<&str> = row.split(':').collect();
        let (cx, cy): (i64, i64) = (v[1].parse().unwrap(), v[2].parse().unwrap());
        let pos = GeoPos::new(
            cx * CHUNK_SIZE_X_CM + 1_000,
            cy * CHUNK_SIZE_X_CM + 1_000,
            0,
        );
        w.submit_action(Action::RegisterAgent {
            agent_id: v[0].into(),
            pos,
        });
    }
    w.step().unwrap();
}
fn site(w: &mut World, spec: &str, (cx, cy): (i32, i32), peers: &str) {
    let (loc, s, mat, owner) = p4(spec);
    w.set_location_anchor(js(format!(
        r#"{{"location_id":"{loc}","active":true,"authority_revision":1,"effective_at":0}}"#
    )))
    .unwrap();
    for id in std::iter::once(owner).chain(peers.split(',').filter(|x| !x.is_empty())) {
        let rev = w
            .state()
            .agent_location_authorities
            .get(id)
            .map_or(1, |a| a.authority_revision + 1);
        w.set_agent_location_authority(js(format!(r#"{{"agent_id":"{id}","location_id":"{loc}","active":true,"authority_revision":{rev},"effective_at":0}}"#))).unwrap();
    }
    w.set_factory_site_authority(js(format!(r#"{{"site_id":"{s}","location_id":"{loc}","owner_agent_id":"{owner}","authorized_agent_ids":[],"chunk_ready":true,"active":true,"authority_revision":1,"registered_at":0}}"#))).unwrap();
    let depot = s.contains("depot");
    w.bind_site_fragment_environment(js(format!(r#"{{"site_id":"{s}","location_id":"{loc}","chunk_coord":{{"x":{cx},"y":{cy},"z":0}},"material":"{mat}","is_micro_depot":{depot},"manifest_version":1}}"#))).unwrap();
}
fn build_fac(w: &mut World, b: &str, s: &str, spec: FactoryModuleSpec) {
    for c in &spec.build_cost {
        set_mat(w, ag(b), &c.kind, c.amount);
    }
    let prev = w
        .agent_resource_balance(b, ResourceKind::Electricity)
        .unwrap_or(0);
    w.set_agent_resource_balance(b, ResourceKind::Electricity, prev + 30)
        .unwrap();
    let (fid, tier, slots, tags) = (
        &spec.factory_id,
        spec.tier,
        spec.recipe_slots,
        serde_json::to_string(&spec.tags).unwrap(),
    );
    w.set_factory_construction_power_profile(js(format!(r#"{{"factory_id":"{fid}","factory_kind":"{fid}","electricity_amount":10,"mode":"start_only_sink","authority_revision":1,"active":true}}"#))).unwrap();
    w.upsert_factory_profile(js(format!(
        r#"{{"factory_id":"{fid}","tier":{tier},"recipe_slots":{slots},"tags":{tags}}}"#
    )))
    .unwrap();
    w.submit_action(Action::BuildFactory {
        builder_agent_id: b.into(),
        site_id: s.into(),
        spec,
    });
    w.step().unwrap();
    w.step().unwrap();
}
fn post(w: &mut World, spec: &str, (qty, price, exp): (i64, i64, WorldTime)) -> ActionId {
    let (m, req, bid, s) = p4(spec);
    let cmd: SiteBeaconCommandV1 = js(format!(
        r#"{{"type":"post_site_beacon","request_id":"{req}","beacon_id":"{bid}","site_id":"{s}","maker_material_ledger":{{"site":"{s}"}},"side":"sell_material","material_kind":"hardware_part","qty":{qty},"settlement_currency":"electricity","unit_price_electricity_or_oc":{price},"expires_at_tick":{exp}}}"#
    ));
    w.submit_action(encode_site_beacon_body_action(m, &cmd))
}
fn fill(w: &mut World, spec: &str, (rev, qty): (u64, i64)) -> ActionId {
    let (t, req, s, bid) = p4(spec);
    let cmd: SiteBeaconCommandV1 = js(format!(
        r#"{{"type":"fulfill_site_beacon","request_id":"{req}","site_id":"{s}","beacon_id":"{bid}","taker_material_ledger":{{"agent":"{t}"}},"expected_revision":{rev},"fill_qty":{qty}}}"#
    ));
    w.submit_action(encode_site_beacon_body_action(t, &cmd))
}
fn xfer(
    w: &mut World,
    a: &str,
    from: &MaterialLedgerId,
    to: &MaterialLedgerId,
    (amt, km): (i64, i64),
) -> ActionId {
    let (fj, tj) = (
        serde_json::to_string(from).unwrap(),
        serde_json::to_string(to).unwrap(),
    );
    w.submit_action(js(format!(r#"{{"type":"TransferMaterial","data":{{"requester_agent_id":"{a}","from_ledger":{fj},"to_ledger":{tj},"kind":"hardware_part","amount":{amt},"distance_km":{km},"route_ids":[],"auto_reroute":false}}}}"#)))
}
fn mine(w: &mut World, a: &str, f: &str, ore: &str, amt: i64) -> ActionId {
    w.submit_action(js(format!(r#"{{"type":"ScheduleRecipe","data":{{"requester_agent_id":"{a}","factory_id":"{f}","recipe_id":"recipe.miner.extract_{ore}","plan":{{"accepted_batches":1,"consume":[],"produce":[{{"kind":"{ore}","amount":{amt}}}],"byproducts":[],"power_required":2,"duration_ticks":1}},"logistics_route_ids":[],"logistics_path_ids":[]}}}}"#)))
}
fn form(w: &mut World, p: &str, id: &str, members: &[&str]) {
    let mj = serde_json::to_string(members).unwrap();
    w.submit_action(js(format!(r#"{{"type":"FormAlliance","data":{{"proposer_agent_id":"{p}","alliance_id":"{id}","members":{mj},"charter":"{id}"}}}}"#)));
}
fn decl_war(w: &mut World, spec: &str) {
    let (a, wid, agg, def) = p4(spec);
    w.submit_action(js(format!(r#"{{"type":"DeclareWar","data":{{"initiator_agent_id":"{a}","war_id":"{wid}","aggressor_alliance_id":"{agg}","defender_alliance_id":"{def}","objective":"cp","intensity":1}}}}"#)));
}
fn deliv(
    w: &mut World,
    spec: &str,
    (al, hp, el): (i64, i64, i64),
    sup: Option<&str>,
) -> Result<oasis7_world_state::CheckpointSupplyIngestOutcomeV1, crate::WorldError> {
    let v: Vec<&str> = spec.split(':').collect();
    w.deliver_physical_supply_to_conflict_checkpoint(
        v[0],
        "site-cp-1",
        v[1],
        v[2],
        &ag(v[2]),
        al,
        hp,
        el,
        sup.map(Into::into),
    )
}
fn set_mat(w: &mut World, l: MaterialLedgerId, k: &str, v: i64) {
    w.set_ledger_material_balance(l, k, v).unwrap();
}
fn mat(w: &World, l: &MaterialLedgerId, k: &str) -> i64 {
    w.ledger_material_balance(l, k)
}
fn set_res(w: &mut World, id: &str, el: i64, da: i64) {
    w.set_agent_resource_balance(id, ResourceKind::Electricity, el)
        .unwrap();
    w.set_agent_resource_balance(id, ResourceKind::Data, da)
        .unwrap();
}
fn el_of(w: &World, id: &str) -> i64 {
    w.agent_resource_balance(id, ResourceKind::Electricity)
        .unwrap()
}
fn dur_of(w: &World, f: &str) -> i64 {
    w.state().factories[f].durability_ppm
}
fn vis(w: &World, id: &str) -> Vec<CrisisForecastReadViewV1> {
    w.state()
        .project_visible_spatial_crises_for_agent(id, w.state().time, 1)
}
fn quote(
    w: &World,
    from: &MaterialLedgerId,
    to: &MaterialLedgerId,
) -> crate::LogisticsTransferQuote {
    w.logistics_transfer_quote("op-met", from, to, "hardware_part", 100, 10, None)
        .unwrap()
}
fn adv_win(w: &mut World, wid: &str) -> Win {
    w.advance_governed_conflict_checkpoint_window(wid).unwrap()["site-cp-1"]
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
fn runtime_fragment_material_decay_spatial_crisis_forecast_and_site_escrow_beacon_lifecycle() {
    let mut w = World::new();
    reg(&mut w, "op-sil:0:0,op-met:2:0,obs-far:12:12,maker:1:1");
    reg(&mut w, "taker-a:1:1,taker-b:1:1");
    site(&mut w, "loc-sil:site-sil:silicate:op-sil", (0, 0), "");
    site(&mut w, "loc-met:site-met:metal:op-met", (2, 0), "");
    site(&mut w, "loc-far:site-far:carbon:obs-far", (12, 12), "");
    site(
        &mut w,
        "loc-d:site-depot-a:silicate:maker",
        (1, 1),
        "taker-a,taker-b",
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
    mine(&mut w, "op-sil", "plant-sil", "iron_ore", 10);
    mine(&mut w, "op-met", "plant-met", "iron_ore", 10);
    let barren = mine(&mut w, "op-met", "plant-met", "water_ice_fuel", 2);
    w.step().unwrap();
    assert!(rejected(&w, barren));
    w.step().unwrap();
    let (sil_out, met_out) = (
        w.state().factories["plant-sil"].output_ledger.clone(),
        w.state().factories["plant-met"].output_ledger.clone(),
    );
    assert_eq!(
        (mat(&w, &sil_out, "iron_ore"), mat(&w, &met_out, "iron_ore")),
        (7, 15)
    );
    let (d_sil, d_met) = (dur_of(&w, "plant-sil"), dur_of(&w, "plant-met"));
    w.step().unwrap();
    assert_eq!(
        (
            d_sil - dur_of(&w, "plant-sil"),
            d_met - dur_of(&w, "plant-met")
        ),
        (2_000, 6_000)
    );
    w.upsert_material_profile(js(r#"{"kind":"hardware_part","tier":2,"category":"component","stack_limit":500,"transport_loss_class":"low","decay_bps_per_tick":0,"default_priority":"standard"}"#)).unwrap();
    let (site_met, obs_far, depot) = (st("site-met"), ag("obs-far"), st("site-depot-a"));
    set_mat(&mut w, site_met.clone(), "hardware_part", 200);
    let (now, af) = (w.state().time, w.state().time + 3);
    let modif: CrisisRuleModifier = js(
        r#"{"route_loss_multiplier_bps":30000,"route_loss_surcharge_bps_per_km":40,"power_attenuation_bps":5000,"ambient_wear_multiplier_bps":20000}"#,
    );
    let anchor = SpatialCrisisAnchor::Chunk(ChunkCoord { x: 2, y: 0, z: 0 });
    w.register_spatial_crisis_v2(
        CrisisInstanceV2::new_checked("c-met", "flare", 3, anchor, now, 3, af, af + 4, modif, now)
            .unwrap(),
    )
    .unwrap();
    set_mat(&mut w, obs_far.clone(), "sensor_pack", 5);
    assert_eq!((vis(&w, "op-met").len(), vis(&w, "obs-far").len()), (1, 0));
    w.register_mounted_sensor_pack("slot-far", "obs-far", Some("site-far".into()))
        .unwrap();
    let ff = vis(&w, "obs-far");
    assert_eq!(
        (ff[0].visibility_source, ff[0].current_tick_inflicts_loss),
        (CrisisForecastVisibilitySource::MountedSensorPack, false)
    );
    assert_eq!(quote(&w, &site_met, &obs_far).loss_bps, 5);
    let dur = dur_of(&w, "plant-met");
    assert!(
        matches!(w.state().plan_site_power_plant_settlement_with_spatial_crises("plant-met", dur, dur - 6_000, "depreciation_tick", w.state().time), PwrOut::Credited(c) if c.electricity_credited == 12)
    );
    while w.state().time < af {
        let prev = dur_of(&w, "plant-met");
        w.step().unwrap();
        assert_eq!(
            prev - dur_of(&w, "plant-met"),
            if w.state().time < af { 6_000 } else { 12_000 }
        );
    }
    let aq = quote(&w, &site_met, &obs_far);
    assert_eq!(aq.loss_bps, 55);
    let dur = dur_of(&w, "plant-met");
    assert!(
        matches!(w.state().plan_site_power_plant_settlement_with_spatial_crises("plant-met", dur, dur - 12_000, "depreciation_tick", w.state().time), PwrOut::Credited(c) if c.electricity_credited == 6)
    );
    xfer(&mut w, "op-met", &site_met, &obs_far, (100, 10));
    w.step().unwrap();
    w.step().unwrap();
    assert_eq!(
        mat(&w, &obs_far, "hardware_part"),
        aq.expected_received_amount
    );

    for id in ["maker", "taker-a", "taker-b", "obs-far"] {
        set_res(&mut w, id, 100, 0);
    }
    set_mat(&mut w, depot.clone(), "hardware_part", 10);
    let (baseline, exp) = (w.snapshot(), w.state().time + 4);
    post(&mut w, "maker:rp1:b1:site-depot-a", (8, 5, exp));
    w.step().unwrap();
    assert_eq!(mat(&w, &depot, "hardware_part"), 2);
    let ds = xfer(&mut w, "maker", &depot, &st("site-far"), (5, 100));
    let rem = fill(&mut w, "obs-far:rf-rem:site-depot-a:b1", (1, 5));
    fill(&mut w, "taker-a:rf-a:site-depot-a:b1", (1, 5));
    let cas = fill(&mut w, "taker-b:rf-b:site-depot-a:b1", (1, 3));
    w.step().unwrap();
    assert!(rejected(&w, ds) && rejected(&w, rem) && rejected(&w, cas));
    assert_eq!(
        (
            mat(&w, &ag("taker-a"), "hardware_part"),
            mat(&w, &ag("taker-b"), "hardware_part")
        ),
        (5, 0)
    );
    assert_eq!((el_of(&w, "maker"), el_of(&w, "taker-a")), (125, 75));
    assert_eq!(
        w.state()
            .site_beacon_fulfilled_receipts_for_party("taker-a")
            .len(),
        1
    );
    while w.state().time < exp {
        w.step().unwrap();
    }
    assert_eq!(mat(&w, &depot, "hardware_part"), 5);
    let replayed = World::from_snapshot(baseline, w.journal().clone()).unwrap();
    assert_eq!(
        replayed.state().spatial_beacon_registry().unwrap(),
        w.state().spatial_beacon_registry().unwrap()
    );
}

#[test]
fn runtime_conflict_checkpoint_pool_enforces_starvation_tie_defender_holds_supplier_isolation_and_m5_guard()
 {
    struct CompetingSandbox;
    impl ModuleSandbox for CompetingSandbox {
        fn call(&mut self, req: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
            let emits = if req.trace_id.starts_with("tick-") {
                let p = js(
                    r#"{"directives":[{"type":"war_conclude","war_id":"war.tied","winner_alliance_id":"alliance.red","loser_alliance_id":"alliance.blue","aggressor_score":999,"defender_score":10,"summary":"override","participant_outcomes":[]}]}"#,
                );
                vec![oasis7_wasm_abi::ModuleEmit {
                    kind: "gameplay.lifecycle.directives".into(),
                    payload: p,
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
    let mut lw = World::new();
    reg(&mut lw, "a1:0:0,a2:1:0,a3:2:0,a4:3:0,d1:4:0,d2:5:0");
    assert_eq!(
        lw.state().active_conflict_settlement_profile(),
        ConflictSettlementProfileV1::LegacyCoreDefer
    );
    form(&mut lw, "a1", "alliance.red", &["a2", "a3", "a4"]);
    form(&mut lw, "d1", "alliance.blue", &["d2"]);
    lw.step().unwrap();
    set_res(&mut lw, "a1", 100, 100);
    decl_war(&mut lw, "a1:war.legacy:alliance.red:alliance.blue");
    while lw.state().wars.get("war.legacy").is_none_or(|x| x.active) {
        lw.step().unwrap();
    }
    assert_eq!(
        lw.state().wars["war.legacy"].winner_alliance_id.as_deref(),
        Some("alliance.red")
    );

    let mut w = World::new();
    reg(&mut w, "a1:0:0,a2:0:0,a3:0:0,a4:0:0");
    reg(&mut w, "d1:0:0,d2:0:0,vendor-solo:0:0");
    site(
        &mut w,
        "loc-cp:site-cp-1:metal:d1",
        (0, 0),
        "a1,a2,a3,a4,d2,vendor-solo",
    );
    site(
        &mut w,
        "loc-cp:site-v-depot:metal:vendor-solo",
        (0, 0),
        "a1",
    );
    site(&mut w, "loc-home:site-red-wh:silicate:a2", (7, 7), "");
    for id in ["a1", "d1", "vendor-solo"] {
        set_res(&mut w, id, 150, 150);
    }
    let v_dep = st("site-v-depot");
    set_mat(&mut w, st("site-red-wh"), "alloy_plate", 9_000);
    set_mat(&mut w, ag("a1"), "logistics_drone", 50);
    set_mat(&mut w, v_dep.clone(), "hardware_part", 6);
    post(
        &mut w,
        "vendor-solo:rvp:bv1:site-v-depot",
        (4, 3, w.state().time + 20),
    );
    w.step().unwrap();
    fill(&mut w, "a1:rvb:site-v-depot:bv1", (1, 4));
    w.step().unwrap();
    form(&mut w, "a1", "alliance.red", &["a2", "a3", "a4"]);
    form(&mut w, "d1", "alliance.blue", &["d2"]);
    w.step().unwrap();
    w.set_versioned_conflict_settlement_profile(ConflictSettlementProfileV1::CheckpointLogisticsV1)
        .unwrap();
    decl_war(&mut w, "a1:war.starved:alliance.red:alliance.blue");
    w.step().unwrap();
    let inst = w
        .open_governed_conflict_for_war("war.starved", "branch-main", 2, &["site-cp-1".into()], 15)
        .unwrap();
    assert!(inst.is_isolated_non_participant("vendor-solo"));
    let v_el = el_of(&w, "vendor-solo");
    deliv(&mut w, "war.starved:rs1:a1", (0, 2, 0), Some("vendor-solo")).unwrap();
    assert!(deliv(&mut w, "war.starved:rs1:a1", (0, 2, 5), Some("vendor-solo")).is_err());
    assert_eq!(
        adv_win(&mut w, "war.starved"),
        Win::SupplyStarvedStreakBroken
    );
    set_mat(&mut w, ag("a1"), "alloy_plate", 20);
    for r in ["war.starved:rw2:a1", "war.starved:rw3:a1"] {
        deliv(&mut w, r, (8, 0, 0), None).unwrap();
        assert_eq!(
            adv_win(&mut w, "war.starved"),
            Win::AttackerControlSustained
        );
    }
    while w.state().wars["war.starved"].active {
        w.step().unwrap();
    }
    let cs = &w.state().wars["war.starved"];
    assert_eq!(
        (cs.winner_alliance_id.as_deref(), el_of(&w, "vendor-solo")),
        (Some("alliance.blue"), v_el)
    );
    assert!(
        !cs.participant_outcomes
            .iter()
            .any(|o| o.agent_id == "vendor-solo")
    );

    let bytes =
        hex::decode("0061736d0100000001040160000003020100070a010672656475636500000a040102000b")
            .unwrap();
    let hash = crate::util::sha256_hex(&bytes);
    w.register_module_artifact(hash.clone(), &bytes).unwrap();
    let manifest: ModuleManifest = js(format!(
        r#"{{"module_id":"m5.noop","name":"N","version":"0.1.0","kind":"reducer","role":"gameplay","wasm_hash":"{hash}","interface_version":"wasm-1","abi_contract":{{"abi_version":1,"input_schema":"gameplay.input@1","output_schema":"gameplay.output@1","gameplay":{{"kind":"crisis","game_modes":["sandbox"],"min_players":1}}}},"exports":["reduce"],"subscriptions":[{{"event_kinds":[],"action_kinds":[],"stage":"tick"}}],"required_caps":[],"limits":{{"max_mem_bytes":65536,"max_gas":10000,"max_call_rate":8,"max_output_bytes":1024,"max_effects":0,"max_emits":2}}}}"#
    ));
    let rec = ModuleRecord {
        manifest,
        registered_at: 0,
        registered_by: "a1".into(),
        audit_event_id: None,
    };
    w.module_registry
        .records
        .insert(ModuleRegistry::record_key("m5.noop", "0.1.0"), rec);
    w.module_registry
        .active
        .insert("m5.noop".into(), "0.1.0".into());
    let mut sb = CompetingSandbox;
    post(
        &mut w,
        "vendor-solo:rvp2:bv2:site-v-depot",
        (2, 3, w.state().time + 2),
    );
    w.step_with_modules(&mut sb).unwrap();
    assert_eq!(mat(&w, &v_dep, "hardware_part"), 0);
    w.step_with_modules(&mut sb).unwrap();
    assert_eq!(mat(&w, &v_dep, "hardware_part"), 2);

    let drone = br#"{"mounted_slots":{"slot-drone-a1":{"owner_id":"a1","host_target":{"target_kind":"site","site_id":"site-cp-1"},"kind":"logistics_drone","status":{"state":"active"},"remaining_service_units":3},"slot-drone-rem":{"owner_id":"a1","host_target":{"target_kind":"site","site_id":"site-red-wh"},"kind":"logistics_drone","status":{"state":"active"},"remaining_service_units":3}}}"#.to_vec();
    let seed = ModuleStateUpdate {
        module_id: "m4.capability_backpressure.v1".into(),
        trace_id: "seed-drone".into(),
        state: drone,
    };
    w.append_event(WorldEventBody::ModuleStateUpdated(seed), None)
        .unwrap();
    set_mat(&mut w, ag("a1"), "alloy_plate", 10);
    set_mat(&mut w, ag("d1"), "alloy_plate", 10);
    set_res(&mut w, "a1", 150, 150);
    decl_war(&mut w, "a1:war.tied:alliance.red:alliance.blue");
    w.step_with_modules(&mut sb).unwrap();
    w.open_governed_conflict_for_war("war.tied", "branch-main", 1, &["site-cp-1".into()], 15)
        .unwrap();
    deliv(&mut w, "war.tied:rt-a:a1", (6, 0, 2), None).unwrap();
    assert_eq!(
        deliv(&mut w, "war.tied:rt-dup:a1", (0, 0, 0), None).unwrap(),
        oasis7_world_state::CheckpointSupplyIngestOutcomeV1::ZeroEligiblePhysicalUnits
    );
    assert_eq!(w.state().conflict_logistics_registry().unwrap().instances["war.tied"].checkpoints["site-cp-1"].attacker_delivered_units, 32);
    deliv(&mut w, "war.tied:rt-d:d1", (8, 0, 0), None).unwrap();
    assert_eq!(adv_win(&mut w, "war.tied"), Win::DefenderHeldStreakBroken);
    while w.state().wars["war.tied"].active {
        w.step_with_modules(&mut sb).unwrap();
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
