use super::*;

#[test]
fn runtime_gameplay_action_claim_first_agent_rejects_non_starter_recovers_stale_binding_and_spawns()
{
    let _guard = lock_test_llm_env();
    let mut server = minimal_llm_runtime_server();
    server
        .world
        .replace_test_world(crate::runtime::World::new_production_hardened());
    assert!(server.world.state().agents.is_empty());

    // 1. Non-starter target is rejected without creating an Agent.
    let (invalid_pub, invalid_priv) = test_signer(93);
    let invalid_ack = register_runtime_session(
        &mut server,
        "player-first-agent-invalid",
        None,
        93,
        invalid_pub.as_str(),
        invalid_priv.as_str(),
    );
    assert_eq!(
        invalid_ack.status,
        AuthoritativeRecoveryStatus::SessionRegistered
    );
    let invalid_req = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_FIRST_AGENT.to_string(),
            target_agent_id: "custom-agent-id".to_string(),
            actor_agent_id: None,
            player_id: "player-first-agent-invalid".to_string(),
            public_key: None,
            auth: None,
        },
        94,
        invalid_pub.as_str(),
        invalid_priv.as_str(),
    );
    let err = server
        .handle_gameplay_action(invalid_req)
        .expect_err("first-agent claim should only accept the starter target");
    assert_eq!(err.code, "invalid_first_agent_claim_target");
    assert!(server.world.state().agents.is_empty());

    // 2. Stale sidecar binding without a world Agent is recovered and starter Agent spawns on step.
    server
        .llm_sidecar
        .bind_agent_player(
            crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID,
            "stale-player",
            None,
            false,
        )
        .expect("seed stale binding");
    let (public_key, private_key) = test_signer(95);
    let register_ack = register_runtime_session(
        &mut server,
        "player-recovered-first-agent",
        None,
        95,
        public_key.as_str(),
        private_key.as_str(),
    );
    assert_eq!(
        register_ack.status,
        AuthoritativeRecoveryStatus::SessionRegistered
    );
    let request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_FIRST_AGENT.to_string(),
            target_agent_id: crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID.to_string(),
            actor_agent_id: None,
            player_id: "player-recovered-first-agent".to_string(),
            public_key: None,
            auth: None,
        },
        96,
        public_key.as_str(),
        private_key.as_str(),
    );
    let ack = server
        .handle_gameplay_action(request)
        .expect("stale first-agent claim action accepted");
    assert_eq!(ack.action_id, crate::viewer::ACTION_CLAIM_FIRST_AGENT);
    assert_eq!(
        ack.target_agent_id,
        crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID
    );
    assert_eq!(
        server
            .llm_sidecar
            .bound_agent_for_player("player-recovered-first-agent"),
        Some(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
    );
    assert_eq!(
        server.llm_sidecar.bound_agent_for_player("stale-player"),
        None
    );

    server
        .world
        .test_world_mut()
        .step()
        .expect("apply first-agent claim");
    let starter_agent = server
        .world
        .state()
        .agents
        .get(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
        .expect("starter agent should exist after claim");
    assert_eq!(
        starter_agent.state.pos,
        crate::viewer::runtime_live::test_first_agent_spawn_pos()
            .expect("formal release starter spawn")
    );
}

#[test]
fn compat_snapshot_waits_for_claimed_first_agent_then_starter_oc_grants_first_llm_budget() {
    let _guard = lock_test_llm_env();
    let mut server = minimal_llm_runtime_server();
    server
        .world
        .replace_test_world(crate::runtime::World::new_production_hardened());
    let (public_key, private_key) = test_signer(97);
    let register_ack = register_runtime_session(
        &mut server,
        "player-starter-oc",
        None,
        97,
        public_key.as_str(),
        private_key.as_str(),
    );
    assert_eq!(
        register_ack.status,
        AuthoritativeRecoveryStatus::SessionRegistered
    );

    let first_agent_request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_FIRST_AGENT.to_string(),
            target_agent_id: crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID.to_string(),
            actor_agent_id: None,
            player_id: "player-starter-oc".to_string(),
            public_key: None,
            auth: None,
        },
        98,
        public_key.as_str(),
        private_key.as_str(),
    );
    server
        .handle_gameplay_action(first_agent_request)
        .expect("first-agent claim accepted");

    let pending_snapshot = server.compat_snapshot(Some("player-starter-oc"));
    let pending_gameplay = pending_snapshot
        .player_gameplay
        .as_ref()
        .expect("player gameplay snapshot");
    assert!(
        !pending_snapshot
            .model
            .agents
            .contains_key(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
    );
    assert!(
        !pending_gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == crate::viewer::ACTION_CLAIM_STARTER_OC),
        "starter OC claim must wait until the first-agent runtime action creates the Agent"
    );
    assert!(
        pending_gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == "advance_step")
    );

    server
        .world
        .test_world_mut()
        .step()
        .expect("apply first-agent claim");
    let ready_snapshot = server.compat_snapshot(Some("player-starter-oc"));
    let ready_gameplay = ready_snapshot
        .player_gameplay
        .as_ref()
        .expect("player gameplay snapshot");
    assert!(
        ready_snapshot
            .model
            .agents
            .contains_key(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
    );
    assert!(
        ready_gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == crate::viewer::ACTION_CLAIM_STARTER_OC)
    );

    let starter_oc_request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_STARTER_OC.to_string(),
            target_agent_id: crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID.to_string(),
            actor_agent_id: None,
            player_id: "player-starter-oc".to_string(),
            public_key: None,
            auth: None,
        },
        99,
        public_key.as_str(),
        private_key.as_str(),
    );
    let ack = server
        .handle_gameplay_action(starter_oc_request)
        .expect("starter OC claim accepted");
    assert_eq!(ack.action_id, crate::viewer::ACTION_CLAIM_STARTER_OC);
    server
        .world
        .test_world_mut()
        .step()
        .expect("apply starter OC claim");

    let starter_agent_id = crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID;
    let starter_owner_account = format!("oc:pk:{public_key}");
    assert_eq!(
        server
            .world
            .test_world()
            .main_token_liquid_balance(starter_owner_account.as_str())
            .saturating_add(
                server
                    .world
                    .test_world()
                    .main_token_restricted_fee_grant_balance(starter_owner_account.as_str()),
            ),
        100_000_000
    );
    assert_eq!(
        server
            .world
            .test_world()
            .main_token_liquid_balance(starter_agent_id),
        0
    );
    let claim = server
        .world
        .state()
        .starter_oc_claims
        .get(starter_agent_id)
        .expect("starter OC claim persisted");
    assert_eq!(claim.player_id, "player-starter-oc");
    assert_eq!(claim.public_key.as_deref(), Some(public_key.as_str()));
}

#[test]
fn runtime_gameplay_action_claim_starter_oc_credits_liquid_oc_once() {
    let _guard = lock_test_llm_env();
    let mut server = minimal_llm_runtime_server();
    let agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("seed agent");
    assert_eq!(
        server
            .world
            .test_world()
            .main_token_liquid_balance(agent_id.as_str()),
        0
    );

    let (public_key, private_key) = test_signer(97);
    let register_ack = register_runtime_session(
        &mut server,
        "player-starter-oc",
        None,
        97,
        public_key.as_str(),
        private_key.as_str(),
    );
    assert_eq!(
        register_ack.status,
        AuthoritativeRecoveryStatus::SessionRegistered
    );
    let request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_STARTER_OC.to_string(),
            target_agent_id: agent_id.clone(),
            actor_agent_id: None,
            player_id: "player-starter-oc".to_string(),
            public_key: Some(public_key.clone()),
            auth: None,
        },
        98,
        public_key.as_str(),
        private_key.as_str(),
    );
    let ack = server
        .handle_gameplay_action(request)
        .expect("starter OC claim action accepted");
    assert_eq!(ack.action_id, crate::viewer::ACTION_CLAIM_STARTER_OC);

    let owner_account_id = format!("oc:pk:{public_key}");
    server
        .world
        .test_world_mut()
        .step()
        .expect("apply starter OC claim");
    assert_eq!(
        server
            .world
            .test_world()
            .main_token_liquid_balance(owner_account_id.as_str())
            .saturating_add(
                server
                    .world
                    .test_world()
                    .main_token_restricted_fee_grant_balance(owner_account_id.as_str()),
            ),
        100_000_000
    );
    assert_eq!(
        server
            .world
            .test_world()
            .main_token_liquid_balance(agent_id.as_str()),
        0
    );
    let claim = server
        .world
        .state()
        .starter_oc_claims
        .get(agent_id.as_str())
        .expect("starter OC claim stored");
    assert_eq!(claim.player_id, "player-starter-oc");
    assert_eq!(claim.public_key.as_deref(), Some(public_key.as_str()));
    assert_eq!(claim.amount, 100_000_000);

    let repeat_request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_STARTER_OC.to_string(),
            target_agent_id: agent_id.clone(),
            actor_agent_id: None,
            player_id: "player-starter-oc".to_string(),
            public_key: Some(public_key.clone()),
            auth: None,
        },
        99,
        public_key.as_str(),
        private_key.as_str(),
    );
    server
        .handle_gameplay_action(repeat_request)
        .expect("repeat starter OC claim can be submitted for consensus rejection");
    server
        .world
        .test_world_mut()
        .step()
        .expect("apply repeat starter OC rejection");
    assert_eq!(
        server
            .world
            .test_world()
            .main_token_liquid_balance(owner_account_id.as_str())
            .saturating_add(
                server
                    .world
                    .test_world()
                    .main_token_restricted_fee_grant_balance(owner_account_id.as_str()),
            ),
        100_000_000
    );
    assert_eq!(
        server
            .llm_sidecar
            .bound_agent_for_player("player-starter-oc"),
        None
    );
}

#[test]
fn runtime_gameplay_action_claim_enforces_actor_and_player_control_before_storing_claim() {
    let _guard = lock_test_llm_env();
    let mut server = minimal_llm_runtime_server();
    let claimer_agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("seed agent");
    server
        .world
        .test_world_mut()
        .set_main_token_supply(crate::runtime::MainTokenSupplyState {
            total_supply: 1_000_000_000_000,
            circulating_supply: 1_000_000_000_000,
            ..crate::runtime::MainTokenSupplyState::default()
        });
    server
        .world
        .test_world_mut()
        .set_agent_reputation_score(claimer_agent_id.as_str(), 0)
        .expect("set reputation");
    server
        .world
        .test_world_mut()
        .set_main_token_account_balance_with_restricted(
            claimer_agent_id.as_str(),
            0,
            0,
            650 * 1_000_000_000,
        )
        .expect("seed slot-1 claim balance");
    for target in ["agent-claim-target", "agent-claim-bound-other"] {
        server
            .world
            .test_world_mut()
            .submit_action(crate::runtime::Action::RegisterAgent {
                agent_id: target.to_string(),
                pos: crate::geometry::GeoPos::new(0, 0, 0),
            });
    }
    server
        .world
        .test_world_mut()
        .step()
        .expect("register claim targets");

    let (public_key, private_key) = test_signer(88);
    let register_ack = register_runtime_session(
        &mut server,
        "player-a",
        Some(claimer_agent_id.as_str()),
        87,
        public_key.as_str(),
        private_key.as_str(),
    );
    assert_eq!(
        register_ack.status,
        AuthoritativeRecoveryStatus::SessionRegistered
    );
    let (other_pub, other_priv) = test_signer(91);
    let other_ack = register_runtime_session(
        &mut server,
        "player-b",
        Some("agent-claim-bound-other"),
        90,
        other_pub.as_str(),
        other_priv.as_str(),
    );
    assert_eq!(
        other_ack.status,
        AuthoritativeRecoveryStatus::SessionRegistered
    );

    // 1. Mismatched actor_agent_id is rejected with actor_agent_mismatch.
    let mismatch_req = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_AGENT.to_string(),
            target_agent_id: "agent-claim-target".to_string(),
            actor_agent_id: Some("other-agent".to_string()),
            player_id: "player-a".to_string(),
            public_key: None,
            auth: None,
        },
        88,
        public_key.as_str(),
        private_key.as_str(),
    );
    let mismatch_err = server
        .handle_gameplay_action(mismatch_req)
        .expect_err("mismatched actor must fail");
    assert_eq!(mismatch_err.code, "actor_agent_mismatch");

    // 2. Target Agent bound to another player is rejected with agent_control_forbidden.
    let forbidden_req = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_AGENT.to_string(),
            target_agent_id: "agent-claim-bound-other".to_string(),
            actor_agent_id: Some(claimer_agent_id.clone()),
            player_id: "player-a".to_string(),
            public_key: None,
            auth: None,
        },
        89,
        public_key.as_str(),
        private_key.as_str(),
    );
    let forbidden_err = server
        .handle_gameplay_action(forbidden_req)
        .expect_err("target agent bound to another player must fail");
    assert_eq!(forbidden_err.code, "agent_control_forbidden");
    assert_eq!(
        forbidden_err.target_agent_id.as_deref(),
        Some("agent-claim-bound-other")
    );

    // 3. Session-only GameplayActionRequest claim_agent is rejected; owner-signed ClaimAgent succeeds.
    let valid_req = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_AGENT.to_string(),
            target_agent_id: "agent-claim-target".to_string(),
            actor_agent_id: Some(claimer_agent_id.clone()),
            player_id: "player-a".to_string(),
            public_key: None,
            auth: None,
        },
        90,
        public_key.as_str(),
        private_key.as_str(),
    );
    let auth_req_err = server
        .handle_gameplay_action(valid_req)
        .expect_err("unsigned owner claim ingress must fail");
    assert_eq!(auth_req_err.code, "claim_owner_auth_required");

    let owner_account_id = format!("oc:pk:{public_key}");
    let chain_id = server
        .world
        .test_world()
        .bound_main_token_chain_id()
        .unwrap_or("oasis7-test")
        .to_string();
    let (signed_claim, _) = oasis7_client_api::runtime_action_auth::sign_claim_agent_action(
        claimer_agent_id.as_str(),
        "agent-claim-target",
        owner_account_id.as_str(),
        chain_id.as_str(),
        1,
        public_key.as_str(),
        private_key.as_str(),
    )
    .expect("sign canonical owner claim");
    server.world.test_world_mut().submit_action(signed_claim);
    server.world.test_world_mut().step().expect("apply claim");
    let claim = server
        .world
        .state()
        .agent_claims
        .get("agent-claim-target")
        .expect("claim stored");
    assert_eq!(claim.claim_owner_id, claimer_agent_id);
    assert_eq!(
        claim.owner_account_id.as_deref(),
        Some(owner_account_id.as_str())
    );
    assert_eq!(
        server.llm_sidecar.bound_agent_for_player("player-a"),
        Some(claimer_agent_id.as_str())
    );
}
