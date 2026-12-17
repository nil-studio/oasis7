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
        ..Default::default()
    };
    let preview = signed_prompt_control_apply_request(
        patch.clone(),
        PromptControlAuthIntent::Preview,
        2,
        &public,
        &private,
    );
    let ack = server
        .handle_prompt_control_for_protocol(
            PromptControlCommand::Preview { request: preview },
            &session.negotiated_protocol,
        )
        .unwrap();
    assert!(ack.preview);
    assert!(ack.request_id.is_none());
    assert_eq!(ack.version, 1);
    assert!(server.llm_sidecar.prompt_profiles.is_empty());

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
}
