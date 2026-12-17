use super::*;

#[test]
fn runtime_prompt_control_script_mode_requires_llm_mode() {
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Script),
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
    let (public_key, private_key) = test_signer(11);
    let request = signed_prompt_control_apply_request(
        crate::viewer::PromptControlApplyRequest {
            agent_id: agent_id.clone(),
            player_id: "player-a".to_string(),
            public_key: None,
            auth: None,
            strong_auth_grant: None,
            expected_version: Some(0),
            updated_by: None,
            system_prompt_override: Some(Some("system".to_string())),
            short_term_goal_override: None,
            long_term_goal_override: None,
            ..Default::default()
        },
        crate::viewer::PromptControlAuthIntent::Preview,
        1,
        public_key.as_str(),
        private_key.as_str(),
    );
    let err = server
        .handle_legacy_prompt_preview(request)
        .expect_err("script mode should reject prompt control");
    assert_eq!(err.code, "llm_mode_required");
    assert!(server.llm_sidecar.prompt_profiles.is_empty());
}

#[test]
fn runtime_prompt_control_preview_requires_signed_bound_player_and_rejects_replay() {
    use crate::viewer::{PromptControlApplyRequest, PromptControlAuthIntent};

    let _guard = lock_test_llm_env();
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
    .expect("runtime server");
    let agent_id = server.world.state().agents.keys().next().unwrap().clone();
    let (public_key, private_key) = test_signer(81);
    let registration = register_runtime_session(
        &mut server,
        "player-a",
        Some(&agent_id),
        1,
        &public_key,
        &private_key,
    );
    assert_eq!(
        registration.status,
        AuthoritativeRecoveryStatus::SessionRegistered
    );

    let request = PromptControlApplyRequest {
        agent_id: agent_id.clone(),
        player_id: "player-a".into(),
        expected_version: Some(0),
        system_prompt_override: Some(Some("preview system prompt".into())),
        ..Default::default()
    };
    let signed = signed_prompt_control_apply_request(
        request.clone(),
        PromptControlAuthIntent::Preview,
        2,
        &public_key,
        &private_key,
    );
    let mut blank_player = request.clone();
    blank_player.player_id = " \t".into();
    let mut tampered = signed.clone();
    tampered.system_prompt_override = Some(Some("unsigned change".into()));
    let (other_public_key, other_private_key) = test_signer(82);
    let wrong_key = signed_prompt_control_apply_request(
        request.clone(),
        PromptControlAuthIntent::Preview,
        2,
        &other_public_key,
        &other_private_key,
    );
    let other_registration = register_runtime_session(
        &mut server,
        "player-b",
        None,
        1,
        &other_public_key,
        &other_private_key,
    );
    assert_eq!(
        other_registration.status,
        AuthoritativeRecoveryStatus::SessionRegistered
    );
    let unbound_player = signed_prompt_control_apply_request(
        PromptControlApplyRequest {
            player_id: "player-b".into(),
            ..request.clone()
        },
        PromptControlAuthIntent::Preview,
        2,
        &other_public_key,
        &other_private_key,
    );
    for (request, expected_code) in [
        (blank_player, "player_id_required"),
        (request, "auth_proof_required"),
        (tampered, "auth_signature_invalid"),
        (wrong_key, "session_key_mismatch"),
        (unbound_player, "agent_control_forbidden"),
    ] {
        let error = server
            .handle_legacy_prompt_preview(request)
            .expect_err("invalid preview must be rejected");
        assert_eq!(error.code, expected_code);
    }

    let preview = server
        .handle_legacy_prompt_preview(signed.clone())
        .expect("bound player's original signature and nonce should still work");
    assert!(preview.preview);
    assert_eq!(preview.version, 1);
    assert_eq!(preview.applied_fields, ["system_prompt_override"]);
    assert!(!preview.digest.is_empty());
    assert!(server.llm_sidecar.prompt_profiles.is_empty());
    let replay = server
        .handle_legacy_prompt_preview(signed)
        .expect_err("a used preview nonce cannot authorize another preview");
    assert_eq!(replay.code, "auth_nonce_replay");
}

#[test]
fn runtime_prompt_control_hosted_legacy_preview_requires_strong_auth() {
    let _guard = lock_test_llm_env();
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm)
            .with_hosted_public_join_mode(true),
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
    let (public_key, private_key) = test_signer(27);
    let request = signed_prompt_control_apply_request(
        crate::viewer::PromptControlApplyRequest {
            agent_id: agent_id.clone(),
            player_id: "player-a".to_string(),
            public_key: None,
            auth: None,
            strong_auth_grant: None,
            expected_version: Some(0),
            updated_by: None,
            system_prompt_override: Some(Some("system".to_string())),
            short_term_goal_override: None,
            long_term_goal_override: None,
            ..Default::default()
        },
        crate::viewer::PromptControlAuthIntent::Preview,
        27,
        public_key.as_str(),
        private_key.as_str(),
    );
    let err = server
        .handle_legacy_prompt_preview(request)
        .expect_err("hosted public join should require strong auth");
    assert_eq!(err.code, "strong_auth_required");
    assert!(
        err.message
            .contains("prompt_control requires hosted strong auth")
    );
    assert!(server.llm_sidecar.prompt_profiles.is_empty());
}

#[test]
fn runtime_prompt_control_hosted_legacy_preview_accepts_valid_backend_grant() {
    let _llm_guard = lock_test_llm_env();
    let _strong_auth_guard = lock_test_hosted_strong_auth_env();
    let (backend_public_key, backend_private_key) = test_signer(28);
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            HOSTED_STRONG_AUTH_GRANT_PUBLIC_KEY_ENV,
            backend_public_key.as_str(),
        );
    }

    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm)
            .with_hosted_public_join_mode(true),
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
    let (player_public_key, player_private_key) = test_signer(29);
    let register_ack = register_runtime_session(
        &mut server,
        "player-a",
        Some(agent_id.as_str()),
        1,
        player_public_key.as_str(),
        player_private_key.as_str(),
    );
    assert_eq!(
        register_ack.status,
        AuthoritativeRecoveryStatus::SessionRegistered
    );

    let make_grant = |issued_at_unix_ms: u64, expires_at_unix_ms: u64| {
        crate::viewer::sign_hosted_prompt_control_strong_auth_grant(
            "prompt_control_preview",
            "player-a",
            player_public_key.as_str(),
            agent_id.as_str(),
            issued_at_unix_ms,
            expires_at_unix_ms,
            backend_public_key.as_str(),
            backend_private_key.as_str(),
        )
        .expect("backend strong-auth grant")
    };
    let make_request = |nonce: u64, grant: crate::viewer::HostedPromptControlStrongAuthGrant| {
        let mut req = signed_prompt_control_apply_request(
            crate::viewer::PromptControlApplyRequest {
                agent_id: agent_id.clone(),
                player_id: "player-a".to_string(),
                public_key: None,
                auth: None,
                strong_auth_grant: None,
                expected_version: Some(0),
                updated_by: Some("player-a".to_string()),
                system_prompt_override: Some(Some("system".to_string())),
                short_term_goal_override: Some(Some("goal".to_string())),
                long_term_goal_override: None,
                ..Default::default()
            },
            crate::viewer::PromptControlAuthIntent::Preview,
            nonce,
            player_public_key.as_str(),
            player_private_key.as_str(),
        );
        req.strong_auth_grant = Some(grant);
        req
    };

    let expired_issued = test_now_unix_ms().saturating_sub(10_000);
    let expired_grant = make_grant(expired_issued, expired_issued.saturating_add(1_000));
    let expired_err = server
        .handle_legacy_prompt_preview(make_request(2, expired_grant))
        .expect_err("expired hosted strong-auth grant must fail");
    assert_eq!(expired_err.code, "strong_auth_grant_invalid");
    assert!(expired_err.message.contains("expired"));
    assert!(server.llm_sidecar.prompt_profiles.is_empty());

    let valid_issued = test_now_unix_ms().saturating_sub(1_000);
    let valid_grant = make_grant(valid_issued, valid_issued.saturating_add(60_000));
    let ack = server
        .handle_legacy_prompt_preview(make_request(3, valid_grant.clone()))
        .expect("hosted Preview with backend grant");
    assert_eq!(ack.version, 1);
    assert!(ack.preview);
    assert!(server.llm_sidecar.prompt_profiles.is_empty());

    let replay_err = server
        .handle_legacy_prompt_preview(make_request(3, valid_grant.clone()))
        .expect_err("replayed nonce should fail even with valid hosted grant");
    assert_eq!(replay_err.code, "auth_nonce_replay");
    assert!(server.llm_sidecar.prompt_profiles.is_empty());

    let _ = server
        .handle_authoritative_recovery(AuthoritativeRecoveryCommand::RevokeSession {
            request: AuthoritativeSessionRevokeRequest {
                player_id: "player-a".to_string(),
                session_pubkey: Some(player_public_key.clone()),
                revoke_reason: "abuse-drill".to_string(),
                revoked_by: Some("qa".to_string()),
            },
        })
        .expect("revoke session");
    let revoked_err = server
        .handle_legacy_prompt_preview(make_request(4, valid_grant))
        .expect_err("revoked session should fail even with valid hosted grant");
    assert_eq!(revoked_err.code, "session_revoked");
    assert!(server.llm_sidecar.prompt_profiles.is_empty());

    clear_hosted_strong_auth_env();
}

#[test]
fn runtime_prompt_control_provider_mode_reports_unsupported() {
    let _guard = runtime_provider_env_lock().lock().expect("env lock");
    clear_runtime_provider_env();
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_DECISION_SOURCE_ENV,
            "provider_backed",
        );
    }
    // SAFETY: This test/setup code mutates process environment in a controlled scope.
    unsafe {
        oasis7_hosted_access::process_env::set_var(
            VIEWER_AGENT_PROVIDER_URL_ENV,
            "http://127.0.0.1:5841",
        );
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
    let (public_key, private_key) = test_signer(31);
    let request = signed_prompt_control_apply_request(
        crate::viewer::PromptControlApplyRequest {
            agent_id: agent_id.clone(),
            player_id: "player-a".to_string(),
            public_key: None,
            auth: None,
            strong_auth_grant: None,
            expected_version: Some(0),
            updated_by: None,
            system_prompt_override: Some(Some("system".to_string())),
            short_term_goal_override: None,
            long_term_goal_override: None,
            ..Default::default()
        },
        crate::viewer::PromptControlAuthIntent::Preview,
        31,
        public_key.as_str(),
        private_key.as_str(),
    );
    let err = server
        .handle_legacy_prompt_preview(request)
        .expect_err("provider mode should reject prompt control");
    assert_eq!(err.code, "agent_provider_prompt_control_unsupported");
    clear_runtime_provider_env();
}
