use super::*;
use crate::formal_read_fixtures as fixtures;
use crate::world_service::{
    SignedReadRequest, authority, client::FormalReadTrustConfigV1,
    formal_projection::ProjectionAudienceV1, formal_read::*, projection::WorldServiceProjection,
};
use fixtures::*;
use oasis7_client_api::world_service::*;
use oasis7_distfs::controlled_authority::formal::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};
fn response(
    world: &oasis7_runtime::World,
    anchor: &VerifiedFormalReadAnchorV1,
    history: FormalReadHistoryV1,
) -> (
    ReadWorldViewRequest,
    ReadWorldViewResponse<WorldServiceProjection>,
) {
    let view = projection(world);
    let commit = commit_ref(anchor, &view);
    let cache = FormalReadVerifier::new(
        &InitialActivationTrustV1 {
            issuer_public_key: public(9),
            world: anchor.authority().definition().world.test_world().clone(),
            initial_state_root: anchor.initial_certificate().body.initial_state_root.clone(),
            governing_manifest_digest: anchor
                .initial_certificate()
                .body
                .governing_manifest_digest
                .clone(),
            recovery_policy_digest: anchor.authority().policy().digest().unwrap(),
        },
        anchor.clone(),
    )
    .unwrap();
    let anchor_ref = cache.anchor_ref().unwrap();
    let inclusion = crate::world_service::formal_projection::commitments_for_world(world)
        .unwrap()
        .inclusion(&ProjectionAudienceV1::public())
        .unwrap();
    let request = ReadWorldViewRequest {
        observation_nonce: Some("07".repeat(32)),
        formal_anchor: Some(anchor_ref.clone()),
        contract_version: 1,
        world: commit.world.clone(),
        scope_id: "public".into(),
        min_commit: None,
        fixed_commit: None,
        deadline_unix_ms: None,
    };
    let response = ReadWorldViewResponse {
        formal_profile: Some(FormalReadProfileV1::controlled()),
        formal_proof: Some(FormalReadSidecarV1 {
            schema_version: 1,
            profile: FormalReadProfileV1::controlled(),
            anchor: anchor_ref,
            history_cbor_hex: history.encode_hex().unwrap(),
            projection: FormalProjectionInclusionV1 {
                schema_version: inclusion.schema_version,
                audience: FormalProjectionAudienceV1 {
                    scope_id: inclusion.audience.scope_id,
                    reader_public_key: inclusion.audience.reader_public_key,
                },
                leaf_index: inclusion.leaf_index,
                leaf_count: inclusion.leaf_count,
                siblings: inclusion.siblings,
            },
        }),
        execution_evidence_scope: None,
        contract_version: 1,
        logical_tick: view.state.time,
        version: ProjectionVersion {
            commit: commit.clone(),
            projection_revision: authority::request_digest("projection", &view).unwrap(),
            visibility_scope: "public".into(),
        },
        continuation: EventCursor {
            stream_id: authority::request_digest("formal-events-v1", &(&commit.world, &"public"))
                .unwrap(),
            scope_id: "public".into(),
            era: view.formal_commit_header.as_ref().unwrap().event_id_era,
            sequence: view
                .formal_commit_header
                .as_ref()
                .unwrap()
                .journal_high_watermark,
            commit,
        },
        view,
    };
    (request, response)
}

#[test]
fn configured_formal_viewer_refresh_consumes_qualified_projection_without_changes() {
    let (world, trust, anchor, _) = actual_world_initial_fixture();
    let (_, reply) = response(
        &world,
        &anchor,
        FormalReadHistoryV1 {
            schema_version: 1,
            steps: vec![],
        },
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for _ in 0..4 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut bytes = Vec::new();
            let (offset, length) = loop {
                let mut chunk = [0; 4096];
                let n = stream.read(&mut chunk).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
                    assert!(
                        header.starts_with("post /v1/world/view "),
                        "unexpected path: {header}"
                    );
                    let length: usize = header
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .unwrap()
                        .trim()
                        .parse()
                        .unwrap();
                    if bytes.len() >= end + 4 + length {
                        break (end + 4, length);
                    }
                }
            };
            let signed: SignedReadRequest<ReadWorldViewRequest> =
                serde_json::from_slice(&bytes[offset..offset + length]).unwrap();
            authority::verify_read_request("/v1/world/view", &signed).unwrap();
            assert_eq!(
                signed.request.formal_anchor,
                reply
                    .formal_proof
                    .as_ref()
                    .map(|proof| proof.anchor.clone())
            );
            let digest = authority::request_digest("/v1/world/view", &signed).unwrap();
            let signed_reply =
                authority::sign_service_response("/v1/world/view", digest, reply.clone(), &h(9))
                    .unwrap();
            let body = serde_json::to_vec(&signed_reply).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(&body).unwrap();
        }
    });
    let checkpoint = anchor.checkpoint();
    let config = WorldServiceClientConfig {
        formal_read_trust: Some(FormalReadTrustConfigV1 {
            initial_trust: trust,
            checkpoint_digest: checkpoint.digest().unwrap(),
            checkpoint,
        }),
        endpoint,
        trusted_service_public_key: public(9),
        expected_world: commit_ref(&anchor, &projection(&world)).world,
        scope_id: "public".into(),
        read_private_key_hex: h(7),
        timeout: Duration::from_secs(5),
        max_response_bytes: 16 * 1024 * 1024,
    };
    let first =
        prepare_world_service_update(config.clone(), None, vec![], Default::default()).unwrap();
    assert!(!first.repeated_read);
    let first_view = first.verified_view.clone();
    assert!(first_view.formal_commit().is_some());
    assert_eq!(
        first_view.projection().state.time,
        world.snapshot().state.time
    );
    let mut viewer =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .unwrap();
    viewer.config.world_id = config.expected_world.world_id.clone();
    viewer.config.world_service = Some(config.clone());
    let mut session = RuntimeLiveSession::new();
    session.subscribed.insert(ViewerStream::Metrics);
    let dispatch = viewer
        .apply_chain_linked_runtime_update(first, &mut session)
        .unwrap();
    assert!(dispatch.advanced);
    let [
        ViewerResponse::Metrics {
            time: Some(tick),
            metrics,
        },
    ] = dispatch.responses.as_slice()
    else {
        panic!("expected a verified empty service sample");
    };
    assert_eq!(*tick, first_view.logical_tick());
    assert_eq!(metrics.total_ticks, *tick);
    assert_eq!(metrics.total_agents, 0);
    let fetch = || {
        prepare_world_service_update(
            config.clone(),
            Some(first_view.clone()),
            vec![],
            Default::default(),
        )
        .unwrap()
    };
    let stale = fetch();
    assert!(stale.verified_view.formal_commit().is_some());
    assert!(stale.service_events.is_empty());
    assert!(stale.repeated_read);
    assert!(viewer.can_reuse_service_refresh(&stale).unwrap());

    let history = viewer.public_world_feed(None, 50);
    assert_eq!(history.status, crate::viewer::WorldFeedStatus::Empty);
    assert!(history.cursor.starts_with("wfs1."));

    // Neither a missing proof pin nor a changed one may inherit this read.
    viewer
        .config
        .world_service
        .as_mut()
        .unwrap()
        .formal_read_trust = None;
    assert!(!viewer.can_reuse_service_refresh(&stale).unwrap());
    assert!(viewer.published_verified_service_view().is_none());
    assert!(runtime_metrics(&viewer, &session).is_none());
    assert_eq!(
        viewer.public_world_feed(None, 50).status,
        crate::viewer::WorldFeedStatus::Unavailable
    );
    viewer.config.world_service = Some(config.clone());
    viewer
        .config
        .world_service
        .as_mut()
        .unwrap()
        .formal_read_trust
        .as_mut()
        .unwrap()
        .checkpoint_digest
        .push('0');
    let batch = viewer.next_authoritative_batch_id;
    let rejected = viewer
        .apply_chain_linked_runtime_update(stale, &mut session)
        .unwrap();
    assert!(!rejected.advanced && rejected.responses.is_empty());
    assert!(viewer.published_spatial_source("public").is_none());
    assert!(runtime_metrics(&viewer, &session).is_none());
    assert_eq!(
        viewer.public_world_feed(None, 50).status,
        crate::viewer::WorldFeedStatus::Unavailable
    );
    assert!(viewer.initial_snapshot_recovery(None).unwrap().is_none());

    // The rejected result must not displace the original working publication.
    viewer.config.world_service = Some(config.clone());
    let repeat = fetch();
    assert!(viewer.can_reuse_service_refresh(&repeat).unwrap());
    let dispatch = viewer
        .apply_chain_linked_runtime_update(repeat, &mut session)
        .unwrap();
    assert!(!dispatch.advanced && dispatch.responses.is_empty());
    assert_eq!(viewer.next_authoritative_batch_id, batch);
    let wire = viewer.compat_snapshot_for_session(&mut session);
    assert!(
        viewer
            .initial_snapshot_recovery(Some(&wire))
            .unwrap()
            .is_some()
    );
    assert!(viewer.published_spatial_source("public").is_some());
    assert!(runtime_metrics(&viewer, &session).is_some());

    // A non-spatial mutation of an empty installation still requires repair.
    let mut drift = viewer.world.state().clone();
    drift.reputation_scores.insert("local-drift".into(), 100);
    viewer
        .world
        .replace_test_world(crate::world::new_with_state(drift));
    let repair = fetch();
    assert!(repair.repeated_read);
    assert!(!viewer.can_reuse_service_refresh(&repair).unwrap());
    assert!(
        viewer
            .apply_chain_linked_runtime_update(repair, &mut session)
            .unwrap()
            .advanced
    );
    assert!(
        !viewer
            .world
            .state()
            .reputation_scores
            .contains_key("local-drift")
    );
    server.join().unwrap();
}
