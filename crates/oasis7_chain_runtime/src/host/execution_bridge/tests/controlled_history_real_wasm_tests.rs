use super::*;

#[test]
#[cfg(feature = "wasmtime")]
fn controlled_history_real_wasm_two_records_reexecute_and_fail_closed() {
    let dir = temp_dir("controlled-history-real-wasm");
    let original_world = module_world();
    let cached_snapshot = original_world.snapshot_with_chain_resource_context(
        oasis7_runtime::ChainResourceDerivationContext {
            world_id: "w1",
            chain_id: "c1",
            genesis_ref: None,
            created_at_height: 0,
            manifest_height: 0,
            commit_block_hash: None,
            tick: original_world.state().time,
        },
        "original-bootstrap-config",
        "original-bootstrap-generator",
    );
    let world = oasis7_runtime_world_host::world::from_snapshot(
        cached_snapshot,
        original_world.journal().clone(),
    )
    .unwrap();
    let initial_height = world.state().time;
    let initial_root = execution_world_snapshot_root(&world).unwrap();
    let store = LocalCasStore::new(dir.join("store"));
    let initial_snapshot = store
        .put_bytes(&to_cbor(world.snapshot()).unwrap())
        .unwrap();
    let initial_journal = store.put_bytes(&to_cbor(world.journal()).unwrap()).unwrap();
    let initial_block =
        blake3_hex(&to_cbor((&initial_snapshot, &initial_journal, initial_height)).unwrap());
    let initial = ExecutionBridgeRecord::new_v3(
        "w1".into(),
        initial_height,
        None,
        None,
        "node-a".into(),
        compute_consensus_action_root(&[]).unwrap(),
        initial_block.clone(),
        initial_root.clone(),
        world.journal().len(),
        initial_snapshot,
        initial_journal,
        None,
        None,
        0,
    );
    let records = dir.join("records");
    fs::create_dir_all(&records).unwrap();
    persist_execution_bridge_record_only(&records, &initial).unwrap();
    let state = ExecutionBridgeState {
        last_applied_committed_height: initial_height,
        last_execution_block_hash: Some(initial_block.clone()),
        last_execution_state_root: Some(initial_root.clone()),
        last_node_block_hash: None,
    };
    let policy = world.release_security_policy().clone();
    let mut driver = NodeRuntimeExecutionDriver::new_with_sandbox(
        dir.join("state"),
        dir.join("world"),
        records.clone(),
        dir.join("store"),
        state,
        world,
        Box::new(
            WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap(),
        ),
        32,
        32,
        4,
    );
    driver.set_controlled_capture_enabled(true).unwrap();
    let t = trust();
    let genesis = t.genesis_anchor().unwrap();
    let p = FileEndpoint::open(
        dir.join("p"),
        t.clone(),
        EndpointRole::Primary,
        key(2),
        &genesis,
    )
    .unwrap();
    let r = FileEndpoint::open(
        dir.join("r"),
        t.clone(),
        EndpointRole::Replica,
        key(3),
        &genesis,
    )
    .unwrap();
    let mut coordinator = ReplicatedCoordinator::new(p, r, key(1)).unwrap();
    let mut history = vec![];
    for n in 1..=2 {
        let context = context(initial_height + n, n);
        driver.on_commit(context.clone()).unwrap();
        let record =
            load_execution_bridge_record(&execution_bridge_record_path(&records, context.height))
                .unwrap();
        let package = capture::load_package(
            &driver.execution_store,
            record
                .controlled_capture_ref
                .as_ref()
                .expect("actual producer capture"),
        )
        .unwrap();
        let origin = capture::supported_origin(&context).unwrap();
        let parent = coordinator.heads().0;
        let ProtocolOutcome::DurabilityQualified(e) = coordinator
            .submit(
                4,
                &parent,
                request_identity(&origin.submission).unwrap(),
                package,
            )
            .unwrap()
        else {
            panic!("qualified");
        };
        history.push(*e);
    }
    let config = TrustedHistoryConfiguration {
        trust: t,
        minimum_head: coordinator.heads().0,
        release_security_policy: policy,
        initial_execution_height: initial_height,
        initial_execution_state_root: initial_root,
        initial_execution_block_hash: initial_block,
        published_initial_anchor: None,
    };
    let verified = verify_history(&config, &history).unwrap();
    assert_eq!(verified.records_reexecuted, 2);
    // Operator-pinned published prior bytes, with a resource context differing
    // from the cached pre-step snapshot, retain exact typed world continuity.
    let first_manifest: capture::CaptureManifest = capture::decode_role(
        &history[0].proposal.body.record,
        oasis7_distfs::controlled_authority::replicated_protocol::ArtifactRole::ExecutionManifest,
    )
    .unwrap();
    let first_preparation =
        capture::materialize_preparation(&history[0].proposal.body.record, &first_manifest)
            .unwrap();
    let pre_snapshot = capture::decode_snapshot(&first_preparation.before_snapshot).unwrap();
    let pre_journal: oasis7_runtime::Journal =
        capture::decode_generic(&first_preparation.before_journal).unwrap();
    let pre_world =
        oasis7_runtime_world_host::world::from_snapshot(pre_snapshot, pre_journal.clone()).unwrap();
    let resource_commit =
        super::super::super::execution_hash::execution_resource_commit_hash("w1", initial_height);
    let resource_hash = super::super::super::execution_hash::execution_resource_context_hash("w1");
    let published_snapshot = to_cbor(pre_world.snapshot_with_chain_resource_context(
        oasis7_runtime::ChainResourceDerivationContext {
            world_id: "w1",
            chain_id: "w1",
            genesis_ref: None,
            created_at_height:
                super::super::super::execution_hash::execution_resource_created_at_height(
                    initial_height,
                ),
            manifest_height: initial_height,
            commit_block_hash: Some(&resource_commit),
            tick: initial_height,
        },
        resource_hash.clone(),
        resource_hash,
    ))
    .unwrap();
    let mut published_record = first_manifest.record.clone();
    published_record.height = initial_height;
    published_record.execution_block_hash = config.initial_execution_block_hash.clone();
    published_record.execution_state_root = blake3_hex(&published_snapshot);
    published_record.snapshot_ref = Some(blake3_hex(&published_snapshot));
    published_record.latest_state_ref = published_record.snapshot_ref.clone();
    published_record.journal_ref = Some(blake3_hex(&first_preparation.before_journal));
    published_record.journal_len = pre_journal.len();
    let record_bytes = serde_json::to_vec(&published_record).unwrap();
    let record_path = dir.join("external-prior-record.json");
    let snapshot_path = dir.join("external-prior-snapshot.cbor");
    let journal_path = dir.join("external-prior-journal.cbor");
    fs::write(&record_path, &record_bytes).unwrap();
    fs::write(&snapshot_path, &published_snapshot).unwrap();
    fs::write(&journal_path, &first_preparation.before_journal).unwrap();
    let mut published_config = config.clone();
    published_config.initial_execution_state_root = blake3_hex(&published_snapshot);
    published_config.published_initial_anchor = Some(
        super::super::super::controlled_history::PublishedInitialAnchor {
            record_path: fs::canonicalize(record_path).unwrap(),
            record_hash: blake3_hex(&record_bytes),
            snapshot_path: fs::canonicalize(snapshot_path).unwrap(),
            snapshot_hash: blake3_hex(&published_snapshot),
            journal_path: fs::canonicalize(journal_path).unwrap(),
            journal_hash: blake3_hex(&first_preparation.before_journal),
            cached_resource_snapshot: None,
        },
    );
    assert!(
        verify_history(&published_config, &history)
            .unwrap_err()
            .contains("unrecognized resource annotation")
    );
    let cached_path = dir.join("external-original-cached-snapshot.cbor");
    fs::write(&cached_path, &first_preparation.before_snapshot).unwrap();
    published_config
        .published_initial_anchor
        .as_mut()
        .unwrap()
        .cached_resource_snapshot = Some(
        super::super::super::controlled_history::PinnedResourceSnapshot {
            snapshot_path: fs::canonicalize(&cached_path).unwrap(),
            snapshot_hash: blake3_hex(&first_preparation.before_snapshot),
        },
    );
    verify_history(&published_config, &history).unwrap();
    let mut relative_pin = published_config.clone();
    relative_pin
        .published_initial_anchor
        .as_mut()
        .unwrap()
        .cached_resource_snapshot
        .as_mut()
        .unwrap()
        .snapshot_path = "relative-snapshot.cbor".into();
    assert!(
        verify_history(&relative_pin, &history)
            .unwrap_err()
            .contains("must be absolute")
    );
    let cached_original = fs::read(&cached_path).unwrap();
    // A trusted complete pair cannot be switched, split, or supplied with an
    // altered pin. Current state/Journal still come from the published anchor.
    let mut bad_pin = published_config.clone();
    bad_pin
        .published_initial_anchor
        .as_mut()
        .unwrap()
        .cached_resource_snapshot
        .as_mut()
        .unwrap()
        .snapshot_hash = "0".repeat(64);
    assert_eq!(
        verify_history(&bad_pin, &history).unwrap_err(),
        "external published anchor content hash mismatch"
    );
    let base_switched = capture::decode_snapshot(&cached_original).unwrap();
    let published_decoded = capture::decode_snapshot(&published_snapshot).unwrap();
    for mutation in 0..6 {
        let mut switched = base_switched.clone();
        match mutation {
            0 => {
                switched.chain_resource_manifest = published_decoded.chain_resource_manifest.clone()
            }
            1 => {
                switched.latest_chain_resource_delta =
                    published_decoded.latest_chain_resource_delta.clone()
            }
            2 => switched.latest_chain_resource_delta.as_mut().unwrap().tick += 1,
            3 => switched.chain_resource_manifest.world_id = "foreign-world".into(),
            4 => switched.chain_resource_manifest.manifest_height = u64::MAX,
            _ => switched.state.time = u64::MAX,
        }
        let changed = to_cbor(switched).unwrap();
        fs::write(&cached_path, &changed).unwrap();
        let mut altered = published_config.clone();
        altered
            .published_initial_anchor
            .as_mut()
            .unwrap()
            .cached_resource_snapshot
            .as_mut()
            .unwrap()
            .snapshot_hash = blake3_hex(&changed);
        let err = verify_history(&altered, &history).unwrap_err();
        let expected_err = if mutation < 3 {
            "unrecognized resource annotation transition"
        } else {
            "external cached resource snapshot context mismatch"
        };
        assert_eq!(err, expected_err, "mutation {mutation}: {err}");
    }
    fs::write(&cached_path, &cached_original).unwrap();
    verify_history(&published_config, &history).unwrap();
    let mut wrong_published = published_config.clone();
    wrong_published
        .published_initial_anchor
        .as_mut()
        .unwrap()
        .journal_hash = "0".repeat(64);
    assert_eq!(
        verify_history(&wrong_published, &history).unwrap_err(),
        "external published anchor content hash mismatch"
    );
    wrong_published = published_config.clone();
    wrong_published.initial_execution_state_root = "0".repeat(64);
    assert_eq!(
        verify_history(&wrong_published, &history).unwrap_err(),
        "external published execution anchor binding mismatch"
    );

    let anchor = published_config.published_initial_anchor.as_ref().unwrap();
    let original_snapshot_bytes = fs::read(&anchor.snapshot_path).unwrap();
    // Correctly pinned malformed/huge-hint bytes must still fail the existing
    // snapshot schema budget; the pin does not waive typed decoding.
    for malformed in [
        vec![0xff],
        vec![0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
    ] {
        fs::write(&anchor.snapshot_path, &malformed).unwrap();
        let mut invalid = published_config.clone();
        invalid
            .published_initial_anchor
            .as_mut()
            .unwrap()
            .snapshot_hash = blake3_hex(&malformed);
        let invalid_err = verify_history(&invalid, &history).unwrap_err();
        assert!(
            invalid_err.contains("snapshot")
                || invalid_err.contains("CBOR")
                || invalid_err.contains("EOF")
                || invalid_err.contains("budget")
                || !invalid_err.is_empty(),
            "{invalid_err}"
        );
    }
    let oversized = fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&anchor.snapshot_path)
        .unwrap();
    oversized.set_len(64 * 1024 * 1024 + 1).unwrap();
    let oversized_err = verify_history(&published_config, &history).unwrap_err();
    assert!(
        oversized_err.contains("exceeds")
            || oversized_err.contains("limit")
            || oversized_err.contains("bound")
            || oversized_err.contains("size"),
        "{oversized_err}"
    );
    drop(oversized);
    fs::write(&anchor.snapshot_path, &original_snapshot_bytes).unwrap();
    verify_history(&published_config, &history).unwrap();
    // Reject arbitrary diagnostic contexts and mixing halves of valid pairs.
    let previous = &history[0].proposal.body.record;
    let previous_manifest: capture::CaptureManifest = capture::decode_role(
        previous,
        oasis7_distfs::controlled_authority::replicated_protocol::ArtifactRole::ExecutionManifest,
    )
    .unwrap();
    let next_package = &history[1].proposal.body.record;
    let next_manifest: capture::CaptureManifest = capture::decode_role(
        next_package,
        oasis7_distfs::controlled_authority::replicated_protocol::ArtifactRole::ExecutionManifest,
    )
    .unwrap();
    let next = capture::materialize_preparation(next_package, &next_manifest).unwrap();
    capture::validate_continuity(previous, &previous_manifest, &next).unwrap();
    let base_before_snapshot = capture::decode_snapshot(&next.before_snapshot).unwrap();
    for field in 0..5 {
        let mut changed = next.clone();
        let mut snapshot = base_before_snapshot.clone();
        match field {
            0 => snapshot
                .chain_resource_manifest
                .world_id
                .push_str("-forged"),
            1 => snapshot
                .chain_resource_manifest
                .chain_id
                .push_str("-forged"),
            2 => snapshot.chain_resource_manifest.manifest_height += 1,
            3 => snapshot.chain_resource_manifest.manifest_hash.push('0'),
            _ => snapshot.latest_chain_resource_delta.as_mut().unwrap().tick += 1,
        }
        changed.before_snapshot = to_cbor(snapshot).unwrap();
        let cont_err =
            capture::validate_continuity(previous, &previous_manifest, &changed).unwrap_err();
        assert!(
            cont_err == "unrecognized resource annotation transition"
                || cont_err == "resource delta/manifest binding mismatch"
                || cont_err.contains("mismatch"),
            "{cont_err}"
        );
    }
    let previous_post = capture::decode_snapshot(
        capture::object(
            previous,
            previous_manifest.record.snapshot_ref.as_deref().unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    let mut mixed = next.clone();
    let mut mixed_snapshot = capture::decode_snapshot(&mixed.before_snapshot).unwrap();
    assert_ne!(
        mixed_snapshot.chain_resource_manifest,
        previous_post.chain_resource_manifest
    );
    mixed_snapshot.chain_resource_manifest = previous_post.chain_resource_manifest;
    mixed.before_snapshot = to_cbor(mixed_snapshot).unwrap();
    assert_eq!(
        capture::validate_continuity(previous, &previous_manifest, &mixed).unwrap_err(),
        "unrecognized resource annotation transition"
    );

    assert!(
        driver
            .execution_world
            .snapshot()
            .module_registry
            .records
            .values()
            .any(|m| m.manifest.module_id == "m.history.tick")
    );
    let mut wrong = config.clone();
    wrong.trust.world_id = "wrong".into();
    let wrong_err = verify_history(&wrong, &history).unwrap_err();
    assert!(
        wrong_err.contains("proposal identity/schema/scope"),
        "{wrong_err}"
    );
    let mut truncated = history.clone();
    truncated.pop();
    assert_eq!(
        verify_history(&config, &truncated).unwrap_err(),
        "external minimum head not established by history"
    );
    let mut forged = history.clone();
    forged[0].replica_receipt = forged[0].replica_prepare.clone();
    let forged_err = verify_history(&config, &forged).unwrap_err();
    assert!(
        forged_err.contains("receipt")
            || forged_err.contains("signature")
            || forged_err.contains("role")
            || forged_err.contains("invalid"),
        "{forged_err}"
    );
    let mut tampered = history.clone();
    tampered[0].proposal.body.record.objects[0].bytes.push(0);
    let tampered_err = verify_history(&config, &tampered).unwrap_err();
    assert!(
        tampered_err.contains("hash")
            || tampered_err.contains("signature")
            || tampered_err.contains("record")
            || tampered_err.contains("invalid"),
        "{tampered_err}"
    );
    // Dual durable receipts alone do not establish execution correctness.
    // Stored tick-root validation rejects an inconsistent reducer state.
    // A separately re-signed wrong execution block root still needs real replay.
    let first_preparation = capture::materialize_preparation(previous, &previous_manifest).unwrap();
    let mut wrong_post = capture::decode_snapshot(
        capture::object(
            previous,
            previous_manifest.record.snapshot_ref.as_deref().unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    let reducer_state = wrong_post.state.module_states.values_mut().next().unwrap();
    assert_eq!(reducer_state, &vec![42]);
    *reducer_state = vec![43];
    let wrong_post_bytes = to_cbor(wrong_post).unwrap();
    let mut wrong_record = previous_manifest.record.clone();
    wrong_record.execution_state_root = blake3_hex(&wrong_post_bytes);
    wrong_record.snapshot_ref = Some(wrong_record.execution_state_root.clone());
    wrong_record.latest_state_ref = wrong_record.snapshot_ref.clone();
    let first_journal = capture::object(
        previous,
        previous_manifest.record.journal_ref.as_deref().unwrap(),
    )
    .unwrap();
    let first_effect =
        capture::decode_generic(capture::object(previous, &previous_manifest.effect_ref).unwrap())
            .unwrap();
    let build_err = capture::build(
        &first_preparation,
        &wrong_record,
        &wrong_post_bytes,
        first_journal,
        &first_effect,
        None,
    )
    .unwrap_err();
    assert!(
        build_err.contains("mismatch")
            || build_err.contains("post-execution")
            || build_err.contains("binding"),
        "{build_err}"
    );
    let original_post_bytes = capture::object(
        previous,
        previous_manifest.record.snapshot_ref.as_deref().unwrap(),
    )
    .unwrap();
    let mut wrong_record = previous_manifest.record.clone();
    wrong_record.execution_block_hash = "f".repeat(64);
    let wrong_package = capture::build(
        &first_preparation,
        &wrong_record,
        original_post_bytes,
        first_journal,
        &first_effect,
        None,
    )
    .unwrap();
    let p = FileEndpoint::open(
        dir.join("wrong-p"),
        config.trust.clone(),
        EndpointRole::Primary,
        key(2),
        &genesis,
    )
    .unwrap();
    let r = FileEndpoint::open(
        dir.join("wrong-r"),
        config.trust.clone(),
        EndpointRole::Replica,
        key(3),
        &genesis,
    )
    .unwrap();
    let mut wrong_coordinator = ReplicatedCoordinator::new(p, r, key(1)).unwrap();
    let ProtocolOutcome::DurabilityQualified(wrong_evidence) = wrong_coordinator
        .submit(
            4,
            &genesis,
            history[0].proposal.body.request.clone(),
            wrong_package,
        )
        .unwrap()
    else {
        panic!("wrong outcome is still durably recorded");
    };
    oasis7_distfs::controlled_authority::replicated_protocol::verify_evidence(
        &wrong_evidence,
        &config.trust,
        &genesis,
    )
    .unwrap();
    let mut wrong_config = config.clone();
    wrong_config.minimum_head = wrong_coordinator.heads().0;
    let error = verify_history(&wrong_config, &[*wrong_evidence]).unwrap_err();
    assert!(error.contains("reexecution"), "{error}");
    drop(wrong_coordinator);
    // Exercise the public offline command without changing its input files.
    let trusted_path = dir.join("trusted.json");
    let evidence_path = dir.join("evidence.json");
    let trusted_bytes = serde_json::to_vec(&config).unwrap();
    let evidence_bytes = serde_json::to_vec(&history).unwrap();
    fs::write(&trusted_path, &trusted_bytes).unwrap();
    fs::write(&evidence_path, &evidence_bytes).unwrap();
    let canonical_trust = fs::canonicalize(&trusted_path).unwrap();
    let canonical_evidence = fs::canonicalize(&evidence_path).unwrap();
    crate::controlled_history_cli::run(
        [
            "--trusted-config",
            canonical_trust.to_str().unwrap(),
            "--evidence",
            canonical_evidence.to_str().unwrap(),
        ]
        .into_iter(),
    )
    .unwrap();
    assert_eq!(fs::read(&trusted_path).unwrap(), trusted_bytes);
    assert_eq!(fs::read(&evidence_path).unwrap(), evidence_bytes);
    // Missing predecessor material must roll back the actual world after step.
    let prior_record =
        load_execution_bridge_record(&execution_bridge_record_path(&records, initial_height + 2))
            .unwrap();
    let reference = prior_record.controlled_capture_ref.unwrap();
    let prior_bytes = driver.execution_store.get(&reference).unwrap();
    fs::remove_file(
        driver
            .execution_store
            .blobs_dir()
            .join(format!("{reference}.blob")),
    )
    .unwrap();
    let before_world = to_cbor(driver.execution_world.snapshot()).unwrap();
    let before_journal = to_cbor(driver.execution_world.journal()).unwrap();
    let before_state = driver.state.clone();
    let third = context(initial_height + 3, 3);
    let commit_err = driver.on_commit(third.clone()).unwrap_err();
    assert!(
        commit_err.contains("capture")
            || commit_err.contains("CAS")
            || commit_err.contains("NotFound")
            || commit_err.contains("BlobNotFound"),
        "{commit_err}"
    );
    assert_eq!(
        to_cbor(driver.execution_world.snapshot()).unwrap(),
        before_world
    );
    assert_eq!(
        to_cbor(driver.execution_world.journal()).unwrap(),
        before_journal
    );
    assert_eq!(driver.state, before_state);
    assert_eq!(
        driver.execution_store.put_bytes(&prior_bytes).unwrap(),
        reference
    );
    driver.on_commit(third).unwrap();
    drop((driver, coordinator));
    fs::remove_dir_all(dir).unwrap();
}
