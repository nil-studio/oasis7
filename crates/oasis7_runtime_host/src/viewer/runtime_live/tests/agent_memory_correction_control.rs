use super::auth_actions::{
    MockHttpResponse, RuntimeLiveMockHttpServer, provider_context_response,
    spawn_runtime_live_mock_http_server_until_drop,
};
use super::*;
use crate::viewer::runtime_live::agency_control::{
    AGENCY_CONTROL_REQUEST_TYPE, AgencyControlOperation, AgencyControlRequest,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
const PLAYER_ID: &str = "agency-owner";
#[path = "agent_delegation_control_result.rs"]
mod delegation_result;
#[path = "agent_memory_correction_control_service_mode.rs"]
mod service_mode;
fn root_identity(world: &crate::runtime::World) -> String {
    world
        .execution_state_identity()
        .expect("world state identity")
        .state_root_hash
}

fn owner_server(seed: u8) -> (ViewerRuntimeLiveServer, String, String, String) {
    owner_server_with_config(
        seed,
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
}

pub(super) fn owner_server_with_config(
    seed: u8,
    config: ViewerRuntimeLiveServerConfig,
) -> (ViewerRuntimeLiveServer, String, String, String) {
    let mut server = ViewerRuntimeLiveServer::new(config).expect("runtime server");
    let agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("seed agent");
    let (public_key, private_key) = test_signer(seed);
    register_runtime_session(
        &mut server,
        PLAYER_ID,
        Some(agent_id.as_str()),
        1_000,
        public_key.as_str(),
        private_key.as_str(),
    );
    let claim = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_CLAIM_STARTER_OC.to_string(),
            target_agent_id: agent_id.clone(),
            actor_agent_id: None,
            player_id: PLAYER_ID.to_string(),
            public_key: None,
            auth: None,
        },
        1_001,
        public_key.as_str(),
        private_key.as_str(),
    );
    server
        .handle_gameplay_action(claim)
        .expect("owner starter claim accepted");
    server
        .world
        .test_world_mut()
        .step()
        .expect("apply owner starter claim");
    let mut chat = crate::viewer::AgentChatRequest {
        agent_id: agent_id.clone(),
        message: "work on the assigned task".into(),
        player_id: Some(PLAYER_ID.into()),
        public_key: Some(public_key.clone()),
        auth: None,
        intent_tick: Some(server.world.state().time),
        intent_seq: Some(1_002),
        world_id: Some(server.config.world_id.clone()),
        reorg_epoch: Some(server.reorg_epoch),
        authority_scope: Some("player_agent_chat".into()),
        replaces_intent_id: None,
        canonical_authority: None,
    };
    chat.auth = Some(
        crate::viewer::sign_agent_chat_auth_proof(&chat, 1_002, &public_key, &private_key).unwrap(),
    );
    let mut candidate = server.world.test_world().clone();
    candidate
        .record_signed_local_agent_chat(&chat, &server.current_owner_authority())
        .expect("record canonical pending owner intent");
    server.world.replace_test_world(candidate);
    let starter_claim = server
        .world
        .state()
        .starter_oc_claims
        .get(agent_id.as_str())
        .expect("signed starter OC action creates the owner claim");
    assert_eq!(starter_claim.player_id, PLAYER_ID);
    assert_eq!(
        starter_claim.public_key.as_deref(),
        Some(public_key.as_str())
    );
    let install = signed_agency_request(
        &server,
        &agent_id,
        "fixture-owner-grant",
        AgencyControlOperation::InstallDelegation {
            grant_id: "owner-grant".into(),
            object_id: agent_id.clone(),
            action_kinds: vec!["MoveAgent".into()],
            period_id: "owner-test-period".into(),
            valid_from_tick: server.world.state().time,
            valid_until_tick: server.world.state().time.saturating_add(100),
            limit_units: 4,
        },
        1_003,
        PLAYER_ID,
        &public_key,
        &private_key,
    );
    let mut candidate = server.world.test_world().clone();
    candidate
        .apply_signed_delegation_control(&install, &server.current_owner_authority())
        .expect("install exact source owner grant");
    server.world.replace_test_world(candidate);
    (server, agent_id, public_key, private_key)
}

pub(super) fn drive_provider_action(
    server: &mut ViewerRuntimeLiveServer,
    expect_failure: bool,
) -> Result<Option<String>, String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        server.llm_sidecar.request_decision();
        match server.enqueue_llm_action_from_sidecar() {
            Ok(Some(_trace)) if !expect_failure => return Ok(None),
            Err(trace) if expect_failure => {
                // Recovery/settlement failures are not the requested provider
                // disposition. Preserve their full trace instead of letting a
                // later correction-state assertion hide the first failure.
                if super::super::decision_trace::decision_trace_provider_error_retryable(&trace)
                    != Some(false)
                {
                    return Err(format!(
                        "provider did not return a typed nonretryable error: {trace:?}"
                    ));
                }
                return Ok(Some(
                    trace.llm_error.unwrap_or_else(|| "provider failed".into()),
                ));
            }
            Ok(None) => {}
            Ok(Some(trace)) => {
                return Err(format!(
                    "provider returned an action instead of failing: {trace:?}"
                ));
            }
            Err(trace) => return Err(format!("provider action failed unexpectedly: {trace:?}")),
        }
        if Instant::now() >= deadline {
            return Err("provider action did not reach its expected terminal state".into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

struct ProviderEnvironmentCleanup;

impl Drop for ProviderEnvironmentCleanup {
    fn drop(&mut self) {
        clear_runtime_provider_env();
    }
}

#[allow(clippy::too_many_arguments)]
fn signed_agency_request(
    server: &ViewerRuntimeLiveServer,
    agent_id: &str,
    request_id: &str,
    command: AgencyControlOperation,
    nonce: u64,
    player_id: &str,
    public_key: &str,
    private_key: &str,
) -> AgencyControlRequest {
    let command_value = serde_json::to_value(&command).expect("serialize command");
    let proof = crate::viewer::auth::sign_agency_control_auth_proof_for_test(
        request_id,
        player_id,
        public_key,
        agent_id,
        server.config.world_id.as_str(),
        server.reorg_epoch,
        &command_value,
        nonce,
        public_key,
        private_key,
    )
    .expect("sign typed agency control");
    AgencyControlRequest {
        frame_type: AGENCY_CONTROL_REQUEST_TYPE.to_string(),
        request_id: request_id.to_string(),
        player_id: player_id.to_string(),
        public_key: public_key.to_string(),
        agent_id: agent_id.to_string(),
        world_id: server.config.world_id.clone(),
        reorg_epoch: server.reorg_epoch,
        command,
        auth: Some(proof),
    }
}

fn current_intent(server: &ViewerRuntimeLiveServer, agent_id: &str) -> (String, String) {
    let intent = server
        .world
        .state()
        .agents
        .get(agent_id)
        .and_then(|cell| cell.intent.as_ref())
        .expect("current canonical Agent intent");
    (intent.intent_id.clone(), intent.request_digest.clone())
}

#[test]
fn owner_interrupt_cancels_only_exact_pending_intent_and_replay_is_read_only() {
    let _provider_lock = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) = owner_server(91);
    let (intent_id, request_digest) = current_intent(&server, agent_id.as_str());
    let command = AgencyControlOperation::InterruptPendingIntent {
        control_id: "interrupt-1".to_string(),
        intent_id: intent_id.clone(),
        request_digest,
        grant_id: None,
        expected_grant_revision: None,
    };
    let request = signed_agency_request(
        &server,
        agent_id.as_str(),
        "owner-interrupt-r1",
        command,
        1_002,
        PLAYER_ID,
        public_key.as_str(),
        private_key.as_str(),
    );
    let first = server.handle_agency_control_request(request.clone());
    assert_eq!(first.status, "ok", "{first:?}");
    assert_eq!(
        first.data.as_ref().unwrap()["intent"]["status"],
        "cancelled"
    );
    assert_eq!(
        first.data.as_ref().unwrap()["intent"]["reason_code"],
        "owner_interrupted_replan_required"
    );

    let after_interrupt = current_intent(&server, agent_id.as_str());
    assert_eq!(after_interrupt.0, intent_id);
    let replay = server.handle_agency_control_request(request);
    assert_eq!(replay.status, "ok", "{replay:?}");
    assert_eq!(replay.data.as_ref().unwrap()["idempotent_replay"], true);
    assert_eq!(
        replay.data.as_ref().unwrap()["intent"]["status"],
        "cancelled"
    );

    let replay_conflict = signed_agency_request(
        &server,
        agent_id.as_str(),
        "owner-interrupt-r2",
        AgencyControlOperation::InterruptPendingIntent {
            control_id: "interrupt-1".to_string(),
            intent_id,
            request_digest: "different-digest".to_string(),
            grant_id: None,
            expected_grant_revision: None,
        },
        1_003,
        PLAYER_ID,
        public_key.as_str(),
        private_key.as_str(),
    );
    let conflict = server.handle_agency_control_request(replay_conflict);
    assert_eq!(conflict.status, "error");
    assert_eq!(
        conflict.error.as_ref().unwrap().code,
        "owner_control_rejected"
    );
    assert!(
        server
            .llm_sidecar
            .validate_player_auth_nonce(PLAYER_ID, 1_003)
            .is_ok()
    );
}

#[test]
fn agency_control_owner_auth_is_bound_to_every_signed_field_and_never_mutates_on_denial() {
    let _provider_lock = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) = owner_server(92);
    let before = root_identity(server.world.test_world());
    let (intent_id, request_digest) = current_intent(&server, agent_id.as_str());
    let mut request = signed_agency_request(
        &server,
        agent_id.as_str(),
        "owner-override-r1",
        AgencyControlOperation::OverridePendingIntent {
            control_id: "override-1".to_string(),
            intent_id,
            request_digest,
            grant_id: "owner-grant".to_string(),
            expected_grant_revision: 1,
        },
        1_002,
        PLAYER_ID,
        public_key.as_str(),
        private_key.as_str(),
    );
    request.reorg_epoch = request.reorg_epoch.saturating_add(1);
    let stale = server.handle_agency_control_request(request);
    assert_eq!(stale.status, "error");
    assert_eq!(stale.error.as_ref().unwrap().code, "stale_world_position");
    assert!(
        server
            .llm_sidecar
            .validate_player_auth_nonce(PLAYER_ID, 1_002)
            .is_ok()
    );
    assert_eq!(root_identity(server.world.test_world()), before);

    let (intruder_public, intruder_private) = test_signer(93);
    register_runtime_session(
        &mut server,
        "intruder-player",
        None,
        1_100,
        intruder_public.as_str(),
        intruder_private.as_str(),
    );
    let unauthorized = signed_agency_request(
        &server,
        agent_id.as_str(),
        "intruder-inspect-r1",
        AgencyControlOperation::Inspect,
        1_101,
        "intruder-player",
        intruder_public.as_str(),
        intruder_private.as_str(),
    );
    let response = server.handle_agency_control_request(unauthorized);
    assert_eq!(response.status, "error");
    assert_eq!(
        response.error.as_ref().unwrap().code,
        "agent_control_forbidden"
    );
    assert!(
        server
            .llm_sidecar
            .validate_player_auth_nonce("intruder-player", 1_101)
            .is_ok()
    );
    assert_eq!(root_identity(server.world.test_world()), before);

    let mut forged = signed_agency_request(
        &server,
        agent_id.as_str(),
        "owner-override-r2",
        AgencyControlOperation::OverridePendingIntent {
            control_id: "override-2".to_string(),
            intent_id: current_intent(&server, agent_id.as_str()).0,
            request_digest: current_intent(&server, agent_id.as_str()).1,
            grant_id: "owner-grant".to_string(),
            expected_grant_revision: 1,
        },
        1_002,
        PLAYER_ID,
        public_key.as_str(),
        private_key.as_str(),
    );
    forged.command = AgencyControlOperation::InterruptPendingIntent {
        control_id: "forged-control".to_string(),
        intent_id: "other-intent".to_string(),
        request_digest: "other-digest".to_string(),
        grant_id: None,
        expected_grant_revision: None,
    };
    let bad_signature = server.handle_agency_control_request(forged);
    assert_eq!(bad_signature.status, "error");
    assert_eq!(
        bad_signature.error.as_ref().unwrap().code,
        "auth_proof_invalid"
    );
    assert!(
        server
            .llm_sidecar
            .validate_player_auth_nonce(PLAYER_ID, 1_002)
            .is_ok()
    );
    assert_eq!(root_identity(server.world.test_world()), before);
}

#[test]
fn inspection_and_player_snapshot_share_owner_projection_but_unauthenticated_snapshots_do_not() {
    let _provider_lock = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) = owner_server(94);
    let owner_snapshot = server.compat_snapshot(Some(PLAYER_ID));
    let owner_model = owner_snapshot
        .player_gameplay
        .as_ref()
        .and_then(|gameplay| gameplay.primary_intent.as_ref())
        .and_then(|intent| intent.agency_read_model.as_ref())
        .expect("owner projection");
    assert_eq!(owner_model.delegation_authorizations.len(), 1);
    assert_eq!(
        owner_model.delegation_authorizations[0].grant.resource_kind,
        "electricity"
    );
    assert!(owner_model.referenced_memory_context.is_none());

    let unauthed_snapshot = server.compat_snapshot(None);
    assert!(
        unauthed_snapshot
            .player_gameplay
            .as_ref()
            .and_then(|gameplay| gameplay.primary_intent.as_ref())
            .and_then(|intent| intent.agency_read_model.as_ref())
            .is_none()
    );
    assert!(
        server
            .compat_snapshot(Some("intruder-player"))
            .player_gameplay
            .as_ref()
            .and_then(|gameplay| gameplay.primary_intent.as_ref())
            .and_then(|intent| intent.agency_read_model.as_ref())
            .is_none()
    );

    // Network snapshots start anonymous. A player becomes the session
    // principal only after the existing signed session-register acknowledgement.
    let mut anonymous_session = RuntimeLiveSession::new();
    let (mut anonymous_writer, anonymous_peer) = test_writer_pair();
    server
        .handle_request(
            ViewerRequest::RequestSnapshot,
            &mut anonymous_session,
            &mut anonymous_writer,
        )
        .expect("anonymous snapshot request");
    let anonymous = read_runtime_live_snapshot(&mut BufReader::new(
        anonymous_peer.try_clone().expect("clone anonymous peer"),
    ));
    assert!(anonymous_session.current_player_id.is_none());
    assert!(
        anonymous
            .player_gameplay
            .as_ref()
            .and_then(|gameplay| gameplay.primary_intent.as_ref())
            .and_then(|intent| intent.agency_read_model.as_ref())
            .is_none()
    );

    let mut owner_session = RuntimeLiveSession::new();
    let (mut owner_writer, _) = test_writer_pair();
    let registration = signed_session_register_request(
        crate::viewer::AuthoritativeSessionRegisterRequest {
            player_id: PLAYER_ID.to_string(),
            public_key: None,
            registration_grant: None,
            auth: None,
            requested_agent_id: Some(agent_id.clone()),
            force_rebind: false,
        },
        1_003,
        public_key.as_str(),
        private_key.as_str(),
    );
    server
        .handle_request(
            ViewerRequest::AuthoritativeRecovery {
                command: AuthoritativeRecoveryCommand::RegisterSession {
                    request: registration,
                },
            },
            &mut owner_session,
            &mut owner_writer,
        )
        .expect("signed owner session registration");
    assert_eq!(owner_session.current_player_id.as_deref(), Some(PLAYER_ID));
    let (mut owner_snapshot_writer, owner_snapshot_peer) = test_writer_pair();
    server
        .handle_request(
            ViewerRequest::RequestSnapshot,
            &mut owner_session,
            &mut owner_snapshot_writer,
        )
        .expect("owner session snapshot");
    let authenticated_snapshot = read_runtime_live_snapshot(&mut BufReader::new(
        owner_snapshot_peer.try_clone().expect("clone owner peer"),
    ));
    assert!(
        authenticated_snapshot
            .player_gameplay
            .as_ref()
            .and_then(|gameplay| gameplay.primary_intent.as_ref())
            .and_then(|intent| intent.agency_read_model.as_ref())
            .is_some_and(|model| model.delegation_authorizations.len() == 1)
    );

    // A signed registration ACK establishes only its original live session.
    // Replaying that consumed ACK on a fresh connection must not set the new
    // session's private snapshot identity.
    let registration_replay = signed_session_register_request(
        crate::viewer::AuthoritativeSessionRegisterRequest {
            player_id: PLAYER_ID.to_string(),
            public_key: None,
            registration_grant: None,
            auth: None,
            requested_agent_id: Some(agent_id.clone()),
            force_rebind: false,
        },
        1_003,
        public_key.as_str(),
        private_key.as_str(),
    );
    let mut replay_session = RuntimeLiveSession::new();
    let (mut replay_writer, replay_peer) = test_writer_pair();
    server
        .handle_request(
            ViewerRequest::AuthoritativeRecovery {
                command: AuthoritativeRecoveryCommand::RegisterSession {
                    request: registration_replay,
                },
            },
            &mut replay_session,
            &mut replay_writer,
        )
        .expect("replayed registration is reported as a protocol error");
    assert!(replay_session.current_player_id.is_none());
    assert!(matches!(
        read_runtime_live_response(&mut BufReader::new(
            replay_peer.try_clone().expect("clone replay peer"),
        )),
        ViewerResponse::AuthoritativeRecoveryError { .. }
    ));
    let (mut replay_snapshot_writer, replay_snapshot_peer) = test_writer_pair();
    server
        .handle_request(
            ViewerRequest::RequestSnapshot,
            &mut replay_session,
            &mut replay_snapshot_writer,
        )
        .expect("anonymous replay connection snapshot");
    let replay_snapshot = read_runtime_live_snapshot(&mut BufReader::new(
        replay_snapshot_peer
            .try_clone()
            .expect("clone replay snapshot peer"),
    ));
    assert!(
        replay_snapshot
            .player_gameplay
            .as_ref()
            .and_then(|gameplay| gameplay.primary_intent.as_ref())
            .and_then(|intent| intent.agency_read_model.as_ref())
            .is_none()
    );

    let inspect = signed_agency_request(
        &server,
        agent_id.as_str(),
        "owner-inspect-r1",
        AgencyControlOperation::Inspect,
        1_004,
        PLAYER_ID,
        public_key.as_str(),
        private_key.as_str(),
    );
    let response = server.handle_agency_control_request(inspect.clone());
    assert_eq!(response.status, "ok", "{response:?}");
    let data = response.data.as_ref().unwrap();
    assert_eq!(
        data["agency"]["delegation_authorizations"][0]["grant"]["resource_kind"],
        "electricity"
    );
    assert_eq!(
        data["player_gameplay"]["primary_intent"]["agency_read_model"]["delegation_authorizations"],
        data["agency"]["delegation_authorizations"]
    );
    assert!(data["agency"].get("private_prompt").is_none());
    assert!(data["agency"].get("raw_trace").is_none());

    // The exact-tag control path does not establish a session identity. A
    // replay from a fresh session fails nonce validation and cannot make the
    // following ordinary snapshot owner-private.
    let replay = server.handle_agency_control_request(inspect);
    assert_eq!(replay.status, "error");
    assert_eq!(replay.error.as_ref().unwrap().code, "auth_nonce_replay");
    let mut session = RuntimeLiveSession::new();
    let (mut writer, peer) = test_writer_pair();
    server
        .handle_request(ViewerRequest::RequestSnapshot, &mut session, &mut writer)
        .expect("fresh connection snapshot");
    let snapshot = read_runtime_live_snapshot(&mut BufReader::new(
        peer.try_clone().expect("clone test peer"),
    ));
    assert!(session.current_player_id.is_none());
    assert!(
        snapshot
            .player_gameplay
            .as_ref()
            .and_then(|gameplay| gameplay.primary_intent.as_ref())
            .and_then(|intent| intent.agency_read_model.as_ref())
            .is_none()
    );
}

#[test]
fn inaccessible_or_stale_memory_correction_does_not_consume_nonce_or_change_runtime() {
    let _provider_lock = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) = owner_server(95);
    let before = root_identity(server.world.test_world());
    let correction = signed_agency_request(
        &server,
        agent_id.as_str(),
        "owner-memory-correction-r1",
        AgencyControlOperation::CorrectMemory {
            correction_id: "correction-1".to_string(),
            target_memory_id: "unreferenced-memory".to_string(),
            expected_revision: 0,
            replacement_summary: "corrected memory summary".to_string(),
        },
        1_002,
        PLAYER_ID,
        public_key.as_str(),
        private_key.as_str(),
    );
    let response = server.handle_agency_control_request(correction);
    assert_eq!(response.status, "error");
    assert_eq!(
        response.error.as_ref().unwrap().code,
        "memory_context_unavailable"
    );
    assert!(
        server
            .llm_sidecar
            .validate_player_auth_nonce(PLAYER_ID, 1_002)
            .is_ok()
    );
    assert_eq!(root_identity(server.world.test_world()), before);
    let owner_corrections = server
        .llm_sidecar
        .agent_memory_corrections(agent_id.as_str());
    assert!(owner_corrections.is_empty());
    let public = server.compat_snapshot(Some(PLAYER_ID));
    assert!(
        public
            .player_gameplay
            .as_ref()
            .and_then(|gameplay| gameplay.primary_intent.as_ref())
            .and_then(|intent| intent.agency_read_model.as_ref())
            .is_some_and(|model| model.memory_corrections.is_empty())
    );

    // A different player cannot use the authenticated endpoint's client
    // identity to inspect or modify the target Agent's private memory.
    let (other_public, other_private) = test_signer(96);
    register_runtime_session(
        &mut server,
        "other-owner",
        None,
        1_200,
        other_public.as_str(),
        other_private.as_str(),
    );
    let other_write = signed_agency_request(
        &server,
        agent_id.as_str(),
        "other-memory-correction-r1",
        AgencyControlOperation::CorrectMemory {
            correction_id: "other-correction".to_string(),
            target_memory_id: "unreferenced-memory".to_string(),
            expected_revision: 0,
            replacement_summary: "attempted private edit".to_string(),
        },
        1_201,
        "other-owner",
        other_public.as_str(),
        other_private.as_str(),
    );
    let rejected = server.handle_agency_control_request(other_write);
    assert_eq!(rejected.status, "error");
    assert_eq!(
        rejected.error.as_ref().unwrap().code,
        "agent_control_forbidden"
    );
    assert!(
        server
            .llm_sidecar
            .validate_player_auth_nonce("other-owner", 1_201)
            .is_ok()
    );
    assert!(
        server
            .llm_sidecar
            .agent_memory_corrections(agent_id.as_str())
            .is_empty()
    );
}

#[test]
fn agency_control_parser_rejects_wrong_frame_and_unknown_fields() {
    use crate::viewer::runtime_live::agency_control::{
        ParsedAgencyControlFrame, parse_agency_control_frame,
    };

    assert!(matches!(
        parse_agency_control_frame(r#"{"type":"viewer_request"}"#),
        ParsedAgencyControlFrame::NotAgencyControl
    ));
    let malformed = parse_agency_control_frame(
        r#"{"type":"agency_control_request","request_id":"r1","unexpected":true}"#,
    );
    assert!(matches!(malformed, ParsedAgencyControlFrame::Invalid(_)));
}

#[path = "agent_memory_correction_control_reload.rs"]
mod reload_tests;
