use super::industrial_progression::{
    build_first_smelter_via_gameplay_action, schedule_first_smelter_run_via_gameplay_action,
    setup_runtime_industrial_gameplay_session,
};
use crate::runtime::MaterialLedgerId;

#[test]
fn viewer_exposes_post_first_product_mining_power_actions_and_energy_loop_projection() {
    let (mut server, player_id, signing_key, agent_id) =
        setup_runtime_industrial_gameplay_session(98);

    // Pre-first-product: progression mining & power actions stay gated off the 0-10m starter path,
    // while GameplayCapabilityQuery already publishes the locked energy_loop projection.
    let pre_snapshot = server.compat_snapshot(Some(player_id));
    let pre_gameplay = pre_snapshot.player_gameplay.as_ref().expect("pre gameplay");
    assert!(!pre_gameplay.available_actions.iter().any(|a| {
        a.action_id == crate::viewer::ACTION_BUILD_RADIATION_POWER_MK1
            || a.action_id == crate::viewer::ACTION_BUILD_MINER_MK1
    }));
    let pre_loop = &pre_gameplay
        .gameplay_capability
        .as_ref()
        .expect("capability")["energy_loop"];
    assert_eq!(pre_loop["first_product_settled"], false);
    assert_eq!(
        pre_loop["domain_separation"]["owner_electricity_authoritative"],
        true
    );
    assert_eq!(
        pre_loop["domain_separation"]["simulator_idle_battery_isolated"],
        true
    );
    assert_eq!(
        pre_loop["domain_separation"]["retired_location_electricity_pool_disabled"],
        true
    );
    assert_eq!(
        pre_loop["domain_separation"]["settlement_boundary"],
        "periodic_depreciation_tick"
    );

    // Complete first Smelter iron_ingot run -> unlocks Radiation Power, Miner, and Thermal Power candidates!
    build_first_smelter_via_gameplay_action(&mut server, player_id, &signing_key, &agent_id, 1);
    schedule_first_smelter_run_via_gameplay_action(
        &mut server,
        player_id,
        &signing_key,
        &agent_id,
        2,
    );
    for _ in 0..8 {
        if server.world.state().starter_first_product_settled() {
            break;
        }
        server.world.step().expect("settle first smelter run");
    }
    assert!(server.world.state().starter_first_product_settled());

    // Bridge iron_ingot to builder ledger and build Radiation Power Plant MK1 + Miner MK1 via gameplay actions.
    server
        .world
        .set_ledger_material_balance(MaterialLedgerId::agent(agent_id.as_str()), "iron_ingot", 24)
        .expect("seed post-first-product iron_ingot");

    let post_snapshot = server.compat_snapshot(Some(player_id));
    let post_gameplay = post_snapshot
        .player_gameplay
        .as_ref()
        .expect("post gameplay");
    let rad_action = post_gameplay
        .available_actions
        .iter()
        .find(|a| a.action_id == crate::viewer::ACTION_BUILD_RADIATION_POWER_MK1)
        .expect("radiation power build action exposed alongside Assembler");
    assert_eq!(rad_action.disabled_reason, None);
    let miner_action = post_gameplay
        .available_actions
        .iter()
        .find(|a| a.action_id == crate::viewer::ACTION_BUILD_MINER_MK1)
        .expect("miner build action exposed alongside Assembler");
    assert_eq!(miner_action.disabled_reason, None);

    for action_id in [
        crate::viewer::ACTION_BUILD_RADIATION_POWER_MK1,
        crate::viewer::ACTION_BUILD_MINER_MK1,
    ] {
        let runtime_action = crate::viewer::build_runtime_action_from_gameplay_request(
            &crate::viewer::GameplayActionRequest {
                action_id: action_id.to_string(),
                target_agent_id: agent_id.clone(),
                actor_agent_id: None,
                player_id: player_id.to_string(),
                public_key: None,
                auth: None,
            },
        )
        .expect("build progression runtime action");
        server.world.submit_action(runtime_action);
        server.world.step().expect("start progression build");
        server.world.step().expect("complete progression build");
    }
    server.world.step().expect("periodic radiation power tick");

    let active_snapshot = server.compat_snapshot(Some(player_id));
    let active_gameplay = active_snapshot
        .player_gameplay
        .as_ref()
        .expect("active gameplay");
    assert!(active_gameplay.available_actions.iter().any(|a| {
        a.action_id == crate::viewer::ACTION_SCHEDULE_MINER_EXTRACT_IRON_ORE
            && a.disabled_reason.is_none()
    }));
    let active_loop = &active_gameplay
        .gameplay_capability
        .as_ref()
        .expect("capability")["energy_loop"];
    assert_eq!(active_loop["first_product_settled"], true);
    assert_eq!(active_loop["active_power_plant_count"], 1);
    assert_eq!(active_loop["active_miner_count"], 1);
    assert_eq!(active_loop["gross_generation_per_tick"], 12);
    assert_eq!(active_loop["positive_net_self_sustaining"], true);
    let rad_candidate = active_loop["candidates"]
        .as_array()
        .expect("candidates array")
        .iter()
        .find(|c| c["factory_kind"] == crate::viewer::FACTORY_RADIATION_POWER_MK1)
        .expect("radiation power candidate");
    assert_eq!(
        rad_candidate["generation_profile"]["gross_output_per_tick"],
        12
    );
}
