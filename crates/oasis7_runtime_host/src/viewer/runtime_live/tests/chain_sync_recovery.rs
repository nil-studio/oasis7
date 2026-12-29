use super::*;

#[test]
fn verified_service_commit_can_advance_without_advancing_clock_or_events() {
    use crate::viewer::runtime_live::chain_link::PreparedChainLinkedRuntimeUpdate;
    use crate::world_service::{
        authority::{request_digest, sign_read_request, sign_service_response},
        verified_view::{ReadEvidencePolicy, VerifiedWorldView},
    };
    use oasis7_client_api::world_service::{
        CommitRef, EventCursor, ExecutionBinding, ProjectionVersion, ReadWorldViewRequest,
        ReadWorldViewResponse, VIEW_PATH, WORLD_SERVICE_CONTRACT_VERSION, WorldIdentity,
    };

    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    let projected_world = server.world.test_world().clone();
    let clock = projected_world.state().time;
    let event_sequence = latest_runtime_event_seq(&crate::world::new_with_state(
        projected_world.state().clone(),
    ));
    let mut projection =
        oasis7_world_service::projection::from_world(&projected_world, None).unwrap();
    projection.runtime_binding = None;
    let world = WorldIdentity {
        world_id: "commit-only-viewer-fixture".into(),
        genesis_digest: "commit-only-genesis".into(),
    };
    let request = sign_read_request(
        VIEW_PATH,
        ReadWorldViewRequest {
            observation_nonce: None,
            formal_anchor: None,
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            world: world.clone(),
            scope_id: "public".into(),
            min_commit: None,
            fixed_commit: None,
            deadline_unix_ms: None,
        },
        &hex::encode([7; 32]),
    )
    .unwrap();
    let digest = request_digest(VIEW_PATH, &request).unwrap();
    let key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
    let service = hex::encode(key.verifying_key().to_bytes());
    let prepare = |position| {
        let commit = CommitRef {
            world: world.clone(),
            binding: ExecutionBinding {
                provider_world_id: world.world_id.clone(),
                branch_id: "main".into(),
                finality_ref: "fixture-finality".into(),
                reorg_generation: 0,
                governing_manifest_ref: "fixture-manifest".into(),
                authority_generation: 1,
                permission_generation: 1,
            },
            position,
            execution_block_hash: format!("block-{position}"),
            state_root_ref: format!("state-{position}"),
        };
        let response = sign_service_response(
            VIEW_PATH,
            digest.clone(),
            ReadWorldViewResponse {
                formal_profile: None,
                formal_proof: None,
                execution_evidence_scope: None,
                contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                version: ProjectionVersion {
                    commit: commit.clone(),
                    projection_revision: "fixture-projection".into(),
                    visibility_scope: "public".into(),
                },
                logical_tick: clock,
                continuation: EventCursor {
                    stream_id: "fixture-stream".into(),
                    scope_id: "public".into(),
                    era: 0,
                    sequence: event_sequence,
                    commit,
                },
                view: projection.clone(),
            },
            &hex::encode(key.to_bytes()),
        )
        .unwrap();
        PreparedChainLinkedRuntimeUpdate {
            repeated_read: false,
            verified_view: VerifiedWorldView::verify_service_assertion(
                response,
                &request,
                &service,
                ReadEvidencePolicy::Ordinary,
            )
            .unwrap(),
            service_events: Vec::new(),
            intent_results: Vec::new(),
            participant_admission_active: None,
        }
    };

    let mut session = RuntimeLiveSession::new();
    session.subscribed.insert(ViewerStream::Events);
    for (position, expected_height, expected_advance) in [
        (40, 40, true),
        (41, 41, true),
        (41, 41, false),
        (40, 41, false),
    ] {
        let result = server
            .apply_chain_linked_runtime_update(prepare(position), &mut session)
            .unwrap();
        assert_eq!(result.advanced, expected_advance);
        assert!(
            !result
                .responses
                .iter()
                .any(|response| matches!(response, ViewerResponse::Event { .. }))
        );
        assert_eq!(server.world.state().time, clock);
        assert_eq!(
            latest_runtime_event_seq(server.world.test_world()),
            event_sequence
        );
        assert_eq!(server.last_chain_committed_height, expected_height);
    }
}

#[test]
fn world_service_submission_does_not_hold_shared_viewer_mutex_and_preserves_unknown_identity() {
    for revoke_during_submit in [false, true] {
        exercise_lost_submit(revoke_during_submit);
    }
}

fn exercise_lost_submit(revoke_during_submit: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let service_key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    server.config.world_service = Some(crate::world_service::client::WorldServiceClientConfig {
        formal_read_trust: None,
        endpoint,
        trusted_service_public_key: hex::encode(service_key.verifying_key().to_bytes()),
        expected_world: oasis7_client_api::world_service::WorldIdentity {
            world_id: "test-world".into(),
            genesis_digest: "genesis".into(),
        },
        scope_id: "public".into(),
        read_private_key_hex: hex::encode([7; 32]),
        timeout: Duration::from_secs(2),
        max_response_bytes: 4096,
    });
    let signer = ed25519_dalek::SigningKey::from_bytes(&[5; 32]);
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
        &hex::encode(signer.verifying_key().to_bytes()),
        &hex::encode([5; 32]),
    );
    let baseline = serde_json::to_value(server.world.state()).unwrap();
    server
        .session_policy
        .register_session(
            "player-service",
            &hex::encode(signer.verifying_key().to_bytes()),
        )
        .unwrap();
    let shared = Arc::new(Mutex::new(server));
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let http = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut bytes = [0; 4096];
        assert!(stream.read(&mut bytes).unwrap() > 0);
        started_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        // Lost response: the accepted signed intent may still commit remotely.
    });
    let worker_shared = shared.clone();
    let worker_request = request.clone();
    let worker = thread::spawn(move || {
        ViewerRuntimeLiveServer::prepare_shared_world_service_submission(
            &worker_shared,
            &ViewerRequest::GameplayAction {
                request: worker_request,
            },
        )
        .unwrap()
        .unwrap()
    });
    started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(
        shared.try_lock().is_ok(),
        "network wait must not hold Viewer mutex"
    );
    if revoke_during_submit {
        shared
            .lock()
            .unwrap()
            .session_policy
            .revoke_session("player-service", None)
            .unwrap();
    }
    release_tx.send(()).unwrap();
    http.join().unwrap();
    let prepared = worker.join().unwrap();
    let expected = prepared.correlation.clone();
    let mut server = shared.lock().unwrap();
    server.prepared_world_service_submission = Some(prepared);
    if revoke_during_submit {
        let error = server.handle_gameplay_action(request.clone()).unwrap_err();
        assert_eq!(error.code, "session_revoked");
        assert!(server.prepared_world_service_submission.is_some());
    } else {
        let error = server.submit_world_service_gameplay(&request).unwrap_err();
        assert_eq!(error.code, "world_service_outcome_unknown");
    }
    server.finish_prepared_submission();
    assert!(server.prepared_world_service_submission.is_none());
    assert_eq!(server.pending_world_service_gameplay.len(), 1);
    assert_eq!(server.pending_world_service_gameplay[0].0, expected);
    let crate::world_service::WorldServicePayloadV1::GameplayJson(bytes) =
        &server.pending_world_service_gameplay[0].1
    else {
        panic!("missing gameplay original")
    };
    assert_eq!(bytes, &serde_json::to_vec(&request).unwrap());
    assert_eq!(
        serde_json::to_value(server.world.state()).unwrap(),
        baseline
    );
    assert!(server.runtime_action_players.is_empty());
    server.prepared_world_service_submission = Some(
        super::super::super::world_service_link::PreparedWorldServiceSubmission {
            gameplay_original: None,
            correlation: expected,
            outcome: Err("must not be consumed as another request".into()),
            admission_error: None,
            feedback_origin: None,
        },
    );
    let mut different = request;
    different.target_agent_id = "different-agent".into();
    different = signed_gameplay_action_request(
        different,
        20,
        &hex::encode(signer.verifying_key().to_bytes()),
        &hex::encode([5; 32]),
    );
    assert_eq!(
        server
            .submit_world_service_gameplay(&different)
            .unwrap_err()
            .code,
        "world_service_invalid_request"
    );
}
