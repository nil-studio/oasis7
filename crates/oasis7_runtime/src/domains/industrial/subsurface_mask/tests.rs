use super::*;
use crate::{FactoryState, MaterialLedgerId, World};
use oasis7_agent_api::spatial_beacon::{
    FragmentMaterialKind as Mat, SiteFragmentEnvironmentBindingV1 as Bind,
};
use oasis7_agent_api::world_geometry::ChunkCoord;
use serde_json::json;

fn bind(site: &str, material: Mat, mv: u32) -> Bind {
    Bind {
        site_id: site.into(),
        location_id: format!("loc.{site}"),
        fragment_id: None,
        material,
        chunk_coord: ChunkCoord { x: 0, y: 0, z: 0 },
        is_micro_depot: false,
        manifest_version: mv,
    }
}

fn add_miner(w: &mut World, id: &str, site: &str) {
    let spec = json!({"factory_id":id,"display_name":id,"tier":1,"tags":["miner"],"build_cost":[],"build_time_ticks":1,"base_power_draw":1,"recipe_slots":1,"throughput_bps":10000,"maintenance_per_tick":0});
    let mut f: FactoryState = serde_json::from_value(
        json!({"factory_id":id,"site_id":site,"builder_agent_id":"a1","built_at":0,"spec":spec}),
    )
    .unwrap();
    (f.input_ledger, f.output_ledger) =
        (MaterialLedgerId::agent("a1"), MaterialLedgerId::agent("a1"));
    w.state.factories.insert(id.into(), f);
}

#[test]
fn legacy_zero_events_and_active_mining_or_survey_reveal_replays_identically() {
    use SubsurfaceDiscoveryOutcomeV1 as Out;
    use SubsurfaceDiscoveryTriggerKindV1::{
        CumulativeMiningThreshold as Mine, SensorPackSurvey as Survey,
    };
    let mut w_leg = World::new();
    let n0 = w_leg.journal.events.len();
    w_leg
        .bind_site_fragment_environment(bind("s.a", Mat::Metal, 1))
        .unwrap();
    assert_eq!(w_leg.journal.events.len(), n0 + 1);
    assert!(
        !w_leg
            .state
            .module_states
            .contains_key(M4_SUBSURFACE_DISCOVERY_STATE_KEY)
    );

    let mut w = World::new();
    add_miner(&mut w, "f.a", "s.a");
    add_miner(&mut w, "f.b", "s.b");
    let snap = w.snapshot();
    w.bind_site_fragment_environment(bind("s.a", Mat::Metal, 1))
        .unwrap();
    assert_eq!(
        w.enable_deterministic_subsurface_discovery(7, 1).unwrap(),
        1
    );
    w.bind_site_fragment_environment(bind("s.b", Mat::Silicate, 1))
        .unwrap();
    assert!(
        w.state
            .project_subsurface_public_mask("s.a")
            .unrevealed_subsurface_layer
    );
    let th = w.state.subsurface_discovery_registry().unwrap().slots["s.a"]
        .reveal_mining_cycles_threshold;
    w.record_subsurface_mining_cycle_journaled("s.a", th - 1)
        .unwrap();
    let e = w
        .settle_subsurface_reveal_journaled("s.a", "f.a", "a1", Mine)
        .unwrap();
    assert!(matches!(e, Out::ThresholdNotMet { .. }));
    w.record_subsurface_mining_cycle_journaled("s.a", 1)
        .unwrap();
    let r1 = w
        .settle_subsurface_reveal_journaled("s.a", "f.a", "a1", Mine)
        .unwrap();
    let r2 = w
        .settle_subsurface_reveal_journaled("s.a", "f.a", "a1", Mine)
        .unwrap();
    assert!(matches!(r1, Out::Revealed(_)) && matches!(r2, Out::AlreadyRevealed { .. }));
    let mut bp = w.state.capability_backpressure_registry().unwrap();
    let slot = serde_json::from_value(json!({"slot_id":"sp1","owner_id":"a1","host_target":{"target_kind":"site","site_id":"s.b"},"kind":"sensor_pack","remaining_service_units":4,"commissioned_at_tick":0,"source_receipt_id":"r1"})).unwrap();
    bp.mounted_slots.insert("sp1".into(), slot);
    w.put_mod(
        M4_CAPABILITY_BACKPRESSURE_STATE_KEY,
        "m-sp1".into(),
        bp.encode_bytes(),
    )
    .unwrap();
    let rs = w
        .settle_subsurface_reveal_journaled("s.b", "f.b", "a1", Survey)
        .unwrap();
    assert!(matches!(rs, Out::Revealed(_)));
    let rep = World::from_snapshot(snap, w.journal.clone()).unwrap();
    let key = M4_SUBSURFACE_DISCOVERY_STATE_KEY;
    assert_eq!(
        rep.state.module_states.get(key),
        w.state.module_states.get(key)
    );
}

#[test]
fn phase3_active_decrements_sensor_pack_and_settles_regional_charter() {
    use SubsurfaceDiscoveryOutcomeV1 as Out;
    use SubsurfaceDiscoveryTriggerKindV1::SensorPackSurvey as Survey;
    assert!(!World::phase3_comparative_advantage_recipes_catalog().is_empty());
    let mut w = World::new();
    assert_eq!(
        w.phase3_midgame_rule_mode(),
        Phase3MidgameRuleModeV1::LegacyDisabled
    );
    add_miner(&mut w, "f.b", "s.b");
    w.bind_site_fragment_environment(bind("s.b", Mat::Silicate, 1))
        .unwrap();
    w.enable_deterministic_subsurface_discovery(7, 1).unwrap();
    let slot = w
        .enable_phase3_midgame_regional_charter(b"seed", "r.west", 1, 100, 1)
        .unwrap();
    assert_eq!(
        w.phase3_midgame_rule_mode(),
        Phase3MidgameRuleModeV1::ActiveV1
    );
    let mut bp = w.state.capability_backpressure_registry().unwrap();
    let sp = serde_json::from_value(json!({"slot_id":"sp1","owner_id":"a1","host_target":{"target_kind":"site","site_id":"s.b"},"kind":"sensor_pack","remaining_service_units":4,"commissioned_at_tick":0,"source_receipt_id":"r1"})).unwrap();
    bp.mounted_slots.insert("sp1".into(), sp);
    w.put_mod(
        M4_CAPABILITY_BACKPRESSURE_STATE_KEY,
        "m-sp1".into(),
        bp.encode_bytes(),
    )
    .unwrap();
    let rs = w
        .settle_subsurface_reveal_journaled("s.b", "f.b", "a1", Survey)
        .unwrap();
    assert!(matches!(rs, Out::Revealed(_)));
    let bp_after = w.state.capability_backpressure_registry().unwrap();
    assert_eq!(bp_after.mounted_slots["sp1"].remaining_service_units, 3);
    let mut inv = BTreeMap::from([(slot.demanded_material.clone(), slot.target_qty + 2)]);
    let rec = w
        .fulfill_regional_charter_journaled(
            "req-c1",
            &slot.charter_id,
            "a1",
            "s.b",
            &mut inv,
            slot.target_qty,
        )
        .unwrap();
    assert_eq!(rec.accepted_qty, slot.target_qty);
    assert_eq!(inv[&slot.demanded_material], 2);
}

#[test]
fn phase4_escort_pitstop_pause_retains_w_and_journals_regional_supply_recognition() {
    let mut w = World::new();
    assert!(!w.phase4_playability_rule_mode().is_active());
    w.enable_phase4_playability_escort().unwrap();
    assert!(w.phase4_playability_rule_mode().is_active());

    add_miner(&mut w, "f.p4", "s.p4");
    let f = w.state.factories.get_mut("f.p4").unwrap();
    f.durability_ppm = 800_000;
    f.production.same_recipe_repeat_count = 5;
    f.production.last_completed_recipe_id = Some("recipe.smelt_iron".into());
    w.append_event(
        WorldEventBody::Domain(crate::DomainEvent::FactoryProductionPaused {
            action_id: 9,
            requester_agent_id: "a1".into(),
            factory_id: "f.p4".into(),
            reason: "planned pitstop".into(),
        }),
        None,
    )
    .unwrap();
    assert_eq!(
        w.state.factories["f.p4"]
            .production
            .same_recipe_repeat_count,
        5
    );

    let receipt = w
        .record_regional_supply_downstream_use_journaled(&RegionalSupplyDownstreamUseInputV1 {
            supply_delivery_id: "del-1",
            downstream_completion_id: "job-7",
            supplier_owner_id: "a1",
            consumer_owner_id: "b2",
            region_id: "r.west",
            site_id: "s.p4",
            epoch: 1,
            supplied_material: "iron_ingot",
            consumed_qty: 2,
            downstream_product_kind: "gear",
            settled_at_tick: 12,
        })
        .unwrap();
    assert_eq!(receipt.recognition_credit_awarded, 4);
    assert!(!receipt.redacted_echo.issues_ledger_reward);
    let ledger = w.regional_supply_recognition_ledger().unwrap();
    assert_eq!(ledger.recognition_credit_by_supplier["a1"], 4);
}
