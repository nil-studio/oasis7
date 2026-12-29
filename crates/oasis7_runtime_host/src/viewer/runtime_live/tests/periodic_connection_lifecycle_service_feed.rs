use super::*;

#[test]
fn repeated_snapshot_reuses_only_an_unchanged_published_service_batch() {
    let fixture = LiveFixture::new(false);
    let prime = || {
        ViewerRuntimeLiveServer::prime_chain_linked_runtime_for_snapshot_minimized_lock(
            &fixture.shared,
            "request_snapshot",
            &RuntimeLiveSession::new(),
        )
        .unwrap()
    };
    let (height, batches, tick) = {
        let server = fixture.shared.lock().unwrap();
        assert!(
            server
                .can_reuse_published_snapshot(&RuntimeLiveSession::new())
                .unwrap()
        );
        (
            server.last_chain_committed_height,
            server.authoritative_batches.len(),
            server.world.state().time,
        )
    };
    assert!(!prime());
    {
        let mut server = fixture.shared.lock().unwrap();
        assert_eq!(server.authoritative_batches.len(), batches);
        assert!(
            server
                .can_reuse_published_snapshot(&RuntimeLiveSession::new())
                .unwrap()
        );
        // Same height and tick, different snapshot. Rehydrate the authenticated
        // version rather than accepting the locally modified state.
        let mut state = server.world.state().clone();
        state.reputation_scores.insert("mirror-only".into(), 100);
        state.agents.insert(
            "mirror-only".into(),
            crate::runtime::AgentCell::new(
                crate::models::AgentState::new("mirror-only", crate::GeoPos::new(1, 2, 3)),
                tick,
            ),
        );
        server
            .llm_sidecar
            .bind_agent_player("mirror-only", "local-test-player-stale", None, false)
            .unwrap();
        server
            .llm_sidecar
            .bind_agent_player("real", "regular-player", None, false)
            .unwrap();
        server
            .world
            .replace_test_world(crate::world::new_with_state(state));
        assert_eq!(server.world.state().time, tick);
        assert!(
            !server
                .can_reuse_published_snapshot(&RuntimeLiveSession::new())
                .unwrap()
        );
    }
    let mut player = RuntimeLiveSession::new();
    player
        .negotiated_protocol
        .capabilities
        .push("player_snapshot_v1".into());
    assert!(
        !ViewerRuntimeLiveServer::prime_chain_linked_runtime_for_snapshot_minimized_lock(
            &fixture.shared,
            "request_snapshot",
            &player,
        )
        .unwrap()
    );
    assert!(
        fixture
            .shared
            .lock()
            .unwrap()
            .world
            .state()
            .reputation_scores
            .contains_key("mirror-only")
    );
    {
        // On player_snapshot_v1 the compatibility archive was not repaired.
        // Its extra agent must not keep a stale local-test identity alive.
        let server = fixture.shared.lock().unwrap();
        assert_eq!(
            server
                .llm_sidecar
                .bound_agent_for_player("local-test-player-stale"),
            None
        );
        assert_eq!(
            server.llm_sidecar.bound_agent_for_player("regular-player"),
            Some("real")
        );
    }
    assert!(prime());
    let server = fixture.shared.lock().unwrap();
    assert_eq!(server.last_chain_committed_height, height);
    assert!(
        !server
            .world
            .state()
            .reputation_scores
            .contains_key("mirror-only")
    );
    assert_eq!(server.authoritative_batches.len(), batches + 1);
    assert!(
        server
            .can_reuse_published_snapshot(&RuntimeLiveSession::new())
            .unwrap()
    );
}

#[test]
fn ordinary_refresh_defers_only_repeats_and_rechecks_the_installed_world() {
    let fixture = LiveFixture::new(false);
    let mut server = fixture.shared.lock().unwrap();
    let fetch = |server: &ViewerRuntimeLiveServer| {
        prepare_world_service_update(
            server.config.world_service.clone().unwrap(),
            server.verified_world_view.clone(),
            Vec::new(),
            server.world_service_query_state.clone(),
        )
        .unwrap()
    };
    let mut session = RuntimeLiveSession::new();
    let changed = fetch(&server);
    assert!(!changed.repeated_read);
    assert!(
        server
            .apply_chain_linked_runtime_update(changed, &mut session)
            .unwrap()
            .advanced
    );
    let batch = server.next_authoritative_batch_id;
    for _ in 0..2 {
        let repeat = fetch(&server);
        assert!(repeat.repeated_read);
        assert!(server.can_reuse_service_refresh(&repeat).unwrap());
        let dispatch = server
            .apply_chain_linked_runtime_update(repeat, &mut session)
            .unwrap();
        assert!(!dispatch.advanced && dispatch.responses.is_empty());
        assert_eq!(server.next_authoritative_batch_id, batch);
    }
    let stale = fetch(&server);
    let mut state = server.world.state().clone();
    state.reputation_scores.insert("local-drift".into(), 100);
    server
        .world
        .replace_test_world(crate::world::new_with_state(state));
    assert!(!server.can_reuse_service_refresh(&stale).unwrap());
    assert!(
        server
            .apply_chain_linked_runtime_update(stale, &mut session)
            .unwrap()
            .advanced
    );
    assert!(
        !server
            .world
            .state()
            .reputation_scores
            .contains_key("local-drift")
    );
    let repeat = fetch(&server);
    assert!(server.can_reuse_service_refresh(&repeat).unwrap());
    let same = server.verified_world_view.as_ref().unwrap().clone();
    server.replace_working_service_view(same);
    assert!(!server.can_reuse_service_refresh(&repeat).unwrap());
}

#[test]
fn published_snapshot_cannot_skip_pending_gameplay_lookup() {
    let fixture = LiveFixture::new(false);
    let mut server = fixture.shared.lock().unwrap();
    let (public, private) = test_signer(5);
    let request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_FIRST_AGENT.into(),
            target_agent_id: crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID.into(),
            actor_agent_id: None,
            player_id: "player-service".into(),
            public_key: None,
            auth: None,
        },
        19,
        &public,
        &private,
    );
    let payload = crate::world_service::WorldServicePayloadV1::GameplayJson(
        serde_json::to_vec(&request).unwrap(),
    );
    let world = server
        .config
        .world_service
        .as_ref()
        .unwrap()
        .expected_world
        .clone();
    let correlation = crate::world_service::derive_correlation(world, &payload).unwrap();
    let view = server.verified_world_view.as_ref().unwrap();
    let refresh = PreparedChainLinkedRuntimeUpdate::service_read(
        server
            .config
            .world_service
            .as_ref()
            .unwrap()
            .read_authority()
            .ok(),
        Some(view),
        view.clone(),
        Vec::new(),
        Vec::new(),
    );
    assert!(server.can_reuse_service_refresh(&refresh).unwrap());
    assert!(
        server
            .can_reuse_published_snapshot(&RuntimeLiveSession::new())
            .unwrap()
    );
    server
        .pending_world_service_gameplay
        .push((correlation, payload));
    assert!(!server.can_reuse_service_refresh(&refresh).unwrap());
    assert!(
        !server
            .can_reuse_published_snapshot(&RuntimeLiveSession::new())
            .unwrap()
    );
    assert_eq!(server.pending_world_service_gameplay.len(), 1);
}

#[test]
fn snapshot_reuse_rejects_rotated_reader_and_even_same_cursor_provider_replacement() {
    let fixture = LiveFixture::new(false);
    let mut server = fixture.shared.lock().unwrap();
    let old = server
        .config
        .world_service
        .as_ref()
        .unwrap()
        .read_private_key_hex
        .clone();
    server
        .config
        .world_service
        .as_mut()
        .unwrap()
        .read_private_key_hex = test_signer(8).1;
    assert!(
        !server
            .can_reuse_published_snapshot(&RuntimeLiveSession::new())
            .unwrap()
    );
    server
        .config
        .world_service
        .as_mut()
        .unwrap()
        .read_private_key_hex = old;
    assert!(
        server
            .can_reuse_published_snapshot(&RuntimeLiveSession::new())
            .unwrap()
    );
    let same = server.verified_world_view.as_ref().unwrap().clone();
    server.replace_working_service_view(same);
    assert!(server.published_verified_service_view().is_some());
    assert!(
        !server
            .can_reuse_published_snapshot(&RuntimeLiveSession::new())
            .unwrap()
    );
}

#[test]
fn periodic_snapshot_reaches_every_primed_session_after_another_connection_advances() {
    let fixture = LiveFixture::new(false);
    let mut first = RuntimeLiveSession::new();
    let mut second = RuntimeLiveSession::new();
    for session in [&mut first, &mut second] {
        session.chain_runtime_authoritatively_primed = true;
        session.initial_snapshot_sent = true;
        session.subscribed.insert(ViewerStream::Snapshot);
        fixture
            .shared
            .lock()
            .unwrap()
            .compat_snapshot_for_session(session);
    }
    let expected_time = {
        let mut server = fixture.shared.lock().unwrap();
        server
            .world
            .test_world_mut()
            .step()
            .expect("advance the independently observed world");
        let identity = server
            .verified_world_view
            .as_ref()
            .unwrap()
            .version()
            .commit
            .world
            .test_world()
            .clone();
        let mut projection =
            oasis7_world_service::projection::from_world(server.world.test_world(), None).unwrap();
        projection.runtime_binding = None;
        let time = server.world.state().time;
        let view = super::super::super::world_view_source::tests::authenticated_fixture_view(
            fixture_view_response(projection, fixture_commit(&identity, 3), time),
            &fixture_view_request(identity),
            server.config.world_service.as_ref().unwrap(),
            crate::world_service::verified_view::ReadEvidencePolicy::Ordinary,
        );
        server.last_chain_committed_height = 3;
        server.install_test_recovery_view(view);
        time
    };
    // The shared verified view already advanced through another connection.
    // Each subscriber must catch up without issuing or winning another read.
    for session in [&mut first, &mut second] {
        let mut poll = SessionPoll::default();
        poll.defer(Duration::from_secs(30));
        let mut output = Vec::new();
        poll.poll(&fixture.shared, session, &mut output).unwrap();
        let snapshots: Vec<_> = serde_json::Deserializer::from_slice(&output)
            .into_iter::<ViewerResponse>()
            .filter_map(|response| match response.unwrap() {
                ViewerResponse::Snapshot { snapshot } => Some(snapshot.time),
                _ => None,
            })
            .collect();
        assert_eq!(
            snapshots,
            vec![expected_time],
            "each session receives the verified advance"
        );
        output.clear();
        poll.poll(&fixture.shared, session, &mut output).unwrap();
        assert!(
            output.is_empty(),
            "unchanged cache must not flood snapshots"
        );
    }
    let mut changed_source = RuntimeLiveSession::new();
    changed_source.chain_runtime_authoritatively_primed = true;
    changed_source.initial_snapshot_sent = true;
    changed_source.subscribed.insert(ViewerStream::Snapshot);
    {
        let mut server = fixture.shared.lock().unwrap();
        server.compat_snapshot_for_session(&mut changed_source);
        server
            .config
            .world_service
            .as_mut()
            .unwrap()
            .scope_id
            .push_str("-changed");
    }
    // Even an outdated cursor cannot turn the old session's prime into
    // permission to reuse a view under a different configured reader.
    changed_source.last_world_service_snapshot = None;
    let mut poll = SessionPoll::default();
    poll.defer(Duration::from_secs(30));
    let mut output = Vec::new();
    poll.poll(&fixture.shared, &mut changed_source, &mut output)
        .unwrap();
    assert!(
        output.is_empty(),
        "changed read source requires a fresh session snapshot"
    );
    fixture
        .shared
        .lock()
        .unwrap()
        .config
        .world_service
        .as_mut()
        .unwrap()
        .scope_id = "public".into();
    for (primed, subscribed, initial) in [
        (false, true, true),
        (true, false, true),
        (true, true, false),
    ] {
        let mut session = RuntimeLiveSession::new();
        fixture
            .shared
            .lock()
            .unwrap()
            .compat_snapshot_for_session(&mut session);
        session.last_world_service_snapshot = None;
        session.chain_runtime_authoritatively_primed = primed;
        session.initial_snapshot_sent = initial;
        if subscribed {
            session.subscribed.insert(ViewerStream::Snapshot);
        }
        let mut poll = SessionPoll::default();
        poll.defer(Duration::from_secs(30));
        let mut output = Vec::new();
        poll.poll(&fixture.shared, &mut session, &mut output)
            .unwrap();
        assert!(
            output.is_empty(),
            "catchup cannot substitute initial authorization or subscription"
        );
    }
}

fn install_feed_fixture_view(
    server: &mut ViewerRuntimeLiveServer,
    session: &mut RuntimeLiveSession,
    output: &mut Vec<u8>,
) {
    let prepared = prepare_world_service_update(
        server
            .config
            .world_service
            .clone()
            .expect("fixture World Service"),
        server.verified_world_view.clone(),
        server.pending_world_service_gameplay.clone(),
        server.world_service_query_state.clone(),
    )
    .expect("prepare verified fixture view");
    let dispatch = server
        .apply_chain_linked_runtime_update(prepared, session)
        .expect("install verified fixture view");
    for response in dispatch.responses {
        send_response(output, &response).expect("encode fixture response");
    }
}

#[test]
fn world_service_prepare_install_request_feed_uses_verified_public_history() {
    let event = crate::runtime::WorldEvent {
        id: 41,
        time: 1,
        caused_by: None,
        body: crate::runtime::WorldEventBody::Domain(
            crate::runtime::DomainEvent::AgentRegistered {
                registration_contract_version: 0,
                agent_id: "public-agent".into(),
                pos: crate::GeoPos::new(1, 2, 3),
            },
        ),
    };
    let fixture = LiveFixture::with_events(false, Some(vec![event]));
    let mut server = fixture.shared.lock().unwrap();
    server.config.world_id = PRIVATE_WORLD_SENTINEL.into();
    let mut session = RuntimeLiveSession::new();
    let mut output = Vec::new();
    install_feed_fixture_view(&mut server, &mut session, &mut output);
    assert!(
        server.world.test_world().journal().events.is_empty(),
        "mapping journal stays disposable"
    );
    output.clear();
    server
        .handle_request(
            ViewerRequest::RequestWorldFeed {
                cursor: None,
                limit: 50,
            },
            &mut session,
            &mut output,
        )
        .unwrap();
    let response: ViewerResponse = serde_json::from_slice(&output).unwrap();
    let ViewerResponse::WorldFeed { feed } = response else {
        panic!("expected feed")
    };
    assert_eq!(feed.status, crate::viewer::WorldFeedStatus::Ready);
    assert_eq!(feed.events.len(), 1);
    assert_eq!(feed.events[0].event_seq, 41);
    server.verified_world_view = None;
    assert_eq!(
        server.public_world_feed(None, 50).status,
        crate::viewer::WorldFeedStatus::Unavailable
    );
}

#[test]
fn installed_public_feed_and_live_events_hide_canary_for_anonymous_and_cross_owner() {
    let event = crate::runtime::WorldEvent {
        id: 41,
        time: 1,
        caused_by: None,
        body: crate::runtime::WorldEventBody::ModuleEmitted(oasis7_wasm_abi::ModuleEmitEvent {
            module_id: "fixture.private".into(),
            trace_id: "fixture".into(),
            kind: "unclassified".into(),
            payload: serde_json::json!({"canary":"synthetic-private-canary"}),
        }),
    };
    for player in [None, Some("other-owner")] {
        let fixture = LiveFixture::with_events(false, Some(vec![event.clone()]));
        let mut server = fixture.shared.lock().unwrap();
        server.config.world_id = PRIVATE_WORLD_SENTINEL.into();
        let mut session = RuntimeLiveSession::new();
        session.current_player_id = player.map(str::to_owned);
        session.subscribed.insert(ViewerStream::Events);
        let mut output = Vec::new();
        install_feed_fixture_view(&mut server, &mut session, &mut output);
        assert!(
            !String::from_utf8(output.clone())
                .unwrap()
                .contains("synthetic-private-canary")
        );
        output.clear();
        server
            .handle_request(
                ViewerRequest::RequestWorldFeed {
                    cursor: None,
                    limit: 50,
                },
                &mut session,
                &mut output,
            )
            .unwrap();
        let ViewerResponse::WorldFeed { feed } = serde_json::from_slice(&output).unwrap() else {
            panic!("expected feed")
        };
        assert!(feed.events.is_empty());
        assert_eq!(feed.status, crate::viewer::WorldFeedStatus::Unavailable);
        assert!(
            !String::from_utf8(output)
                .unwrap()
                .contains("synthetic-private-canary")
        );
    }
}
