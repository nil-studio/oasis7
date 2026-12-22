use super::*;
use oasis7_client_api::world_service::RequestKey;

fn register_verified_player(
    server: &mut ViewerRuntimeLiveServer,
    player: impl Into<String>,
) -> VerifiedPlayerAuth {
    let player_id = player.into();
    server
        .session_policy
        .register_session(&player_id, "key-a")
        .unwrap();
    VerifiedPlayerAuth {
        player_id,
        public_key: "key-a".into(),
        nonce: 1,
        hosted_registration_nonce: None,
    }
}

fn server_and_subject() -> (ViewerRuntimeLiveServer, VerifiedPlayerAuth) {
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    let verified = register_verified_player(&mut server, "owner");
    (server, verified)
}

fn reset_server_and_subject(
    server: &mut ViewerRuntimeLiveServer,
    base_world_id: &str,
) -> VerifiedPlayerAuth {
    server.config.world_id = base_world_id.to_string();
    server.reorg_epoch = 0;
    server.session_policy = RuntimeSessionPolicy::default();
    server.prompt_control_authority = PromptControlRuntimeAuthority::new(
        server.config.prompt_result_cache_capacity,
        server.config.prompt_result_receipt_max_bytes,
    )
    .unwrap();
    server.llm_sidecar = Box::new(RuntimeLlmSidecar::new(server.config.decision_mode));
    server.scoped_gameplay_feedback.clear();
    server.pending_gameplay_feedback.clear();
    server.active_gameplay_feedback_origin = None;
    server.active_gameplay_feedback_authorized = false;
    server.latest_player_gameplay_feedback = None;
    register_verified_player(server, "owner")
}

fn session_feedback_stage(session: &RuntimeLiveSession) -> Option<String> {
    session
        .local_gameplay_feedback
        .lock()
        .unwrap()
        .feedback
        .as_ref()
        .map(|item| item.stage.clone())
}

fn correlation(id: &str) -> RequestCorrelation {
    RequestCorrelation {
        key: RequestKey {
            world: WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            verified_subject: "key-a".into(),
            operation_domain: "gameplay".into(),
            nonce_scope: "player_auth".into(),
            request_id_or_nonce: id.into(),
        },
        payload_digest: format!("digest-{id}"),
    }
}

fn feedback(stage: &str) -> PlayerGameplayRecentFeedback {
    ViewerRuntimeLiveServer::make_player_gameplay_feedback(
        "world_service_intent",
        stage,
        "request disposition",
        None,
        None,
        None,
        None,
        0,
        0,
    )
}

#[test]
fn delayed_result_reaches_only_original_live_connection_generation() {
    let (mut server, verified) = server_and_subject();
    let mut sender = RuntimeLiveSession::new();
    let mut other = RuntimeLiveSession::new();
    let origin = server.new_gameplay_feedback_origin(&verified);
    let origin = server
        .begin_gameplay_feedback_request(&mut sender, origin)
        .unwrap();
    server.set_local_request_gameplay_feedback(&origin, feedback("pending"));
    server.pending_gameplay_feedback_origin(&correlation("first"), Some(origin));
    server.complete_pending_gameplay_feedback(&correlation("first"), feedback("committed"));
    assert_eq!(
        session_feedback_stage(&sender).as_deref(),
        Some("committed")
    );
    assert!(session_feedback_stage(&other).is_none());
    assert!(
        sender.gameplay_feedback_owner.is_none(),
        "request result does not grant historical reads"
    );
    assert!(server.scoped_gameplay_feedback.is_empty());
    assert!(server.latest_player_gameplay_feedback.is_none());

    let origin = server.new_gameplay_feedback_origin(&verified);
    let origin = server
        .begin_gameplay_feedback_request(&mut sender, origin)
        .unwrap();
    server.pending_gameplay_feedback_origin(&correlation("obsolete"), Some(origin));
    server.begin_gameplay_feedback_request(&mut sender, None);
    server.record_session_gameplay_rejection(
        &mut sender,
        &GameplayActionError {
            code: "auth_proof_required".into(),
            message: "new request".into(),
            action_id: None,
            target_agent_id: None,
        },
        None,
    );
    server.complete_pending_gameplay_feedback(&correlation("obsolete"), feedback("committed"));
    assert_eq!(session_feedback_stage(&sender).as_deref(), Some("rejected"));

    let origin = server.new_gameplay_feedback_origin(&verified);
    let origin = server
        .begin_gameplay_feedback_request(&mut other, origin)
        .unwrap();
    let weak = Arc::downgrade(&other.local_gameplay_feedback);
    server.pending_gameplay_feedback_origin(&correlation("disconnected"), Some(origin));
    drop(other);
    assert!(
        weak.upgrade().is_none(),
        "pending result does not keep a disconnected session alive"
    );
    server.complete_pending_gameplay_feedback(&correlation("disconnected"), feedback("committed"));
    assert!(server.pending_gameplay_feedback.is_empty());
    assert!(server.latest_player_gameplay_feedback.is_none());
}

#[test]
fn delayed_player_result_cannot_replace_newer_request_or_cross_an_authority_fence() {
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    let base_world_id = server.config.world_id.clone();
    for change in [
        "newer_request",
        "rotate",
        "revoke",
        "rebind",
        "reorg",
        "world",
    ] {
        let verified = reset_server_and_subject(&mut server, &base_world_id);
        server
            .llm_sidecar
            .bind_agent_player("agent", "owner", Some("key-a"), true)
            .unwrap();
        let origin = server.new_gameplay_feedback_origin(&verified).unwrap();
        server.set_scoped_gameplay_feedback(origin.clone(), feedback("pending"));
        server.active_gameplay_feedback_authorized = true;
        server.pending_gameplay_feedback_origin(&correlation("original"), Some(origin));
        server.active_gameplay_feedback_authorized = false;
        match change {
            "newer_request" => {
                let newer = server.new_gameplay_feedback_origin(&verified).unwrap();
                server.set_scoped_gameplay_feedback(newer, feedback("newer"));
            }
            "rotate" => {
                server
                    .session_policy
                    .rotate_session("owner", "key-a", "key-b")
                    .unwrap();
            }
            "revoke" => {
                server
                    .session_policy
                    .revoke_session("owner", Some("key-a"))
                    .unwrap();
            }
            "rebind" => {
                server
                    .prompt_control_authority
                    .advance_binding_epoch("agent");
            }
            "reorg" => {
                server.reorg_epoch += 1;
            }
            "world" => {
                server.config.world_id = "other-world".into();
            }
            _ => unreachable!(),
        }
        server.complete_pending_gameplay_feedback(&correlation("original"), feedback("committed"));
        let current = server.scoped_feedback_for_player(Some("owner"));
        if change == "newer_request" {
            assert_eq!(current.unwrap().stage, "newer");
        } else {
            assert!(current.is_none(), "stale feedback survived {change}");
        }
        assert!(server.latest_player_gameplay_feedback.is_none());
    }
}

#[test]
fn local_pending_result_is_cancelled_by_identity_change_or_rebind() {
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    let base_world_id = server.config.world_id.clone();
    for rebind in [false, true] {
        let verified = reset_server_and_subject(&mut server, &base_world_id);
        server
            .llm_sidecar
            .bind_agent_player("agent", "owner", Some("key-a"), true)
            .unwrap();
        let mut session = RuntimeLiveSession::new();
        let origin = server.new_gameplay_feedback_origin(&verified);
        let origin = server.begin_gameplay_feedback_request(&mut session, origin);
        server.pending_gameplay_feedback_origin(&correlation("pending"), origin);
        if rebind {
            server
                .prompt_control_authority
                .advance_binding_epoch("agent");
        } else {
            session.current_player_id = Some("other-owner".into());
            server.clear_session_gameplay_feedback(&mut session);
        }
        server.complete_pending_gameplay_feedback(&correlation("pending"), feedback("committed"));
        assert!(session_feedback_stage(&session).is_none());
        assert!(server.scoped_gameplay_feedback.is_empty());
    }
}

#[test]
fn scoped_feedback_cache_is_bounded_and_removes_invalid_owners() {
    let (mut server, _) = server_and_subject();
    for index in 0..=MAX_SCOPED_GAMEPLAY_FEEDBACK_PLAYERS {
        let player = format!("owner-{index}");
        let verified = register_verified_player(&mut server, player);
        let origin = server.new_gameplay_feedback_origin(&verified).unwrap();
        server.set_scoped_gameplay_feedback(origin, feedback("queued"));
    }
    assert_eq!(
        server.scoped_gameplay_feedback.len(),
        MAX_SCOPED_GAMEPLAY_FEEDBACK_PLAYERS
    );
    assert!(server.scoped_feedback_for_player(Some("owner-0")).is_none());
    server
        .session_policy
        .revoke_session("owner-1", Some("key-a"))
        .unwrap();
    server.prune_scoped_gameplay_feedback();
    assert!(!server.scoped_gameplay_feedback.contains_key("owner-1"));
}

#[test]
fn repeated_pending_correlation_keeps_each_connection_and_original_order() {
    let (mut server, verified) = server_and_subject();
    let mut first = RuntimeLiveSession::new();
    let mut second = RuntimeLiveSession::new();
    let original = server.new_gameplay_feedback_origin(&verified).unwrap();
    let original_order = original.order;
    let original = server.begin_gameplay_feedback_request(&mut first, Some(original));
    server.pending_gameplay_feedback_origin(&correlation("same"), original);
    let retry = server.new_gameplay_feedback_origin(&verified);
    let retry = server.begin_gameplay_feedback_request(&mut second, retry);
    let retry = server
        .reuse_pending_gameplay_feedback_origin(&correlation("same"), retry)
        .unwrap();
    assert_eq!(retry.order, original_order);
    server.pending_gameplay_feedback_origin(&correlation("same"), Some(retry));
    server.complete_pending_gameplay_feedback(&correlation("same"), feedback("committed"));
    for session in [&first, &second] {
        assert_eq!(
            session_feedback_stage(session).as_deref(),
            Some("committed")
        );
        assert!(session.gameplay_feedback_owner.is_none());
    }
    assert!(server.scoped_gameplay_feedback.is_empty());
}

#[test]
fn authorized_retry_of_initial_unknown_owner_keeps_its_local_terminal_recipient() {
    let (mut server, verified) = server_and_subject();
    let key = correlation("initially-unbound");
    let mut session = RuntimeLiveSession::new();
    let origin = server.new_gameplay_feedback_origin(&verified);
    let origin = server.begin_gameplay_feedback_request(&mut session, origin);
    server.pending_gameplay_feedback_origin(&key, origin);

    server
        .llm_sidecar
        .bind_agent_player("agent", "owner", Some("key-a"), true)
        .unwrap();
    let fresh = server.new_gameplay_feedback_origin(&verified);
    server.active_gameplay_feedback_origin =
        server.begin_gameplay_feedback_request(&mut session, fresh);
    server.authorize_active_gameplay_feedback();
    server.finish_gameplay_feedback_request(&mut session);
    assert!(session.gameplay_feedback_owner.is_some());

    let candidate = server.new_gameplay_feedback_origin(&verified);
    assert!(server.gameplay_feedback_session_matches(&session, candidate.as_ref()));
    let candidate = server.begin_gameplay_feedback_request(&mut session, candidate);
    let original = server
        .reuse_pending_gameplay_feedback_origin(&key, candidate)
        .unwrap();
    assert!(
        original.owner.agent_binding.is_none(),
        "first fence stays immutable"
    );
    server.active_gameplay_feedback_authorized = true;
    server.active_gameplay_feedback_origin = Some(original.clone());
    server.set_request_gameplay_feedback(original.clone(), feedback("pending"));
    server.pending_gameplay_feedback_origin(&key, Some(original));
    server.finish_gameplay_feedback_request(&mut session);
    assert!(
        server.scoped_gameplay_feedback.is_empty(),
        "no historical-read widening"
    );
    assert_eq!(
        server
            .pending_gameplay_feedback
            .values()
            .next()
            .unwrap()
            .recipients
            .len(),
        1
    );
    server.complete_pending_gameplay_feedback(&key, feedback("committed"));
    assert_eq!(
        session_feedback_stage(&session).as_deref(),
        Some("committed")
    );
}

#[test]
fn changing_ack_player_clears_private_reader_even_without_a_snapshot_subscription() {
    let (mut server, verified) = server_and_subject();
    let mut session = RuntimeLiveSession::new();
    let origin = server.new_gameplay_feedback_origin(&verified);
    server.active_gameplay_feedback_origin =
        server.begin_gameplay_feedback_request(&mut session, origin);
    server.authorize_active_gameplay_feedback();
    server.finish_gameplay_feedback_request(&mut session);
    assert!(session.subscribed.is_empty());
    let previous = server.new_gameplay_feedback_origin(&verified);
    assert!(server.gameplay_feedback_session_matches(&session, previous.as_ref()));
    server.set_gameplay_feedback_session_player(&mut session, "other-owner".into());
    assert!(session.gameplay_feedback_owner.is_none());
    assert!(!server.gameplay_feedback_session_matches(&session, previous.as_ref()));
}

#[test]
fn pending_recipients_prune_retries_and_disconnects_without_replacing_original_fence() {
    let (mut server, verified) = server_and_subject();
    let key = correlation("bounded");
    let mut session = RuntimeLiveSession::new();
    let original = server.new_gameplay_feedback_origin(&verified).unwrap();
    let order = original.order;
    let original = server.begin_gameplay_feedback_request(&mut session, Some(original));
    server.pending_gameplay_feedback_origin(&key, original);
    for _ in 0..128 {
        let origin = server.new_gameplay_feedback_origin(&verified);
        let origin = server.begin_gameplay_feedback_request(&mut session, origin);
        let origin = server.reuse_pending_gameplay_feedback_origin(&key, origin);
        server.pending_gameplay_feedback_origin(&key, origin);
    }
    let record = server.pending_gameplay_feedback.values().next().unwrap();
    assert_eq!(record.original.order, order);
    assert_eq!(record.recipients.len(), 1);
    drop(session);
    let mut sessions = Vec::new();
    for _ in 0..=MAX_PENDING_FEEDBACK_RECIPIENTS {
        let mut session = RuntimeLiveSession::new();
        let origin = server.new_gameplay_feedback_origin(&verified);
        let origin = server.begin_gameplay_feedback_request(&mut session, origin);
        let origin = server.reuse_pending_gameplay_feedback_origin(&key, origin);
        server.pending_gameplay_feedback_origin(&key, origin);
        sessions.push(session);
    }
    let record = server.pending_gameplay_feedback.values().next().unwrap();
    assert_eq!(record.original.order, order);
    assert_eq!(record.recipients.len(), MAX_PENDING_FEEDBACK_RECIPIENTS);
    let payload = crate::world_service::WorldServicePayloadV1::GameplayJson(vec![]);
    server.remember_pending_world_service_gameplay(key.clone(), payload.clone());
    server.remember_pending_world_service_gameplay(key.clone(), payload);
    assert_eq!(server.pending_world_service_gameplay.len(), 1);
    server.complete_pending_gameplay_feedback(&key, feedback("committed"));
    assert_eq!(
        session_feedback_stage(sessions.last().unwrap()).as_deref(),
        Some("committed")
    );
    assert!(server.pending_gameplay_feedback.is_empty());
}

#[test]
fn evicted_player_feedback_is_not_recreated_by_an_old_terminal_result() {
    let (mut server, verified) = server_and_subject();
    let original = server.new_gameplay_feedback_origin(&verified).unwrap();
    server.set_scoped_gameplay_feedback(original.clone(), feedback("pending"));
    server.active_gameplay_feedback_authorized = true;
    server.pending_gameplay_feedback_origin(&correlation("evicted"), Some(original));
    server.active_gameplay_feedback_authorized = false;
    for index in 0..MAX_SCOPED_GAMEPLAY_FEEDBACK_PLAYERS {
        let player = format!("replacement-{index}");
        let verified = register_verified_player(&mut server, player);
        let origin = server.new_gameplay_feedback_origin(&verified).unwrap();
        server.set_scoped_gameplay_feedback(origin, feedback("newer"));
    }
    assert!(server.scoped_feedback_for_player(Some("owner")).is_none());
    server
        .session_policy
        .revoke_session("replacement-0", Some("key-a"))
        .unwrap();
    server.prune_scoped_gameplay_feedback();
    server.complete_pending_gameplay_feedback(&correlation("evicted"), feedback("committed"));
    assert!(server.scoped_feedback_for_player(Some("owner")).is_none());
}
