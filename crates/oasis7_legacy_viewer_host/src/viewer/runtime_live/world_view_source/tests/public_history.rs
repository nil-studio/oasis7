use super::*;
use crate::viewer::WorldFeedStatus;

#[test]
fn missing_public_history_with_verified_nonzero_cursor_is_unavailable() {
    let server = fixture();
    assert!(
        server
            .verified_world_view
            .as_ref()
            .unwrap()
            .projection()
            .events
            .is_empty()
    );
    assert_eq!(
        server.public_world_feed(None, 50).status,
        WorldFeedStatus::Unavailable
    );
}

pub(super) fn install_fixture_history(
    server: &mut ViewerRuntimeLiveServer,
    ids: &[u64],
    revision: &str,
    permission: u64,
) {
    let view = edited_view(server, |reply| {
        reply.version.projection_revision = revision.into();
        reply.version.commit.binding.permission_generation = permission;
        reply.continuation.sequence = ids.last().copied().unwrap_or(0);
        reply.continuation.commit = reply.version.commit.clone();
        reply.view.events = ids
            .iter()
            .map(|id| crate::runtime::WorldEvent {
                id: *id,
                time: *id,
                caused_by: None,
                body: crate::runtime::WorldEventBody::SnapshotCreated(
                    crate::runtime::SnapshotMeta {
                        journal_len: *id as usize,
                    },
                ),
            })
            .collect();
    });
    publish(server, view);
}

#[test]
fn public_history_cursor_survives_new_projection_but_rejects_permission_change() {
    let mut server = fixture();
    install_fixture_history(&mut server, &[1], "first", 1);
    let first = server.public_world_feed(None, 50);
    assert_eq!(first.status, WorldFeedStatus::Ready);
    install_fixture_history(&mut server, &[1, 2], "changed-content-digest", 1);
    let next = server.public_world_feed(Some(&first.cursor), 50);
    assert_eq!(next.status, WorldFeedStatus::Replay);
    assert_eq!(
        next.events
            .iter()
            .map(|event| event.event_seq)
            .collect::<Vec<_>>(),
        vec![2]
    );
    install_fixture_history(&mut server, &[1, 2], "changed-content-digest", 2);
    assert_eq!(
        server.public_world_feed(Some(&next.cursor), 50).status,
        WorldFeedStatus::Gap
    );
}

fn publish(server: &mut ViewerRuntimeLiveServer, view: VerifiedWorldView) {
    server
        .install_published_recovery_view(view, &server.world.snapshot())
        .unwrap();
}

fn require_unavailable(server: &ViewerRuntimeLiveServer) {
    let feed = server.public_world_feed(None, 50);
    assert_eq!(feed.status, WorldFeedStatus::Unavailable);
    assert!(feed.events.is_empty());
}

#[test]
fn public_history_requires_publication_even_at_the_same_tick() {
    for fault in [
        "unpublished-branch",
        "unpublished-root",
        "newer-owner-revoked",
    ] {
        let mut server = fixture();
        install_fixture_history(&mut server, &[1], "first", 1);
        let original = server.verified_world_view.clone().unwrap();
        replace_session_view_from_provider_read(&mut server, fault);
        require_unavailable(&server);
        server.replace_working_service_view(original);
        assert_eq!(
            server.public_world_feed(None, 50).status,
            WorldFeedStatus::Ready
        );
    }

    let mut server = fixture();
    install_fixture_history(&mut server, &[1], "first", 1);
    server.last_chain_committed_height += 1;
    require_unavailable(&server);
    server.last_chain_committed_height -= 1;
    let mut drift = server.world.state().clone();
    drift.time += 1;
    server.world = oasis7_runtime_host::world::new_with_state(drift);
    require_unavailable(&server);
}

pub(super) fn edited_view(
    server: &ViewerRuntimeLiveServer,
    edit: impl FnOnce(&mut ReadWorldViewResponse<WorldServiceProjection>),
) -> VerifiedWorldView {
    let config = server.config.world_service.as_ref().unwrap();
    let old = server.verified_world_view.as_ref().unwrap();
    let mut response = ReadWorldViewResponse {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        formal_profile: None,
        formal_proof: None,
        execution_evidence_scope: None,
        version: old.version().clone(),
        logical_tick: old.logical_tick(),
        continuation: old.continuation().clone(),
        view: old.projection().clone(),
    };
    edit(&mut response);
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
    authenticated_fixture_view(response, &request, config, ReadEvidencePolicy::Ordinary)
}

#[test]
fn same_cursor_provider_read_cannot_rewrite_published_history_or_crisis_authority() {
    let mut server = fixture();
    install_fixture_history(&mut server, &[1], "first", 1);
    let original = server.verified_world_view.clone().unwrap();
    let event = edited_view(&server, |reply| reply.view.events[0].time += 1);
    let crisis = edited_view(&server, |reply| {
        reply.view.state.crises.insert(
            "x".into(),
            crate::runtime::CrisisState::spawned("x", "power_shortage", 2, 10, 0),
        );
    });
    for replacement in [event, crisis] {
        server.replace_working_service_view(replacement.clone());
        require_unavailable(&server);
        server.replace_working_service_view(replacement);
        require_unavailable(&server);
        server.replace_working_service_view(original.clone());
        assert_eq!(
            server.public_world_feed(None, 50).status,
            WorldFeedStatus::Ready
        );
    }
}

#[test]
fn public_history_cursor_is_partitioned_by_reader_stream_and_era() {
    let mut server = fixture();
    install_fixture_history(&mut server, &[1], "first", 1);
    for fault in ["stream", "era", "reader"] {
        let first = server.public_world_feed(None, 50);
        assert_eq!(first.status, WorldFeedStatus::Ready);
        if fault == "reader" {
            server
                .config
                .world_service
                .as_mut()
                .unwrap()
                .read_private_key_hex = hex::encode([8; 32]);
            require_unavailable(&server);
        }
        let view = edited_view(&server, |reply| match fault {
            "stream" => reply.continuation.stream_id.push_str("-next"),
            "era" => reply.continuation.era += 1,
            _ => {}
        });
        publish(&mut server, view);
        let gap = server.public_world_feed(Some(&first.cursor), 50);
        assert_eq!(gap.status, WorldFeedStatus::Gap);
        assert!(gap.events.is_empty() && gap.snapshot_reload_required);
    }
}
