use super::*;
use crate::{FactoryState, MaterialLedgerId, Snapshot, World, WorldConfig};
use oasis7_agent_api::spatial_beacon::{
    ChunkCoord, FragmentMaterialKind as Mat, SiteFragmentEnvironmentBindingV1 as Bind,
};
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
    let mut w = World::new(WorldConfig::default());
    let n0 = w.journal.events.len();
    w.bind_site_fragment_environment(bind("s.a", Mat::Metal, 1))
        .unwrap();
    assert_eq!(w.journal.events.len(), n0 + 1);
    assert!(
        !w.state
            .module_states
            .contains_key(M4_SUBSURFACE_DISCOVERY_STATE_KEY)
    );
    let snap = Snapshot {
        state: w.state.clone(),
        ..Default::default()
    };
    let start = w.journal.events.len();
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
    add_miner(&mut w, "f.a", "s.a");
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
    add_miner(&mut w, "f.b", "s.b");
    let mut bp = w.state.capability_backpressure_registry().unwrap();
    let slot = serde_json::from_value(json!({"slot_id":"sp1","owner_id":"a1","host_target":{"target_kind":"site","site_id":"s.b"},"kind":"sensor_pack","remaining_service_units":4,"commissioned_at_tick":0,"source_receipt_id":"r1"})).unwrap();
    bp.mounted_slots.insert("sp1".into(), slot);
    let enc = w.state.store_capability_backpressure_registry(&bp);
    w.put_mod(M4_CAPABILITY_BACKPRESSURE_STATE_KEY, "m-sp1".into(), enc)
        .unwrap();
    let rs = w
        .settle_subsurface_reveal_journaled("s.b", "f.b", "a1", Survey)
        .unwrap();
    assert!(matches!(rs, Out::Revealed(_)));
    let jr = crate::Journal {
        events: w.journal.events[start..].to_vec(),
        ..Default::default()
    };
    let rep = World::from_snapshot(snap, jr).unwrap();
    let key = M4_SUBSURFACE_DISCOVERY_STATE_KEY;
    assert_eq!(
        rep.state.module_states.get(key),
        w.state.module_states.get(key)
    );
}
