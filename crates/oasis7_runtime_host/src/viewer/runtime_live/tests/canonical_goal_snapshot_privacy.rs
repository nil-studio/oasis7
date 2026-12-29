use super::*;
use crate::runtime::{Action as RuntimeAction, WorldState};
use crate::world_service::*;
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

static OBSERVER_FIXTURE_SEQUENCE: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

fn observer_fixture() -> (PathBuf, RuntimeWorld, String, serde_json::Value) {
    let dir = std::env::temp_dir().join(format!(
        "oasis7-goal-observer-{}-{}-{}",
        std::process::id(),
        OBSERVER_FIXTURE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let private = hex::encode([91u8; 32]);
    let public = sign_read_request("fixture", (), &private)
        .unwrap()
        .subject_public_key;
    let mut world = crate::world::new_with_state(WorldState::default());
    world.submit_action(RuntimeAction::RegisterAgent {
        agent_id: "owner-agent".into(),
        pos: crate::GeoPos::new(0, 0, 0),
    });
    world.step().unwrap();
    world.submit_action(RuntimeAction::ClaimStarterOc {
        agent_id: "owner-agent".into(),
        player_id: "owner".into(),
        public_key: Some(public.clone()),
    });
    world.step().unwrap();
    world
        .install_capability_agent_identity("owner-agent", "owner", 1)
        .unwrap();
    world
        .bind_cognition_runtime("privacy-world", "main", 0, None, "pending", 0)
        .unwrap();
    let mut chat = crate::viewer::AgentChatRequest {
        agent_id: "owner-agent".into(),
        message: "PRIVATE_CANONICAL_OWNER_GOAL".into(),
        player_id: Some("owner".into()),
        public_key: Some(public.clone()),
        auth: None,
        intent_tick: Some(2),
        intent_seq: Some(1),
        world_id: Some("privacy-world".into()),
        reorg_epoch: Some(0),
        authority_scope: Some("player_agent_chat".into()),
        replaces_intent_id: None,
        canonical_authority: Some(oasis7_proto::viewer::CanonicalAgentChatAuthorityV1 {
            branch_id: "main".into(),
            agent_identity_generation: 1,
        }),
    };
    chat.auth =
        Some(crate::viewer::sign_agent_chat_auth_proof(&chat, 1, &public, &private).unwrap());
    let payload = WorldServicePayloadV1::AgentChat(chat.clone());
    let receipt = world.apply_authenticated_agent_chat(&chat).unwrap();
    let identity = WorldIdentity {
        world_id: "privacy-world".into(),
        genesis_digest: "fixture".into(),
    };
    let request = SubmitIntentRequest {
        contract_version: 1,
        correlation: derive_correlation(identity, &payload).unwrap(),
        deadline_unix_ms: None,
        signed_payload: payload,
    };
    world
        .record_world_service_result(CanonicalIntentResultV1 {
            request: request.clone(),
            action_id: 1,
            committed_height: 1,
            receipt,
            rejected: None,
        })
        .unwrap();
    let original = serde_json::to_value(request).unwrap();
    // Pre-commit input has a second direct exposure even without a result.
    world.submit_action(RuntimeAction::WorldServiceIntent {
        request: original.clone(),
    });
    world
        .save_to_dir_with_chain_resource_context(
            &dir,
            crate::runtime::ChainResourceDerivationContext {
                world_id: "privacy-world",
                chain_id: "fixture-chain",
                genesis_ref: None,
                created_at_height: 2,
                manifest_height: 2,
                commit_block_hash: None,
                tick: 2,
            },
            "fixture",
            "fixture",
        )
        .unwrap();
    let observer = RuntimeWorld::load_observer_with_control(
        &dir,
        crate::runtime::ObserverReadLimits::default(),
        crate::runtime::ObserverLoadControl::default(),
    )
    .unwrap();
    (dir, observer, public, original)
}
#[test]
fn canonical_goal_full_observer_public_snapshot_omits_raw_signed_input() {
    let (dir, observer, public, _) = observer_fixture();
    let original = serde_json::to_value(observer.snapshot()).unwrap();
    let original_journal = serde_json::to_value(observer.journal()).unwrap();
    assert!(
        original
            .to_string()
            .contains("PRIVATE_CANONICAL_OWNER_GOAL")
    );
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    server.world.replace_test_world(observer);
    let owner_before = projection::from_authenticated_world(
        server.world.test_world(),
        Some("owner-agent"),
        &public,
    )
    .unwrap()
    .canonical_agent_chat
    .clone()
    .unwrap();
    let snapshot = server.compat_snapshot(None);
    assert!(
        !serde_json::to_string(&snapshot)
            .unwrap()
            .contains("PRIVATE_CANONICAL_OWNER_GOAL")
    );
    assert!(
        snapshot
            .player_gameplay
            .unwrap()
            .canonical_agent_chat
            .is_none()
    );
    let mut session = RuntimeLiveSession::new();
    let (mut writer, peer) = test_writer_pair();
    server
        .handle_request(
            ViewerRequest::HelloV2 {
                version: VIEWER_PROTOCOL_VERSION,
                client: "public-goal-probe".into(),
                capabilities: Vec::new(),
            },
            &mut session,
            &mut writer,
        )
        .unwrap();
    server
        .handle_request(ViewerRequest::RequestSnapshot, &mut session, &mut writer)
        .unwrap();
    let responses = read_available_runtime_live_responses(&peer, Duration::from_millis(25));
    assert!(
        responses
            .iter()
            .any(|response| matches!(response, ViewerResponse::Snapshot { .. }))
    );
    assert!(
        !serde_json::to_string(&responses)
            .unwrap()
            .contains("PRIVATE_CANONICAL_OWNER_GOAL")
    );
    assert_eq!(
        serde_json::to_value(server.world.snapshot()).unwrap(),
        original
    );
    assert_eq!(
        serde_json::to_value(server.world.test_world().journal()).unwrap(),
        original_journal
    );
    let owner_after = projection::from_authenticated_world(
        server.world.test_world(),
        Some("owner-agent"),
        &public,
    )
    .unwrap()
    .canonical_agent_chat
    .clone()
    .unwrap();
    assert_eq!(owner_before, owner_after);
    assert_eq!(
        owner_after.goal.unwrap().message,
        "PRIVATE_CANONICAL_OWNER_GOAL"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn canonical_goal_outbound_filter_preserves_non_chat_and_filters_effect_inputs() {
    let (dir, observer, _, request) = observer_fixture();
    let mut snapshot = observer.snapshot();
    snapshot.pending_actions.clear();
    snapshot
        .capability_revocation_state
        .world_service_results
        .clear();
    let preserved = serde_json::to_value(&snapshot).unwrap();
    snapshot_privacy::omit_private_canonical_chat(&mut snapshot);
    assert_eq!(serde_json::to_value(&snapshot).unwrap(), preserved);
    let effect = crate::runtime::EffectIntent {
        birth_era: None,
        intent_id: "chat-effect".into(),
        kind: "world_service".into(),
        params: serde_json::json!({"input": request}),
        cap_ref: "fixture".into(),
        origin: crate::runtime::EffectOrigin::System,
    };
    let mut public_effect = effect.clone();
    public_effect.intent_id = "public-effect".into();
    public_effect.params = serde_json::json!({"kind":"cognition_proposal", "public":true});
    snapshot.pending_effects = vec![effect.clone(), public_effect.clone()];
    snapshot
        .inflight_effects
        .insert(effect.intent_id.clone(), effect);
    snapshot
        .inflight_effects
        .insert(public_effect.intent_id.clone(), public_effect.clone());
    snapshot_privacy::omit_private_canonical_chat(&mut snapshot);
    assert_eq!(snapshot.pending_effects, vec![public_effect.clone()]);
    assert_eq!(snapshot.inflight_effects.len(), 1);
    assert_eq!(
        snapshot.inflight_effects.get("public-effect"),
        Some(&public_effect)
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn canonical_goal_owner_browser_read_forwards_original_proof_and_isolates_sessions() {
    use crate::world_service::{authority, client::WorldServiceClientConfig};
    use oasis7_client_api::world_service::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };
    let (dir, world, public, _) = observer_fixture();
    let identity = WorldIdentity {
        world_id: "privacy-world".into(),
        genesis_digest: "fixture".into(),
    };
    let commit = CommitRef {
        world: identity.clone(),
        binding: ExecutionBinding {
            provider_world_id: "privacy-world".into(),
            branch_id: "main".into(),
            finality_ref: "fixture".into(),
            reorg_generation: 0,
            governing_manifest_ref: "fixture".into(),
            authority_generation: 1,
            permission_generation: 1,
        },
        position: 2,
        execution_block_hash: "fixture".into(),
        state_root_ref: "fixture".into(),
    };
    let request = ReadWorldViewRequest {
        observation_nonce: None,
        formal_anchor: None,
        contract_version: 1,
        world: identity.clone(),
        scope_id: "agent:owner-agent".into(),
        min_commit: Some(commit.clone()),
        fixed_commit: None,
        deadline_unix_ms: None,
    };
    let mut projection = projection::from_world(&world, None).unwrap();
    projection.runtime_binding = None;
    let response = ReadWorldViewResponse {
        formal_profile: None,
        formal_proof: None,
        execution_evidence_scope: None,
        contract_version: 1,
        version: ProjectionVersion {
            commit: commit.clone(),
            projection_revision: "fixture".into(),
            visibility_scope: "public".into(),
        },
        logical_tick: world.state().time,
        continuation: EventCursor {
            stream_id: "fixture".into(),
            scope_id: "public".into(),
            era: 0,
            sequence: 0,
            commit,
        },
        view: projection,
    };
    let mut private_response = response.clone();
    private_response.version.visibility_scope = request.scope_id.clone();
    private_response.continuation.scope_id = request.scope_id.clone();
    private_response.view =
        projection::from_authenticated_world(&world, Some("owner-agent"), &public).unwrap();
    private_response.view.runtime_binding = None;
    let expected_capability =
        private_response.view.world_rule_status.as_ref().unwrap()["gameplay_capability"].clone();
    let owner_response = private_response.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let expected =
        authority::sign_read_request(VIEW_PATH, request.clone(), &hex::encode([91; 32])).unwrap();
    let original = serde_json::to_value(&expected).unwrap();
    let expected_wire = original.clone();
    let worker = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut bytes = Vec::new();
        let (offset, length) = loop {
            let mut buffer = [0; 1024];
            let count = socket.read(&mut buffer).unwrap();
            assert!(count > 0);
            bytes.extend_from_slice(&buffer[..count]);
            if let Some(index) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&bytes[..index]).to_lowercase();
                let length: usize = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .unwrap()
                    .trim()
                    .parse()
                    .unwrap();
                if bytes.len() >= index + 4 + length {
                    break (index + 4, length);
                }
            }
        };
        let signed: SignedReadRequest<ReadWorldViewRequest> =
            serde_json::from_slice(&bytes[offset..offset + length]).unwrap();
        assert_eq!(serde_json::to_value(&signed).unwrap(), expected_wire);
        authority::verify_read_request(VIEW_PATH, &signed).unwrap();
        let signed_response = authority::sign_service_response(
            VIEW_PATH,
            authority::request_digest(VIEW_PATH, &signed).unwrap(),
            private_response,
            &hex::encode([9; 32]),
        )
        .unwrap();
        let body = serde_json::to_vec(&signed_response).unwrap();
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        socket.write_all(&body).unwrap();
    });
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    server.world.replace_test_world(world);
    server.config.world_id = identity.world_id.clone();
    server.config.world_service = Some(WorldServiceClientConfig {
        formal_read_trust: None,
        endpoint,
        trusted_service_public_key: authority::sign_read_request(
            "fixture",
            (),
            &hex::encode([9; 32]),
        )
        .unwrap()
        .subject_public_key,
        expected_world: identity,
        scope_id: "public".into(),
        read_private_key_hex: hex::encode([7; 32]),
        timeout: Duration::from_secs(3),
        max_response_bytes: 1024 * 1024,
    });
    let mut public_request = request.clone();
    public_request.scope_id = "public".into();
    let reader_config = server.config.world_service.as_ref().unwrap().clone();
    server.verified_world_view = Some(verified_fixture_assertion_bound(
        response.clone(),
        &public_request,
        &reader_config,
    ));
    assert!(
        server
            .verified_world_view
            .as_ref()
            .unwrap()
            .projection()
            .canonical_agent_owner
            .is_none()
    );
    server
        .session_policy
        .register_session("owner", &public)
        .unwrap();
    let unchanged = serde_json::to_value(server.world.snapshot()).unwrap();
    let mut owner = RuntimeLiveSession::new();
    owner.current_player_id = Some("owner".into());
    server
        .llm_sidecar
        .bind_agent_player("owner-agent", "owner", Some(&public), false)
        .unwrap();
    let pending = server
        .compat_snapshot_for_session(&mut owner)
        .player_gameplay
        .unwrap();
    assert_eq!(pending.blocker_kind.as_deref(), Some("llm_required"));
    assert!(pending.canonical_agent_chat.is_none());
    assert_eq!(pending.progress_percent, 0);
    assert!(
        !pending
            .available_actions
            .iter()
            .any(|action| action.action_id == "claim_first_agent")
    );
    let mut output = Vec::new();
    server
        .handle_owner_read_context("owner-agent".into(), &mut owner, &mut output)
        .unwrap();
    assert!(
        !String::from_utf8(output.clone())
            .unwrap()
            .contains("PRIVATE_CANONICAL_OWNER_GOAL")
    );
    let shared = Arc::new(std::sync::Mutex::new(server));
    let prepared = ViewerRuntimeLiveServer::prepare_shared_owner_read(
        &shared,
        &ViewerRequest::CanonicalAgentOwnerRead {
            request: original.clone(),
        },
        &owner,
    )
    .unwrap();
    let mut server = shared.lock().unwrap();
    server.prepared_owner_read = prepared.map(Box::new);
    server
        .handle_owner_read(original.clone(), &mut owner, &mut output)
        .unwrap();
    worker.join().unwrap();
    assert!(
        owner
            .owner_read_view
            .as_ref()
            .unwrap()
            .projection()
            .canonical_agent_chat
            .as_ref()
            .unwrap()
            .goal
            .is_some()
    );
    let own_snapshot = server.compat_snapshot_for_session(&mut owner);
    assert_eq!(
        own_snapshot
            .player_gameplay
            .as_ref()
            .unwrap()
            .gameplay_capability
            .as_ref(),
        Some(&expected_capability)
    );
    // A newer genuine owner read may not borrow an older shared snapshot's coordinates.
    let mut older = response.clone();
    older.version.commit.position -= 1;
    older.continuation.commit = older.version.commit.clone();
    let mut older_request = public_request.clone();
    older_request.min_commit = None;
    server.verified_world_view = Some(verified_fixture_assertion_bound(
        older,
        &older_request,
        &reader_config,
    ));
    assert_no_personal_capability(
        server
            .compat_snapshot_for_session(&mut owner)
            .player_gameplay
            .unwrap()
            .gameplay_capability
            .as_ref(),
    );
    assert!(
        owner.owner_read_view.is_some(),
        "owner authority remains valid but its newer query is not aligned"
    );
    server.verified_world_view = Some(verified_fixture_assertion_bound(
        response.clone(),
        &public_request,
        &reader_config,
    ));
    assert_eq!(
        server
            .compat_snapshot_for_session(&mut owner)
            .player_gameplay
            .unwrap()
            .gameplay_capability
            .as_ref(),
        Some(&expected_capability)
    );
    let current_owner_read = owner.owner_read_view.clone();
    let mut legacy_owner_response = owner_response;
    legacy_owner_response
        .view
        .world_rule_status
        .as_mut()
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("gameplay_capability");
    let legacy_owner_response =
        serde_json::from_slice(&serde_json::to_vec(&legacy_owner_response).unwrap()).unwrap();
    owner.owner_read_view = Some(verified_fixture_assertion_with_reader(
        legacy_owner_response,
        &request,
        &hex::encode([91; 32]),
    ));
    assert!(
        server
            .compat_snapshot_for_session(&mut owner)
            .player_gameplay
            .unwrap()
            .gameplay_capability
            .is_none()
    );
    owner.owner_read_view = current_owner_read;

    assert!(
        own_snapshot
            .player_gameplay
            .as_ref()
            .unwrap()
            .canonical_agent_chat
            .is_some(),
        "authenticated owner read must converge the requesting session snapshot"
    );
    assert!(
        !own_snapshot
            .player_gameplay
            .as_ref()
            .unwrap()
            .available_actions
            .iter()
            .any(|action| action.action_id == "claim_first_agent")
    );

    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("PRIVATE_CANONICAL_OWNER_GOAL")
    );
    assert!(
        server
            .verified_world_view
            .as_ref()
            .unwrap()
            .projection()
            .canonical_agent_chat
            .is_none()
    );
    assert_eq!(
        serde_json::to_value(server.world.snapshot()).unwrap(),
        unchanged
    );
    assert!(
        !serde_json::to_string(&server.compat_snapshot(None))
            .unwrap()
            .contains("PRIVATE_CANONICAL_OWNER_GOAL")
    );
    let mut foreign = RuntimeLiveSession::new();
    foreign.current_player_id = Some("foreign".into());
    foreign.owner_read_view = owner.owner_read_view.clone();
    foreign.owner_read_context = owner.owner_read_context.clone();
    assert_no_personal_capability(
        server
            .compat_snapshot_for_session(&mut foreign)
            .player_gameplay
            .unwrap()
            .gameplay_capability
            .as_ref(),
    );
    assert!(foreign.owner_read_view.is_none());
    assert!(
        server
            .handle_owner_read_context("owner-agent".into(), &mut foreign, &mut Vec::new())
            .is_err()
    );
    assert!(
        server
            .handle_owner_read(original, &mut foreign, &mut Vec::new())
            .is_err()
    );
    assert!(foreign.owner_read_view.is_none());
    assert!(
        server
            .llm_sidecar
            .canonical_owner_goal
            .as_ref()
            .unwrap()
            .goal
            .is_some()
    );
    assert!(
        !serde_json::to_string(&server.compat_snapshot(Some("foreign")))
            .unwrap()
            .contains("PRIVATE_CANONICAL_OWNER_GOAL")
    );
    assert_eq!(
        server.llm_sidecar.prompt_profiles["owner-agent"]
            .short_term_goal_override
            .as_deref(),
        Some("PRIVATE_CANONICAL_OWNER_GOAL")
    );
    let mut newer_public = response;
    newer_public.version.commit.position += 1;
    newer_public.continuation.commit = newer_public.version.commit.clone();
    server.verified_world_view = Some(verified_fixture_assertion_bound(
        newer_public,
        &public_request,
        &reader_config,
    ));
    server.invalidate_owner_read_session(&mut owner);
    server.configure_service_provider();
    assert!(owner.owner_read_view.is_none());
    assert!(server.llm_sidecar.canonical_owner_goal.is_none());
    assert!(
        server.llm_sidecar.prompt_profiles["owner-agent"]
            .short_term_goal_override
            .is_none()
    );
    owner.current_player_id = None;
    server.invalidate_owner_read_session(&mut owner);
    assert!(owner.owner_read_view.is_none());
    assert!(owner.owner_read_context.is_none());
    server.configure_service_provider();
    let delivered_goal = server.llm_sidecar.prompt_profiles["owner-agent"]
        .short_term_goal_override
        .clone();
    server.configure_service_provider();
    assert_eq!(
        server.llm_sidecar.prompt_profiles["owner-agent"].short_term_goal_override,
        delivered_goal
    );
    owner.current_player_id = Some("owner".into());
    server
        .handle_owner_read_context("owner-agent".into(), &mut owner, &mut Vec::new())
        .unwrap();
    let new_key = authority::sign_read_request("fixture", (), &hex::encode([92; 32]))
        .unwrap()
        .subject_public_key;
    let rotation = server
        .session_policy
        .validate_session_registration("owner", &new_key, true)
        .unwrap();
    server.session_policy.commit_session_registration(rotation);
    server.invalidate_owner_read_session(&mut owner);
    assert!(owner.owner_read_context.is_none());
    assert!(owner.owner_read_view.is_none());
    server.configure_service_provider();
    assert!(server.llm_sidecar.canonical_owner_goal.is_none());
    assert!(
        server.llm_sidecar.prompt_profiles["owner-agent"]
            .short_term_goal_override
            .is_none()
    );

    fs::remove_dir_all(dir).unwrap();
}

fn verified_fixture_assertion_with_reader(
    response: oasis7_client_api::world_service::ReadWorldViewResponse<
        crate::world_service::projection::WorldServiceProjection,
    >,
    request: &oasis7_client_api::world_service::ReadWorldViewRequest,
    reader_private: &str,
) -> crate::world_service::verified_view::VerifiedWorldView {
    use crate::world_service::authority;
    let path = oasis7_client_api::world_service::VIEW_PATH;
    let request = authority::sign_read_request(path, request.clone(), reader_private).unwrap();
    let digest = authority::request_digest(path, &request).unwrap();
    let response =
        authority::sign_service_response(path, digest, response, &hex::encode([9; 32])).unwrap();
    let key = authority::sign_read_request("fixture", (), &hex::encode([9; 32]))
        .unwrap()
        .subject_public_key;
    crate::world_service::verified_view::VerifiedWorldView::verify_service_assertion(
        response,
        &request,
        &key,
        crate::world_service::verified_view::ReadEvidencePolicy::Ordinary,
    )
    .unwrap()
}

fn configure_capability_consumer_server(
    server: &mut ViewerRuntimeLiveServer,
    owner_reader: bool,
    legacy: bool,
) -> (PathBuf, String, serde_json::Value) {
    use oasis7_client_api::world_service::*;
    let (dir, mut world, owner, _) = observer_fixture();
    let reader_private = hex::encode([if owner_reader { 91 } else { 7 }; 32]);
    let reader = sign_read_request("fixture", (), &reader_private)
        .unwrap()
        .subject_public_key;
    let delegation = sign_read_request(
        "delegation",
        AgentSignerDelegationChangeV1 {
            world_id: "privacy-world".into(),
            branch_id: "main".into(),
            agent_id: "owner-agent".into(),
            owner_binding: "owner".into(),
            agent_identity_generation: 1,
            generation: 1,
            delegate_public_key: sign_read_request("fixture", (), &hex::encode([7; 32]))
                .unwrap()
                .subject_public_key,
            revoked: false,
            nonce: 1,
        },
        &hex::encode([91; 32]),
    )
    .unwrap();
    world.apply_agent_signer_delegation(&delegation).unwrap();
    crate::world_service::agent_authority::validate_agent_signer(
        &world,
        "owner-agent",
        &reader,
        if owner_reader { 0 } else { 1 },
    )
    .unwrap();
    let mut projection =
        projection::from_authenticated_world(&world, Some("owner-agent"), &reader).unwrap();
    projection.runtime_binding = None;
    assert_eq!(projection.canonical_agent_chat.is_some(), owner_reader);
    let expected = projection.world_rule_status.as_ref().unwrap()["gameplay_capability"].clone();
    if legacy {
        projection
            .world_rule_status
            .as_mut()
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("gameplay_capability");
    }
    let world_id = WorldIdentity {
        world_id: "privacy-world".into(),
        genesis_digest: "fixture".into(),
    };
    let commit = CommitRef {
        world: world_id.clone(),
        binding: ExecutionBinding {
            provider_world_id: "privacy-world".into(),
            branch_id: "main".into(),
            finality_ref: "fixture".into(),
            reorg_generation: 0,
            governing_manifest_ref: "fixture".into(),
            authority_generation: 1,
            permission_generation: 1,
        },
        position: 2,
        execution_block_hash: "fixture".into(),
        state_root_ref: "fixture".into(),
    };
    let request = ReadWorldViewRequest {
        observation_nonce: None,
        formal_anchor: None,
        contract_version: 1,
        world: world_id.clone(),
        scope_id: "agent:owner-agent".into(),
        min_commit: None,
        fixed_commit: None,
        deadline_unix_ms: None,
    };
    let response = ReadWorldViewResponse {
        formal_profile: None,
        formal_proof: None,
        execution_evidence_scope: None,
        contract_version: 1,
        version: ProjectionVersion {
            commit: commit.clone(),
            projection_revision: "fixture".into(),
            visibility_scope: request.scope_id.clone(),
        },
        logical_tick: world.state().time,
        continuation: EventCursor {
            stream_id: "fixture".into(),
            scope_id: request.scope_id.clone(),
            era: 0,
            sequence: 0,
            commit,
        },
        view: projection,
    };
    let signed = sign_read_request(VIEW_PATH, request.clone(), &reader_private).unwrap();
    let signed_response = sign_service_response(
        VIEW_PATH,
        request_digest(VIEW_PATH, &signed).unwrap(),
        response,
        &hex::encode([9; 32]),
    )
    .unwrap();
    let config = crate::world_service::client::WorldServiceClientConfig {
        formal_read_trust: None,
        endpoint: "http://127.0.0.1:1".into(),
        trusted_service_public_key: sign_read_request("fixture", (), &hex::encode([9; 32]))
            .unwrap()
            .subject_public_key,
        expected_world: world_id,
        scope_id: request.scope_id,
        read_private_key_hex: reader_private,
        timeout: std::time::Duration::from_secs(3),
        max_response_bytes: 1024 * 1024,
    };
    let verified = crate::world_service::client::RemoteWorldServiceClient::new(config.clone())
        .unwrap()
        .accept_view_response(signed_response, signed)
        .unwrap();
    server.config.world_id = "privacy-world".into();
    server.world.replace_test_world(world);
    server.config.world_service = Some(config);
    server.verified_world_view = Some(verified);
    server.session_policy = Default::default();
    server
        .session_policy
        .register_session("owner", &owner)
        .unwrap();
    (dir, owner, expected)
}

fn capability_consumer_fixture(
    owner_reader: bool,
    legacy: bool,
) -> (PathBuf, ViewerRuntimeLiveServer, String, serde_json::Value) {
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    let (dir, owner, expected) =
        configure_capability_consumer_server(&mut server, owner_reader, legacy);
    (dir, server, owner, expected)
}

#[test]
fn canonical_capability_keeps_authenticated_binding_without_chat_authority() {
    let (dir, mut server, key, expected) = capability_consumer_fixture(false, false);
    assert_eq!(
        server.canonical_session_agent("owner", &key).as_deref(),
        Some("owner-agent")
    );
    let gameplay = server
        .compat_snapshot(Some("owner"))
        .player_gameplay
        .unwrap();
    assert!(gameplay.canonical_agent_chat.is_none());
    assert_eq!(gameplay.gameplay_capability.as_ref(), Some(&expected));
    assert_no_personal_capability(
        server
            .compat_snapshot(None)
            .player_gameplay
            .unwrap()
            .gameplay_capability
            .as_ref(),
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn canonical_capability_rejects_stale_foreign_rotated_and_legacy_sources() {
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    for invalid in ["scope", "tick", "owner", "rotation", "revoked", "legacy"] {
        for chat in [false, true] {
            let (dir, key, _) =
                configure_capability_consumer_server(&mut server, chat, invalid == "legacy");
            match invalid {
                "scope" => server.config.world_service.as_mut().unwrap().scope_id = "public".into(),
                "tick" => {
                    let mut state = server.world.state().clone();
                    state.time += 1;
                    server
                        .world
                        .replace_test_world(crate::world::new_with_state(state));
                }
                "revoked" => {
                    server.session_policy.revoke_session("owner", None).unwrap();
                }
                "rotation" => {
                    server
                        .session_policy
                        .rotate_session(
                            "owner",
                            &key,
                            &sign_read_request("fixture", (), &hex::encode([6; 32]))
                                .unwrap()
                                .subject_public_key,
                        )
                        .unwrap();
                }
                _ => {}
            }
            let player = if invalid == "owner" {
                "foreign"
            } else {
                "owner"
            };
            let capability = server
                .compat_snapshot(Some(player))
                .player_gameplay
                .unwrap()
                .gameplay_capability;
            if invalid == "legacy" {
                assert!(capability.is_none());
            } else {
                assert_no_personal_capability(capability.as_ref());
            }
            fs::remove_dir_all(dir).unwrap();
        }
    }
}

fn assert_no_personal_capability(query: Option<&serde_json::Value>) {
    if let Some(query) = query {
        assert_ne!(query["subject"]["kind"], "personal");
        assert!(query["subject"]["owner_agent_id"].is_null());
        for field in [
            "personal_stage",
            "first_settlement",
            "current_stable_line",
            "primary_factory_id",
            "current_recipe_id",
        ] {
            assert!(query[field].is_null(), "{field}");
        }
        for option in query["recovery"].as_array().unwrap() {
            assert_eq!(option["status"], "unknown");
            assert!(option["action"].is_null());
        }
    }
}

fn verified_fixture_assertion_bound(
    response: oasis7_client_api::world_service::ReadWorldViewResponse<
        crate::world_service::projection::WorldServiceProjection,
    >,
    request: &oasis7_client_api::world_service::ReadWorldViewRequest,
    config: &crate::world_service::client::WorldServiceClientConfig,
) -> crate::world_service::verified_view::VerifiedWorldView {
    use crate::world_service::authority;
    let signed =
        authority::sign_read_request(VIEW_PATH, request.clone(), &config.read_private_key_hex)
            .unwrap();
    let response = authority::sign_service_response(
        VIEW_PATH,
        authority::request_digest(VIEW_PATH, &signed).unwrap(),
        response,
        &hex::encode([9; 32]),
    )
    .unwrap();
    crate::world_service::client::RemoteWorldServiceClient::new(config.clone())
        .unwrap()
        .accept_view_response(response, signed)
        .unwrap()
}
