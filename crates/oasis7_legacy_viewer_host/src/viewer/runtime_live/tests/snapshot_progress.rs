use super::snapshot_provider_probe::spawn_runtime_provider_probe_server;
use super::*;

fn with_shared_fresh_llm_server(run: impl FnOnce(&mut ViewerRuntimeLiveServer)) {
    static SHARED_FRESH_LLM_SERVER: std::sync::LazyLock<std::sync::Mutex<ViewerRuntimeLiveServer>> =
        std::sync::LazyLock::new(|| {
            std::sync::Mutex::new(
                ViewerRuntimeLiveServer::new(
                    ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
                        .with_decision_mode(ViewerLiveDecisionMode::Llm),
                )
                .expect("shared fresh llm runtime server"),
            )
        });
    struct FeedbackReset<'a>(&'a mut ViewerRuntimeLiveServer);
    impl Drop for FeedbackReset<'_> {
        fn drop(&mut self) {
            self.0.latest_player_gameplay_feedback = None;
        }
    }

    let _env_guard = lock_test_llm_env();
    let mut guard = SHARED_FRESH_LLM_SERVER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.latest_player_gameplay_feedback = None;
    let reset = FeedbackReset(&mut guard);
    run(reset.0);
}

#[test]
fn accepted_intent_identity_requires_current_canonical_runtime_projection() {
    let from_runtime = super::super::player_agency_projection::canonical_accepted_runtime_intent_id(
        "accepted",
        Some("runtime_projection"),
        Some("current"),
        Some("intent:agent-0:7"),
    );
    assert_eq!(from_runtime.as_deref(), Some("intent:agent-0:7"));
    assert_eq!(
        super::super::player_agency_projection::canonical_accepted_runtime_intent_id(
            "accepted",
            Some("prompt_control_compatibility"),
            Some("current"),
            Some("move_agent"),
        ),
        None,
        "action labels from legacy feedback are not accepted AgentIntent IDs"
    );
    assert_eq!(
        super::super::player_agency_projection::canonical_accepted_runtime_intent_id(
            "accepted",
            Some("runtime_projection"),
            Some("stale"),
            Some("intent:agent-0:7"),
        ),
        None
    );
    assert_eq!(
        super::super::player_agency_projection::canonical_accepted_runtime_intent_id(
            "proposed",
            Some("runtime_projection"),
            Some("current"),
            Some("intent:agent-0:7"),
        ),
        None
    );
}
use std::thread;
use std::time::Duration;

pub(super) const SNAPSHOT_PLAYER_ID: &str = "player-snapshot";

pub(super) fn bind_agent_for_snapshot(server: &mut ViewerRuntimeLiveServer, agent_id: &str) {
    server
        .llm_sidecar
        .bind_agent_player(
            agent_id,
            SNAPSHOT_PLAYER_ID,
            Some("snapshot-public-key"),
            false,
        )
        .expect("bind snapshot player to agent");
}

#[test]
fn runtime_provider_compat_snapshot_exposes_agent_execution_debug_contexts() {
    let _guard = runtime_provider_env_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    clear_runtime_provider_env();
    let (base_url, serve) = spawn_runtime_provider_probe_server();
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_DECISION_SOURCE_ENV,
            "provider_backed",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(VIEWER_AGENT_PROVIDER_URL_ENV, base_url);
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_PROVIDER_PROFILE_ENV,
            "oasis7_p0_low_freq_npc",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_EXECUTION_LANE_ENV,
            "player_parity",
        );
    }
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
    .expect("runtime server");

    let agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("seed agent");
    let snapshot = server.compat_snapshot(None);
    let context = snapshot
        .model
        .agent_execution_debug_contexts
        .get(agent_id.as_str())
        .expect("debug context in snapshot");
    assert_eq!(
        context.provider_mode.as_deref(),
        Some("provider_loopback_http")
    );
    assert_eq!(context.compatibility_status.as_deref(), Some("ready"));
    assert_eq!(
        context.provider_check_source.as_deref(),
        Some("runtime_live_probe")
    );
    assert_eq!(context.provider_check_status.as_deref(), Some("ready"));
    assert_eq!(context.execution_mode.as_deref(), Some("player_parity"));
    assert_eq!(
        context.observation_schema_version.as_deref(),
        Some(DEFAULT_PROVIDER_OBSERVATION_SCHEMA_VERSION)
    );
    assert_eq!(
        context.action_schema_version.as_deref(),
        Some(DEFAULT_PROVIDER_ACTION_SCHEMA_VERSION)
    );
    assert_eq!(context.environment_class.as_deref(), Some("runtime_live"));
    assert_eq!(
        context.capabilities,
        vec!["decision".to_string(), "feedback".to_string()]
    );
    assert_eq!(
        context.supported_action_sets,
        vec![
            "wait".to_string(),
            "wait_ticks".to_string(),
            "move_agent".to_string(),
            "speak_to_nearby".to_string(),
            "inspect_target".to_string(),
            "simple_interact".to_string(),
        ]
    );
    assert_eq!(
        context.provider_reported_capabilities,
        vec!["decision".to_string(), "feedback".to_string()]
    );
    assert_eq!(context.provider_reported_supported_action_sets.len(), 6);
    assert_eq!(context.fallback_reason, None);
    assert_eq!(context.provider_check_fallback_reason, None);
    assert_eq!(context.provider_check_error, None);
    assert_eq!(
        context.agent_profile.as_deref(),
        Some("oasis7_p0_low_freq_npc")
    );
    clear_runtime_provider_env();
    serve.join().expect("server thread should finish");
}

#[test]
fn runtime_provider_compat_snapshot_tracks_alias_fallback_reason() {
    assert_runtime_canonical_provider_snapshot("agent_direct_connect", Duration::ZERO);
}

#[test]
fn runtime_provider_alias_snapshot_survives_delayed_initialization() {
    // Model CI scheduling/runtime setup taking longer than the fixture's
    // former two-second lifetime without relaxing provider readiness.
    assert_runtime_canonical_provider_snapshot(
        "provider_loopback_http",
        Duration::from_millis(2100),
    );
}

fn assert_runtime_canonical_provider_snapshot(retired: &str, initialization_delay: Duration) {
    let _guard = runtime_provider_env_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    clear_runtime_provider_env();
    // Keep both required snapshot cases. A retired alias must fail before a
    // probe, and correcting it must leave no alias fallback in the snapshot.
    // SAFETY: the provider environment lock is held through cleanup.
    unsafe {
        oasis7_hosted_access::process_env::set_var(VIEWER_AGENT_DECISION_SOURCE_ENV, retired);
    }
    let invalid = super::control_plane::runtime_provider_settings_from_env();
    clear_runtime_provider_env();
    assert!(invalid.unwrap_err().contains(retired));
    let (base_url, serve) = spawn_runtime_provider_probe_server();
    thread::sleep(initialization_delay);
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_DECISION_SOURCE_ENV,
            "provider_backed",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(VIEWER_AGENT_PROVIDER_URL_ENV, base_url);
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_PROVIDER_PROFILE_ENV,
            "oasis7_p0_low_freq_npc",
        );
    }
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
    .expect("runtime server");

    let agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("seed agent");
    let snapshot = server.compat_snapshot(Some(SNAPSHOT_PLAYER_ID));
    let context = snapshot
        .model
        .agent_execution_debug_contexts
        .get(agent_id.as_str())
        .expect("debug context in snapshot");
    assert_eq!(context.compatibility_status.as_deref(), Some("ready"));
    assert_eq!(context.fallback_reason, None);
    assert_eq!(
        context.provider_check_status.as_deref(),
        Some("ready"),
        "provider probe failed: {:?}",
        context.provider_check_error
    );
    assert_eq!(
        context.provider_check_source.as_deref(),
        Some("runtime_live_probe")
    );
    assert_eq!(context.provider_check_error, None);
    clear_runtime_provider_env();
    serve.join().expect("server thread should finish");
}

#[test]
fn compat_snapshot_exposes_player_gameplay_snapshot() {
    let _guard = runtime_provider_env_lock().lock().expect("env lock");
    let mut server = lock_shared_script_minimal_server();
    let snapshot = server.compat_snapshot(Some(SNAPSHOT_PLAYER_ID));
    let gameplay = snapshot
        .player_gameplay
        .as_ref()
        .expect("player gameplay snapshot");
    assert_eq!(
        gameplay.stage_id,
        crate::simulator::PlayerGameplayStageId::FirstSessionLoop
    );
    assert_eq!(gameplay.goal_id, "first_session_loop.configure_llm_access");
    assert_eq!(
        gameplay.stage_status,
        crate::simulator::PlayerGameplayStageStatus::Blocked
    );
    assert_eq!(gameplay.blocker_kind.as_deref(), Some("llm_required"));
    assert_eq!(
        gameplay.available_actions[0].protocol_action,
        "request_snapshot"
    );
    assert!(
        gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == "advance_step"
                && action.disabled_reason.as_deref().is_some())
    );
    assert!(
        !gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == "build_factory_smelter_mk1")
    );
    assert!(
        !gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == "chat_first_agent")
    );
    assert!(gameplay.recent_feedback.is_none());
}

#[test]
fn compat_snapshot_requires_starter_oc_before_first_agent_chat() {
    let _guard = runtime_provider_env_lock().lock().expect("env lock");
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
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

    let snapshot = server.compat_snapshot(Some("player-snapshot"));
    let gameplay = snapshot
        .player_gameplay
        .as_ref()
        .expect("player gameplay snapshot");
    let starter_oc_action = gameplay
        .available_actions
        .iter()
        .find(|action| action.action_id == crate::viewer::ACTION_CLAIM_STARTER_OC)
        .expect("starter OC action");
    assert_eq!(starter_oc_action.protocol_action, "gameplay_action.submit");
    assert!(starter_oc_action.disabled_reason.is_none());
    let chat_action = gameplay
        .available_actions
        .iter()
        .find(|action| action.action_id == "chat_first_agent")
        .expect("first agent chat action");
    assert_eq!(
        chat_action.disabled_reason.as_deref(),
        Some("claim starter OC before using LLM/agent chat for this Agent")
    );
}

#[test]
fn compat_snapshot_does_not_publish_player_bound_actions_without_bound_agent() {
    let _guard = runtime_provider_env_lock().lock().expect("env lock");
    let mut server = lock_shared_unconfigured_llm_minimal_server();

    let snapshot = server.compat_snapshot(Some("player-snapshot"));
    let gameplay = snapshot
        .player_gameplay
        .as_ref()
        .expect("player gameplay snapshot");
    assert!(gameplay.agent_claim.is_none());
    assert!(
        !gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == crate::viewer::ACTION_CLAIM_STARTER_OC)
    );
    assert!(
        !gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == "chat_first_agent")
    );
    assert!(
        !gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == "build_factory_smelter_mk1")
    );
}

#[test]
fn compat_snapshot_with_unbound_starter_only_publishes_first_agent_claim_for_unbound_player() {
    let _guard = runtime_provider_env_lock().lock().expect("env lock");
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
    .expect("runtime server");
    if !server
        .world
        .state()
        .agents
        .contains_key(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
    {
        server
            .world
            .submit_action(crate::runtime::Action::RegisterAgent {
                agent_id: crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID.to_string(),
                pos: crate::viewer::runtime_live::test_first_agent_spawn_pos()
                    .expect("formal release starter spawn"),
            });
        server.world.step().expect("register unbound starter agent");
    }

    let snapshot = server.compat_snapshot(Some("unbound-player"));
    let gameplay = snapshot
        .player_gameplay
        .as_ref()
        .expect("player gameplay snapshot");
    assert!(
        gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == crate::viewer::ACTION_CLAIM_FIRST_AGENT)
    );
    assert!(
        !gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == crate::viewer::ACTION_CLAIM_STARTER_OC)
    );
    assert!(
        !gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == "chat_first_agent")
    );
    assert!(
        !gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == "build_factory_smelter_mk1")
    );
}

#[test]
fn compat_snapshot_surfaces_agent_override_causality_from_runtime_events() {
    let _guard = runtime_provider_env_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    clear_runtime_provider_env();
    let (base_url, serve) = spawn_runtime_provider_probe_server();
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_DECISION_SOURCE_ENV,
            "provider_backed",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(VIEWER_AGENT_PROVIDER_URL_ENV, base_url);
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_PROVIDER_PROFILE_ENV,
            "oasis7_p0_low_freq_npc",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_EXECUTION_LANE_ENV,
            "player_parity",
        );
    }
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
    .expect("runtime server");

    let original_action = crate::runtime::Action::MoveAgent {
        agent_id: "agent-primary".to_string(),
        to: crate::geometry::GeoPos::new(100, 0, 0),
    };
    let override_action = crate::runtime::Action::MoveAgent {
        agent_id: "agent-primary".to_string(),
        to: crate::geometry::GeoPos::new(250, 0, 0),
    };
    let causality =
        super::super::player_agency_projection::player_gameplay_causality_from_runtime_events(&[
            crate::runtime::WorldEvent {
                id: 1,
                time: 1,
                caused_by: None,
                body: crate::runtime::WorldEventBody::RuleDecisionRecorded(
                    crate::runtime::RuleDecisionRecord {
                        action_id: 7,
                        module_id: "test.rule".to_string(),
                        stage: crate::runtime::ModuleSubscriptionStage::PreAction,
                        verdict: crate::runtime::RuleVerdict::Modify,
                        override_action: Some(override_action.clone()),
                        cost: crate::runtime::ResourceDelta::default(),
                        notes: vec!["reroute to safer waypoint".to_string()],
                    },
                ),
            },
            crate::runtime::WorldEvent {
                id: 2,
                time: 1,
                caused_by: None,
                body: crate::runtime::WorldEventBody::ActionOverridden(
                    crate::runtime::ActionOverrideRecord {
                        action_id: 7,
                        original_action,
                        override_action,
                    },
                ),
            },
        ])
        .expect("agent override causality");
    assert_eq!(
        causality.kind,
        crate::simulator::PlayerGameplayCausalityKind::AgentOverride
    );
    assert!(causality.detail.contains("test.rule"));
    assert!(causality.detail.contains("reroute to safer waypoint"));

    server.set_latest_player_gameplay_feedback_with_causality(
        crate::simulator::PlayerGameplayRecentFeedback {
            request_auth_nonce: None,
            action: "move_agent".to_string(),
            stage: "completed_advanced".to_string(),
            effect: "world advanced: logicalTime +1, eventSeq +2".to_string(),
            intent_summary: None,
            target_agent_id: None,
            reason: None,
            hint: None,
            delta_logical_time: 1,
            delta_event_seq: 2,
        },
        Some(causality),
    );

    // Shared world feedback is observer status, not a private player receipt.
    let snapshot = server.compat_snapshot(None);
    let gameplay = snapshot
        .player_gameplay
        .as_ref()
        .expect("player gameplay snapshot");
    assert_eq!(
        gameplay.execution_state,
        crate::simulator::PlayerGameplayExecutionState::Completed
    );
    assert_eq!(
        gameplay.causality_kind,
        Some(crate::simulator::PlayerGameplayCausalityKind::AgentOverride)
    );
    assert!(
        gameplay
            .causality_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("redirected the accepted action"))
    );
    assert!(
        gameplay
            .causality_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("reroute to safer waypoint"))
    );
    assert_eq!(gameplay.accepted_intent_id, None);
    assert_eq!(
        gameplay.status_reason.as_deref(),
        gameplay.causality_detail.as_deref()
    );
    assert_eq!(
        gameplay.last_world_change.as_deref(),
        Some("world advanced: logicalTime +1, eventSeq +2")
    );
    assert_eq!(
        gameplay.resume_anchor.as_deref(),
        Some(
            "Establish your first sustainable capability (post_onboarding.establish_first_capability)"
        )
    );
    assert_eq!(
        gameplay.resume_next_step.as_deref(),
        Some(
            "Advance 2-3 more times and prioritize the first output, the first stable line, or one clear recovery signal."
        )
    );

    clear_runtime_provider_env();
    serve.join().expect("server thread should finish");
}

#[test]
fn compat_snapshot_surfaces_control_feeling_contract_fields_from_gameplay_feedback() {
    with_shared_fresh_llm_server(|server| {
        server.latest_player_gameplay_feedback = Some(crate::simulator::PlayerGameplayRecentFeedback {
        request_auth_nonce: None,
        action: "gameplay_action:build_factory_smelter_mk1".to_string(),
        stage: "accepted".to_string(),
        effect: "queued gameplay action build_factory_smelter_mk1 for agent-0 as runtime action 7"
            .to_string(),
        intent_summary: Some(
            "queue gameplay action build_factory_smelter_mk1 for agent-0".to_string(),
        ),
        target_agent_id: Some("agent-0".to_string()),
        reason: None,
        hint: Some("advance 1-2 steps to apply the queued gameplay action".to_string()),
        delta_logical_time: 0,
        delta_event_seq: 0,
    });

        let snapshot = server.compat_snapshot(Some("player-snapshot"));
        let gameplay = snapshot
            .player_gameplay
            .as_ref()
            .expect("player gameplay snapshot");
        assert_eq!(gameplay.accepted_intent_id.as_deref(), None);
        assert_eq!(
            gameplay.intent_summary.as_deref(),
            Some("queue gameplay action build_factory_smelter_mk1 for agent-0")
        );
        assert_eq!(gameplay.intent_scope.as_deref(), Some("gameplay_action"));
        assert_eq!(gameplay.intent_target.as_deref(), Some("agent-0"));
        assert_eq!(
            gameplay.status_reason.as_deref(),
            Some("advance 1-2 steps to apply the queued gameplay action")
        );
        assert_eq!(gameplay.last_world_change, None);
        assert_eq!(
            gameplay.resume_anchor.as_deref(),
            Some(
                "Create the first visible world feedback (first_session_loop.create_first_world_feedback)"
            )
        );
        assert_eq!(
            gameplay.resume_next_step.as_deref(),
            Some("Request a snapshot, advance 1 step, then inspect the new delta and events.")
        );
        assert_eq!(
            gameplay.response_window_class.as_deref(),
            Some("waiting_for_committed_progress")
        );
        assert_eq!(gameplay.stalled_reason, None);
        assert_eq!(
            gameplay.escalation_hint.as_deref(),
            Some("advance 1-2 steps to apply the queued gameplay action")
        );
        assert_eq!(gameplay.fallback_action_id.as_deref(), Some("advance_step"));
        assert_eq!(
            gameplay.fallback_action_label.as_deref(),
            Some("Advance 1 step to create the first world feedback")
        );
    });
}

#[path = "snapshot_progress_claims_and_onboarding.rs"]
mod claims_and_onboarding_tests;
