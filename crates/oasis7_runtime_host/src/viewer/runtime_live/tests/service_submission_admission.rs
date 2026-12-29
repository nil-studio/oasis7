use super::*;

#[test]
fn signed_unregistered_mismatched_and_revoked_sessions_never_submit_to_service() {
    let shared = Arc::new(Mutex::new(
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap(),
    ));
    let baseline = serde_json::to_value(shared.lock().unwrap().world.state()).unwrap();
    for state in ["unregistered", "mismatched", "revoked"] {
        for collect in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let service = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
            let key = ed25519_dalek::SigningKey::from_bytes(&[5; 32]);
            let public = hex::encode(key.verifying_key().to_bytes());
            {
                let mut server = shared.lock().unwrap();
                server.session_policy = Default::default();
                server.prepared_world_service_submission = None;
                server.config.world_service =
                    Some(crate::world_service::client::WorldServiceClientConfig {
                        formal_read_trust: None,
                        endpoint: format!("http://{}", listener.local_addr().unwrap()),
                        trusted_service_public_key: hex::encode(service.verifying_key().to_bytes()),
                        expected_world: oasis7_client_api::world_service::WorldIdentity {
                            world_id: "test-world".into(),
                            genesis_digest: "genesis".into(),
                        },
                        scope_id: "public".into(),
                        read_private_key_hex: hex::encode([7; 32]),
                        timeout: Duration::from_millis(100),
                        max_response_bytes: 4096,
                    });
                match state {
                    "mismatched" => {
                        server
                            .session_policy
                            .register_session("player-service", &hex::encode([6; 32]))
                            .unwrap();
                    }
                    "revoked" => {
                        server
                            .session_policy
                            .register_session("player-service", &public)
                            .unwrap();
                        server
                            .session_policy
                            .revoke_session("player-service", Some(&public))
                            .unwrap();
                    }
                    _ => {}
                }
            }
            let request = if collect {
                let mut command = crate::viewer::CollectDataCommand::Submit {
                    request: crate::viewer::CollectDataRequest {
                        electricity_cost: 7,
                        data_amount: 11,
                        player_id: "player-service".into(),
                        public_key: Some(public.clone()),
                        auth: None,
                    },
                };
                let proof = crate::viewer::sign_collect_data_auth_proof(
                    &command,
                    19,
                    &public,
                    &hex::encode([5; 32]),
                )
                .unwrap();
                let crate::viewer::CollectDataCommand::Submit { request } = &mut command else {
                    unreachable!()
                };
                request.auth = Some(proof);
                ViewerRequest::CollectData { command }
            } else {
                ViewerRequest::GameplayAction {
                    request: signed_gameplay_action_request(
                        crate::viewer::GameplayActionRequest {
                            action_id: crate::viewer::ACTION_CLAIM_FIRST_AGENT.into(),
                            target_agent_id: crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID
                                .into(),
                            actor_agent_id: None,
                            player_id: "player-service".into(),
                            public_key: None,
                            auth: None,
                        },
                        19,
                        &public,
                        &hex::encode([5; 32]),
                    ),
                }
            };

            let prepared =
                ViewerRuntimeLiveServer::prepare_shared_world_service_submission(&shared, &request)
                    .unwrap()
                    .unwrap();
            let expected_code = match state {
                "mismatched" => "session_key_mismatch",
                "revoked" => "session_revoked",
                _ => "session_not_found",
            };
            assert_eq!(
                prepared.admission_error.as_ref().unwrap().code,
                expected_code
            );
            let mut server = shared.lock().unwrap();
            if state == "unregistered" {
                // Later session admission cannot turn a rejected preparation into Submit.
                server
                    .session_policy
                    .register_session("player-service", &public)
                    .unwrap();
            }
            server.prepared_world_service_submission = Some(prepared);
            let error = match &request {
                ViewerRequest::GameplayAction { request } => {
                    server.submit_world_service_gameplay(request).unwrap_err()
                }
                ViewerRequest::CollectData { command } => {
                    server.submit_world_service_gameplay(command).unwrap_err()
                }
                _ => unreachable!(),
            };
            assert_eq!(error.code, expected_code);
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock,
                "unauthorized request crossed Submit boundary"
            );
            assert!(server.pending_world_service_gameplay.is_empty());
            assert!(server.runtime_action_players.is_empty());
            assert_eq!(
                serde_json::to_value(server.world.state()).unwrap(),
                baseline
            );
        }
    }
}

#[test]
fn gameplay_ack_requires_the_service_clock_on_the_exact_signed_request() {
    use super::super::mock_http::{
        MockHttpResponse, spawn_runtime_live_mock_http_server_until_drop, test_world_service_config,
    };
    use crate::world_service::{SUBMIT_PATH, WorldServicePayloadV1, authority};
    use oasis7_client_api::world_service::{
        AdmissionDurability, IntentOutcome, IntentResponse, SubmitIntentRequest,
    };

    let _guard = lock_test_llm_env();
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
    for mode in [
        "signed",
        "missing",
        "tampered",
        "mismatched",
        "post_enqueue_503",
    ] {
        let service = spawn_runtime_live_mock_http_server_until_drop(move |input| {
            assert_eq!(input.path, SUBMIT_PATH);
            let original: SubmitIntentRequest<WorldServicePayloadV1> =
                serde_json::from_slice(&input.body).unwrap();
            if mode == "post_enqueue_503" {
                return MockHttpResponse {
                    status_code: 503,
                    body: r#"{"error":"pending_outcome_unknown"}"#.into(),
                };
            }
            let mut correlation = original.correlation.clone();
            if mode == "mismatched" {
                correlation.key.request_id_or_nonce.push('9');
            }
            let mut response = authority::sign_service_response(
                SUBMIT_PATH,
                authority::request_digest(SUBMIT_PATH, &original).unwrap(),
                IntentResponse {
                    gameplay_submit_tick: (mode != "missing").then_some(907),
                    terminal_recovery_authority: None,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    contract_version: 1,
                    correlation,
                    outcome: IntentOutcome::<serde_json::Value>::Received {
                        durability: AdmissionDurability::Volatile,
                    },
                },
                &test_signer(9).1,
            )
            .unwrap();
            if mode == "tampered" {
                response.payload.gameplay_submit_tick = Some(908);
            }
            MockHttpResponse {
                status_code: 200,
                body: serde_json::to_string(&response).unwrap(),
            }
        });
        let mut server = ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(
            WorldScenario::Minimal,
        ))
        .unwrap();
        server.config.world_service =
            Some(test_world_service_config(service.base_url(), "test-world"));
        server
            .session_policy
            .register_session("player-service", &public)
            .unwrap();
        let result = server.handle_gameplay_action(request.clone());
        if mode == "signed" {
            let ack = result.unwrap();
            assert_eq!(ack.submission_status.as_deref(), Some("received"));
            assert_eq!(ack.accepted_at_tick, 907);
            assert_ne!(ack.accepted_at_tick, server.world.state().time);
        } else {
            assert_eq!(result.unwrap_err().code, "world_service_outcome_unknown");
        }
        assert_eq!(server.pending_world_service_gameplay.len(), 1);
        let (_, original) = &server.pending_world_service_gameplay[0];
        let WorldServicePayloadV1::GameplayJson(bytes) = original else {
            panic!("pending gameplay payload required");
        };
        assert_eq!(bytes, &serde_json::to_vec(&request).unwrap());
        assert!(server.runtime_action_players.is_empty());
    }
}

#[test]
fn world_service_seeded_starter_agent_blocks_claim_first_agent_publish_and_submit() {
    use super::super::mock_http::{
        MockHttpResponse, spawn_runtime_live_mock_http_server_until_drop, test_world_service_config,
    };

    let _guard = lock_test_llm_env();
    let (public, private) = test_signer(11);
    let service = spawn_runtime_live_mock_http_server_until_drop(|_| MockHttpResponse {
        status_code: 500,
        body: "claim_first_agent should be blocked before reaching world service".into(),
    });
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    server.config.world_service = Some(test_world_service_config(service.base_url(), "test-world"));
    server
        .world
        .test_world_mut()
        .submit_action(crate::runtime::Action::RegisterAgent {
            agent_id: crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID.into(),
            pos: crate::viewer::runtime_live::test_first_agent_spawn_pos()
                .expect("formal release starter spawn"),
        });
    server
        .world
        .test_world_mut()
        .step()
        .expect("seed unbound starter-agent-0");
    assert!(
        server
            .world
            .state()
            .agents
            .contains_key(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
    );
    assert!(
        server
            .world
            .state()
            .resolved_agent_owner(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
            .is_none()
    );
    server
        .session_policy
        .register_session("player-service", &public)
        .unwrap();

    let presentation = server.project_player_gameplay(
        server.world.state(),
        None,
        super::super::control_blocking::SnapshotAudience {
            player: Some("player-service"),
            feedback: None,
            owner_view: None,
            verified: true,
        },
    );
    assert!(
        presentation
            .gameplay
            .available_actions
            .iter()
            .all(|action| action.action_id != crate::viewer::ACTION_CLAIM_FIRST_AGENT),
        "WorldService mode must not publish claim_first_agent when starter-agent-0 already exists"
    );

    let request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_FIRST_AGENT.into(),
            target_agent_id: crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID.into(),
            actor_agent_id: None,
            player_id: "player-service".into(),
            public_key: None,
            auth: None,
        },
        21,
        &public,
        &private,
    );
    let err = server.handle_gameplay_action(request).expect_err(
        "stale claim_first_agent submission must fail fast when starter-agent-0 exists",
    );
    assert_eq!(err.code, "agent_already_exists");
    assert_eq!(
        err.action_id.as_deref(),
        Some(crate::viewer::ACTION_CLAIM_FIRST_AGENT)
    );
    assert_eq!(
        err.target_agent_id.as_deref(),
        Some(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
    );
}

#[test]
fn world_service_sync_rejection_and_expiry_preserve_code_action_and_target() {
    use super::super::mock_http::{
        MockHttpResponse, spawn_runtime_live_mock_http_server_until_drop, test_world_service_config,
    };
    use crate::world_service::{SUBMIT_PATH, WorldServicePayloadV1, authority};
    use oasis7_client_api::world_service::{
        IntentOutcome, IntentResponse, SubmitIntentRequest, WorldServiceErrorKind,
    };

    let _guard = lock_test_llm_env();
    let (public, private) = test_signer(12);
    let request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_FIRST_AGENT.into(),
            target_agent_id: crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID.into(),
            actor_agent_id: None,
            player_id: "player-service".into(),
            public_key: None,
            auth: None,
        },
        22,
        &public,
        &private,
    );

    for (mode, expected_code) in [
        ("rejected_agent_already_exists", "agent_already_exists"),
        ("expired", "world_service_intent_expired"),
    ] {
        let service = spawn_runtime_live_mock_http_server_until_drop(move |input| {
            assert_eq!(input.path, SUBMIT_PATH);
            let original: SubmitIntentRequest<WorldServicePayloadV1> =
                serde_json::from_slice(&input.body).unwrap();
            let outcome = if mode == "expired" {
                IntentOutcome::<serde_json::Value>::Expired
            } else {
                IntentOutcome::<serde_json::Value>::Rejected {
                    reason: WorldServiceErrorKind::Conflict,
                    rejection_code: Some("agent_already_exists".into()),
                }
            };
            let response = authority::sign_service_response(
                SUBMIT_PATH,
                authority::request_digest(SUBMIT_PATH, &original).unwrap(),
                IntentResponse {
                    gameplay_submit_tick: None,
                    terminal_recovery_authority: None,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    contract_version: 1,
                    correlation: original.correlation,
                    outcome,
                },
                &test_signer(9).1,
            )
            .unwrap();
            MockHttpResponse {
                status_code: 200,
                body: serde_json::to_string(&response).unwrap(),
            }
        });
        let mut server = ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(
            WorldScenario::Minimal,
        ))
        .unwrap();
        server.config.world_service =
            Some(test_world_service_config(service.base_url(), "test-world"));
        server
            .session_policy
            .register_session("player-service", &public)
            .unwrap();

        let err = server
            .submit_world_service_gameplay(&request)
            .expect_err("sync rejection or expiry must return structured error");
        assert_eq!(err.code, expected_code, "mode: {mode}");
        assert_eq!(
            err.action_id.as_deref(),
            Some(crate::viewer::ACTION_CLAIM_FIRST_AGENT),
            "mode: {mode}"
        );
        assert_eq!(
            err.target_agent_id.as_deref(),
            Some(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID),
            "mode: {mode}"
        );
    }
}

#[test]
fn world_service_async_chain_link_rejection_and_expiry_preserve_action_target_and_reason() {
    use crate::viewer::runtime_live::chain_link::PreparedChainLinkedRuntimeUpdate;
    use crate::viewer::runtime_live::world_service_link::PreparedWorldServiceSubmission;
    use crate::world_service::{
        VIEW_PATH, WorldServicePayloadV1, authority, client::RemoteWorldServiceClient,
    };
    use oasis7_client_api::world_service::{
        CommitRef, EventCursor, ExecutionBinding, IntentOutcome, IntentResponse, ProjectionVersion,
        ReadWorldViewRequest, ReadWorldViewResponse, SubmitObservation, WorldIdentity,
        WorldServiceErrorKind,
    };

    let _guard = lock_test_llm_env();
    let (public, private) = test_signer(13);
    let (service_pub, service_priv) = test_signer(9);
    let (read_pub, read_priv) = test_signer(7);
    let _ = read_pub;

    for (mode, outcome, expected_stage, expected_reason) in [
        (
            "rejected_agent_already_exists",
            IntentOutcome::Rejected {
                reason: WorldServiceErrorKind::Conflict,
                rejection_code: Some("agent_already_exists".into()),
            },
            "rejected",
            "agent_already_exists",
        ),
        (
            "expired",
            IntentOutcome::Expired,
            "expired",
            "world_service_intent_expired",
        ),
    ] {
        let mut server = ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(
            WorldScenario::Minimal,
        ))
        .unwrap();
        let identity = WorldIdentity {
            world_id: "test-world".into(),
            genesis_digest: "genesis".into(),
        };
        let ws_config = crate::world_service::client::WorldServiceClientConfig {
            formal_read_trust: None,
            endpoint: "http://127.0.0.1:9".into(),
            trusted_service_public_key: service_pub.clone(),
            expected_world: identity.clone(),
            scope_id: "public".into(),
            read_private_key_hex: read_priv.clone(),
            timeout: Duration::from_secs(2),
            max_response_bytes: 2 * 1024 * 1024,
        };
        server.config.world_service = Some(ws_config.clone());
        server.config.world_id = "test-world".into();

        let commit = CommitRef {
            world: identity.clone(),
            binding: ExecutionBinding {
                provider_world_id: "provider".into(),
                branch_id: "branch".into(),
                finality_ref: "finality".into(),
                reorg_generation: 0,
                governing_manifest_ref: "manifest".into(),
                authority_generation: 1,
                permission_generation: 1,
            },
            position: 10,
            execution_block_hash: "block".into(),
            state_root_ref: "root".into(),
        };
        let view_req = authority::sign_read_request(
            VIEW_PATH,
            ReadWorldViewRequest {
                observation_nonce: None,
                formal_anchor: None,
                contract_version: 1,
                world: identity.clone(),
                scope_id: "public".into(),
                min_commit: None,
                fixed_commit: None,
                deadline_unix_ms: None,
            },
            &read_priv,
        )
        .unwrap();
        let view_resp = authority::sign_service_response(
            VIEW_PATH,
            authority::request_digest(VIEW_PATH, &view_req).unwrap(),
            ReadWorldViewResponse {
                formal_profile: None,
                formal_proof: None,
                execution_evidence_scope: None,
                contract_version: 1,
                version: ProjectionVersion {
                    commit: commit.clone(),
                    projection_revision: "projection".into(),
                    visibility_scope: "public".into(),
                },
                logical_tick: server.world.state().time,
                continuation: EventCursor {
                    stream_id: "stream".into(),
                    scope_id: "public".into(),
                    era: 0,
                    sequence: 0,
                    commit,
                },
                view: {
                    let mut projection = crate::world_service::projection::from_world(
                        server.world.test_world(),
                        None,
                    )
                    .unwrap();
                    projection.runtime_binding = None;
                    projection
                },
            },
            &service_priv,
        )
        .unwrap();
        let verified_view = RemoteWorldServiceClient::new(ws_config.clone())
            .unwrap()
            .accept_view_response(view_resp, view_req)
            .unwrap();
        server.last_chain_committed_height = verified_view.version().commit.position;
        server.install_test_recovery_view(verified_view.clone());

        server
            .session_policy
            .register_session("player-service", &public)
            .unwrap();
        let mut session = RuntimeLiveSession::new_with_playing(false);
        session.current_player_id = Some("player-service".into());

        let request = signed_gameplay_action_request(
            crate::viewer::GameplayActionRequest {
                action_id: crate::viewer::ACTION_CLAIM_FIRST_AGENT.into(),
                target_agent_id: crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID.into(),
                actor_agent_id: None,
                player_id: "player-service".into(),
                public_key: None,
                auth: None,
            },
            23,
            &public,
            &private,
        );
        let payload = WorldServicePayloadV1::GameplayJson(serde_json::to_vec(&request).unwrap());
        let correlation = crate::world_service::derive_correlation(identity, &payload).unwrap();
        let viewer_request = ViewerRequest::GameplayAction {
            request: request.clone(),
        };
        let feedback_origin = server.gameplay_request_feedback_origin(&viewer_request);
        server.prepared_world_service_submission = Some(PreparedWorldServiceSubmission {
            gameplay_original: None,
            correlation: correlation.clone(),
            admission_error: None,
            feedback_origin,
            outcome: Ok(SubmitObservation::Response(Box::new(IntentResponse {
                gameplay_submit_tick: Some(731),
                terminal_recovery_authority: None,
                formal_profile: None,
                execution_evidence_scope: None,
                contract_version: 1,
                correlation: correlation.clone(),
                outcome: IntentOutcome::Pending,
            }))),
        });
        let mut output = Vec::new();
        server
            .handle_request(viewer_request, &mut session, &mut output)
            .unwrap();
        assert_eq!(server.pending_world_service_gameplay.len(), 1);

        let prepared = PreparedChainLinkedRuntimeUpdate::service_read(
            ws_config.read_authority().ok(),
            Some(&verified_view),
            verified_view.clone(),
            Vec::new(),
            vec![IntentResponse {
                gameplay_submit_tick: None,
                terminal_recovery_authority: None,
                formal_profile: None,
                execution_evidence_scope: None,
                contract_version: 1,
                correlation,
                outcome,
            }],
        );
        server
            .apply_chain_linked_runtime_update(prepared, &mut session)
            .unwrap();
        assert!(server.pending_world_service_gameplay.is_empty());

        let feedback = session
            .local_gameplay_feedback
            .lock()
            .unwrap()
            .feedback
            .clone()
            .expect("completed async feedback must be recorded on session");
        assert_eq!(
            feedback.action,
            crate::viewer::ACTION_CLAIM_FIRST_AGENT,
            "mode: {mode}"
        );
        assert_eq!(
            feedback.target_agent_id.as_deref(),
            Some(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID),
            "mode: {mode}"
        );
        assert_eq!(feedback.stage, expected_stage, "mode: {mode}");
        assert_eq!(
            feedback.reason.as_deref(),
            Some(expected_reason),
            "mode: {mode}"
        );
        assert!(feedback.hint.is_some(), "mode: {mode}");
    }
}

#[test]
fn world_service_prepared_submission_blocks_stale_claim_before_http_and_preserves_committed_replay()
{
    use super::super::mock_http::{
        MockHttpResponse, spawn_runtime_live_mock_http_server_until_drop, test_world_service_config,
    };
    use crate::viewer::runtime_live::world_service_link::PreparedWorldServiceSubmission;
    use crate::world_service::WorldServicePayloadV1;
    use oasis7_client_api::world_service::{
        CommitRef, ExecutionBinding, IntentOutcome, IntentResponse, SubmitObservation,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    let _guard = lock_test_llm_env();
    let (public, private) = test_signer(14);
    let http_hits = Arc::new(AtomicUsize::new(0));
    let hit_counter = http_hits.clone();
    let service = spawn_runtime_live_mock_http_server_until_drop(move |_| {
        hit_counter.fetch_add(1, Ordering::SeqCst);
        MockHttpResponse {
            status_code: 500,
            body: "stale claim must not reach HTTP submit".into(),
        }
    });

    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    let ws_config = test_world_service_config(service.base_url(), "test-world");
    server.config.world_service = Some(ws_config.clone());
    server
        .world
        .test_world_mut()
        .submit_action(crate::runtime::Action::RegisterAgent {
            agent_id: crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID.into(),
            pos: crate::viewer::runtime_live::test_first_agent_spawn_pos()
                .expect("formal release starter spawn"),
        });
    server
        .world
        .test_world_mut()
        .step()
        .expect("seed unbound starter-agent-0");
    server
        .session_policy
        .register_session("player-service", &public)
        .unwrap();

    let request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_FIRST_AGENT.into(),
            target_agent_id: crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID.into(),
            actor_agent_id: None,
            player_id: "player-service".into(),
            public_key: None,
            auth: None,
        },
        24,
        &public,
        &private,
    );
    let shared = Arc::new(Mutex::new(server));
    let prepared = ViewerRuntimeLiveServer::prepare_shared_world_service_submission(
        &shared,
        &ViewerRequest::GameplayAction {
            request: request.clone(),
        },
    )
    .expect("prepare submission")
    .expect("prepared submission present");
    assert_eq!(
        http_hits.load(Ordering::SeqCst),
        0,
        "stale claim_first_agent must be blocked before calling submit_original"
    );
    let admission_err = prepared
        .admission_error
        .as_ref()
        .expect("admission_error must be populated");
    assert_eq!(admission_err.code, "agent_already_exists");
    assert_eq!(
        admission_err.action_id.as_deref(),
        Some(crate::viewer::ACTION_CLAIM_FIRST_AGENT)
    );
    assert_eq!(
        admission_err.target_agent_id.as_deref(),
        Some(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
    );

    let mut server = shared.lock().unwrap();
    server.prepared_world_service_submission = Some(prepared);
    let err = server
        .handle_gameplay_action(request.clone())
        .expect_err("handler must return prepared admission error");
    assert_eq!(err.code, "agent_already_exists");

    // When a prepared submission already received an authoritative Committed
    // disposition (e.g., replay of a committed claim after the agent appeared),
    // handle_gameplay_action must preserve it instead of overwriting with local
    // agent_already_exists.
    let payload = WorldServicePayloadV1::GameplayJson(serde_json::to_vec(&request).unwrap());
    let correlation =
        crate::world_service::derive_correlation(ws_config.expected_world.clone(), &payload)
            .unwrap();
    let commit = CommitRef {
        world: ws_config.expected_world,
        binding: ExecutionBinding {
            provider_world_id: "provider".into(),
            branch_id: "branch".into(),
            finality_ref: "finality".into(),
            reorg_generation: 0,
            governing_manifest_ref: "manifest".into(),
            authority_generation: 1,
            permission_generation: 1,
        },
        position: 11,
        execution_block_hash: "block".into(),
        state_root_ref: "root".into(),
    };
    server.prepared_world_service_submission = Some(PreparedWorldServiceSubmission {
        gameplay_original: None,
        correlation: correlation.clone(),
        admission_error: None,
        feedback_origin: None,
        outcome: Ok(SubmitObservation::Response(Box::new(IntentResponse {
            gameplay_submit_tick: Some(500),
            terminal_recovery_authority: None,
            formal_profile: None,
            execution_evidence_scope: None,
            contract_version: 1,
            correlation,
            outcome: IntentOutcome::Committed {
                commit: Box::new(commit),
                receipt: serde_json::json!({ "action_id": 77 }),
            },
        }))),
    });
    let ack = server
        .handle_gameplay_action(request)
        .expect("authoritative committed disposition must be preserved");
    assert_eq!(ack.runtime_action_id, 77);
    assert_eq!(ack.submission_status.as_deref(), Some("committed"));
    assert_eq!(ack.accepted_at_tick, 500);
}

#[test]
fn world_service_participant_admission_policy_survives_world_reconstruction_and_blocks_claim() {
    use super::super::mock_http::{
        MockHttpResponse, spawn_runtime_live_mock_http_server_until_drop, test_world_service_config,
    };
    use crate::viewer::runtime_live::chain_link::PreparedChainLinkedRuntimeUpdate;
    use crate::viewer::runtime_live::world_service_link::read_verified_participant_policy_available;
    use crate::world_service::{VIEW_PATH, authority, client::RemoteWorldServiceClient};
    use oasis7_client_api::world_service::{
        CommitRef, EventCursor, ExecutionBinding, ProjectionVersion, ReadWorldViewRequest,
        ReadWorldViewResponse, SignedReadRequest,
        participant_discovery::{PARTICIPANT_POLICY_PATH, ParticipantPolicyRequestV1},
    };

    let _guard = lock_test_llm_env();
    let (public, private) = test_signer(15);
    let (_, service_priv) = test_signer(9);
    let (_, read_priv) = test_signer(7);
    let policy_service_priv = service_priv.clone();
    let service = spawn_runtime_live_mock_http_server_until_drop(move |input| {
        assert_eq!(input.path, PARTICIPANT_POLICY_PATH);
        let signed: SignedReadRequest<ParticipantPolicyRequestV1> =
            serde_json::from_slice(&input.body).expect("decode participant policy request");
        authority::verify_read_request(PARTICIPANT_POLICY_PATH, &signed)
            .expect("verify participant policy read request");
        signed
            .request
            .validate()
            .expect("valid participant policy request");
        let response = authority::sign_service_response(
            PARTICIPANT_POLICY_PATH,
            authority::request_digest(PARTICIPANT_POLICY_PATH, &signed).unwrap(),
            serde_json::json!({
                "available": true,
                "world_id": signed.request.expected_world.world_id,
                "genesis_digest": signed.request.expected_world.genesis_digest,
                "logical_tick": "0",
                "authority_source": "governed",
            }),
            &policy_service_priv,
        )
        .unwrap();
        MockHttpResponse {
            status_code: 200,
            body: serde_json::to_string(&response).unwrap(),
        }
    });

    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    let ws_config = test_world_service_config(service.base_url(), "test-world");
    assert_eq!(
        read_verified_participant_policy_available(&ws_config, None),
        Some(true)
    );
    server.config.world_service = Some(ws_config.clone());
    server.config.world_id = "test-world".into();
    assert!(
        !server
            .world
            .state()
            .agents
            .contains_key(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID),
        "world must not have legacy starter-agent-0"
    );

    let commit = CommitRef {
        world: ws_config.expected_world.clone(),
        binding: ExecutionBinding {
            provider_world_id: "provider".into(),
            branch_id: "branch".into(),
            finality_ref: "finality".into(),
            reorg_generation: 0,
            governing_manifest_ref: "manifest".into(),
            authority_generation: 1,
            permission_generation: 1,
        },
        position: 12,
        execution_block_hash: "block-12".into(),
        state_root_ref: "root-12".into(),
    };
    let view_req = authority::sign_read_request(
        VIEW_PATH,
        ReadWorldViewRequest {
            observation_nonce: None,
            formal_anchor: None,
            contract_version: 1,
            world: ws_config.expected_world.clone(),
            scope_id: "public".into(),
            min_commit: None,
            fixed_commit: None,
            deadline_unix_ms: None,
        },
        &read_priv,
    )
    .unwrap();
    let view_resp = authority::sign_service_response(
        VIEW_PATH,
        authority::request_digest(VIEW_PATH, &view_req).unwrap(),
        ReadWorldViewResponse {
            formal_profile: None,
            formal_proof: None,
            execution_evidence_scope: None,
            contract_version: 1,
            version: ProjectionVersion {
                commit: commit.clone(),
                projection_revision: "projection-12".into(),
                visibility_scope: "public".into(),
            },
            logical_tick: server.world.state().time,
            continuation: EventCursor {
                stream_id: "stream".into(),
                scope_id: "public".into(),
                era: 0,
                sequence: 0,
                commit,
            },
            view: {
                let mut projection =
                    crate::world_service::projection::from_world(server.world.test_world(), None)
                        .unwrap();
                projection.runtime_binding = None;
                projection
            },
        },
        &service_priv,
    )
    .unwrap();
    let verified_view = RemoteWorldServiceClient::new(ws_config.clone())
        .unwrap()
        .accept_view_response(view_resp, view_req)
        .unwrap();

    // Advance height with a simulated transient policy-observation failure (None)
    // so apply_chain_linked_runtime_update reconstructs self.world without a policy yet.
    let initial_prepared = PreparedChainLinkedRuntimeUpdate::service_read(
        ws_config.read_authority().ok(),
        None,
        verified_view.clone(),
        Vec::new(),
        Vec::new(),
    )
    .with_participant_admission_active(None);
    let mut session = RuntimeLiveSession::new_with_playing(false);
    server
        .apply_chain_linked_runtime_update(initial_prepared, &mut session)
        .unwrap();
    assert!(
        server.needs_world_service_participant_policy_refresh(),
        "transient policy observation failure must keep policy refresh armed on unchanged commits"
    );

    // Subsequent unchanged-commit refresh recovers the authenticated policy without
    // requiring a new commit.
    let recovered_prepared = PreparedChainLinkedRuntimeUpdate::service_read(
        ws_config.read_authority().ok(),
        Some(&verified_view),
        verified_view.clone(),
        Vec::new(),
        Vec::new(),
    )
    .with_participant_admission_active(Some(true));
    server
        .apply_chain_linked_runtime_update(recovered_prepared, &mut session)
        .unwrap();

    assert!(
        server.canonical_participant_admission_active(),
        "authenticated participant admission policy must survive world reconstruction and unchanged-commit recovery"
    );
    assert!(
        !server.needs_world_service_participant_policy_refresh(),
        "successful policy observation for the current commit must clear pending policy retry"
    );
    server
        .session_policy
        .register_session("player-service", &public)
        .unwrap();
    let presentation = server.project_player_gameplay(
        server.world.state(),
        None,
        super::super::control_blocking::SnapshotAudience {
            player: Some("player-service"),
            feedback: None,
            owner_view: None,
            verified: true,
        },
    );
    assert!(
        presentation
            .gameplay
            .available_actions
            .iter()
            .all(|action| action.action_id != crate::viewer::ACTION_CLAIM_FIRST_AGENT),
        "claim_first_agent must not be published when remote participant admission is active"
    );

    let request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_FIRST_AGENT.into(),
            target_agent_id: crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID.into(),
            actor_agent_id: None,
            player_id: "player-service".into(),
            public_key: None,
            auth: None,
        },
        25,
        &public,
        &private,
    );
    let err = server
        .handle_gameplay_action(request)
        .expect_err("claim_first_agent must fail fast with participant_entry_required");
    assert_eq!(err.code, "participant_entry_required");
    assert_eq!(
        err.action_id.as_deref(),
        Some(crate::viewer::ACTION_CLAIM_FIRST_AGENT)
    );
    assert_eq!(
        err.target_agent_id.as_deref(),
        Some(crate::viewer::FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
    );
}
