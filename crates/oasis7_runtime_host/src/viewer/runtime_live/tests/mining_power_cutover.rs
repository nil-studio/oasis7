use super::industrial_progression::{
    build_first_smelter_via_gameplay_action, setup_runtime_industrial_gameplay_session,
};
use super::*;
use crate::runtime::MaterialLedgerId;

#[test]
fn viewer_exposes_post_first_product_mining_power_actions_and_energy_loop_projection() {
    let _guard = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) =
        setup_runtime_industrial_gameplay_session(98);

    // Pre-first-product: progression mining & power actions stay gated off the 0-10m starter path,
    // while GameplayCapabilityQuery already publishes the locked energy_loop projection.
    let pre_snapshot = server.compat_snapshot(Some("player-a"));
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
    build_first_smelter_via_gameplay_action(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        98,
    );
    server
        .handle_gameplay_action(signed_gameplay_action_request(
            crate::viewer::GameplayActionRequest {
                action_id: crate::viewer::ACTION_SCHEDULE_SMELTER_IRON_INGOT.to_string(),
                target_agent_id: agent_id.clone(),
                actor_agent_id: None,
                player_id: "player-a".to_string(),
                public_key: None,
                auth: None,
            },
            99,
            public_key.as_str(),
            private_key.as_str(),
        ))
        .expect("queue first smelter iron_ingot run");
    for _ in 0..12 {
        if server.world.state().starter_first_product_settled() {
            break;
        }
        server
            .world
            .test_world_mut()
            .step()
            .expect("settle first smelter run");
    }
    assert!(server.world.state().starter_first_product_settled());

    // Bridge iron_ingot to builder ledger and build Radiation Power Plant MK1 + Miner MK1 via authenticated gameplay actions.
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(MaterialLedgerId::agent(agent_id.as_str()), "iron_ingot", 24)
        .expect("seed post-first-product iron_ingot");

    let post_snapshot = server.compat_snapshot(Some("player-a"));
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

    for (nonce, action_id) in [
        (100_u64, crate::viewer::ACTION_BUILD_RADIATION_POWER_MK1),
        (101_u64, crate::viewer::ACTION_BUILD_MINER_MK1),
    ] {
        server
            .handle_gameplay_action(signed_gameplay_action_request(
                crate::viewer::GameplayActionRequest {
                    action_id: action_id.to_string(),
                    target_agent_id: agent_id.clone(),
                    actor_agent_id: None,
                    player_id: "player-a".to_string(),
                    public_key: None,
                    auth: None,
                },
                nonce,
                public_key.as_str(),
                private_key.as_str(),
            ))
            .expect("submit progression build gameplay action");
        server
            .world
            .test_world_mut()
            .step()
            .expect("start progression build");
        server
            .world
            .test_world_mut()
            .step()
            .expect("complete progression build");
    }
    server
        .world
        .test_world_mut()
        .step()
        .expect("periodic radiation power tick");

    let active_snapshot = server.compat_snapshot(Some("player-a"));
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

    // Recycling the starter Smelter after the durable first-product milestone must keep
    // progression mining/power build and extraction actions exposed.
    let mut recycled_state = server.world.state().clone();
    recycled_state
        .factories
        .remove(crate::viewer::FACTORY_SMELTER_MK1);
    server
        .world
        .replace_test_world(crate::runtime::World::new_with_state(recycled_state));
    let recycled_snapshot = server.compat_snapshot(Some("player-a"));
    let recycled_actions = &recycled_snapshot
        .player_gameplay
        .as_ref()
        .expect("recycled gameplay")
        .available_actions;
    assert!(
        recycled_actions
            .iter()
            .any(|a| a.action_id == crate::viewer::ACTION_BUILD_THERMAL_POWER_MK1)
    );
    assert!(recycled_actions.iter().any(|a| {
        a.action_id == crate::viewer::ACTION_SCHEDULE_MINER_EXTRACT_IRON_ORE
            && a.disabled_reason.is_none()
    }));
}
