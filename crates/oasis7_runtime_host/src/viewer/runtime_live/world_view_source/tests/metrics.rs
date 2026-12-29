use super::public_history::{edited_view, install_fixture_history};
use super::*;
use oasis7_simulator::RuntimePerfHealth;

fn metrics_only() -> RuntimeLiveSession {
    let mut session = RuntimeLiveSession::new();
    session.subscribed.insert(ViewerStream::Metrics);
    session
}

fn assert_unavailable(server: &mut ViewerRuntimeLiveServer) {
    let responses = initial_snapshot_responses(server, ViewerStream::Metrics);
    assert!(matches!(responses.as_slice(),
        [ViewerResponse::AuthoritativeRecoveryError { error }] if error.code == "source_unavailable"
    ));
    let mut bytes = Vec::new();
    server
        .emit_background_play_snapshot(&mut metrics_only(), &mut bytes)
        .unwrap();
    assert!(bytes.is_empty());
}

#[test]
fn subscribed_service_sample_uses_neither_filtered_events_nor_local_journal() {
    let mut server = fixture();
    server
        .world
        .test_world_mut()
        .submit_action(RuntimeAction::RegisterAgent {
            agent_id: "local-agent".into(),
            pos: crate::GeoPos::new(1, 2, 3),
        });
    server.world.test_world_mut().step().unwrap();
    assert!(!server.world.test_world().journal().events.is_empty());
    let view = edited_view(&server, |reply| {
        reply.logical_tick = server.world.state().time;
        reply.view.state = server.world.state().clone();
    });
    server.install_test_recovery_view(view);
    install_fixture_history(&mut server, &[1, 2], "with-history", 1);

    let first = initial_snapshot_responses(&mut server, ViewerStream::Metrics);
    let [
        ViewerResponse::Metrics {
            time: Some(tick),
            metrics,
        },
    ] = first.as_slice()
    else {
        panic!("expected one service metric response");
    };
    assert_eq!(*tick, server.world.state().time);
    assert_eq!(metrics.total_ticks, *tick);
    assert_eq!(metrics.total_agents, server.world.state().agents.len());
    assert_eq!(metrics.agents_active, metrics.total_agents);
    assert_eq!(metrics.total_actions, 0);
    assert_eq!(metrics.runtime_perf.health, RuntimePerfHealth::Unknown);

    let mut session = metrics_only();
    let mut bytes = Vec::new();
    server
        .emit_background_play_snapshot(&mut session, &mut bytes)
        .unwrap();
    let response: ViewerResponse = serde_json::from_slice(&bytes).unwrap();
    let ViewerResponse::Metrics {
        metrics: repeat, ..
    } = response
    else {
        panic!("expected subscribed metric sample");
    };
    assert_eq!(&repeat, metrics);
    session.subscribed.clear();
    assert!(runtime_metrics(&server, &session).is_none());
    bytes.clear();
    server
        .emit_background_play_snapshot(&mut session, &mut bytes)
        .unwrap();
    assert!(bytes.is_empty());
}

#[test]
fn metrics_cannot_use_an_unpublished_or_displaced_source() {
    let mut server = fixture();
    let original = server.verified_world_view.clone().unwrap();
    assert!(runtime_metrics(&server, &metrics_only()).is_some());
    for fault in [
        "unpublished-root",
        "unpublished-continuation",
        "newer-owner-revoked",
    ] {
        replace_session_view_from_provider_read(&mut server, fault);
        assert_unavailable(&mut server);
        server.replace_working_service_view(original.clone());
        assert!(runtime_metrics(&server, &metrics_only()).is_some());
    }
    server
        .config
        .world_service
        .as_mut()
        .unwrap()
        .read_private_key_hex = hex::encode([8; 32]);
    assert_unavailable(&mut server);
    server.config.world_service = None;
    server.world.sync_mode(false);
    assert_unavailable(&mut server);
}

#[test]
fn metrics_reject_same_cursor_count_changes_and_installation_drift() {
    let mut server = fixture();
    let initial = server.world.state().clone();
    let changed = edited_view(&server, |reply| reply.view.state.agents.clear());
    server.replace_working_service_view(changed.clone());
    assert_unavailable(&mut server);
    // A matching local mutation cannot republish the changed count.
    server
        .world
        .replace_test_world(crate::world::new_with_state(
            changed.projection().state.clone(),
        ));
    assert_unavailable(&mut server);
    server.install_test_recovery_view(changed);
    assert_eq!(server.published_metric_counts(), Some((initial.time, 0)));
    server
        .world
        .replace_test_world(crate::world::new_with_state(initial));
    assert_unavailable(&mut server);
    let mut drift = server
        .verified_world_view
        .as_ref()
        .unwrap()
        .projection()
        .state
        .clone();
    drift.time += 1;
    server
        .world
        .replace_test_world(crate::world::new_with_state(drift));
    assert_unavailable(&mut server);
    server.verified_world_view = None;
    assert_unavailable(&mut server);
}

#[test]
fn local_metrics_keep_the_existing_journal_and_subscription_contract() {
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    server
        .world
        .test_world_mut()
        .submit_action(RuntimeAction::RegisterAgent {
            agent_id: "local-agent".into(),
            pos: crate::GeoPos::new(1, 2, 3),
        });
    server.world.test_world_mut().step().unwrap();
    assert!(!server.world.test_world().journal().events.is_empty());
    assert!(runtime_metrics(&server, &RuntimeLiveSession::new()).is_none());
    let replies = initial_snapshot_responses(&mut server, ViewerStream::Metrics);
    let [
        ViewerResponse::Metrics {
            time: Some(tick),
            metrics,
        },
    ] = replies.as_slice()
    else {
        panic!("expected one local metric response");
    };
    assert_eq!(*tick, server.world.state().time);
    assert_eq!(
        metrics.total_actions,
        server.world.test_world().journal().len() as u64
    );
}
