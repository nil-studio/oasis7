//! Regression tests for clean verified-parent snapshot reuse, dependency
//! isolation across alternative/failed previews, and fail-closed storage
//! checks in `FormalBftHeaderNodeDriverV3` (#8587).
use super::*;
use oasis7_node::{NodeBftPrivateCandidatePackageV3, NodeConsensusAction};

fn action(action_id: u64, agent_id: &str) -> NodeConsensusAction {
    NodeConsensusAction::from_payload(action_id, validator_id(0), payload(agent_id)).unwrap()
}

fn certify_single_validator(
    schedule: &BftHeaderHeightScheduleV3,
    candidate: &NodeBftPrivateCandidateV3,
) -> VerifiedBftHeaderCertificateV3 {
    let block_id = candidate.public_value.header.block_id().unwrap();
    let proposer_id = schedule.expected_proposer_for_round(0).unwrap();
    let key = fixtures::key(120);
    let commitment = &candidate.public_value.execution_commitment;
    let proposal = BftProposalHeaderV3::sign(
        commitment.scope.clone(),
        commitment.height,
        0,
        commitment.active_validator_set_hash.clone(),
        commitment.schedule_policy_hash.clone(),
        proposer_id.clone(),
        block_id.clone(),
        None,
        &key,
    )
    .unwrap();
    let precommit = BftVoteV3::sign(
        schedule.scope().clone(),
        schedule.height(),
        0,
        BftVotePhaseV3::Precommit,
        commitment.active_validator_set_hash.clone(),
        commitment.schedule_policy_hash.clone(),
        BftVoteValueV3::Block { block_id },
        proposer_id,
        &key,
    )
    .unwrap();
    let certified = FormalBftCertifiedHeaderV3::new(
        BftHeaderCommitCertificateV3 {
            proposal,
            valid_round_evidence: None,
            precommits: vec![precommit],
        },
        candidate.public_value.header.clone(),
        commitment.clone(),
    )
    .unwrap();
    verify_formal_bft_header_certificate_v3(schedule, &certified).unwrap()
}

#[test]
fn wire3_node_verified_parent_cache_isolates_previews_and_matches_cold_execution() {
    thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(parent_cache_equivalence_and_isolation_case)
        .unwrap()
        .join()
        .unwrap();
}

fn parent_cache_equivalence_and_isolation_case() {
    let h = qualified_handoff_v3_with_count_and_setup(1, |_| {});

    let cached_root = Scratch::new();
    let cached_store = cas(cached_root.path());
    let cached_driver = driver(&h, cached_root.path(), &cached_store);
    let cached_binding = signer_binding(&cached_driver);

    let cold_root = Scratch::new();
    let cold_store = cas(cold_root.path());
    let cold_driver = driver(&h, cold_root.path(), &cold_store);
    let cold_binding = signer_binding(&cold_driver);

    cached_driver
        .lock()
        .unwrap()
        .configure_bft_v3_execution(&cached_binding)
        .unwrap();
    cold_driver
        .lock()
        .unwrap()
        .configure_bft_v3_execution(&cold_binding)
        .unwrap();

    assert_eq!(
        cached_driver.lock().unwrap().parent_rebuild_counts(),
        (1, 0),
        "configure must perform one cold parent build"
    );

    let mut schedule = cached_binding.initial_schedule().clone();
    for step in 0..3u64 {
        let height = schedule.height();
        let (cold_before_previews, hits_before_previews) =
            cached_driver.lock().unwrap().parent_rebuild_counts();

        let expected_cold_rebuilds_at_start = if step == 0 {
            cold_before_previews
        } else {
            // First hook call after commit_bft_v3_certificate advances cursor_height
            // performs exactly one cold build to prime the new clean parent.
            cold_before_previews + 1
        };

        let context = cached_driver
            .lock()
            .unwrap()
            .current_bft_v3_execution_context(&schedule)
            .unwrap();
        let cold_context = cold_driver
            .lock()
            .unwrap()
            .current_bft_v3_execution_context(&schedule)
            .unwrap();
        assert_eq!(context, cold_context);
        assert_eq!(context.height, height);

        // Exercise repeated context checks, alternative previews, and a rejected
        // batch on cached_driver before building & retaining the canonical batch.
        assert_eq!(
            cached_driver
                .lock()
                .unwrap()
                .pending_bft_v3_private_candidate(&context)
                .unwrap(),
            None
        );
        let alt_batch = vec![action(1000 + step * 10 + 1, &format!("alt-agent-{height}"))];
        cached_driver
            .lock()
            .unwrap()
            .validate_bft_v3_action_batch(&schedule, &alt_batch)
            .unwrap();
        let _alt_candidate = cached_driver
            .lock()
            .unwrap()
            .build_bft_v3_candidate(NodeBftBuildContextV3 {
                execution: context.clone(),
                actions: alt_batch,
            })
            .unwrap();
        let bad_action =
            NodeConsensusAction::from_payload(9999 + step, validator_id(0), vec![0xff, 0x00])
                .unwrap();
        assert!(
            cached_driver
                .lock()
                .unwrap()
                .validate_bft_v3_action_batch(&schedule, &[bad_action])
                .is_err(),
            "malformed action batch must still reject cleanly"
        );

        let canonical_actions = vec![action(
            2000 + step * 10 + 2,
            &format!("canonical-agent-{height}"),
        )];
        cached_driver
            .lock()
            .unwrap()
            .validate_bft_v3_action_batch(&schedule, &canonical_actions)
            .unwrap();
        let cached_candidate = cached_driver
            .lock()
            .unwrap()
            .build_bft_v3_candidate(NodeBftBuildContextV3 {
                execution: context.clone(),
                actions: canonical_actions.clone(),
            })
            .unwrap();
        cached_driver
            .lock()
            .unwrap()
            .preview_bft_v3_candidate(&context, &cached_candidate)
            .unwrap();
        let cached_retain_digest = cached_driver
            .lock()
            .unwrap()
            .retain_bft_v3_private_candidate(&context, &cached_candidate)
            .unwrap();
        let cached_package: NodeBftPrivateCandidatePackageV3 = cached_driver
            .lock()
            .unwrap()
            .export_bft_v3_private_candidate(&cached_candidate.public_value)
            .unwrap();

        // Build and retain the exact same canonical batch on cold_driver without
        // any prior alternative or rejected previews.
        let cold_candidate = cold_driver
            .lock()
            .unwrap()
            .build_bft_v3_candidate(NodeBftBuildContextV3 {
                execution: cold_context.clone(),
                actions: canonical_actions,
            })
            .unwrap();
        let _cold_retain_digest = cold_driver
            .lock()
            .unwrap()
            .retain_bft_v3_private_candidate(&cold_context, &cold_candidate)
            .unwrap();
        let cold_package = cold_driver
            .lock()
            .unwrap()
            .export_bft_v3_private_candidate(&cold_candidate.public_value)
            .unwrap();

        assert_eq!(cached_package.candidate, cold_package.candidate);
        assert_eq!(
            cached_package.dependency_nodes, cold_package.dependency_nodes,
            "alternative or failed previews must not contaminate retained dependency closure at height {height}"
        );
        assert!(!cached_retain_digest.is_empty());

        let (cold_after_previews, hits_after_previews) =
            cached_driver.lock().unwrap().parent_rebuild_counts();
        assert_eq!(
            cold_after_previews, expected_cold_rebuilds_at_start,
            "all repeated previews at height {height} must reuse the clean verified parent"
        );
        assert!(
            hits_after_previews >= hits_before_previews + 7,
            "expected repeated cache hits at height {height}, got {hits_before_previews} -> {hits_after_previews}"
        );

        let verified_cert = certify_single_validator(&schedule, &cached_candidate);
        let next_schedule = verified_cert.next_height_schedule().clone();

        let cached_commit = cached_driver
            .lock()
            .unwrap()
            .commit_bft_v3_certificate(verified_cert.clone())
            .unwrap();
        let cold_commit = cold_driver
            .lock()
            .unwrap()
            .commit_bft_v3_certificate(verified_cert)
            .unwrap();
        assert_eq!(cached_commit.height, height);
        assert_eq!(cached_commit.header_id, cold_commit.header_id);
        assert_eq!(
            cached_commit.execution_commitment_hash,
            cold_commit.execution_commitment_hash
        );
        assert_eq!(
            cached_commit.execution_state_root,
            cold_commit.execution_state_root
        );
        assert_eq!(cached_commit.state_root, cold_commit.state_root);
        assert_eq!(
            cached_commit.post_manifest_hash,
            cold_commit.post_manifest_hash
        );

        let (cold_after_commit, _) = cached_driver.lock().unwrap().parent_rebuild_counts();
        assert_eq!(
            cold_after_commit,
            cold_after_previews + 1,
            "commit_bft_v3_certificate must always perform an uncached cold parent rebuild"
        );

        schedule = next_schedule;
    }
}

#[test]
fn wire3_node_verified_parent_cache_detects_cas_and_record_corruption_fail_closed() {
    thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(parent_cache_storage_tamper_case)
        .unwrap()
        .join()
        .unwrap();
}

fn parent_cache_storage_tamper_case() {
    let h = qualified_handoff_v3_with_count_and_setup(1, |_| {});
    let root = Scratch::new();
    let store = cas(root.path());
    let actual = driver(&h, root.path(), &store);
    let binding = signer_binding(&actual);

    actual
        .lock()
        .unwrap()
        .configure_bft_v3_execution(&binding)
        .unwrap();
    let schedule_h3 = binding.initial_schedule().clone();
    let context_h3 = actual
        .lock()
        .unwrap()
        .current_bft_v3_execution_context(&schedule_h3)
        .unwrap();
    let candidate_h3 = actual
        .lock()
        .unwrap()
        .build_bft_v3_candidate(NodeBftBuildContextV3 {
            execution: context_h3.clone(),
            actions: vec![action(3101, "tamper-agent-h3")],
        })
        .unwrap();
    actual
        .lock()
        .unwrap()
        .retain_bft_v3_private_candidate(&context_h3, &candidate_h3)
        .unwrap();
    let cert_h3 = certify_single_validator(&schedule_h3, &candidate_h3);
    let schedule_h4 = cert_h3.next_height_schedule().clone();
    actual
        .lock()
        .unwrap()
        .commit_bft_v3_certificate(cert_h3)
        .unwrap();

    // Prime the verified parent cache at cursor_height = 3 (height 4 schedule),
    // and verify a second call hits the cache cleanly before tampering.
    let context_h4 = actual
        .lock()
        .unwrap()
        .current_bft_v3_execution_context(&schedule_h4)
        .unwrap();
    let (cold_primed, hits_primed) = actual.lock().unwrap().parent_rebuild_counts();
    assert_eq!(
        actual
            .lock()
            .unwrap()
            .current_bft_v3_execution_context(&schedule_h4)
            .unwrap(),
        context_h4
    );
    assert_eq!(
        actual.lock().unwrap().parent_rebuild_counts(),
        (cold_primed, hits_primed + 1)
    );

    // 1. Corrupt a pin shard under `formal-bft-header-prefix-v1` while the
    // in-memory parent cache is warm: the very next hook call must reject
    // fail-closed via `verify_cached_cut_storage`.
    let scope = "formal-bft-header-prefix-v1";
    let shards = store.list_pin_scope_shards(scope).unwrap();
    let target_shard = shards
        .iter()
        .find(|shard| shard.contains("-height-"))
        .expect("committed height 3 must publish a formal-prefix pin shard")
        .clone();
    let bogus_ref = "0".repeat(64);
    store
        .replace_pin_scope_shard(
            scope,
            &target_shard,
            &std::collections::BTreeSet::from([bogus_ref]),
        )
        .unwrap();

    assert!(
        actual
            .lock()
            .unwrap()
            .current_bft_v3_execution_context(&schedule_h4)
            .is_err(),
        "cached parent hit must verify durable pin shards and CAS blobs fail-closed"
    );

    // 2. Separately verify ledger record tampering is caught immediately by reload
    // even when a warm parent cache exists.
    let root2 = Scratch::new();
    let store2 = cas(root2.path());
    let actual2 = driver(&h, root2.path(), &store2);
    let binding2 = signer_binding(&actual2);
    actual2
        .lock()
        .unwrap()
        .configure_bft_v3_execution(&binding2)
        .unwrap();
    let ctx2 = actual2
        .lock()
        .unwrap()
        .current_bft_v3_execution_context(&schedule_h3)
        .unwrap();
    let cand2 = actual2
        .lock()
        .unwrap()
        .build_bft_v3_candidate(NodeBftBuildContextV3 {
            execution: ctx2.clone(),
            actions: vec![action(3201, "tamper-record-h3")],
        })
        .unwrap();
    actual2
        .lock()
        .unwrap()
        .retain_bft_v3_private_candidate(&ctx2, &cand2)
        .unwrap();
    let cert2 = certify_single_validator(&schedule_h3, &cand2);
    let sched2_h4 = cert2.next_height_schedule().clone();
    actual2
        .lock()
        .unwrap()
        .commit_bft_v3_certificate(cert2)
        .unwrap();
    actual2
        .lock()
        .unwrap()
        .current_bft_v3_execution_context(&sched2_h4)
        .unwrap();

    let record_h3_path = root2
        .path()
        .join("ledger/formal-bft-header-prefix-v1/record-00000000000000000003.cbor");
    fs::write(&record_h3_path, b"corrupted-record").unwrap();
    assert!(
        actual2
            .lock()
            .unwrap()
            .current_bft_v3_execution_context(&sched2_h4)
            .is_err(),
        "corrupted durable record must reject immediately on reload despite warm parent cache"
    );
}
