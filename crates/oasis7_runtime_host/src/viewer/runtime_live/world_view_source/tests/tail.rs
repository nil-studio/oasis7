use super::*;

#[test]
fn displaced_snapshot_ack_is_public_and_bound_to_the_old_published_cut() {
    let mut server = fixture_owned(41, 1, false, true);
    let owner_key = owner_test_key();
    let [register, _, rotate, _] = lifecycle_commands(&owner_key, &hex::encode([6; 32]));
    server.handle_authoritative_recovery(register).unwrap();
    assert_eq!(
        server
            .canonical_session_agent("owner", &owner_key)
            .as_deref(),
        Some("a")
    );

    replace_session_view_from_provider_read(&mut server, "newer-owner-revoked");
    assert!(server.published_verified_service_view().is_none());
    assert_eq!(
        server
            .handle_authoritative_recovery(rotate)
            .unwrap_err()
            .code,
        "canonical_owner_not_ready"
    );
    assert_eq!(
        server.session_policy.active_session_public_key("owner"),
        Some(owner_key.as_str())
    );

    server
        .llm_sidecar
        .agent_player_bindings
        .insert("a".into(), "unpublished-owner".into());
    server
        .llm_sidecar
        .agent_public_key_bindings
        .insert("a".into(), hex::encode([6; 32]));
    server
        .llm_sidecar
        .player_auth_last_nonce
        .insert("unpublished-owner".into(), 99);
    let mut session = RuntimeLiveSession::new();
    session.current_player_id = Some("owner".into());
    session.subscribed.insert(ViewerStream::Snapshot);
    let mut wire = Vec::new();
    server
        .handle_request_with_chain_prime(
            ViewerRequest::RequestSnapshot,
            &mut session,
            &mut wire,
            Some(Ok(())),
        )
        .unwrap();
    let replies: Vec<ViewerResponse> = serde_json::Deserializer::from_slice(&wire)
        .into_iter()
        .map(Result::unwrap)
        .collect();
    let [
        ViewerResponse::Snapshot { snapshot },
        ViewerResponse::AuthoritativeRecoveryAck { ack },
    ] = replies.as_slice()
    else {
        panic!("expected an ordered Snapshot and published recovery Ack");
    };
    assert_eq!(ack.status, AuthoritativeRecoveryStatus::CatchUpReady);
    assert_eq!(ack.snapshot_height, 41);
    assert_eq!(ack.snapshot_hash, "root");
    assert_eq!(ack.log_cursor, 1);
    assert_eq!(ack.acknowledged_at_tick, snapshot.time);
    let public = snapshot.player_gameplay.as_ref().unwrap();
    assert!(public.agent_claim.is_none() && public.canonical_agent_chat.is_none());
    assert!(snapshot.model.agent_player_bindings.is_empty());
    assert!(snapshot.model.agent_player_public_key_bindings.is_empty());
    assert!(snapshot.model.player_auth_last_nonce.is_empty());
    assert_eq!(
        server.llm_sidecar.player_auth_last_nonce["unpublished-owner"],
        99
    );
    let mut spatial_session = RuntimeLiveSession::new();
    spatial_session.chain_runtime_authoritatively_primed = true;
    let mut spatial_wire = Vec::new();
    server
        .handle_request_with_chain_prime(
            ViewerRequest::RequestWorldView {
                query: serde_json::json!({"request_generation":"signed-cut","page_size":10}),
            },
            &mut spatial_session,
            &mut spatial_wire,
            None,
        )
        .unwrap();
    let ViewerResponse::WorldView { view } = serde_json::from_slice(&spatial_wire).unwrap() else {
        panic!("expected a spatial projection");
    };
    assert_eq!(
        view["source_binding"]["version"]["commit"]["position"],
        "41"
    );
    assert_eq!(view["entities"][0]["entity_id"], "a");
    assert!(spatial_session.last_world_service_snapshot.is_none());
    assert!(!view.to_string().contains("unpublished-owner"));
    let (version, cursor) = session.last_world_service_snapshot.unwrap();
    assert_eq!(version.commit.position, 41);
    assert_eq!(cursor.sequence, 1);

    let mut mirror = server.world.state().clone();
    mirror.reputation_scores.insert("a".into(), 100);
    server
        .world
        .replace_test_world(crate::world::new_with_state(mirror));
    let responses = initial_snapshot_responses(&mut server, ViewerStream::Snapshot);
    assert!(responses.iter().any(|reply| matches!(reply,
        ViewerResponse::AuthoritativeRecoveryError { error } if error.code == "source_unavailable"
    )));
    server
        .config
        .world_service
        .as_mut()
        .unwrap()
        .read_private_key_hex = hex::encode([8; 32]);
    assert!(server.displaced_snapshot_recovery_view().is_none());
}

#[test]
fn initial_recovery_cursor_uses_verified_root_position_sequence_and_tick() {
    let mut server = fixture_bound(41, 1, false);
    server.last_chain_committed_height = 41;
    let mut mirror = server.world.state().clone();
    mirror.time = 90;
    server
        .world
        .replace_test_world(crate::world::new_with_state(mirror));
    // An events-only connection requests a cursor without a snapshot body.
    // A divergent local compatibility mirror cannot define that cursor.
    let responses = initial_snapshot_responses(&mut server, ViewerStream::Events);
    let ack = responses
        .iter()
        .find_map(|response| match response {
            ViewerResponse::AuthoritativeRecoveryAck { ack } => Some(ack),
            _ => None,
        })
        .expect("verified initial recovery ack");
    assert_eq!(ack.status, AuthoritativeRecoveryStatus::CatchUpReady);
    assert_eq!(ack.snapshot_hash, "root");
    assert_eq!(ack.snapshot_height, 41);
    assert_eq!(ack.log_cursor, 1);
    assert_eq!(ack.acknowledged_at_tick, 0);
    assert!(ack.stable_batch_id.is_none());
}

#[test]
fn initial_recovery_refuses_unverified_or_mismatched_snapshot_source() {
    for mode in [
        "no-view",
        "reader",
        "stale-height",
        "unpublished-branch",
        "unpublished-root",
        "unpublished-continuation",
        "diverged-snapshot",
        "diverged-non-spatial",
        "controlled",
    ] {
        let mut server = fixture_bound(41, 1, mode == "controlled");
        server.last_chain_committed_height = 41;
        match mode {
            "no-view" => server.verified_world_view = None,
            "reader" => {
                server
                    .config
                    .world_service
                    .as_mut()
                    .unwrap()
                    .read_private_key_hex = hex::encode([8; 32]);
            }
            "stale-height" => server.last_chain_committed_height = 40,
            "unpublished-branch" | "unpublished-root" | "unpublished-continuation" => {
                replace_session_view_from_provider_read(&mut server, mode);
            }
            "diverged-snapshot" => {
                let mut mirror = server.world.state().clone();
                mirror.agents.get_mut("a").unwrap().state.pos.x_cm += 1;
                server
                    .world
                    .replace_test_world(crate::world::new_with_state(mirror));
            }
            "diverged-non-spatial" => {
                let mut mirror = server.world.state().clone();
                mirror.reputation_scores.insert("a".into(), 20);
                assert_eq!(
                    spatial_state_digest(&mirror),
                    spatial_state_digest(server.world.state())
                );
                server
                    .world
                    .replace_test_world(crate::world::new_with_state(mirror));
            }
            _ => {}
        }
        let responses = initial_snapshot_responses(&mut server, ViewerStream::Snapshot);
        assert!(
            responses.iter().any(|response| matches!(
                response, ViewerResponse::AuthoritativeRecoveryError { error }
                    if error.code == "source_unavailable"
            )),
            "{mode}"
        );
        assert!(
            responses.iter().all(|response| !matches!(
                response,
                ViewerResponse::AuthoritativeRecoveryAck { .. }
            )),
            "{mode}"
        );
    }
}

#[test]
fn initial_recovery_keeps_matching_service_snapshot_and_offline_cursor() {
    let mut remote = fixture_bound(41, 1, false);
    remote.last_chain_committed_height = 41;
    let mut offline =
        crate::viewer::runtime_live::tests::tests_support::lock_shared_script_minimal_server();
    let offline_cursor = offline.offline_recovery_cursor().unwrap();
    for (server, expected_root, expected_height, expected_cursor) in [
        (&mut remote, "root", 41, 1),
        (
            &mut *offline,
            offline_cursor.snapshot_hash.as_str(),
            offline_cursor.snapshot_height,
            offline_cursor.log_cursor,
        ),
    ] {
        let responses = initial_snapshot_responses(server, ViewerStream::Snapshot);
        let [
            ViewerResponse::Snapshot { snapshot },
            ViewerResponse::AuthoritativeRecoveryAck { ack },
        ] = responses.as_slice()
        else {
            panic!("expected snapshot followed by recovery ack")
        };
        assert_eq!(ack.acknowledged_at_tick, snapshot.time);
        assert_eq!(ack.snapshot_hash, expected_root);
        assert_eq!(ack.snapshot_height, expected_height);
        assert_eq!(ack.log_cursor, expected_cursor);
        if let Some(view) = &server.verified_world_view {
            assert!(snapshot.runtime_snapshot.as_ref().unwrap().state == view.projection().state);
        }
    }
}

#[test]
fn verified_source_binds_current_to_actual_snapshot_without_private_reader_identity() {
    let mut server = fixture();
    let source = server.world_view_source_authority("alice");
    assert!(source.current());
    assert_eq!(source.source_ref(), "verified_world_service_cut");
    let snapshot = server.compat_snapshot_for_session(&mut RuntimeLiveSession::new());
    assert!(source.validate_snapshot(&snapshot));
    let mut tampered = snapshot.clone();
    tampered.model.agents.get_mut("a").unwrap().pos.x_cm += 1;
    assert!(!source.validate_snapshot(&tampered));
    let mut missing = snapshot.clone();
    missing.runtime_snapshot = None;
    assert!(!source.validate_snapshot(&missing));
    assert_eq!(
        source.binding().unwrap()["version"]["commit"]["position"],
        "1"
    );
    let wire = source.binding().unwrap().to_string();
    assert!(!wire.contains("local-read-authority"));
    assert!(!wire.contains(&hex::encode([7; 32])));
}
#[test]
fn stale_local_projection_or_reader_config_cannot_promote_remote_freshness() {
    let mut server = fixture();
    let mut changed = server.world.state().clone();
    changed.agents.get_mut("a").unwrap().state.pos.x_cm += 1;
    server
        .world
        .replace_test_world(crate::world::new_with_state(changed));
    assert!(!server.world_view_source_authority("alice").current());
    let mut server = fixture();
    server
        .config
        .world_service
        .as_mut()
        .unwrap()
        .read_private_key_hex = hex::encode([8; 32]);
    assert!(!server.world_view_source_authority("alice").current());
    let first = fixture().world_view_source_authority("alice");
    let config = server.config.world_service.as_ref().unwrap();
    let view = server.verified_world_view.as_ref().unwrap();
    let response = ReadWorldViewResponse {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        formal_profile: None,
        formal_proof: None,
        execution_evidence_scope: view.execution_evidence_scope().map(str::to_owned),
        version: view.version().clone(),
        logical_tick: view.logical_tick(),
        continuation: view.continuation().clone(),
        view: view.projection().clone(),
    };
    let request = ReadWorldViewRequest {
        observation_nonce: None,
        formal_anchor: None,
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        world: config.expected_world.clone(),
        scope_id: config.scope_id.clone(),
        min_commit: None,
        fixed_commit: None,
        deadline_unix_ms: None,
    };
    let verified_view =
        authenticated_fixture_view(response, &request, config, ReadEvidencePolicy::Ordinary);
    let reread = super::super::super::chain_link::PreparedChainLinkedRuntimeUpdate {
        repeated_read: false,
        verified_view,
        service_events: Vec::new(),
        intent_results: Vec::new(),
        participant_admission_active: None,
    };
    let batch = server.next_authoritative_batch_id;
    let dispatch = server
        .apply_chain_linked_runtime_update(reread, &mut RuntimeLiveSession::new())
        .unwrap();
    assert!(!dispatch.advanced && dispatch.responses.is_empty());
    assert_eq!(server.next_authoritative_batch_id, batch);
    let wire = server.compat_snapshot_for_session(&mut RuntimeLiveSession::new());
    assert!(
        server
            .initial_snapshot_recovery(Some(&wire))
            .unwrap()
            .is_some()
    );
    let rebound = server.world_view_source_authority("alice");
    assert!(rebound.current());
    assert_ne!(
        first.scope_key(),
        rebound.scope_key(),
        "new reader identity must not reuse old cache"
    );
    assert_eq!(
        first.binding(),
        rebound.binding(),
        "private reader binding stays out of wire data"
    );
    let mut server = fixture();
    server.config.world_service.as_mut().unwrap().scope_id = "agent:a".into();
    assert!(!server.world_view_source_authority("alice").current());
    let mut server = fixture();
    server.config.world_id = "other-world".into();
    assert!(!server.world_view_source_authority("alice").current());
}
#[test]
fn audience_and_viewer_epoch_fence_frozen_scope_without_using_commit_position() {
    let mut server = fixture();
    let first = server.world_view_source_authority("alice");
    assert_ne!(
        first.scope_key(),
        server.world_view_source_authority("bob").scope_key()
    );
    server.reorg_epoch += 1;
    assert_ne!(
        first.scope_key(),
        server.world_view_source_authority("alice").scope_key()
    );
}
#[test]
fn commit_advancement_can_finish_frozen_pages_but_permission_change_cannot() {
    let first = fixture_bound(1, 1, false).world_view_source_authority("alice");
    let next = fixture_bound(2, 1, false).world_view_source_authority("alice");
    assert!(next.current());
    assert_eq!(first.scope_key(), next.scope_key());
    assert_ne!(first.binding(), next.binding());
    let changed = fixture_bound(2, 2, false).world_view_source_authority("alice");
    assert_ne!(first.scope_key(), changed.scope_key());
    assert!(
        !fixture_bound(1, 1, true)
            .world_view_source_authority("alice")
            .current()
    );
}
#[test]
fn display_proof_ignores_private_intent_but_covers_spatial_dependencies() {
    let server = fixture();
    let mut state = server.world.state().clone();
    let digest = spatial_state_digest(&state);
    // Private cognition journals/owner intent are not source authority for geometry.
    let intent=serde_json::from_value(serde_json::json!({"schema_version":2,"agent_id":"a","intent_id":"private","kind":"goal","summary":"PRIVATE_COGNITION","status":"active","source":"owner","logical_time":0,"event_seq":0,"updated_at":0})).unwrap();
    state.agents.get_mut("a").unwrap().intent = Some(intent);
    assert_eq!(digest, spatial_state_digest(&state));
    state.agent_intent_ledger.insert(
        "a".into(),
        state.agents.get("a").unwrap().intent.clone().unwrap(),
    );
    let private_ledger = (0..10_000)
        .map(|i| (format!("PRIVATE_UNRELATED_LEDGER_{i}"), i as i64))
        .collect();
    state.material_ledgers.insert(
        crate::runtime::MaterialLedgerId::Agent("private".into()),
        private_ledger,
    );
    assert_eq!(
        digest,
        spatial_state_digest(&state),
        "unrelated ledgers and private cognition cannot change spatial identity"
    );
    state.module_visual_entities.insert(
        "facility".into(),
        oasis7_agent_api::world_entity::ModuleVisualEntity::default(),
    );
    assert_ne!(digest, spatial_state_digest(&state));
    let mut state = server.world.state().clone();
    state.logistics_routes.insert(
        "route".into(),
        crate::runtime::LogisticsRouteV1 {
            route_id: "route".into(),
            from_ledger: crate::runtime::MaterialLedgerId::World,
            to_ledger: crate::runtime::MaterialLedgerId::Agent("a".into()),
            kind: "freight".into(),
            distance_km: 1,
            priority: Default::default(),
            owner_agent_id: "a".into(),
            available: true,
            capacity_units: 1,
            reserved_capacity_units: 0,
            tariff_electricity_per_unit: 0,
        },
    );
    assert_ne!(digest, spatial_state_digest(&state));
    let mut state = server.world.state().clone();
    state
        .location_anchors
        .insert("site".into(), crate::runtime::LocationAnchorV1::default());
    assert_ne!(digest, spatial_state_digest(&state));
    let mut state = server.world.state().clone();
    state.factory_site_authorities.insert(
        "site".into(),
        crate::runtime::FactorySiteAuthorityV1::default(),
    );
    assert_ne!(digest, spatial_state_digest(&state));
}
#[test]
fn absent_or_unbound_world_service_view_is_unknown() {
    let mut server = fixture();
    server.verified_world_view = None;
    assert!(!server.world_view_source_authority("alice").current());
    let mut server = fixture();
    server.config.world_id.push_str("-mismatch");
    assert!(!server.world_view_source_authority("alice").current());
}
