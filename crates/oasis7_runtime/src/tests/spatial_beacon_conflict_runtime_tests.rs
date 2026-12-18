use crate::{
    Action, ActionId, CausedBy, DomainEvent, MaterialLedgerId, World, WorldEventBody, WorldTime,
};
use oasis7_agent_api::spatial_beacon::*;
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_agent_api::world_geometry::{CHUNK_SIZE_X_CM, ChunkCoord};
use oasis7_agent_api::world_quote::{FACTORY_KIND_RADIATION_POWER_MK1, progression_factory_spec};
use oasis7_wasm_abi::FactoryModuleSpec;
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
fn vis(w: &World, id: &str) -> Vec<SpatialCrisisForecastProjectionV1> {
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
    {
        use crate::gameplay_state::StarterOcClaimState;
        use oasis7_agent_api::agent_delegation::AgentDelegationGrantV1;
        use oasis7_agent_api::world_quote::{
            FACTORY_KIND_MINER_MK1, MATERIAL_FRAGMENT_IRON_VEIN, RECIPE_MINER_EXTRACT_IRON_ORE,
        };
        let mut qw = w.clone();
        let mut m_spec = progression_factory_spec(FACTORY_KIND_MINER_MK1, "miner-q").unwrap();
        m_spec.build_time_ticks = 1;
        build_fac(&mut qw, "op-met", "site-met", m_spec);
        set_mat(&mut qw, st("site-met"), MATERIAL_FRAGMENT_IRON_VEIN, 16);
        qw.state.starter_oc_claims.insert(
            "op-met".into(),
            StarterOcClaimState {
                agent_id: "op-met".into(),
                player_id: "p-met".into(),
                amount: 1,
                ..Default::default()
            },
        );
        qw.bind_cognition_runtime("w-q", "main", 0, None, "pending", 0)
            .unwrap();
        qw.install_agent_delegation_grant(AgentDelegationGrantV1 {
            grant_id: "g-miner".into(),
            source_id: "starter_claim:op-met:0".into(),
            issuer_id: "p-met".into(),
            owner_id: "p-met".into(),
            organization_id: None,
            agent_id: "op-met".into(),
            object_id: "miner-q".into(),
            action_kinds: vec!["ScheduleRecipe".into()],
            revision: 1,
            period_id: "p0".into(),
            valid_from_tick: 0,
            valid_until_tick: 1000,
            limit_units: 500,
            resource_kind: "electricity".into(),
            revoked: false,
        })
        .unwrap();
        let rq = qw
            .builtin_recipe_quote("op-met", "miner-q", RECIPE_MINER_EXTRACT_IRON_ORE, 1)
            .unwrap();
        assert!(rq.rejection.is_none());
        assert_eq!(
            rq.preview.unwrap().produce,
            vec![MaterialStack::new("iron_ore", 12)]
        );
        let lq = qw
            .builtin_recipe_liquidity_quote("op-met", "miner-q", RECIPE_MINER_EXTRACT_IRON_ORE)
            .unwrap();
        assert!(lq.presets[0].rejection.is_none());
        assert_eq!(
            lq.presets[0].preview.as_ref().unwrap().produce,
            vec![MaterialStack::new("iron_ore", 12)]
        );
    }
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
