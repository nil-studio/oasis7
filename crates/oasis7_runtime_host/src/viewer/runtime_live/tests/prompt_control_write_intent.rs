use super::*;

#[test]
fn runtime_prompt_control_apply_updates_snapshot_and_bindings() {
    let _guard = lock_test_llm_env();
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::TwoBases)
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
    let (public_key, private_key) = test_signer(12);
    let register_ack = register_runtime_session(
        &mut server,
        "player-a",
        Some(agent_id.as_str()),
        1,
        public_key.as_str(),
        private_key.as_str(),
    );
    assert_eq!(
        register_ack.status,
        AuthoritativeRecoveryStatus::SessionRegistered
    );

    let request = signed_prompt_control_apply_request(
        crate::viewer::PromptControlApplyRequest {
            agent_id: agent_id.clone(),
            player_id: "player-a".to_string(),
            public_key: None,
            auth: None,
            strong_auth_grant: None,
            expected_version: Some(0),
            updated_by: Some("player-a".into()),
            request_id: Some("apply-snapshot".into()),
            session_epoch: register_ack.session_epoch,
            binding_epoch: register_ack.binding_epoch,
            expected_authority_epoch: Some(server.prompt_control_authority.authority_epoch.clone()),
            system_prompt_override: Some(Some("system".to_string())),
            short_term_goal_override: None,
            long_term_goal_override: None,
        },
        crate::viewer::PromptControlAuthIntent::Apply,
        2,
        public_key.as_str(),
        private_key.as_str(),
    );
    let ack = server
        .handle_prompt_control_for_protocol(
            crate::viewer::PromptControlCommand::Apply { request },
            &prompt_write_protocol(),
        )
        .expect("llm mode apply");
    assert_eq!(ack.version, 1);
    let feedback = server
        .scoped_feedback_for_player(Some("player-a"))
        .expect("prompt-control feedback recorded");
    assert_eq!(feedback.action, "prompt_control.apply");
    assert_eq!(feedback.stage, "completed_advanced");
    assert_eq!(feedback.target_agent_id.as_deref(), Some(agent_id.as_str()));
    assert!(
        feedback
            .intent_summary
            .as_deref()
            .is_some_and(|summary| summary.contains(agent_id.as_str()))
    );
    let snapshot = server.compat_snapshot(None);
    let profile = snapshot
        .model
        .agent_prompt_profiles
        .get(agent_id.as_str())
        .expect("profile in snapshot");
    assert_eq!(profile.version, 1);
    assert_eq!(
        snapshot
            .model
            .agent_player_bindings
            .get(agent_id.as_str())
            .map(String::as_str),
        Some("player-a")
    );
    assert_eq!(
        snapshot
            .model
            .player_auth_last_nonce
            .get("player-a")
            .copied(),
        Some(2)
    );
}

struct ScopedRuntimeChatEchoEnv {
    previous: Option<std::ffi::OsString>,
}

impl ScopedRuntimeChatEchoEnv {
    fn enable() -> Self {
        let previous = std::env::var_os(RUNTIME_AGENT_CHAT_ECHO_ENV);
        // SAFETY: Callers hold `lock_test_llm_env()` across creation and drop.
        unsafe { oasis7_hosted_access::process_env::set_var(RUNTIME_AGENT_CHAT_ECHO_ENV, "1") };
        Self { previous }
    }
}

impl Drop for ScopedRuntimeChatEchoEnv {
    fn drop(&mut self) {
        // SAFETY: Callers bind `_guard = lock_test_llm_env()` before `_echo_env`.
        unsafe {
            match self.previous.as_ref() {
                Some(value) => {
                    oasis7_hosted_access::process_env::set_var(RUNTIME_AGENT_CHAT_ECHO_ENV, value);
                }
                None => {
                    oasis7_hosted_access::process_env::remove_var(RUNTIME_AGENT_CHAT_ECHO_ENV);
                }
            }
        }
    }
}

#[test]
fn runtime_prompt_control_keeps_the_canonical_primary_intent_truth() {
    let _guard = lock_test_llm_env();
    let _echo_env = ScopedRuntimeChatEchoEnv::enable();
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
    seed_agent_chat_oc(&mut server, &agent_id);
    let (public_key, private_key) = test_signer(94);
    let register_ack = register_runtime_session(
        &mut server,
        "player-a",
        Some(agent_id.as_str()),
        1,
        public_key.as_str(),
        private_key.as_str(),
    );
    assert_eq!(
        register_ack.status,
        AuthoritativeRecoveryStatus::SessionRegistered
    );

    let authority_epoch = server.prompt_control_authority.authority_epoch.clone();
    let apply_goal = |expected_version, nonce, short_term_goal_override| {
        signed_prompt_control_apply_request(
            crate::viewer::PromptControlApplyRequest {
                agent_id: agent_id.clone(),
                player_id: "player-a".to_string(),
                public_key: None,
                auth: None,
                strong_auth_grant: None,
                expected_version,
                updated_by: Some("player-a".into()),
                request_id: Some(format!("apply-goal-{nonce}")),
                session_epoch: register_ack.session_epoch,
                binding_epoch: register_ack.binding_epoch,
                expected_authority_epoch: Some(authority_epoch.clone()),
                system_prompt_override: None,
                short_term_goal_override,
                long_term_goal_override: None,
            },
            crate::viewer::PromptControlAuthIntent::Apply,
            nonce,
            public_key.as_str(),
            private_key.as_str(),
        )
    };
    let primary_intent = |server: &mut ViewerRuntimeLiveServer| {
        serde_json::to_value(
            server
                .compat_snapshot(Some("player-a"))
                .player_gameplay
                .expect("bound player gameplay snapshot"),
        )
        .expect("serialize gameplay snapshot")
    };

    server
        .handle_prompt_control_for_protocol(
            crate::viewer::PromptControlCommand::Apply {
                request: apply_goal(
                    Some(0),
                    2,
                    Some(Some("Keep the iron line stable.".to_string())),
                ),
            },
            &prompt_write_protocol(),
        )
        .expect("first goal accepted");
    let no_change = server
        .handle_prompt_control_for_protocol(
            crate::viewer::PromptControlCommand::Apply {
                request: apply_goal(
                    Some(1),
                    3,
                    Some(Some("Keep the iron line stable.".to_string())),
                ),
            },
            &prompt_write_protocol(),
        )
        .expect("same guidance is accepted without mutation");
    assert_eq!(no_change.reason_code.as_deref(), Some("no_change"));
    assert_eq!(no_change.mutation_count, Some(0));
    let unchanged = primary_intent(&mut server);
    assert_eq!(
        unchanged
            .pointer("/primary_intent/status")
            .and_then(serde_json::Value::as_str),
        Some("accepted")
    );
    assert_eq!(
        unchanged
            .pointer("/primary_intent/message")
            .and_then(serde_json::Value::as_str),
        Some("Keep the iron line stable.")
    );

    let guidance = &unchanged["primary_intent"];
    assert_eq!(guidance["source_class"], "prompt_control_compatibility");
    assert_eq!(guidance["freshness"], "unknown");
    assert_eq!(guidance["control_state"], "unknown");
    for field in ["intent_id", "event_seq", "receipt_ref", "agency_read_model"] {
        assert!(guidance.get(field).is_none());
    }
    assert!(server.world.state().agents[&agent_id].intent.is_none());
    assert!(server.offline_prompt_goal(&agent_id, "player-b").is_none());

    server
        .handle_prompt_control_for_protocol(
            crate::viewer::PromptControlCommand::Apply {
                request: apply_goal(Some(1), 4, Some(None)),
            },
            &prompt_write_protocol(),
        )
        .expect("clearing the shared goal requires resume");
    let resume_required = primary_intent(&mut server);
    assert_eq!(
        resume_required
            .pointer("/primary_intent/status")
            .and_then(serde_json::Value::as_str),
        Some("blocked")
    );
    assert_eq!(
        resume_required
            .pointer("/primary_intent/message")
            .and_then(serde_json::Value::as_str),
        Some("Keep the iron line stable.")
    );
    assert_eq!(
        resume_required
            .pointer("/primary_intent/resume_required")
            .and_then(serde_json::Value::as_bool),
        Some(true)
    );

    let rejected = server
        .handle_prompt_control_for_protocol(
            crate::viewer::PromptControlCommand::Apply {
                request: apply_goal(
                    Some(999),
                    5,
                    Some(Some("Expand immediately despite the outage.".to_string())),
                ),
            },
            &prompt_write_protocol(),
        )
        .expect_err("stale version must reject without replacing the handoff");
    assert_eq!(rejected.code, "version_conflict");
    assert_eq!(primary_intent(&mut server), resume_required);

    // Reestablish the Prompt field, then let a real signed Agent Chat write a
    // different handoff. A same-value Prompt Apply must preserve both views.
    let stable_prompt = "Keep the iron line stable.";
    server
        .handle_prompt_control_for_protocol(
            crate::viewer::PromptControlCommand::Apply {
                request: apply_goal(Some(2), 6, Some(Some(stable_prompt.into()))),
            },
            &prompt_write_protocol(),
        )
        .expect("restore the original Prompt guidance");
    let chat_goal = "Stabilize power first.";
    let chat = signed_agent_chat_request(
        crate::viewer::AgentChatRequest {
            agent_id: agent_id.clone(),
            player_id: Some("player-a".into()),
            public_key: None,
            auth: None,
            canonical_authority: None,
            message: chat_goal.into(),
            intent_tick: Some(7),
            intent_seq: Some(7),
            world_id: None,
            reorg_epoch: None,
            authority_scope: None,
            replaces_intent_id: None,
        },
        7,
        &public_key,
        &private_key,
    );
    let chat_receipt = server
        .handle_agent_chat(chat)
        .expect("current signed chat intent");
    let chat_intent_id = chat_receipt
        .intent_id
        .as_deref()
        .expect("native chat intent");
    let chat_handoff = primary_intent(&mut server);
    assert_eq!(
        chat_handoff
            .pointer("/primary_intent/intent_id")
            .and_then(serde_json::Value::as_str),
        Some(chat_intent_id),
    );
    assert_eq!(
        chat_handoff
            .pointer("/primary_intent/message")
            .and_then(serde_json::Value::as_str),
        Some("Agent guidance accepted; the Agent will evaluate its next world action."),
    );

    let guidance = server.llm_sidecar.prompt_profiles[&agent_id].clone();
    assert_eq!(
        guidance.short_term_goal_override.as_deref(),
        Some(stable_prompt)
    );
    let effects = serde_json::to_value(server.persisted_session_side_effects()).unwrap();
    assert!(effects.get("primary_intents").is_none());
    let unchanged = server
        .handle_prompt_control_for_protocol(
            crate::viewer::PromptControlCommand::Apply {
                request: apply_goal(Some(3), 8, Some(Some(stable_prompt.into()))),
            },
            &prompt_write_protocol(),
        )
        .expect("repeating the Prompt field must not replace the current chat intent");
    assert_eq!(unchanged.reason_code.as_deref(), Some("no_change"));
    assert_eq!(unchanged.mutation_count, Some(0));
    assert_eq!(server.llm_sidecar.prompt_profiles[&agent_id], guidance);
    assert_eq!(
        primary_intent(&mut server).pointer("/primary_intent"),
        chat_handoff.pointer("/primary_intent"),
    );
}
