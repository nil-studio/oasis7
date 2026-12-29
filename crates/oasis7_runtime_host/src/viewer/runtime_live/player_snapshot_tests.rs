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
fn player_frame_and_recovery_ignore_same_tick_mirror_drift() {
    let mut server = fixture();
    let mut session = negotiate(&mut server);
    let mut mirror = server.world.state().clone();
    mirror.agents.remove("a");
    server
        .world
        .replace_test_world(crate::world::new_with_state(mirror));
    let first = request(&mut server, &mut session, ViewerRequest::RequestSnapshot);
    assert_eq!(
        first[0]["snapshot"]["model"]["agents"]["a"]["pos"]["x_cm"],
        10
    );
    assert_eq!(first[1]["type"], "authoritative_recovery_ack");
    let view = server.published_verified_service_view().unwrap();
    assert_eq!(
        first[1]["ack"]["snapshot_hash"],
        view.version().commit.state_root_ref
    );
    assert_eq!(first[1]["ack"]["log_cursor"], view.continuation().sequence);
    let scope = request(
        &mut server,
        &mut session,
        ViewerRequest::RequestScopeSnapshot {
            request_generation: "same-cut".into(),
        },
    );
    assert_eq!(scope[0]["snapshot"]["model"], first[0]["snapshot"]["model"]);
    assert!(!server.world.state().agents.contains_key("a"));
    let mut old = RuntimeLiveSession::new();
    old.subscribed.insert(ViewerStream::Snapshot);
    let full = request(&mut server, &mut old, ViewerRequest::RequestSnapshot);
    assert_eq!(full[1]["error"]["code"], "source_unavailable");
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
        let scoped = matches!(request_kind, ViewerRequest::RequestScopeSnapshot { .. });
        let responses = request(&mut server, &mut session, request_kind);
        assert_eq!(
            responses[0]
                .get("request_generation")
                .and_then(Value::as_str),
            scoped.then_some("try")
        );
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
    let audience = server.snapshot_audience(&mut session);
    let prepared = server.prepare_session_snapshot(audience).unwrap();
    let owner = server.player_frame(
        &prepared.view.projection().state,
        &prepared.gameplay,
        Some(("owner", "a", "own-key")),
    );
    assert_eq!(owner["model"]["agent_player_bindings"]["a"], "owner");
    assert_eq!(
        owner["model"]["agent_prompt_profiles"]["a"]["long_term_goal_override"],
        "owner-goal"
    );
    assert!(!owner.to_string().contains("hidden-plan"));
    let public = server.player_frame(&prepared.view.projection().state, &prepared.gameplay, None);
    assert_eq!(public["model"]["agent_prompt_profiles"], json!({}));
    assert_eq!(
        public["model"]["agent_player_public_key_bindings"],
        json!({})
    );
    assert!(!public.to_string().contains("owner-goal"));
    assert_eq!(public["model"]["agent_execution_debug_contexts"], json!({}));
    let mut stale = prepared;
    stale.owner = Some(("former-owner".into(), "a".into()));
    let mut wire = Vec::new();
    server
        .write_player_snapshot(&mut wire, stale, None)
        .unwrap();
    let rejected: Value = serde_json::from_slice(&wire).unwrap();
    assert_eq!(
        rejected["snapshot"]["model"]["agent_prompt_profiles"],
        json!({})
    );
}

#[test]
fn manufactured_profiles_require_the_current_root_and_key() {
    let derived = ResolvedAgentOwnerV1 {
        primary_agent_id: "primary".into(),
        player_id: "p".into(),
        public_key: Some("new".into()),
        source_id: "claim".into(),
        generation: 2,
    };
    assert!(same_owner(&derived, "p", "primary", "new"));
    assert!(!same_owner(&derived, "p", "primary", "old"));
    assert!(!same_owner(&derived, "p", "former", "new"));
    assert!(!same_owner(&derived, "other", "primary", "new"));
}

#[test]
fn contract_and_probe_status_do_not_expose_provider_details() {
    let context = oasis7_simulator::AgentExecutionDebugContext {
        execution_mode: Some("contract".into()),
        provider_check_status: Some("unreachable".into()),
        provider_check_error: Some("private-error".into()),
        provider_config_ref: Some("private-path".into()),
        provider_check_fallback_reason: Some("private-reason".into()),
        ..Default::default()
    };
    let data = owner_diagnostics(&context);
    assert_eq!(data["execution_mode"], "contract");
    assert_eq!(data["provider_check_status"], "unreachable");
    assert!(!data.to_string().contains("private"));
}

#[test]
fn published_card_selects_a_factory_with_byproducts_and_omits_source_records() {
    let mut server = fixture();
    let mut session = negotiate(&mut server);
    let audience = server.snapshot_audience(&mut session);
    let prepared = server.prepare_session_snapshot(audience).unwrap();
    let mut state =
        crate::viewer::runtime_live::request_dispatch::published_spatial_records::tests::state();
    let mut empty = state.factories["factory"].clone();
    empty.factory_id = "a-first".into();
    empty.output_ledger = MaterialLedgerId::site("empty");
    state.factories.insert(empty.factory_id.clone(), empty);
    state
        .material_ledgers
        .entry(MaterialLedgerId::site("site"))
        .or_default()
        .insert("slag".into(), 8);
    let frame = server.player_frame(&state, &prepared.gameplay, None);
    let card = &frame["player_gameplay"]["factory_capability_backpressure"];
    assert_eq!(card["factory_id"], "factory");
    assert_eq!(card["occupancy"][0]["committed_total"], 8);
    let comparison = &card["clearance_comparisons"][0];
    assert_eq!(comparison["available_amount"], 8);
    assert_eq!(
        comparison["clear_to_sink_quote"],
        json!({"electricity_cost":4})
    );
    assert_eq!(
        comparison["slag_subgrade_backfill_quote"],
        json!({"slag_required":8,"structural_frame_offset":2})
    );
    for key in [
        "factories",
        "material_ledgers",
        "pending_recipe_jobs",
        "module_states",
    ] {
        assert!(frame["runtime_snapshot"]["state"].get(key).is_none());
    }
}

#[test]
fn world_service_claim_snapshot_ignores_local_world_epoch_length_ticks() {
    let (mut server, public_key) =
        crate::viewer::runtime_live::world_view_source::tests::owned_fixture();
    let mut state = server
        .published_verified_service_view()
        .expect("published service view")
        .projection()
        .state
        .clone();
    state.time = 240;
    server
        .session_policy
        .register_session("owner", &public_key)
        .expect("register session");
    server
        .llm_sidecar
        .agent_player_bindings
        .insert("a".into(), "owner".into());
    server
        .world
        .test_world_mut()
        .set_governance_execution_policy(crate::runtime::GovernanceExecutionPolicy {
            epoch_length_ticks: 1,
            ..crate::runtime::GovernanceExecutionPolicy::default()
        })
        .expect("mutate disposable local world policy");

    // In WorldService mode, disposable self.world policy drift must not leak into claim epochs.
    let service = server.project_player_gameplay(
        &state,
        server.published_verified_service_view(),
        super::control_blocking::SnapshotAudience {
            player: Some("owner"),
            feedback: None,
            owner_view: None,
            verified: true,
        },
    );
    assert_eq!(
        service
            .gameplay
            .agent_claim
            .as_ref()
            .expect("service claim snapshot")
            .current_epoch,
        240 / crate::runtime::GovernanceExecutionPolicy::default().epoch_length_ticks
    );

    // In offline mode, the local world's governance_execution_policy applies.
    server.config.world_service = None;
    server.world.sync_mode(false);
    let offline = server.project_player_gameplay(
        &state,
        None,
        super::control_blocking::SnapshotAudience {
            player: Some("owner"),
            feedback: None,
            owner_view: None,
            verified: false,
        },
    );
    assert_eq!(
        offline
            .gameplay
            .agent_claim
            .as_ref()
            .expect("offline claim snapshot")
            .current_epoch,
        240
    );
}
