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
