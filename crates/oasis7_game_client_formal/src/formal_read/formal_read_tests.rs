use crate::authority;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub(super) struct WorldServiceProjection(
    pub oasis7_client_api::world_read_observation::WorldReadObservationV1,
);
impl std::ops::Deref for WorldServiceProjection {
    type Target = oasis7_client_api::world_read_observation::WorldReadObservationV1;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for WorldServiceProjection {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl super::FormalReadProjection for WorldServiceProjection {
    fn validate_contents(
        response: &ReadWorldViewResponse<Self>,
        request: &ReadWorldViewRequest,
    ) -> Result<(), String> {
        response
            .validate(request)
            .map_err(|error| error.to_string())?;
        response
            .view
            .0
            .validate_bound_contents(&response.version, response.logical_tick, request)
    }
}

type FormalReadVerifier = super::FormalReadVerifier<WorldServiceProjection>;
use super::*;
#[path = "protocol_fixtures.rs"]
pub(super) mod fixtures;
#[path = "protocol_response_fixture.rs"]
mod response_fixture;
use fixtures::*;
use oasis7_client_api::world_service::WorldIdentity;
use oasis7_formal_protocol::controlled_authority::formal::*;
pub(super) use response_fixture::response;
use std::time::Duration;

#[path = "formal_bft_transport_tests.rs"]
mod bft_transport_tests;
#[path = "formal_http_transport_tests.rs"]
mod http_transport_tests;

fn assert_err_contains<T, E: std::fmt::Display>(result: Result<T, E>, expected: &str) {
    let Err(err) = result else {
        panic!("expected Err containing {expected:?}, got Ok");
    };
    let msg = err.to_string();
    assert!(msg.contains(expected), "expected {expected:?} in {msg:?}");
}

fn assert_formal_read_historical_v2_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected formal read historical v2 rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}

#[test]
fn client_configured_checkpoint_cannot_be_replaced_by_another_higher_pinned_anchor() {
    use crate::remote_world_service::{FormalReadTrustConfigV1, WorldServiceClientConfig};
    type RemoteWorldServiceClient =
        crate::remote_world_service::RemoteWorldServiceReader<WorldServiceProjection>;
    let (world, trust, anchor, _) = protocol_initial_fixture();
    let checkpoint = anchor.checkpoint();
    let config = WorldServiceClientConfig {
        formal_read_trust: Some(FormalReadTrustConfigV1 {
            initial_trust: trust.clone(),
            checkpoint_digest: checkpoint.digest().unwrap(),
            checkpoint: checkpoint.clone(),
        }),
        endpoint: "http://127.0.0.1:9".into(),
        trusted_service_public_key: public(9),
        expected_world: commit_ref(&anchor, &projection(&world)).world,
        scope_id: "public".into(),
        read_private_key_hex: h(7),
        timeout: std::time::Duration::from_secs(1),
        max_response_bytes: 1_048_576,
    };
    // An independently pinned checkpoint is valid only under its own external
    // pin. Its height cannot prove continuity with the client's configured pin.
    let mut other = checkpoint;
    other.head_record.position += 1;
    other.head_record.kind = FormalRecordKindV1::Execution;
    other.head_record.parent_record_id = h(88);
    other.head_record.frozen_reservation_id = Some(h(89));
    let other_anchor =
        VerifiedFormalReadAnchorV1::from_fixed_pin(&other, &other.digest().unwrap(), &trust)
            .unwrap();
    assert_err_contains(
        RemoteWorldServiceClient::new_formal(config, trust, other_anchor),
        "supplied formal anchor differs from exact configured fixed pin; resume requires verified lineage",
    );
}

#[test]
fn formal_cursor_restore_failure_is_atomic_and_existing_projection_cache_cannot_rewind() {
    use crate::remote_world_service::{FormalReadTrustConfigV1, WorldServiceClientConfig};
    type RemoteWorldServiceClient =
        crate::remote_world_service::RemoteWorldServiceReader<WorldServiceProjection>;
    let (world, trust, anchor, _) = protocol_initial_fixture();
    let (request, reply) = response(
        &world,
        &anchor,
        FormalReadHistoryV1 {
            schema_version: 1,
            steps: vec![],
        },
    );
    let mut verifier = FormalReadVerifier::new(&trust, anchor.clone()).unwrap();
    verifier.verify_view(&reply, &request, &public(7)).unwrap();
    let valid = verifier.export_cursor().unwrap();
    let checkpoint = anchor.checkpoint();
    let config = WorldServiceClientConfig {
        endpoint: "http://127.0.0.1:9".into(),
        trusted_service_public_key: public(9),
        expected_world: reply.version.commit.world.clone(),
        scope_id: "public".into(),
        read_private_key_hex: h(7),
        timeout: std::time::Duration::from_secs(1),
        max_response_bytes: 16 * 1024 * 1024,
        formal_read_trust: Some(FormalReadTrustConfigV1 {
            initial_trust: trust,
            checkpoint_digest: checkpoint.digest().unwrap(),
            checkpoint,
        }),
    };
    let client = RemoteWorldServiceClient::new(config).unwrap();
    let origin = client.formal_anchor_ref().unwrap();
    let mut invalid = valid.clone();
    invalid.frames.push(valid.frames[0].clone());
    assert_err_contains(
        client.restore_formal_cursor(&invalid),
        "formal cursor repeats an observation frame nonce",
    );
    assert_eq!(client.formal_anchor_ref().unwrap(), origin);
    assert_err_contains(
        client.formal_cursor(),
        "HistoryUnavailable: cursor frames do not start at the exact external origin",
    );
    let mut invalid = valid.clone();
    invalid.commit.binding.permission_generation += 1;
    assert_err_contains(
        client.restore_formal_cursor(&invalid),
        "formal cursor final binding differs from replay-verified frames",
    );
    assert_eq!(client.formal_anchor_ref().unwrap(), origin);
    assert_err_contains(
        client.formal_cursor(),
        "HistoryUnavailable: cursor frames do not start at the exact external origin",
    );
    client.restore_formal_cursor(&valid).unwrap();
    let before =
        authority::request_digest("cursor-state-test", &client.formal_cursor().unwrap()).unwrap();
    assert_err_contains(
        client.restore_formal_cursor(&valid),
        "formal cursor restore can only seed a fresh CURRENT external-origin client",
    );
    assert_eq!(
        authority::request_digest("cursor-state-test", &client.formal_cursor().unwrap()).unwrap(),
        before
    );
}

#[test]
fn independent_reader_transport_reuse_isolates_formal_failure_and_trust() {
    use crate::remote_world_service::{
        FormalReadTrustConfigV1, RemoteWorldServiceReader, WorldServiceClientConfig,
    };
    let (world, trust, anchor, _) = protocol_initial_fixture();
    let checkpoint = anchor.checkpoint();
    let config = WorldServiceClientConfig {
        formal_read_trust: Some(FormalReadTrustConfigV1 {
            initial_trust: trust,
            checkpoint_digest: checkpoint.digest().unwrap(),
            checkpoint,
        }),
        endpoint: "http://127.0.0.1:9".into(),
        trusted_service_public_key: public(9),
        expected_world: commit_ref(&anchor, &projection(&world)).world,
        scope_id: "public".into(),
        read_private_key_hex: h(7),
        timeout: std::time::Duration::from_secs(1),
        max_response_bytes: 1_048_576,
    };
    let seed = RemoteWorldServiceReader::<WorldServiceProjection>::new(config.clone()).unwrap();
    let fork = seed.independent_clone().unwrap();
    assert!(fork.config() == &config);
    assert_eq!(
        fork.read_authority_identity().unwrap(),
        seed.read_authority_identity().unwrap()
    );
    assert!(!std::sync::Arc::ptr_eq(
        seed.formal_read.as_ref().unwrap(),
        fork.formal_read.as_ref().unwrap()
    ));
    let original = seed.formal_current_anchor().unwrap();
    let poisoned = fork.formal_read.as_ref().unwrap().clone();
    let join_err = std::thread::spawn(move || {
        let _guard = poisoned.lock().unwrap();
        panic!("injected isolated reader failure");
    })
    .join()
    .expect_err("poisoning reader thread should panic");
    let panic_msg = join_err.downcast_ref::<&str>().copied().unwrap_or_default();
    assert_eq!(panic_msg, "injected isolated reader failure");
    assert_err_contains(
        fork.formal_current_anchor(),
        "formal verifier cache is poisoned",
    );
    assert_eq!(
        seed.formal_current_anchor()
            .unwrap()
            .checkpoint()
            .digest()
            .unwrap(),
        original.checkpoint().digest().unwrap()
    );
    assert!(
        seed.independent_clone()
            .unwrap()
            .formal_current_anchor()
            .is_ok()
    );
}

#[test]
fn client_resume_formal_history_pages_validates_boundary_and_digest_atomically() {
    use crate::remote_world_service::{FormalReadTrustConfigV1, WorldServiceClientConfig};
    type RemoteWorldServiceClient =
        crate::remote_world_service::RemoteWorldServiceReader<WorldServiceProjection>;
    let (world, trust, anchor, _) = protocol_initial_fixture();
    let mut live = FormalReadVerifier::new(&trust, anchor.clone()).unwrap();
    let start = live.replay_cursor().unwrap();
    let (world1, anchor1, proof1) = protocol_successor_fixture(&anchor, world);
    let (world2, anchor2, proof2) = protocol_successor_fixture(&anchor1, world1);
    let (world3, anchor3, proof3) = protocol_successor_fixture(&anchor2, world2.clone());
    let step1 = FormalReadStepV1::Commit(Box::new(proof1));
    let step2 = FormalReadStepV1::Commit(Box::new(proof2));
    let (mut q1, mut r1) = response(
        &world2,
        &anchor,
        FormalReadHistoryV1 {
            schema_version: 1,
            steps: vec![step1.clone(), step2.clone()],
        },
    );
    let c2 = commit_ref(&anchor2, &r1.view);
    r1.version.commit = c2.clone();
    r1.continuation.commit = c2;
    q1.observation_nonce = Some("11".repeat(32));
    live.verify_view(&r1, &q1, &public(7)).unwrap();
    let mid = live.replay_cursor().unwrap();
    let first_page = FormalReadHistoryPageV1 {
        schema_version: 1,
        start,
        end: mid.clone(),
        history: FormalReadHistoryV1 {
            schema_version: 1,
            steps: vec![step1, step2],
        },
    };
    let step3 = FormalReadStepV1::Commit(Box::new(proof3));
    let (mut q2, mut r2) = response(
        &world3,
        &anchor2,
        FormalReadHistoryV1 {
            schema_version: 1,
            steps: vec![step3.clone()],
        },
    );
    let c3 = commit_ref(&anchor3, &r2.view);
    r2.version.commit = c3.clone();
    r2.continuation.commit = c3;
    q2.observation_nonce = Some("22".repeat(32));
    live.verify_view(&r2, &q2, &public(7)).unwrap();
    let second_page = FormalReadHistoryPageV1 {
        schema_version: 1,
        start: mid,
        end: live.replay_cursor().unwrap(),
        history: FormalReadHistoryV1 {
            schema_version: 1,
            steps: vec![step3],
        },
    };
    let persisted_pages: Vec<(String, Vec<u8>)> = [first_page.clone(), second_page]
        .into_iter()
        .map(|p| {
            let b = p.encode_bytes().unwrap();
            (hex::encode(blake3::hash(&b).as_bytes()), b)
        })
        .collect();
    let mut random_suffix = [0u8; 8];
    getrandom::fill(&mut random_suffix).unwrap();
    let history_store_root = std::env::temp_dir().join(format!(
        "oasis7-formal-history-pages-{}-{}",
        std::process::id(),
        hex::encode(random_suffix)
    ));
    std::fs::create_dir(&history_store_root).unwrap();
    let history_store = history_store_root.clone();
    for (digest, bytes) in &persisted_pages {
        std::fs::write(history_store.join(digest), bytes).unwrap();
    }

    let origin_checkpoint = anchor.checkpoint();
    let origin_digest = origin_checkpoint.digest().unwrap();
    let client = RemoteWorldServiceClient::new_formal(
        WorldServiceClientConfig {
            formal_read_trust: Some(FormalReadTrustConfigV1 {
                initial_trust: trust.clone(),
                checkpoint: origin_checkpoint,
                checkpoint_digest: origin_digest.clone(),
            }),
            endpoint: "http://127.0.0.1:1".into(),
            trusted_service_public_key: public(9),
            expected_world: WorldIdentity {
                world_id: trust.world.world_id.clone(),
                genesis_digest: trust.world.genesis_digest.clone(),
            },
            scope_id: "public".into(),
            read_private_key_hex: hex::encode(key(7).to_bytes()),
            timeout: Duration::from_secs(1),
            max_response_bytes: 16 * 1024 * 1024,
        },
        trust.clone(),
        anchor.clone(),
    )
    .unwrap();
    // Preserve the complete portable cursor across the same serialization
    // boundary used by a reopened external client.
    let expected_cursor: super::FormalReadReplayCursorV1 =
        serde_json::from_value(serde_json::to_value(live.replay_cursor().unwrap()).unwrap())
            .unwrap();
    // Boundary observation never commits a partially verified history.
    let before_boundary = client.formal_replay_cursor().unwrap();
    let mut bad_final = expected_cursor.clone();
    bad_final.checkpoint_digest = "ff".repeat(32);
    assert_formal_read_historical_v2_err(
        client.resume_formal_history_pages_at_boundary(
            &origin_digest,
            persisted_pages.iter().cloned().map(Ok),
            &bad_final,
            Some(&first_page.end.anchor),
        ),
        "client .resume_formal_history_pages_at_boundary( &origin_digest, persist",
    );
    assert_eq!(client.formal_replay_cursor().unwrap(), before_boundary);
    let mut corrupted_suffix = persisted_pages.clone();
    corrupted_suffix.last_mut().unwrap().1.push(0);
    assert_formal_read_historical_v2_err(
        client.resume_formal_history_pages_at_boundary(
            &origin_digest,
            corrupted_suffix.into_iter().map(Ok),
            &expected_cursor,
            Some(&first_page.end.anchor),
        ),
        "client .resume_formal_history_pages_at_boundary( &origin_digest, corrupt",
    );
    assert_eq!(client.formal_replay_cursor().unwrap(), before_boundary);
    // An authenticated commit inside a page is not the saved page-end cut.
    let interior = match &first_page.history.steps[0] {
        FormalReadStepV1::Commit(proof) => FormalReadAnchorRefV1 {
            position: proof.decision.record.position,
            record_id: proof.decision.record.record_id().unwrap(),
            active_authority_id: first_page.end.anchor.active_authority_id.clone(),
        },
        _ => panic!("fixture first step must be a commit"),
    };
    assert_ne!(interior, first_page.end.anchor);
    assert_formal_read_historical_v2_err(
        client.resume_formal_history_pages_at_boundary(
            &origin_digest,
            persisted_pages.iter().cloned().map(Ok),
            &expected_cursor,
            Some(&interior),
        ),
        "client .resume_formal_history_pages_at_boundary( &origin_digest, persist",
    );
    assert_eq!(client.formal_replay_cursor().unwrap(), before_boundary);
    client
        .resume_formal_history_pages(
            &origin_digest,
            persisted_pages.iter().map(|(digest, _)| {
                std::fs::read(history_store.join(digest))
                    .map(|bytes| {
                        assert_eq!(blake3::hash(&bytes).to_hex().as_str(), digest);
                        (digest.clone(), bytes)
                    })
                    .map_err(|error| format!("{error:?}"))
            }),
            &expected_cursor,
        )
        .unwrap();
    assert_eq!(client.formal_replay_cursor().unwrap(), expected_cursor);
    assert_eq!(
        serde_json::to_value(client.formal_replay_cursor().unwrap()).unwrap(),
        serde_json::to_value(live.replay_cursor().unwrap()).unwrap()
    );
    std::fs::remove_dir_all(&history_store_root).unwrap();
}
