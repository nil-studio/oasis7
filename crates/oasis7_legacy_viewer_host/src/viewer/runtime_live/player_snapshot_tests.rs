use super::*;
use crate::viewer::runtime_live::world_view_source::tests::fixture;

fn request(
    server: &mut ViewerRuntimeLiveServer,
    session: &mut RuntimeLiveSession,
    request: ViewerRequest,
) -> Vec<Value> {
    let mut wire = Vec::new();
    server
        .handle_request_with_chain_prime(request, session, &mut wire, Some(Ok(())))
        .unwrap();
    String::from_utf8(wire)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn negotiate(server: &mut ViewerRuntimeLiveServer) -> RuntimeLiveSession {
    let mut session = RuntimeLiveSession::new();
    let hello = request(
        server,
        &mut session,
        ViewerRequest::HelloV2 {
            client: "browser".into(),
            version: VIEWER_PROTOCOL_VERSION,
            capabilities: vec![CAPABILITY.into()],
        },
    );
    assert_eq!(hello[0]["capabilities"], json!([CAPABILITY]));
    session.subscribed.insert(ViewerStream::Snapshot);
    session
}

#[test]
fn negotiated_first_frame_scope_and_reconnect_keep_their_own_format() {
    let mut server = fixture();
    let mut session = negotiate(&mut server);
    server
        .llm_sidecar
        .agent_player_bindings
        .insert("a".into(), "other-owner".into());
    server
        .llm_sidecar
        .player_auth_last_nonce
        .insert("unrelated-player".into(), 42);
    let first = request(&mut server, &mut session, ViewerRequest::RequestSnapshot);
    assert_eq!(first[0]["type"], "snapshot");
    assert_eq!(first[1]["type"], "authoritative_recovery_ack");
    let frame = &first[0]["snapshot"];
    assert_eq!(frame["model"]["agents"]["a"]["pos"]["x_cm"], 10);
    assert!(frame["player_gameplay"].is_object());
    assert_eq!(frame["model"]["agent_player_bindings"], json!({}));
    assert!(!frame.to_string().contains("unrelated-player"));
    assert!(frame["runtime_snapshot"]["state"].get("agents").is_none());
    assert!(frame.get("chain_resource_manifest").is_none());
    oasis7_viewer_codec::decode_client_viewer_response(&first[0]).unwrap();
    let scope = request(
        &mut server,
        &mut session,
        ViewerRequest::RequestScopeSnapshot {
            request_generation: "fresh".into(),
        },
    );
    assert_eq!(scope[0]["request_generation"], "fresh");
    assert_eq!(scope[0]["snapshot"]["model"], frame["model"]);
    oasis7_viewer_codec::decode_client_viewer_response(&scope[0]).unwrap();

    let mut old = RuntimeLiveSession::new();
    old.subscribed.insert(ViewerStream::Snapshot);
    let full = request(&mut server, &mut old, ViewerRequest::RequestSnapshot);
    assert!(full[0]["snapshot"]["runtime_snapshot"]["state"]["agents"].is_object());
    assert_eq!(
        full[0]["snapshot"]["player_gameplay"],
        frame["player_gameplay"]
    );
    assert_eq!(full[1], first[1]);
}

#[test]
fn service_loss_never_downgrades_a_negotiated_snapshot_to_the_mirror() {
    let mut server = fixture();
    let mut session = negotiate(&mut server);
    server.verified_world_view = None;
    for request_kind in [
        ViewerRequest::RequestSnapshot,
        ViewerRequest::RequestScopeSnapshot {
            request_generation: "try".into(),
        },
    ] {
        let responses = request(&mut server, &mut session, request_kind);
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0]["error"]["code"], "source_unavailable");
        assert!(session.last_world_service_snapshot.is_none());
    }
}

#[test]
fn only_authorized_profiles_are_visible_and_short_term_goals_never_cross_the_wire() {
    let mut server = fixture();
    let mut profile = oasis7_simulator::AgentPromptProfile::for_agent("a");
    profile.short_term_goal_override = Some("hidden-plan".into());
    profile.long_term_goal_override = Some("owner-goal".into());
    server
        .llm_sidecar
        .prompt_profiles
        .insert("a".into(), profile);
    let mut session = negotiate(&mut server);
    let prepared = server.prepare_session_snapshot(&mut session);
    let owner = server.player_frame(&prepared, Some(("owner", "a", "own-key")));
    assert_eq!(owner["model"]["agent_player_bindings"]["a"], "owner");
    assert_eq!(
        owner["model"]["agent_prompt_profiles"]["a"]["long_term_goal_override"],
        "owner-goal"
    );
    assert!(!owner.to_string().contains("hidden-plan"));
    let public = server.player_frame(&prepared, None);
    assert_eq!(public["model"]["agent_prompt_profiles"], json!({}));
    assert_eq!(
        public["model"]["agent_player_public_key_bindings"],
        json!({})
    );
    assert!(!public.to_string().contains("owner-goal"));
}
