use super::*;
use crate::runtime::{AgentCell, CapabilityAuthorizationEvent, WorldEvent, WorldEventBody};
use crate::world_service::verified_view::ReadEvidencePolicy;
use oasis7_client_api::world_service::{
    ReadWorldViewRequest, ReadWorldViewResponse, WORLD_SERVICE_CONTRACT_VERSION,
};

const PUBLISHER: &str = "service-publisher";
const PLAYER: &str = "social-owner";

fn publish(server: &mut ViewerRuntimeLiveServer, key: &str, scope: &str, visible_id: u64) {
    let mut config = super::super::mock_http::test_world_service_config(
        "http://127.0.0.1:1",
        &server.config.world_id,
    );
    config.max_response_bytes = 2 * 1024 * 1024;
    server.config.world_service = Some(config.clone());
    let base = super::super::periodic_connection_lifecycle::verified_service_view(server);
    let mut projection = base.projection().clone();
    projection.state.agents.insert(
        PUBLISHER.into(),
        AgentCell::new(
            crate::models::AgentState::new(PUBLISHER, crate::GeoPos::new(1, 2, 3)),
            0,
        ),
    );
    projection.state.starter_oc_claims.insert(PUBLISHER.into(), serde_json::from_value(serde_json::json!({
        "agent_id": PUBLISHER, "player_id": PLAYER, "public_key": key, "amount": 0, "claimed_at": 0
    })).unwrap());
    let visible = WorldEvent {
        id: visible_id,
        time: base.logical_tick(),
        caused_by: None,
        body: WorldEventBody::SnapshotCreated(crate::runtime::SnapshotMeta { journal_len: 1 }),
    };
    let hidden = WorldEvent {
        id: visible_id + 1,
        body: WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::WorldServiceIntentRecorded {
                key: "private".into(),
                record: serde_json::json!({"request":{"signed_payload":{"kind":"agent_chat"}}}),
            },
        ),
        ..visible.clone()
    };
    projection.events = vec![visible, hidden];
    config.scope_id = scope.into();
    let mut response = ReadWorldViewResponse {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        formal_profile: None,
        formal_proof: None,
        execution_evidence_scope: None,
        version: base.version().clone(),
        logical_tick: base.logical_tick(),
        continuation: base.continuation().clone(),
        view: projection,
    };
    response.version.visibility_scope = scope.into();
    response.continuation.scope_id = scope.into();
    response.continuation.sequence = 2;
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
    let view = super::super::super::world_view_source::tests::authenticated_fixture_view(
        response,
        &request,
        &config,
        ReadEvidencePolicy::Ordinary,
    );
    server.config.world_service = Some(config);
    server.last_chain_committed_height = view.version().commit.position;
    server.install_test_recovery_view(view);
}

#[test]
fn social_fact_quote_binds_publisher_stock_and_evidence_to_one_publication() {
    let _guard = lock_test_llm_env();
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    server.config.world_id = "social-quote-fixture".into();
    let local = server
        .world
        .test_world()
        .journal()
        .events
        .first()
        .unwrap()
        .id;
    let visible = local + 1_000;
    let (key, secret) = test_signer(102);
    publish(&mut server, &key, "public", visible);
    register_runtime_session(&mut server, PLAYER, Some(PUBLISHER), 1, &key, &secret);
    let request =
        |id| signed_publish_social_fact_quote_request(PUBLISHER, id, PLAYER, 2, &key, &secret);

    assert!(!server.world.state().agents.contains_key(PUBLISHER));
    let quote = server
        .handle_publish_social_fact_quote(request(visible))
        .unwrap();
    assert_eq!(quote.actor_id, PUBLISHER);
    for id in [local, visible + 1] {
        let error = server
            .handle_publish_social_fact_quote(request(id))
            .unwrap_err();
        assert_eq!(
            error.message,
            format!("quote_publish_social_fact rejected: social evidence event missing: {id}")
        );
    }

    publish(&mut server, &key, "agent:service-publisher", visible);
    assert_eq!(
        server
            .handle_publish_social_fact_quote(request(visible))
            .unwrap(),
        quote
    );
    let denied = |server: &mut ViewerRuntimeLiveServer| {
        let error = server
            .handle_publish_social_fact_quote(request(visible))
            .unwrap_err();
        assert_eq!(error.code, "player_agent_binding_required");
        assert!(error.target_agent_id.is_none());
    };
    publish(&mut server, &key, "agent:other", visible);
    denied(&mut server);
    publish(&mut server, &test_signer(103).0, "public", visible);
    denied(&mut server);
    publish(&mut server, &key, "public", visible);
    let config = server.config.world_service.clone();
    server
        .config
        .world_service
        .as_mut()
        .unwrap()
        .read_private_key_hex = test_signer(104).1;
    denied(&mut server);
    server.config.world_service = config;
    server.last_chain_committed_height += 1;
    denied(&mut server);
    server.last_chain_committed_height -= 1;
    server.verified_world_view = None;
    denied(&mut server);
}
