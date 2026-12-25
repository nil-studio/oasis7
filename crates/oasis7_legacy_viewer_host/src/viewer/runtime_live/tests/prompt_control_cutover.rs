use super::*;

#[test]
fn legacy_preview_and_negotiated_writes_preserve_receipts_and_mutation_order() {
    use crate::viewer::{
        PromptControlApplyRequest, PromptControlAuthIntent, PromptControlCommand,
        PromptControlRollbackRequest,
    };

    let _env = lock_test_llm_env();
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
    .unwrap();
    let agent = server.world.state().agents.keys().next().unwrap().clone();
    let player = "local-prompt-cutover";
    let (public, private) = test_signer(106);
    let registration =
        register_runtime_session(&mut server, player, Some(&agent), 1, &public, &private);
    assert_eq!(
        registration.status,
        AuthoritativeRecoveryStatus::SessionRegistered
    );
    let authority = server.prompt_control_authority.authority_epoch.clone();
    let mut session = RuntimeLiveSession::new();
    let patch = PromptControlApplyRequest {
        agent_id: agent.clone(),
        player_id: player.into(),
        expected_version: Some(0),
        system_prompt_override: Some(Some("keep the local guidance".into())),
        short_term_goal_override: Some(Some("steady supply".into())),
        ..Default::default()
    };
    let preview = signed_prompt_control_apply_request(
        PromptControlApplyRequest {
            request_id: Some("cutover-unnegotiated-preview".into()),
            session_epoch: registration.session_epoch,
            binding_epoch: registration.binding_epoch,
            expected_authority_epoch: Some(authority.clone()),
            ..patch.clone()
        },
        PromptControlAuthIntent::Preview,
        2,
        &public,
        &private,
    );
    let unnegotiated = server
        .handle_prompt_control_for_protocol(
            PromptControlCommand::Preview { request: preview },
            &session.negotiated_protocol,
        )
        .expect_err("unnegotiated preview must require prompt_control_result_v1");
    assert_eq!(unnegotiated.code, "prompt_control_capability_required");
    assert!(server.llm_sidecar.prompt_profiles.is_empty());
    assert!(server.offline_prompt_goal(&agent, player).is_none());

    let mut wire = Vec::new();
    server
        .handle_request(
            ViewerRequest::HelloV2 {
                client: "local-prompt-cutover".into(),
                version: VIEWER_PROTOCOL_VERSION,
                capabilities: prompt_write_protocol().capabilities,
            },
            &mut session,
            &mut wire,
        )
        .unwrap();
    assert!(viewer_protocol_supports_prompt_control_result(
        &session.negotiated_protocol
    ));
    let apply = signed_prompt_control_apply_request(
        PromptControlApplyRequest {
            request_id: Some("cutover-apply".into()),
            session_epoch: registration.session_epoch,
            binding_epoch: registration.binding_epoch,
            expected_authority_epoch: Some(authority.clone()),
            updated_by: Some(player.into()),
            ..patch
        },
        PromptControlAuthIntent::Apply,
        3,
        &public,
        &private,
    );
    let applied = server
        .handle_prompt_control_for_protocol(
            PromptControlCommand::Apply {
                request: apply.clone(),
            },
            &session.negotiated_protocol,
        )
        .unwrap();
    assert_eq!(applied.request_id.as_deref(), Some("cutover-apply"));
    assert_eq!(applied.version, 1);
    assert_eq!(applied.mutation_count, Some(1));
    assert!(!applied.idempotent_replay);
    let events = server.pending_virtual_events.len();
    let replay = server
        .handle_prompt_control_for_protocol(
            PromptControlCommand::Apply { request: apply },
            &session.negotiated_protocol,
        )
        .unwrap();
    assert!(replay.idempotent_replay);
    assert_eq!(replay.version, 1);
    assert_eq!(server.pending_virtual_events.len(), events);

    assert_eq!(
        server.offline_prompt_goal(&agent, player),
        Some(("steady supply", false))
    );
    let mut rollback = PromptControlRollbackRequest {
        request_id: Some("cutover-rollback".into()),
        session_epoch: registration.session_epoch,
        binding_epoch: registration.binding_epoch,
        expected_authority_epoch: Some(authority),
        expected_version: Some(1),
        to_version: 0,
        updated_by: Some(player.into()),
        agent_id: agent.clone(),
        player_id: player.into(),
        public_key: Some(public.clone()),
        ..Default::default()
    };
    rollback.auth = Some(
        crate::viewer::sign_prompt_control_rollback_auth_proof(&rollback, 4, &public, &private)
            .unwrap(),
    );
    let rolled_back = server
        .handle_prompt_control_for_protocol(
            PromptControlCommand::Rollback { request: rollback },
            &session.negotiated_protocol,
        )
        .unwrap();
    assert_eq!(rolled_back.request_id.as_deref(), Some("cutover-rollback"));
    assert_eq!(rolled_back.rolled_back_to_version, Some(0));
    assert_eq!(rolled_back.version, 2);
    assert_eq!(rolled_back.mutation_count, Some(1));
    assert!(
        server.llm_sidecar.prompt_profiles[&agent]
            .system_prompt_override
            .is_none()
    );
    assert_eq!(server.pending_virtual_events.len(), events + 1);
    let feedback = server.scoped_feedback_for_player(Some(player)).unwrap();
    assert_eq!(feedback.action, "prompt_control.rollback");
    assert_eq!(feedback.target_agent_id.as_deref(), Some(agent.as_str()));
    assert_eq!(
        server.offline_prompt_goal(&agent, player),
        Some(("steady supply", true))
    );

    // The previous goal is private even after clearing. A different authority,
    // a changed historical value or a new binding must not resurrect it.
    let prior = server.prompt_control_authority.clone();
    server.prompt_control_authority.authority_epoch.push('0');
    assert!(server.offline_prompt_goal(&agent, player).is_none());
    server.prompt_control_authority = prior;
    let history = server
        .llm_sidecar
        .prompt_profile_history
        .get_mut(&agent)
        .unwrap();
    let original = history
        .get_mut(&1)
        .unwrap()
        .short_term_goal_override
        .replace("tampered".into());
    assert!(server.offline_prompt_goal(&agent, player).is_none());
    server
        .llm_sidecar
        .prompt_profile_history
        .get_mut(&agent)
        .unwrap()
        .get_mut(&1)
        .unwrap()
        .short_term_goal_override = original;
    assert_eq!(
        server.offline_prompt_goal(&agent, player),
        Some(("steady supply", true))
    );
    server
        .prompt_control_authority
        .advance_binding_epoch(&agent);
    assert!(server.offline_prompt_goal(&agent, player).is_none());
}

#[test]
fn preview_dispatch_correlates_only_negotiated_receipts_without_write_feedback() {
    use crate::viewer::{PromptControlApplyRequest, PromptControlAuthIntent, PromptControlCommand};

    fn dispatch(
        server: &mut ViewerRuntimeLiveServer,
        session: &mut RuntimeLiveSession,
        request: PromptControlApplyRequest,
    ) -> serde_json::Value {
        let mut wire = Vec::new();
        server
            .handle_request(
                ViewerRequest::PromptControl {
                    command: Box::new(PromptControlCommand::Preview { request }),
                },
                session,
                &mut wire,
            )
            .unwrap();
        // Typed decoding alone would discard the top-level correlation field.
        serde_json::from_slice(&wire).unwrap()
    }

    let _env = lock_test_llm_env();
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
    .unwrap();
    let agent = server.world.state().agents.keys().next().unwrap().clone();
    let player = "player-preview-wire";
    let (public, private) = test_signer(107);
    let registration =
        register_runtime_session(&mut server, player, Some(&agent), 1, &public, &private);
    let mut session = RuntimeLiveSession::new();
    let events = server.pending_virtual_events.len();
    let patch = PromptControlApplyRequest {
        agent_id: agent,
        player_id: player.into(),
        expected_version: Some(0),
        system_prompt_override: Some(Some("preview only".into())),
        ..Default::default()
    };
    let sign = |request, nonce| {
        signed_prompt_control_apply_request(
            request,
            PromptControlAuthIntent::Preview,
            nonce,
            &public,
            &private,
        )
    };
    let legacy = dispatch(
        &mut server,
        &mut session,
        PromptControlApplyRequest {
            public_key: Some(public.clone()),
            auth: Some(crate::viewer::PlayerAuthProof {
                scheme: crate::viewer::PlayerAuthScheme::Ed25519,
                player_id: player.into(),
                public_key: public.clone(),
                nonce: 2,
                signature: format!(
                    "{}{}",
                    crate::viewer::VIEWER_PLAYER_AUTH_SIGNATURE_V1_PREFIX,
                    "00".repeat(64)
                ),
            }),
            ..patch.clone()
        },
    );
    assert_eq!(
        legacy["error"]["code"],
        "prompt_control_capability_required"
    );
    assert!(legacy.get("request_auth_nonce").is_none());

    let preview = sign(
        PromptControlApplyRequest {
            request_id: Some("wire-preview".into()),
            session_epoch: registration.session_epoch,
            binding_epoch: registration.binding_epoch,
            expected_authority_epoch: Some(server.prompt_control_authority.authority_epoch.clone()),
            ..patch
        },
        3,
    );
    let rejected = dispatch(&mut server, &mut session, preview.clone());
    assert_eq!(
        rejected["error"]["code"],
        "prompt_control_capability_required"
    );
    assert!(rejected.get("request_auth_nonce").is_none());

    server
        .handle_request(
            ViewerRequest::HelloV2 {
                client: "preview-wire".into(),
                version: VIEWER_PROTOCOL_VERSION,
                capabilities: prompt_write_protocol().capabilities,
            },
            &mut session,
            &mut Vec::new(),
        )
        .unwrap();
    let mut unsigned = preview.clone();
    unsigned.auth = None;
    let missing = dispatch(&mut server, &mut session, unsigned);
    assert_eq!(missing["error"]["code"], "auth_required");
    assert!(missing.get("request_auth_nonce").is_none());

    let mut tampered = preview.clone();
    tampered.auth.as_mut().unwrap().nonce = 4;
    let denied = dispatch(&mut server, &mut session, tampered);
    assert_eq!(denied["type"], "prompt_control_error");
    assert_eq!(denied["request_auth_nonce"], 4);
    assert_eq!(denied["error"]["code"], "auth_invalid");
    assert_eq!(denied["error"]["request_id"], "wire-preview");
    assert_eq!(denied["error"]["preview"], true);

    let accepted = dispatch(&mut server, &mut session, preview);
    assert_eq!(accepted["type"], "prompt_control_ack");
    assert_eq!(accepted["request_auth_nonce"], 3);
    assert_eq!(accepted["ack"]["request_id"], "wire-preview");
    assert_eq!(accepted["ack"]["preview"], true);
    assert_eq!(accepted["ack"]["mutation_count"], 0);
    assert_eq!(accepted["ack"]["reason_code"], "preview_only");
    assert!(server.llm_sidecar.prompt_profiles.is_empty());
    assert_eq!(server.pending_virtual_events.len(), events);
    assert!(server.scoped_feedback_for_player(Some(player)).is_none());
}
