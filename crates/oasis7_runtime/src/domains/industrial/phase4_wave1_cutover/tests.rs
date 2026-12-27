use oasis7_agent_api::GeoPos;
use oasis7_agent_api::phase4_duo_rd_and_frontier::{
    ChunkCoord3iV1, DUO_EXPEDITION_RD_PRESET_ID_V1 as PRESET, DUO_RD_FIXED_EPOCH,
    PioneerAllowedStepV1::MicroDepotAnchor as Step, RD_FAST_TOTAL_DATA_HOLD as D_HOLD,
    RD_FAST_TOTAL_ELECTRICITY_HOLD as E_HOLD,
};
use oasis7_agent_api::world_action::{
    M4_CAPABILITY_BACKPRESSURE_STATE_KEY as BP_KEY, ResourceKind,
};
use oasis7_agent_api::world_geometry::CHUNK_SIZE_X_CM;
use oasis7_wasm_abi::ModuleStateUpdate;
use oasis7_world_state::duo_rd_fast_track::ActivateDuoRdCharterInputV1;
use oasis7_world_state::frontier_survey_ledger::world_phase4_frontier_survey_rule_mode as fr_mode;
use oasis7_world_state::spatial_tradeoff_and_substitution::{
    M4_PHASE4_SPATIAL_SUBSTITUTION_STATE_KEY as KEY_SP, Phase4SpatialSubstitutionLedgerV1 as SpLed,
    world_phase4_spatial_industrial_rule_mode as sp_mode,
};
use serde_json::json;

use crate::tests::economy::test_support::{authorize_factory_build, factory_spec};
use crate::{Action, MaterialLedgerId, World, WorldEventBody};

#[test]
fn runtime_wave1_factory_built_auto_records_tradeoff_verifies_survey_prereqs_and_funds_rd() {
    let mut w = World::new();
    assert!(!sp_mode(&w.state).is_active() && !fr_mode(&w.state).is_active());
    let (c0, c1) = (ChunkCoord3iV1::new(0, 0, 0), ChunkCoord3iV1::new(1, 0, 0));
    w.enable_phase4_wave1_industrial_and_frontier(77, 1, &[c0])
        .unwrap();
    w.submit_action(Action::RegisterAgent {
        agent_id: "a".into(),
        pos: GeoPos::new(CHUNK_SIZE_X_CM + 10, 0, 0),
    });
    w.submit_action(Action::RegisterAgent {
        agent_id: "b".into(),
        pos: GeoPos::new(0, 0, 0),
    });
    w.step().unwrap();
    let la = MaterialLedgerId::agent("a");
    w.set_ledger_material_balance(la.clone(), "steel_plate", 20)
        .unwrap();
    w.set_ledger_material_balance(la, "circuit_board", 4)
        .unwrap();
    authorize_factory_build(&mut w, "a", "s1", "f1");
    w.submit_action(Action::BuildFactory {
        builder_agent_id: "a".into(),
        site_id: "s1".into(),
        spec: factory_spec("f1", 1, 1),
    });
    w.step().unwrap();
    w.step().unwrap();
    let sp: SpLed = serde_json::from_slice(&w.state.module_states[KEY_SP]).unwrap();
    assert!(w.has_factory("f1") && sp.site_tradeoff_receipts_by_factory.contains_key("f1"));

    assert!(
        w.admit_and_survey_frontier_site_journaled("r0", c1, c0, "ghost", Step, 120)
            .is_err()
    );
    assert!(
        w.admit_and_survey_frontier_site_journaled("r1", c1, c0, "a", Step, 120)
            .is_err()
    );
    let mut bp = w.state.capability_backpressure_registry().unwrap();
    let sl = json!({"slot_id":"s1","owner_id":"a","host_target":{"target_kind":"agent","agent_id":"a"},"kind":"sensor_pack","remaining_service_units":4,"commissioned_at_tick":0,"source_receipt_id":"rc1"});
    bp.mounted_slots
        .insert("s1".into(), serde_json::from_value(sl).unwrap());
    let u = ModuleStateUpdate {
        module_id: BP_KEY.into(),
        trace_id: "t1".into(),
        state: bp.encode_bytes(),
    };
    w.append_event(WorldEventBody::ModuleStateUpdated(u), None)
        .unwrap();
    let win = w
        .admit_and_survey_frontier_site_journaled("r1", c1, c0, "a", Step, 120)
        .unwrap();
    w.step().unwrap();
    assert_eq!(
        w.admit_and_survey_frontier_site_journaled("r1", c1, c0, "a", Step, 120)
            .unwrap(),
        win
    );

    w.set_agent_resource_balance("a", ResourceKind::Data, 60_000)
        .unwrap();
    w.set_agent_resource_balance("a", ResourceKind::Electricity, 500)
        .unwrap();
    let (t, ps) = (w.state.time, vec!["a".into(), "b".into()]);
    let rec = w
        .activate_duo_rd_fast_charter_journaled(ActivateDuoRdCharterInputV1 {
            charter_id: "c1".into(),
            lineage_id: "l1".into(),
            preset_id: PRESET.into(),
            accepted_principals: ps.iter().cloned().collect(),
            principals: ps,
            weights_bps: vec![5_000, 5_000],
            terms_digest: "td".into(),
            payer_id: "a".into(),
            epoch: DUO_RD_FIXED_EPOCH,
            work_units_cap: 2,
            quote_tick: t,
            activated_at_tick: t,
            work_window_ticks: 60,
            current_body_bytes: 512,
        })
        .unwrap();
    assert_eq!(
        rec.locked_operational_data + rec.locked_closure_data,
        D_HOLD
    );
    assert_eq!(
        w.agent_resource_balance("a", ResourceKind::Data).unwrap(),
        60_000 - D_HOLD as i64
    );
    assert_eq!(
        w.agent_resource_balance("a", ResourceKind::Electricity)
            .unwrap(),
        500 - E_HOLD as i64
    );
}
