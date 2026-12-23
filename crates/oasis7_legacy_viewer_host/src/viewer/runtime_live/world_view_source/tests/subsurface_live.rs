use super::*;
use oasis7_agent_api::spatial_beacon::{FragmentMaterialKind, SiteFragmentEnvironmentBindingV1};
use oasis7_agent_api::world_geometry::ChunkCoord;
use oasis7_world_state::{FactoryState, MaterialLedgerId};
use serde_json::{Value, json};

fn signed(s: &ViewerRuntimeLiveServer, id: &str, cmd: Value, nonce: u64) -> Value {
    let (pk, sk) = (owner_test_key(), hex::encode([5u8; 32]));
    let auth = crate::viewer::auth::sign_agency_control_auth_proof_for_test(
        id,
        "owner",
        &pk,
        "a",
        &s.config.world_id,
        s.reorg_epoch,
        &cmd,
        nonce,
        &pk,
        &sk,
    )
    .unwrap();
    let kind = super::super::agency_control::AGENCY_CONTROL_REQUEST_TYPE;
    json!({"type":kind,"request_id":id,"player_id":"owner","public_key":pk,"agent_id":"a","world_id":s.config.world_id,"reorg_epoch":s.reorg_epoch,"command":cmd,"auth":auth})
}

#[test]
fn signed_enable_and_survey_subsurface_pocket_reveals_and_projects_pivot() {
    let mut s = fixture_owned(1, 1, false, true);
    (
        s.config.world_service,
        s.verified_world_view,
        s.published_recovery_projection,
    ) = (None, None, None);
    s.llm_sidecar
        .bind_agent_player("a", "owner", Some(&owner_test_key()), false)
        .unwrap();
    let mut sess = RuntimeLiveSession::new();
    let [reg_cmd, ..] = lifecycle_commands(&owner_test_key(), &hex::encode([6; 32]));
    s.handle_request(
        ViewerRequest::AuthoritativeRecovery { command: reg_cmd },
        &mut sess,
        &mut Vec::new(),
    )
    .unwrap();
    let env = SiteFragmentEnvironmentBindingV1 {
        site_id: "site.alpha".into(),
        location_id: "loc.alpha".into(),
        fragment_id: None,
        material: FragmentMaterialKind::Metal,
        chunk_coord: ChunkCoord { x: 0, y: 0, z: 0 },
        is_micro_depot: false,
        manifest_version: 1,
    };
    s.world.bind_site_fragment_environment(env).unwrap();
    let (mut snap, jr) = (s.world.snapshot(), s.world.journal().clone());
    let spec = json!({"factory_id":"f.m","display_name":"f.m","tier":1,"tags":["miner"],"build_cost":[],"build_time_ticks":1,"base_power_draw":1,"recipe_slots":1,"throughput_bps":10000,"maintenance_per_tick":0});
    let mut f: FactoryState = serde_json::from_value(
        json!({"factory_id":"f.m","site_id":"site.alpha","builder_agent_id":"a","built_at":0,"spec":spec}),
    )
    .unwrap();
    (f.input_ledger, f.output_ledger) =
        (MaterialLedgerId::agent("a"), MaterialLedgerId::agent("a"));
    snap.state.factories.insert("f.m".into(), f);
    let mut bp = snap.state.capability_backpressure_registry().unwrap();
    let slot = serde_json::from_value(json!({"slot_id":"s.a","owner_id":"a","host_target":{"target_kind":"site","site_id":"site.alpha"},"kind":"sensor_pack","remaining_service_units":4,"commissioned_at_tick":0,"source_receipt_id":"r.a"})).unwrap();
    bp.mounted_slots.insert("s.a".into(), slot);
    snap.state.store_capability_backpressure_registry(&bp);
    snap.journal_commitment.clear();
    s.world = oasis7_runtime_host::world::from_snapshot(snap, jr).unwrap();
    let en = signed(
        &s,
        "r1",
        json!({"operation":"enable_subsurface_discovery","world_seed":7}),
        8,
    );
    assert_eq!(s.handle_custom_flywheel_control_request(en).status, "ok");
    let sv = signed(
        &s,
        "r2",
        json!({"operation":"survey_subsurface_pocket","site_id":"site.alpha","target_factory_id":"f.m"}),
        9,
    );
    let res = s.handle_custom_flywheel_control_request(sv);
    assert_eq!(res.data.unwrap()["outcome"], json!("revealed"));
    let pg = serde_json::to_value(
        s.compat_snapshot_for_session(&mut sess)
            .player_gameplay
            .unwrap(),
    )
    .unwrap();
    assert_eq!(pg["subsurface_pocket_reveals"].as_array().unwrap().len(), 1);
    assert_eq!(
        pg["latest_outcome_dispatch"]["primary_causal_pivot"],
        json!("subsurface_pocket_revealed")
    );
}
