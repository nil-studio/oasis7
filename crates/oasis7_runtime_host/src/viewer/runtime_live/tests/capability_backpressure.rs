use super::industrial_progression as ip;
use super::*;
use crate::runtime::MaterialLedgerId as Lid;
use crate::viewer::runtime_live::player_gameplay::{
    is_capability_backpressure_action_id, is_spatial_beacon_action_id,
};
use oasis7_agent_api::world_action::*;
use serde_json::json;
type Srv = ViewerRuntimeLiveServer;

fn acts(s: &mut Srv) -> Vec<crate::simulator::PlayerGameplayAction> {
    let Some(gp) = s.compat_snapshot(Some("player-a")).player_gameplay else {
        panic!()
    };
    gp.available_actions
}
fn dis(s: &mut Srv, id: &str) -> String {
    let o = acts(s).into_iter().find(|a| a.action_id == id);
    o.and_then(|a| a.disabled_reason).unwrap_or_default()
}
fn set_b(s: &mut Srv, l: &Lid, k: &str, v: i64) {
    s.world
        .test_world_mut()
        .set_ledger_material_balance(l.clone(), k, v)
        .unwrap();
}

#[test]
fn viewer_runtime_live_executes_dual_byproduct_clearance_and_capability_mounting() {
    let _g = lock_test_llm_env();
    let (mut s, aid, pk, sk) = ip::setup_runtime_industrial_gameplay_session(91);
    ip::build_first_smelter_via_gameplay_action(&mut s, &aid, &pk, &sk, 1_001);
    let mk = |id: &str, n: u64| {
        let j = json!({"action_id": id, "target_agent_id": aid, "player_id": "player-a"});
        signed_gameplay_action_request(serde_json::from_value(j).unwrap(), n, &pk, &sk)
    };
    let run = |s: &mut Srv, id: &str, n: u64| {
        s.handle_gameplay_action(mk(id, n)).unwrap();
        s.world.test_world_mut().step().unwrap();
    };
    let b = |s: &Srv, l: &Lid, k: &str| s.world.test_world().ledger_material_balance(l, k);
    let iron = crate::viewer::ACTION_SCHEDULE_SMELTER_IRON_INGOT;
    run(&mut s, iron, 1_002);
    let done = s.world.state().industry_progress.completed_recipe_jobs;
    while s.world.state().industry_progress.completed_recipe_jobs <= done {
        s.world.test_world_mut().step().unwrap();
    }
    let (sm_l, ag_l) = (Lid::site("site-smelter"), Lid::agent(&aid));
    let as_l = Lid::site("site-assembler");
    set_b(&mut s, &sm_l, "slag", 2);
    let c2 = "clear_byproduct_to_sink:factory.smelter.mk1:slag:2";
    assert!(acts(&mut s).iter().any(|a| a.action_id == c2));
    let cfg = json!({"op": "configure_factory_output_container", "factory_id": "factory.smelter.mk1", "spec": OutputContainerSpec::standard_smelter()});
    run(&mut s, &format!("m4_capability_backpressure:{cfg}"), 1_003);
    set_b(&mut s, &sm_l, "slag", 12);
    set_b(&mut s, &ag_l, "structural_frame", 6);
    set_b(&mut s, &ag_l, "iron_ingot", 10);
    set_b(&mut s, &ag_l, "copper_wire", 0);
    assert!(dis(&mut s, ACTION_BUILD_ASSEMBLER_MK1_WITH_SLAG_BACKFILL).contains("copper_wire"));
    set_b(&mut s, &ag_l, "copper_wire", 8);
    assert!(dis(&mut s, iron).contains("OutputContainerFull"));
    assert!(dis(&mut s, "build_factory_assembler_mk1").contains("4:1 BackfillSlagSubgrade"));
    let c12 = "clear_byproduct_to_sink:factory.smelter.mk1:slag:12";
    let has_c12 = acts(&mut s)
        .iter()
        .any(|a| a.action_id == c12 && a.label.contains("[BACKPRESSURE]"));
    assert!(has_c12 && dis(&mut s, ACTION_BUILD_ASSEMBLER_MK1_WITH_SLAG_BACKFILL).is_empty());

    let c4 = "clear_byproduct_to_sink:factory.smelter.mk1:slag:4";
    run(&mut s, c4, 1_004);
    assert_eq!(b(&s, &sm_l, "slag"), 8);
    run(&mut s, ACTION_BUILD_ASSEMBLER_MK1_WITH_SLAG_BACKFILL, 1_005);
    s.world.test_world_mut().step().unwrap();
    assert!(s.world.test_world().has_factory("factory.assembler.mk1") && b(&s, &sm_l, "slag") == 0);

    set_b(&mut s, &sm_l, "slag", 2);
    set_b(&mut s, &as_l, "assembly_scrap", 4);
    for k in "module_rack logistics_drone sensor_pack".split_whitespace() {
        set_b(&mut s, &as_l, k, 1);
    }
    let asm_clr = "clear_byproduct_to_sink:factory.assembler.mk1:assembly_scrap:4";
    assert!(acts(&mut s).iter().any(|a| a.action_id == asm_clr));
    run(&mut s, asm_clr, 1_006);
    assert_eq!(
        (b(&s, &sm_l, "slag"), b(&s, &as_l, "assembly_scrap")),
        (2, 0)
    );

    run(&mut s, ACTION_COMMISSION_MODULE_RACK, 1_007);
    run(&mut s, ACTION_COMMISSION_LOGISTICS_DRONE, 1_008);
    assert_eq!(
        s.world
            .state()
            .effective_factory_concurrent_job_slots("factory.assembler.mk1"),
        2
    );
    assert!(acts(&mut s).iter().any(|a| a.label.contains("units=3")));

    let anc = serde_json::from_value(json!({"location_id": "loc-remote", "active": true, "authority_revision": 1, "effective_at": 0})).unwrap();
    let rev = s.world.state().agent_location_authorities[&aid].authority_revision + 1;
    let auth = serde_json::from_value(json!({"agent_id": aid, "location_id": "loc-remote", "active": true, "authority_revision": rev, "effective_at": 0})).unwrap();
    s.world.test_world_mut().set_location_anchor(anc).unwrap();
    s.world
        .test_world_mut()
        .set_agent_location_authority(auth)
        .unwrap();
    assert!(dis(&mut s, ACTION_COMMISSION_SENSOR_PACK).contains("co-located"));
    set_b(&mut s, &ag_l, "sensor_pack", 1);
    assert!(dis(&mut s, ACTION_COMMISSION_SENSOR_PACK).is_empty());
    run(&mut s, ACTION_COMMISSION_SENSOR_PACK, 1_009);
    assert_eq!(
        (b(&s, &as_l, "sensor_pack"), b(&s, &ag_l, "sensor_pack")),
        (1, 0)
    );

    let wid = s.config.world_id.clone();
    let ew = crate::world_service::WorldIdentity {
        world_id: wid,
        genesis_digest: "f".into(),
    };
    s.config.world_service = Some(crate::world_service::client::WorldServiceClientConfig {
        formal_read_trust: None,
        endpoint: "http://127.0.0.1:9".into(),
        trusted_service_public_key: pk.clone(),
        expected_world: ew,
        scope_id: "public".into(),
        read_private_key_hex: sk.clone(),
        timeout: Duration::from_millis(20),
        max_response_bytes: 65536,
    });
    let no_cap = acts(&mut s)
        .iter()
        .all(|a| !is_capability_backpressure_action_id(&a.action_id));
    assert!(no_cap);
    let ws_err = "capability_backpressure_world_service_unavailable";
    for (id, n) in [(ACTION_COMMISSION_MODULE_RACK, 1_010), (c4, 1_011)] {
        assert_eq!(
            s.handle_gameplay_action(mk(id, n)).unwrap_err().code,
            ws_err
        );
    }
}

#[test]
fn viewer_runtime_live_dispatches_site_escrow_beacons_and_rejects_world_service_mode() {
    let _g = lock_test_llm_env();
    let (mut s, aid, pk, sk) = ip::setup_runtime_industrial_gameplay_session(92);
    ip::build_first_smelter_via_gameplay_action(&mut s, &aid, &pk, &sk, 2_001);
    let mk = |id: &str, n: u64| {
        let j = json!({"action_id": id, "target_agent_id": aid, "player_id": "player-a"});
        signed_gameplay_action_request(serde_json::from_value(j).unwrap(), n, &pk, &sk)
    };
    let sm_l = Lid::site("site-smelter");
    set_b(&mut s, &sm_l, "hardware_part", 6);
    let exp = s.world.state().time + 15;
    let post_cmd = json!({"op":"post_site_beacon","request_id":"r-b1","beacon_id":"beacon-1","site_id":"site-smelter","maker_material_ledger":sm_l,"side":"sell_material","material_kind":"hardware_part","qty":4,"settlement_currency":"electricity","unit_price_electricity_or_oc":3,"expires_at_tick":exp});
    s.handle_gameplay_action(mk(&format!("m4_site_escrow_beacon:{post_cmd}"), 2_002))
        .unwrap();
    s.world.test_world_mut().step().unwrap();
    assert_eq!(
        s.world
            .test_world()
            .ledger_material_balance(&sm_l, "hardware_part"),
        2
    );
    let cancel_id = acts(&mut s)
        .into_iter()
        .find(|a| is_spatial_beacon_action_id(&a.action_id) && a.label.contains("Cancel escrow"))
        .expect("advertised cancel action")
        .action_id;
    s.handle_gameplay_action(mk(&cancel_id, 2_003)).unwrap();
    s.world.test_world_mut().step().unwrap();
    assert_eq!(
        s.world
            .test_world()
            .ledger_material_balance(&sm_l, "hardware_part"),
        6
    );
    assert!(
        acts(&mut s)
            .iter()
            .all(|a| !is_spatial_beacon_action_id(&a.action_id))
    );
    let post2 = json!({"op":"post_site_beacon","request_id":"r-b2","beacon_id":"beacon-2","site_id":"site-smelter","maker_material_ledger":sm_l,"side":"sell_material","material_kind":"hardware_part","qty":2,"settlement_currency":"electricity","unit_price_electricity_or_oc":3,"expires_at_tick":exp + 10});
    s.handle_gameplay_action(mk(&format!("m4_site_escrow_beacon:{post2}"), 2_004))
        .unwrap();
    s.world.test_world_mut().step().unwrap();
    let ew = crate::world_service::WorldIdentity {
        world_id: s.config.world_id.clone(),
        genesis_digest: "f".into(),
    };
    s.config.world_service = Some(crate::world_service::client::WorldServiceClientConfig {
        formal_read_trust: None,
        endpoint: "http://127.0.0.1:9".into(),
        trusted_service_public_key: pk.clone(),
        expected_world: ew,
        scope_id: "public".into(),
        read_private_key_hex: sk.clone(),
        timeout: Duration::from_millis(20),
        max_response_bytes: 65536,
    });
    assert!(
        acts(&mut s)
            .iter()
            .all(|a| !is_spatial_beacon_action_id(&a.action_id))
    );
    assert_eq!(
        s.handle_gameplay_action(mk(&format!("m4_site_escrow_beacon:{post2}"), 2_005))
            .unwrap_err()
            .code,
        "spatial_beacon_world_service_unavailable"
    );
}
