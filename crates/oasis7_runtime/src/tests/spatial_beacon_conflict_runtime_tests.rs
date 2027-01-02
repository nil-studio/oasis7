use crate::{
    Action, ActionId, CausedBy, DomainEvent, MaterialLedgerId as L, World, WorldEventBody,
    WorldTime,
};
use oasis7_agent_api::FactoryModuleSpec;
use oasis7_agent_api::spatial_beacon::*;
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_agent_api::world_geometry::{CHUNK_SIZE_X_CM, ChunkCoord};
use oasis7_agent_api::world_quote::{FACTORY_KIND_RADIATION_POWER_MK1, progression_factory_spec};
use oasis7_world_state::state::PowerPlantTickSettlementOutcome as PwrOut;
use serde::de::DeserializeOwned;
fn js<T: DeserializeOwned>(s: impl AsRef<str>) -> T {
    serde_json::from_str(s.as_ref()).unwrap()
}
fn p4(s: &str) -> [&str; 4] {
    s.split(':').collect::<Vec<_>>().try_into().unwrap()
}
fn reg(w: &mut World, csv: &str) {
    for row in csv.split(',') {
        let v: Vec<&str> = row.split(':').collect();
        let (cx, cy): (i64, i64) = (v[1].parse().unwrap(), v[2].parse().unwrap());
        let (px, py) = (cx * CHUNK_SIZE_X_CM + 1_000, cy * CHUNK_SIZE_X_CM + 1_000);
        let (agent_id, pos) = (v[0].into(), GeoPos::new(px, py, 0));
        w.submit_action(Action::RegisterAgent { agent_id, pos });
    }
    w.step().unwrap();
}
fn site(w: &mut World, spec: &str, (cx, cy): (i32, i32), peers: &str) {
    let [loc, s, mat, owner] = p4(spec);
    let anc = format!(
        r#"{{"location_id":"{loc}","active":true,"authority_revision":1,"effective_at":0}}"#
    );
    w.set_location_anchor(js(anc)).unwrap();
    for id in std::iter::once(owner).chain(peers.split(',').filter(|x| !x.is_empty())) {
        let rev = w
            .state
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
        set_mat(w, L::agent(b), &c.kind, c.amount);
    }
    let el = ResourceKind::Electricity;
    let prev = w.agent_resource_balance(b, el).unwrap_or(0);
    w.set_agent_resource_balance(b, el, prev + 30).unwrap();
    let (fid, tags) = (&spec.factory_id, serde_json::to_string(&spec.tags).unwrap());
    w.set_factory_construction_power_profile(js(format!(r#"{{"factory_id":"{fid}","factory_kind":"{fid}","electricity_amount":10,"mode":"start_only_sink","authority_revision":1,"active":true}}"#))).unwrap();
    let prof = format!(
        r#"{{"factory_id":"{fid}","tier":{},"recipe_slots":{},"tags":{tags}}}"#,
        spec.tier, spec.recipe_slots
    );
    w.upsert_factory_profile(js(prof)).unwrap();
    let (builder_agent_id, site_id) = (b.into(), s.into());
    w.submit_action(Action::BuildFactory {
        builder_agent_id,
        site_id,
        spec,
    });
    w.step().unwrap();
    w.step().unwrap();
}
fn post(w: &mut World, spec: &str, (qty, price, exp): (i64, i64, WorldTime)) -> ActionId {
    let [m, req, bid, s] = p4(spec);
    let cmd: SiteBeaconCommandV1 = js(format!(
        r#"{{"op":"post_site_beacon","request_id":"{req}","beacon_id":"{bid}","site_id":"{s}","maker_material_ledger":"site:{s}","side":"sell_material","material_kind":"hardware_part","qty":{qty},"settlement_currency":"electricity","unit_price_electricity_or_oc":{price},"expires_at_tick":{exp}}}"#
    ));
    w.submit_action(encode_site_beacon_body_action(m, &cmd))
}
fn fill(w: &mut World, spec: &str, (rev, qty): (u64, i64)) -> ActionId {
    let [t, req, s, bid] = p4(spec);
    let cmd: SiteBeaconCommandV1 = js(format!(
        r#"{{"op":"fulfill_site_beacon","request_id":"{req}","site_id":"{s}","beacon_id":"{bid}","taker_material_ledger":"agent:{t}","expected_revision":{rev},"fill_qty":{qty}}}"#
    ));
    w.submit_action(encode_site_beacon_body_action(t, &cmd))
}
fn xfer(w: &mut World, a: &str, f: &L, t: &L, (amt, km): (i64, i64)) -> ActionId {
    let fj = serde_json::to_string(f).unwrap();
    let tj = serde_json::to_string(t).unwrap();
    w.submit_action(js(format!(r#"{{"type":"TransferMaterial","data":{{"requester_agent_id":"{a}","from_ledger":{fj},"to_ledger":{tj},"kind":"hardware_part","amount":{amt},"distance_km":{km},"route_ids":[],"auto_reroute":false}}}}"#)))
}
fn mine(w: &mut World, a: &str, f: &str, ore: &str, amt: i64) -> ActionId {
    w.submit_action(js(format!(r#"{{"type":"ScheduleRecipe","data":{{"requester_agent_id":"{a}","factory_id":"{f}","recipe_id":"recipe.miner.extract_{ore}","plan":{{"accepted_batches":1,"consume":[],"produce":[{{"kind":"{ore}","amount":{amt}}}],"byproducts":[],"power_required":2,"duration_ticks":1}},"logistics_route_ids":[],"logistics_path_ids":[]}}}}"#)))
}
fn set_mat(w: &mut World, l: L, k: &str, v: i64) {
    w.set_ledger_material_balance(l, k, v).unwrap();
}
fn mat(w: &World, l: &L, k: &str) -> i64 {
    w.ledger_material_balance(l, k)
}
fn dur_of(w: &World, f: &str) -> i64 {
    w.state().factories[f].durability_ppm
}
fn vis(w: &World, id: &str) -> Vec<SpatialCrisisForecastProjectionV1> {
    w.state()
        .project_visible_spatial_crises_for_agent(id, w.state().time, 1)
}
fn quote(w: &World, f: &L, t: &L) -> crate::LogisticsTransferQuote {
    w.logistics_transfer_quote("op-met", f, t, "hardware_part", 100, 10, None)
        .unwrap()
}
fn rejected(w: &World, aid: ActionId) -> bool {
    use WorldEventBody::Domain as D;
    w.journal().events.iter().any(|e| {
        e.caused_by == Some(CausedBy::Action(aid))
            && matches!(e.body, D(DomainEvent::ActionRejected { .. }))
    })
}
#[test]
fn runtime_fragment_material_decay_spatial_crisis_forecast_and_site_escrow_beacon_lifecycle() {
    let mut w = World::new();
    let roster = "op-sil:0:0,op-met:2:0,obs-far:12:12,maker:1:1,taker-a:1:1,taker-b:1:1";
    reg(&mut w, roster);
    for r in "loc-sil:site-sil:silicate:op-sil#0#0#;loc-met:site-met:metal:op-met#2#0#;loc-far:site-far:carbon:obs-far#12#12#;loc-d:site-depot-a:silicate:maker#1#1#taker-a,taker-b".split(';') {
        let v: Vec<&str> = r.split('#').collect();
        site(&mut w, v[0], (v[1].parse().unwrap(), v[2].parse().unwrap()), v[3]);
    }
    let mut s_sil =
        progression_factory_spec(FACTORY_KIND_RADIATION_POWER_MK1, "plant-sil").unwrap();
    (s_sil.build_time_ticks, s_sil.recipe_slots) = (1, 2);
    s_sil.maintenance_per_tick = 2;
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
    let f = &w.state().factories;
    assert_eq!(mat(&w, &f["plant-sil"].output_ledger, "iron_ore"), 7);
    assert_eq!(mat(&w, &f["plant-met"].output_ledger, "iron_ore"), 15);
    {
        use crate::{AgentDelegationGrantV1, MaterialStack};
        use oasis7_agent_api::world_quote::{
            FACTORY_KIND_MINER_MK1, MATERIAL_FRAGMENT_IRON_VEIN, RECIPE_MINER_EXTRACT_IRON_ORE,
        };
        let mut qw = w.clone();
        let mut m_spec = progression_factory_spec(FACTORY_KIND_MINER_MK1, "miner-q").unwrap();
        m_spec.build_time_ticks = 1;
        build_fac(&mut qw, "op-met", "site-met", m_spec);
        let mut lw = qw.clone();
        assert!(
            lw.state()
                .owner_energy_loop_projection("op-met")
                .positive_net_self_sustaining
        );
        lw.register_spatial_crisis_v2(js(r#"{"crisis_id":"c-lp","kind":"flare","severity":3,"anchor":{"anchor_kind":"chunk","target":{"x":2,"y":0,"z":0}},"forecast_tick":0,"min_lead_ticks":1,"active_from_tick":1,"active_until_tick":99,"modifier":{"route_loss_multiplier_bps":10000,"route_loss_surcharge_bps_per_km":0,"power_attenuation_bps":5000,"ambient_wear_multiplier_bps":10000},"status":"active"}"#)).unwrap();
        lw.submit_action(js(r#"{"type":"ScheduleRecipe","data":{"requester_agent_id":"op-met","factory_id":"plant-met","recipe_id":"recipe.miner.extract_iron_ore","plan":{"accepted_batches":1,"consume":[],"produce":[{"kind":"iron_ore","amount":10}],"byproducts":[],"power_required":8,"duration_ticks":1},"logistics_route_ids":[],"logistics_path_ids":[]}}"#));
        lw.step().unwrap();
        let lp = lw.state().owner_energy_loop_projection("op-met");
        assert!(
            (lp.gross_generation_per_tick, lp.net_electricity_per_tick) == (6, -2)
                && !lp.positive_net_self_sustaining
        );
        let iv = MATERIAL_FRAGMENT_IRON_VEIN;
        set_mat(&mut qw, L::site("site-met"), iv, 16);
        let clm = js(r#"{"agent_id":"op-met","player_id":"p-met","amount":1,"claimed_at":0}"#);
        qw.state.starter_oc_claims.insert("op-met".into(), clm);
        qw.bind_cognition_runtime("w-q", "main", 0, None, "pending", 0)
            .unwrap();
        let g = r#"{"grant_id":"g-miner","source_id":"starter_claim:op-met:0","issuer_id":"p-met","owner_id":"p-met","agent_id":"op-met","object_id":"miner-q","action_kinds":["ScheduleRecipe"],"revision":1,"period_id":"p0","valid_from_tick":0,"valid_until_tick":1000,"limit_units":500,"resource_kind":"electricity","revoked":false}"#;
        qw.install_agent_delegation_grant(js::<AgentDelegationGrantV1>(g))
            .unwrap();
        let rec = RECIPE_MINER_EXTRACT_IRON_ORE;
        let v1q = qw
            .builtin_recipe_quote("op-met", "miner-q", rec, 1)
            .unwrap();
        let sel = v1q.validate_builtin_or_progression_selection("op-met", "miner-q", rec, 1);
        assert!(v1q.rejection.is_some() && sel.is_ok());
        let pq = qw
            .builtin_paced_recipe_quote("op-met", "miner-q", rec, 1)
            .unwrap();
        let lq = qw.builtin_recipe_liquidity_quote("op-met", "miner-q", rec);
        let exp = [MaterialStack::new("iron_ore", 12)];
        assert_eq!(pq.preview.unwrap().produce, exp);
        if cfg!(any(feature = "wasmtime", feature = "readonly-quote-wasm")) {
            assert_eq!(lq.unwrap().presets[0].preview.as_ref().unwrap().produce, exp);
        } else {
            assert!(lq.is_err());
        }
    }
    let (ds0, dm0) = (dur_of(&w, "plant-sil"), dur_of(&w, "plant-met"));
    w.step().unwrap();
    assert_eq!(
        (ds0 - dur_of(&w, "plant-sil"), dm0 - dur_of(&w, "plant-met")),
        (2_000, 6_000)
    );
    w.upsert_material_profile(js(r#"{"kind":"hardware_part","tier":2,"category":"component","stack_limit":500,"transport_loss_class":"low","decay_bps_per_tick":0,"default_priority":"standard"}"#)).unwrap();
    let (site_met, obs_far) = (L::site("site-met"), L::agent("obs-far"));
    let depot = L::site("site-depot-a");
    set_mat(&mut w, site_met.clone(), "hardware_part", 200);
    let (now, af) = (w.state().time, w.state().time + 3);
    let mj = r#"{"route_loss_multiplier_bps":30000,"route_loss_surcharge_bps_per_km":40,"power_attenuation_bps":5000,"ambient_wear_multiplier_bps":20000}"#;
    let anchor = SpatialCrisisAnchor::Chunk(ChunkCoord { x: 2, y: 0, z: 0 });
    let cr =
        CrisisInstanceV2::new_checked("c-met", "flare", 3, anchor, now, 3, af, af + 4, js(mj), now)
            .unwrap();
    w.register_spatial_crisis_v2(cr).unwrap();
    set_mat(&mut w, obs_far.clone(), "sensor_pack", 5);
    assert_eq!((vis(&w, "op-met").len(), vis(&w, "obs-far").len()), (1, 0));
    let sf = Some("site-far".into());
    w.register_mounted_sensor_pack("slot-far", "obs-far", sf)
        .unwrap();
    let ff = &vis(&w, "obs-far")[0];
    let src = CrisisForecastVisibilitySource::MountedSensorPack;
    assert!(ff.visibility_source == src && !ff.current_tick_inflicts_loss);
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
    let mut near_max = w.clone();
    near_max
        .set_agent_resource_balance("op-met", ResourceKind::Electricity, i64::MAX - 6)
        .unwrap();
    assert!(
        matches!(near_max.state().plan_site_power_plant_settlement_with_spatial_crises("plant-met", dur, dur - 12_000, "depreciation_tick", near_max.state().time), PwrOut::Credited(c) if (c.electricity_credited, c.electricity_after) == (6, i64::MAX))
    );
    xfer(&mut w, "op-met", &site_met, &obs_far, (100, 10));
    for _ in 0..2 {
        w.step().unwrap();
    }
    assert_eq!(
        mat(&w, &obs_far, "hardware_part"),
        aq.expected_received_amount
    );
    let el_k = ResourceKind::Electricity;
    for id in ["maker", "taker-a", "taker-b", "obs-far"] {
        w.set_agent_resource_balance(id, el_k, 100).unwrap();
    }
    set_mat(&mut w, depot.clone(), "hardware_part", 10);
    let (baseline, exp) = (w.snapshot(), w.state().time + 4);
    post(&mut w, "maker:rp1:b1:site-depot-a", (8, 5, exp));
    w.step().unwrap();
    assert_eq!(mat(&w, &depot, "hardware_part"), 2);
    let ds = xfer(&mut w, "maker", &depot, &L::site("site-far"), (5, 100));
    let rem = fill(&mut w, "obs-far:rf-rem:site-depot-a:b1", (1, 5));
    fill(&mut w, "taker-a:rf-a:site-depot-a:b1", (1, 5));
    let cas = fill(&mut w, "taker-b:rf-b:site-depot-a:b1", (1, 3));
    w.step().unwrap();
    assert!(rejected(&w, ds) && rejected(&w, rem) && rejected(&w, cas));
    let ta = mat(&w, &L::agent("taker-a"), "hardware_part");
    assert_eq!((ta, mat(&w, &L::agent("taker-b"), "hardware_part")), (5, 0));
    assert_eq!(w.agent_resource_balance("maker", el_k), Ok(125));
    assert_eq!(w.agent_resource_balance("taker-a", el_k), Ok(75));
    let fills = w
        .state
        .site_beacon_fulfilled_receipts_for_party("taker-a")
        .len();
    assert_eq!(fills, 1);
    while w.state().time < exp {
        w.step().unwrap();
    }
    assert_eq!(mat(&w, &depot, "hardware_part"), 5);
    let rep = World::from_snapshot(baseline, w.journal().clone()).unwrap();
    assert_eq!(
        rep.state().spatial_beacon_registry(),
        w.state().spatial_beacon_registry()
    );
}

#[test]
fn runtime_conflict_checkpoint_pool_enforces_starvation_tie_defender_holds_supplier_isolation_and_m5_guard()
 {
    use oasis7_agent_api::conflict_logistics::{CheckpointWindowStatusV1 as Win, *};
    use oasis7_wasm_abi::{
        ModuleCallFailure, ModuleCallRequest, ModuleManifest, ModuleOutput, ModuleRecord,
        ModuleRegistry, ModuleSandbox, ModuleStateUpdate,
    };
    struct CompetingSandbox(bool);
    impl ModuleSandbox for CompetingSandbox {
        fn call(&mut self, req: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
            let emits = if self.0 && req.trace_id.starts_with("tick-") {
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
    let set_res = |w: &mut World, id: &str, el: i64, da: i64| {
        w.set_agent_resource_balance(id, ResourceKind::Electricity, el)
            .unwrap();
        w.set_agent_resource_balance(id, ResourceKind::Data, da)
            .unwrap();
    };
    let form = |w: &mut World, p: &str, id: &str, members: &[&str]| {
        let mj = serde_json::to_string(members).unwrap();
        w.submit_action(js(format!(
            r#"{{"type":"FormAlliance","data":{{"proposer_agent_id":"{p}","alliance_id":"{id}","members":{mj},"charter":"{id}"}}}}"#
        )));
    };
    let decl_war = |w: &mut World, spec: &str| {
        let [a, wid, agg, def] = p4(spec);
        w.submit_action(js(format!(
            r#"{{"type":"DeclareWar","data":{{"initiator_agent_id":"{a}","war_id":"{wid}","aggressor_alliance_id":"{agg}","defender_alliance_id":"{def}","objective":"cp","intensity":1}}}}"#
        )));
    };
    let deliv =
        |w: &mut World,
         spec: &str,
         (al, hp, el): (i64, i64, i64),
         sup: Option<&str>|
         -> Result<oasis7_world_state::CheckpointSupplyIngestOutcomeV1, crate::WorldError> {
            let v: Vec<&str> = spec.split(':').collect();
            w.deliver_physical_supply_to_conflict_checkpoint(
                v[0],
                "site-cp-1",
                v[1],
                v[2],
                &L::agent(v[2]),
                al,
                hp,
                el,
                sup.map(Into::into),
            )
        };
    let adv_win = |w: &mut World, wid: &str| -> Win {
        w.advance_governed_conflict_checkpoint_window(wid).unwrap()["site-cp-1"]
    };

    let mut w = World::new();
    reg(
        &mut w,
        "a1:0:0,a2:0:0,a3:0:0,a4:0:0,d1:0:0,d2:0:0,vendor-solo:0:0",
    );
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
    let v_dep = L::site("site-v-depot");
    set_mat(&mut w, L::site("site-red-wh"), "alloy_plate", 9_000);
    set_mat(&mut w, L::agent("a1"), "logistics_drone", 50);
    set_mat(&mut w, v_dep.clone(), "hardware_part", 6);
    let exp1 = w.state().time + 20;
    post(&mut w, "vendor-solo:rvp:bv1:site-v-depot", (4, 3, exp1));
    w.step().unwrap();
    fill(&mut w, "a1:rvb:site-v-depot:bv1", (1, 4));
    w.step().unwrap();
    assert_eq!(
        w.state().active_conflict_settlement_profile(),
        ConflictSettlementProfileV1::LegacyCoreDefer
    );
    form(&mut w, "a1", "alliance.red", &["a2", "a3", "a4"]);
    form(&mut w, "d1", "alliance.blue", &["d2"]);
    w.step().unwrap();
    decl_war(&mut w, "a1:war.legacy:alliance.red:alliance.blue");
    while w.state().wars.get("war.legacy").is_none_or(|x| x.active) {
        w.step().unwrap();
    }
    assert_eq!(
        w.state().wars["war.legacy"].winner_alliance_id.as_deref(),
        Some("alliance.red")
    );
    set_res(&mut w, "a1", 150, 150);
    w.set_versioned_conflict_settlement_profile(ConflictSettlementProfileV1::CheckpointLogisticsV1)
        .unwrap();
    decl_war(&mut w, "a1:war.starved:alliance.red:alliance.blue");
    w.step().unwrap();
    let inst = w
        .open_governed_conflict_for_war("war.starved", "branch-main", 2, &["site-cp-1".into()], 15)
        .unwrap();
    assert!(inst.is_isolated_non_participant("vendor-solo"));
    let v_el = w
        .agent_resource_balance("vendor-solo", ResourceKind::Electricity)
        .unwrap();
    deliv(&mut w, "war.starved:rs1:a1", (0, 2, 0), Some("vendor-solo")).unwrap();
    assert_beacon_conflict_err(
        &deliv(&mut w, "war.starved:rs1:a1", (0, 2, 5), Some("vendor-solo")),
        "deliv(&mut w, \"war.starved:rs1:a1\", (0, 2, 5), Some(\"vendor-solo\"))",
    );
    assert_beacon_conflict_err(
        &deliv(&mut w, "war.starved: :a1", (0, 1, 0), None),
        "deliv(&mut w, \"war.starved: :a1\", (0, 1, 0), None)",
    );
    assert_eq!(
        adv_win(&mut w, "war.starved"),
        Win::SupplyStarvedStreakBroken
    );
    set_mat(&mut w, L::agent("a1"), "alloy_plate", 20);
    // Same-tick re-close and same-tick post-close delivery MUST reject (PRRT_kwDORHhWec7GqX3R).
    assert_beacon_conflict_err(
        &w.advance_governed_conflict_checkpoint_window("war.starved"),
        "w.advance_governed_conflict_checkpoint_window(\"war.starved\")",
    );
    assert_beacon_conflict_err(
        &deliv(&mut w, "war.starved:rs-closed:a1", (8, 0, 0), None),
        "deliv(&mut w, \"war.starved:rs-closed:a1\", (8, 0, 0), None)",
    );
    for r in ["war.starved:rw2:a1", "war.starved:rw3:a1"] {
        w.step().unwrap();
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
        (
            cs.winner_alliance_id.as_deref(),
            w.agent_resource_balance("vendor-solo", ResourceKind::Electricity)
                .unwrap(),
        ),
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
    let mut sb = CompetingSandbox(false);
    let exp2 = w.state().time + 2;
    post(&mut w, "vendor-solo:rvp2:bv2:site-v-depot", (2, 3, exp2));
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
    set_mat(&mut w, L::agent("a1"), "alloy_plate", 10);
    set_mat(&mut w, L::agent("d1"), "alloy_plate", 10);
    set_res(&mut w, "a1", 150, 150);
    decl_war(&mut w, "a1:war.tied:alliance.red:alliance.blue");
    w.step_with_modules(&mut sb).unwrap();
    w.open_governed_conflict_for_war("war.tied", "branch-main", 1, &["site-cp-1".into()], 15)
        .unwrap();
    sb.0 = true;
    let out_a = deliv(&mut w, "war.tied:rt-a:a1", (6, 0, 2), None).unwrap();
    assert!(matches!(
        out_a,
        oasis7_world_state::CheckpointSupplyIngestOutcomeV1::Credited {
            credited_units: 32,
            attacker_delivered_units: 32,
            ..
        }
    ));
    assert_eq!(
        deliv(&mut w, "war.tied:rt-dup:a1", (0, 0, 0), None).unwrap(),
        oasis7_world_state::CheckpointSupplyIngestOutcomeV1::ZeroEligiblePhysicalUnits
    );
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

    w.module_registry.active.clear();
    set_mat(&mut w, L::agent("a1"), "alloy_plate", 80);
    set_res(&mut w, "a1", 250, 250);
    decl_war(&mut w, "a1:war.gapped:alliance.red:alliance.blue");
    w.step().unwrap();
    w.open_governed_conflict_for_war("war.gapped", "branch-main", 2, &["site-cp-1".into()], 15)
        .unwrap();
    w.step().unwrap();
    deliv(&mut w, "war.gapped:rg-1:a1", (8, 0, 0), None).unwrap();
    assert_eq!(adv_win(&mut w, "war.gapped"), Win::AttackerControlSustained);
    let g_due =
        w.state().wars["war.gapped"].declared_at + w.state().wars["war.gapped"].max_duration_ticks;
    while w.state().time + 1 < g_due {
        w.step().unwrap();
    }
    deliv(&mut w, "war.gapped:rg-end:a1", (8, 0, 0), None).unwrap();
    w.step().unwrap();
    assert_eq!(
        w.state().wars["war.gapped"].winner_alliance_id.as_deref(),
        Some("alliance.blue")
    );

    set_res(&mut w, "a1", 250, 250);
    decl_war(&mut w, "a1:war.sustained:alliance.red:alliance.blue");
    w.step().unwrap();
    w.open_governed_conflict_for_war("war.sustained", "branch-main", 2, &["site-cp-1".into()], 15)
        .unwrap();
    let s_due = w.state().wars["war.sustained"].declared_at
        + w.state().wars["war.sustained"].max_duration_ticks;
    while w.state().time + 2 < s_due {
        w.step().unwrap();
    }
    deliv(&mut w, "war.sustained:rs-penult:a1", (8, 0, 0), None).unwrap();
    assert_eq!(
        adv_win(&mut w, "war.sustained"),
        Win::AttackerControlSustained
    );
    w.step().unwrap();
    deliv(&mut w, "war.sustained:rs-final:a1", (8, 0, 0), None).unwrap();
    w.step().unwrap();
    assert_eq!(
        w.state().wars["war.sustained"]
            .winner_alliance_id
            .as_deref(),
        Some("alliance.red")
    );

    // Regression 1 (PRRT_kwDORHhWec7GqHyB): mistyped checkpoint on lazy first delivery must NOT persist conflict admission.
    set_res(&mut w, "a1", 250, 250);
    set_mat(&mut w, L::agent("a1"), "alloy_plate", 40);
    decl_war(&mut w, "a1:war.lazy.atomic:alliance.red:alliance.blue");
    w.step().unwrap();
    assert_beacon_conflict_err(
        &w.deliver_physical_supply_to_conflict_checkpoint(
            "war.lazy.atomic",
            "site-typo-nonexistent",
            "r-typo",
            "a1",
            &L::agent("a1"),
            8,
            0,
            0,
            None,
        ),
        "w.deliver_physical_supply_to_conflict_checkpoint( \"war.lazy.atomic\"...",
    );
    assert!(
        !w.state()
            .conflict_logistics_registry()
            .unwrap()
            .instances
            .contains_key("war.lazy.atomic")
    );
    // Subsequent early delivery on valid checkpoint succeeds, AND Regression 2 (PRRT_kwDORHhWec7GqHyA):
    // early delivery in H=1 without further deliveries before expiry expires across unsupplied ticks -> DefenderHoldsStatusQuo!
    deliv(&mut w, "war.lazy.atomic:r-early:a1", (8, 0, 0), None).unwrap();
    while w.state().wars["war.lazy.atomic"].active {
        w.step().unwrap();
    }
    assert_eq!(
        w.state().wars["war.lazy.atomic"]
            .winner_alliance_id
            .as_deref(),
        Some("alliance.blue")
    );

    // Regression 3 (PRRT_kwDORHhWec7GrNKU & PRRT_kwDORHhWec7GrNKW):
    // Two distinct conflicts ("x" and "pending:x") sharing the same branch, checkpoint, and receipt ID
    // must not collide on world-global material transfer IDs or overwrite each other's window progress!
    reg(&mut w, "p1:0:0,p2:0:0,q1:0:0,q2:0:0");
    for id in ["p1", "p2", "q1", "q2"] {
        w.set_agent_location_authority(js(format!(
            r#"{{"agent_id":"{id}","location_id":"loc-cp","active":true,"authority_revision":1,"effective_at":0}}"#
        )))
        .unwrap();
    }
    set_res(&mut w, "a1", 250, 250);
    set_res(&mut w, "p1", 250, 250);
    set_mat(&mut w, L::agent("a1"), "alloy_plate", 40);
    set_mat(&mut w, L::agent("a1"), "hardware_part", 20);
    set_mat(&mut w, L::agent("p1"), "alloy_plate", 40);
    set_mat(&mut w, L::agent("p1"), "hardware_part", 20);
    form(&mut w, "p1", "alliance.p", &["p2"]);
    form(&mut w, "q1", "alliance.q", &["q2"]);
    w.step().unwrap();
    w.submit_action(Action::DeclareWar {
        initiator_agent_id: "a1".into(),
        war_id: "x".into(),
        aggressor_alliance_id: "alliance.red".into(),
        defender_alliance_id: "alliance.blue".into(),
        objective: "site-cp-1".into(),
        intensity: 1,
    });
    w.submit_action(Action::DeclareWar {
        initiator_agent_id: "p1".into(),
        war_id: "pending:x".into(),
        aggressor_alliance_id: "alliance.p".into(),
        defender_alliance_id: "alliance.q".into(),
        objective: "site-cp-1".into(),
        intensity: 1,
    });
    w.step().unwrap();
    w.open_governed_conflict_for_war("x", "branch-main", 1, &["site-cp-1".into()], 15)
        .unwrap();
    w.open_governed_conflict_for_war("pending:x", "branch-main", 1, &["site-cp-1".into()], 15)
        .unwrap();
    // Advance "pending:x" first to close its current tick window.
    assert_eq!(adv_win(&mut w, "pending:x"), Win::SupplyStarvedStreakBroken);
    // Delivering and advancing "x" with the exact same receipt ID must NOT touch "pending:x"'s closed boundary
    // AND next-tick delivery to "pending:x" with the exact same receipt ID must succeed without transfer_id mismatch!
    w.deliver_physical_supply_to_conflict_checkpoint(
        "x",
        "site-cp-1",
        "shared-rcpt-1",
        "a1",
        &L::agent("a1"),
        4,
        2,
        0,
        None,
    )
    .unwrap();
    assert_beacon_conflict_err(
        &w.advance_governed_conflict_checkpoint_window("pending:x"),
        "w.advance_governed_conflict_checkpoint_window(\"pending:x\")",
    );
    assert_eq!(adv_win(&mut w, "x"), Win::AttackerControlSustained);
    assert_beacon_conflict_err(
        &w.advance_governed_conflict_checkpoint_window("pending:x"),
        "w.advance_governed_conflict_checkpoint_window(\"pending:x\")",
    );
    w.step().unwrap();
    w.deliver_physical_supply_to_conflict_checkpoint(
        "pending:x",
        "site-cp-1",
        "shared-rcpt-1",
        "p1",
        &L::agent("p1"),
        4,
        2,
        0,
        None,
    )
    .unwrap();
}

fn assert_beacon_conflict_err<T, E: std::fmt::Debug>(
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
