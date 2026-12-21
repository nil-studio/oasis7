use super::*;

#[test]
fn compat_snapshot_exposes_player_agent_claim_overview() {
    let _guard = runtime_provider_env_lock().lock().expect("env lock");
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .expect("runtime server");
    let primary_agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("primary agent");
    bind_agent_for_snapshot(&mut server, primary_agent_id.as_str());

    server
        .world
        .set_governance_execution_policy(crate::runtime::GovernanceExecutionPolicy {
            epoch_length_ticks: 1,
            ..crate::runtime::GovernanceExecutionPolicy::default()
        })
        .expect("set governance policy");
    server
        .world
        .set_agent_reputation_score(primary_agent_id.as_str(), 0)
        .expect("set reputation");
    server
        .world
        .set_main_token_supply(crate::runtime::MainTokenSupplyState {
            total_supply: 1_000,
            circulating_supply: 1_000,
            ..crate::runtime::MainTokenSupplyState::default()
        });
    server
        .world
        .set_main_token_account_balance(primary_agent_id.as_str(), 1_000, 0)
        .expect("seed main token balance");
    server
        .world
        .submit_action(crate::runtime::Action::RegisterAgent {
            agent_id: "agent-claim-target".to_string(),
            pos: crate::geometry::GeoPos::new(0, 0, 0),
        });
    server.world.step().expect("register claim target");
    server
        .world
        .submit_action(crate::runtime::Action::ClaimAgent {
            claimer_agent_id: primary_agent_id.clone(),
            target_agent_id: "agent-claim-target".to_string(),
        });
    server.world.step().expect("claim target");
    server
        .world
        .submit_action(crate::runtime::Action::ReleaseAgentClaim {
            claimer_agent_id: primary_agent_id.clone(),
            target_agent_id: "agent-claim-target".to_string(),
        });
    server.world.step().expect("request release");

    let anonymous_snapshot = server.compat_snapshot(None);
    let anonymous_gameplay = anonymous_snapshot
        .player_gameplay
        .as_ref()
        .expect("anonymous player gameplay snapshot");
    assert!(anonymous_gameplay.agent_claim.is_none());
    assert!(anonymous_gameplay.available_actions.iter().all(|action| {
        action.action_id != crate::viewer::ACTION_CLAIM_STARTER_OC
            && action.action_id != "chat_first_agent"
            && action
                .target_agent_id
                .as_deref()
                .is_none_or(|target| target != primary_agent_id.as_str())
    }));

    let snapshot = server.compat_snapshot(Some(SNAPSHOT_PLAYER_ID));
    let claim = snapshot
        .player_gameplay
        .as_ref()
        .and_then(|gameplay| gameplay.agent_claim.as_ref())
        .expect("player agent claim snapshot");
    assert_eq!(claim.claimer_agent_id, primary_agent_id);
    assert_eq!(claim.claim_cap, 1);
    assert_eq!(claim.owned_claim_count, 1);
    assert_eq!(claim.current_epoch, snapshot.time);
    assert_eq!(claim.restricted_starter_claim_balance, 0);
    assert_eq!(claim.slot_1_eligible_claim_balance, 650);

    let quote = claim.next_claim_quote.as_ref().expect("next claim quote");
    assert_eq!(quote.transferable_liquid_balance, 650);
    assert_eq!(quote.restricted_starter_claim_balance, 0);
    assert_eq!(
        quote.blocked_reason.as_deref(),
        Some("agent claim cap exceeded: owned=1 cap=1")
    );

    let owned = claim.owned_claims.first().expect("owned claim entry");
    assert_eq!(owned.target_agent_id, "agent-claim-target");
    assert_eq!(owned.status, "release_cooldown");
    assert_eq!(owned.claim_bond_locked_restricted_amount, 0);
    assert_eq!(owned.claim_bond_locked_liquid_amount, 200);
    assert!(owned.release_ready_in_epochs.is_some());
    assert!(owned.forced_reclaim_in_epochs.is_some());
}

#[test]
fn compat_snapshot_flags_restricted_balance_as_ineligible_for_slot_2() {
    let _guard = runtime_provider_env_lock().lock().expect("env lock");
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .expect("runtime server");
    let primary_agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("primary agent");
    bind_agent_for_snapshot(&mut server, primary_agent_id.as_str());

    server
        .world
        .set_governance_execution_policy(crate::runtime::GovernanceExecutionPolicy {
            epoch_length_ticks: 1,
            ..crate::runtime::GovernanceExecutionPolicy::default()
        })
        .expect("set governance policy");
    server
        .world
        .set_agent_reputation_score(primary_agent_id.as_str(), 10)
        .expect("set reputation");
    server
        .world
        .set_main_token_supply(crate::runtime::MainTokenSupplyState {
            total_supply: 650,
            circulating_supply: 650,
            ..crate::runtime::MainTokenSupplyState::default()
        });
    server
        .world
        .set_main_token_account_balance_with_restricted(primary_agent_id.as_str(), 0, 0, 650)
        .expect("seed restricted-only claim balance");
    server
        .world
        .submit_action(crate::runtime::Action::RegisterAgent {
            agent_id: "agent-claim-slot2-target-a".to_string(),
            pos: crate::geometry::GeoPos::new(0, 0, 0),
        });
    server
        .world
        .submit_action(crate::runtime::Action::RegisterAgent {
            agent_id: "agent-claim-slot2-target-b".to_string(),
            pos: crate::geometry::GeoPos::new(0, 0, 0),
        });
    server.world.step().expect("register claim targets");
    server
        .world
        .submit_action(crate::runtime::Action::ClaimAgent {
            claimer_agent_id: primary_agent_id.clone(),
            target_agent_id: "agent-claim-slot2-target-a".to_string(),
        });
    server
        .world
        .step()
        .expect("claim slot 1 using restricted balance");

    let snapshot = server.compat_snapshot(Some(SNAPSHOT_PLAYER_ID));
    let claim = snapshot
        .player_gameplay
        .as_ref()
        .and_then(|gameplay| gameplay.agent_claim.as_ref())
        .expect("player agent claim snapshot");
    let quote = claim.next_claim_quote.as_ref().expect("next claim quote");
    assert_eq!(quote.slot_index, 2);
    assert_eq!(quote.transferable_liquid_balance, 0);
    assert_eq!(quote.restricted_starter_claim_balance, 325);
    assert_eq!(quote.eligible_claim_balance, 0);
    assert_eq!(
        quote.blocked_reason.as_deref(),
        Some(
            "restricted_balance_not_eligible_for_slot slot=2 liquid=0 restricted=325 required=488"
        )
    );
}

#[test]
fn compat_snapshot_exposes_slot_1_auto_funding_from_dedicated_pool() {
    let _guard = runtime_provider_env_lock().lock().expect("env lock");
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .expect("runtime server");
    let primary_agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("primary agent");
    bind_agent_for_snapshot(&mut server, primary_agent_id.as_str());

    server
        .world
        .set_governance_execution_policy(crate::runtime::GovernanceExecutionPolicy {
            epoch_length_ticks: 1,
            ..crate::runtime::GovernanceExecutionPolicy::default()
        })
        .expect("set governance policy");
    server
        .world
        .set_main_token_supply(crate::runtime::MainTokenSupplyState {
            total_supply: 325,
            circulating_supply: 0,
            ..crate::runtime::MainTokenSupplyState::default()
        });
    server
        .world
        .set_main_token_treasury_balance(
            crate::runtime::MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
            325,
        )
        .expect("seed dedicated pool");

    let snapshot = server.compat_snapshot(Some(SNAPSHOT_PLAYER_ID));
    let claim = snapshot
        .player_gameplay
        .as_ref()
        .and_then(|gameplay| gameplay.agent_claim.as_ref())
        .expect("player agent claim snapshot");
    assert_eq!(claim.claimer_agent_id, primary_agent_id);
    assert_eq!(claim.restricted_starter_claim_balance, 0);
    assert_eq!(claim.slot_1_auto_restricted_starter_claim_amount, 325);
    assert_eq!(claim.slot_1_eligible_claim_balance, 325);

    let quote = claim.next_claim_quote.as_ref().expect("next claim quote");
    assert_eq!(quote.slot_index, 1);
    assert_eq!(quote.auto_restricted_starter_claim_amount, 325);
    assert_eq!(quote.eligible_claim_balance, 325);
    assert_eq!(quote.eligible_balance_after, 0);
    assert_eq!(quote.upkeep_runway_epochs, 0);
    assert_eq!(quote.next_upkeep_due_epoch, Some(claim.current_epoch + 1));
    assert_eq!(
        quote.projected_grace_entry_epoch,
        Some(claim.current_epoch + 1)
    );
    assert!(quote.low_runway_warning);
    assert_eq!(
        quote.recommended_claim_action.as_deref(),
        Some("wait_or_fund_first")
    );
    assert_eq!(quote.blocked_reason, None);
}

#[test]
fn compat_snapshot_promotes_to_post_onboarding_after_control_feedback() {
    with_shared_fresh_llm_server(|server| {
        server.latest_player_gameplay_feedback =
            Some(crate::simulator::PlayerGameplayRecentFeedback {
                request_auth_nonce: None,
                action: "step".to_string(),
                stage: "completed_advanced".to_string(),
                effect: "world advanced: logicalTime +1, eventSeq +1".to_string(),
                intent_summary: None,
                target_agent_id: None,
                reason: None,
                hint: None,
                delta_logical_time: 1,
                delta_event_seq: 1,
            });
        let snapshot = server.compat_snapshot(None);
        let gameplay = snapshot
            .player_gameplay
            .as_ref()
            .expect("player gameplay snapshot");
        assert_eq!(
            gameplay.stage_id,
            crate::simulator::PlayerGameplayStageId::PostOnboarding
        );
        assert!(gameplay.goal_id.starts_with("post_onboarding."));
        assert_eq!(
            gameplay
                .recent_feedback
                .as_ref()
                .expect("recent feedback")
                .stage,
            "completed_advanced"
        );
    });
}

#[test]
fn compat_snapshot_ignores_zero_delta_completed_advanced_for_last_world_change() {
    with_shared_fresh_llm_server(|server| {
        server.latest_player_gameplay_feedback =
            Some(crate::simulator::PlayerGameplayRecentFeedback {
                request_auth_nonce: None,
                action: "prompt_control.apply".to_string(),
                stage: "completed_advanced".to_string(),
                effect: "applied prompt-control override".to_string(),
                intent_summary: Some("apply prompt-control override".to_string()),
                target_agent_id: None,
                reason: None,
                hint: None,
                delta_logical_time: 0,
                delta_event_seq: 0,
            });

        let snapshot = server.compat_snapshot(None);
        let gameplay = snapshot
            .player_gameplay
            .as_ref()
            .expect("player gameplay snapshot");
        assert_ne!(
            gameplay.last_world_change.as_deref(),
            Some("applied prompt-control override")
        );
        assert_eq!(
            gameplay
                .recent_feedback
                .as_ref()
                .expect("recent feedback")
                .stage,
            "completed_advanced"
        );
    });
}

#[test]
fn compat_snapshot_keeps_first_session_loop_for_fresh_llm_session() {
    with_shared_fresh_llm_server(|server| {
        let snapshot = server.compat_snapshot(None);
        let gameplay = snapshot
            .player_gameplay
            .as_ref()
            .expect("player gameplay snapshot");
        assert_eq!(
            gameplay.stage_id,
            crate::simulator::PlayerGameplayStageId::FirstSessionLoop
        );
        assert_eq!(
            gameplay.stage_status,
            crate::simulator::PlayerGameplayStageStatus::Active
        );
        assert_eq!(
            gameplay.goal_id,
            "first_session_loop.create_first_world_feedback"
        );
        assert_eq!(gameplay.blocker_kind, None);
    });
}

#[test]
fn compat_snapshot_keeps_first_session_loop_after_bootstrap_tick_blocked_feedback() {
    let _guard = lock_test_llm_env();
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
    .expect("runtime server");
    server.world.step().expect("advance world once");
    server.latest_player_gameplay_feedback = Some(crate::simulator::PlayerGameplayRecentFeedback {
        request_auth_nonce: None,
        action: "play".to_string(),
        stage: "blocked".to_string(),
        effect: "gameplay blocked before requested advance completed: logicalTime +0, eventSeq +0"
            .to_string(),
        intent_summary: None,
        target_agent_id: None,
        reason: Some("simulated retention blocker".to_string()),
        hint: Some("repair the blocker before retrying play".to_string()),
        delta_logical_time: 0,
        delta_event_seq: 0,
    });

    let snapshot = server.compat_snapshot(None);
    let gameplay = snapshot
        .player_gameplay
        .as_ref()
        .expect("player gameplay snapshot");
    assert_eq!(
        gameplay.stage_id,
        crate::simulator::PlayerGameplayStageId::FirstSessionLoop
    );
    assert_eq!(
        gameplay.stage_status,
        crate::simulator::PlayerGameplayStageStatus::Active
    );
    assert_eq!(
        gameplay.goal_id,
        "first_session_loop.create_first_world_feedback"
    );
    assert_eq!(
        gameplay
            .recent_feedback
            .as_ref()
            .expect("recent feedback")
            .stage,
        "blocked"
    );
    assert_eq!(gameplay.blocker_kind, None);
}

#[test]
fn compat_snapshot_blocks_first_session_when_chain_sync_is_unavailable() {
    let _guard = lock_test_llm_env();
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
    .expect("runtime server");
    let unavailable =
        super::super::mock_http::spawn_runtime_live_mock_http_server_until_drop(|request| {
            assert_eq!(request.path, crate::world_service::VIEW_PATH);
            super::super::mock_http::MockHttpResponse {
                status_code: 503,
                body: "{}".into(),
            }
        });
    server.config.world_service = Some(super::super::mock_http::test_world_service_config(
        unavailable.base_url(),
        &server.config.world_id,
    ));
    let mut session = RuntimeLiveSession::new();
    let mut output = Vec::new();
    let error = server
        .handle_request(ViewerRequest::RequestSnapshot, &mut session, &mut output)
        .expect_err("an unavailable authenticated view must block the first snapshot");
    assert!(server.verified_world_view.is_none());
    assert!(!session.initial_snapshot_sent);
    assert!(!session.chain_runtime_authoritatively_primed);
    assert!(
        serde_json::Deserializer::from_slice(&output)
            .into_iter::<ViewerResponse>()
            .all(|response| !matches!(response.unwrap(), ViewerResponse::Snapshot { .. }))
    );
    server.record_chain_sync_failure(&error);

    let snapshot = server.compat_snapshot(None);
    let gameplay = snapshot
        .player_gameplay
        .as_ref()
        .expect("player gameplay snapshot");
    assert_eq!(
        gameplay.stage_id,
        crate::simulator::PlayerGameplayStageId::FirstSessionLoop
    );
    assert_eq!(
        gameplay.stage_status,
        crate::simulator::PlayerGameplayStageStatus::Blocked
    );
    assert_eq!(gameplay.goal_id, "first_session_loop.recover_runtime_sync");
    assert_eq!(
        gameplay.blocker_kind.as_deref(),
        Some("runtime_sync_unavailable")
    );
    assert!(
        gameplay
            .blocker_detail
            .as_deref()
            .is_some_and(|detail| !detail.is_empty())
    );
    let pause = gameplay
        .available_actions
        .iter()
        .find(|action| action.protocol_action == "live_control.pause")
        .expect("global safety Pause must remain published during initial sync failure");
    assert!(pause.disabled_reason.is_none());
    assert!(
        gameplay
            .available_actions
            .iter()
            .filter(|action| {
                !matches!(
                    action.protocol_action.as_str(),
                    "request_snapshot" | "live_control.pause"
                )
            })
            .all(|action| action.disabled_reason.is_some())
    );
}

#[path = "snapshot_player_progress.rs"]
mod player_progress;
