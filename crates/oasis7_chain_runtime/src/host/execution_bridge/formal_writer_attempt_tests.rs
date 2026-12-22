//! Publication/unknown/partial-reclaim fault fixtures use modeled endpoints.
use super::*;

#[test]
fn published_attempt_reclamation_retries_independent_readback_and_partial_unlink() {
    let policy = ReleaseSecurityPolicy::default();
    let (world, _, anchor, _) = fixtures::actual_world_initial_fixture_with_execution_policy(
        formal_package::execution_policy_material(&policy)
            .unwrap()
            .2,
    );
    let original = continuation(&world);
    let primary = endpoint(&anchor, EndpointRole::Primary, false);
    let replica = endpoint(&anchor, EndpointRole::Replica, false);
    let root = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("oasis7-attempt-reclaim-{}", std::process::id()));
    assert!(!root.exists());
    let open = || {
        FormalWriter::open(
            root.clone(),
            fixtures::key(4),
            policy.clone(),
            world.clone(),
            anchor.clone(),
            primary.clone(),
            replica.clone(),
        )
    };
    let mut writer = open().unwrap();
    writer.prepare(&original).unwrap();
    let proof = writer.resume_original().unwrap();
    let attempt = std::fs::read_dir(root.join("attempts"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    #[derive(Deserialize)]
    struct Summary {
        phase: String,
        duplicate_outputs: Vec<String>,
    }
    let summary = || -> Summary {
        serde_cbor::from_slice(&std::fs::read(attempt.join("attempt-lifecycle-v1.cbor")).unwrap())
            .unwrap()
    };
    let outputs = summary().duplicate_outputs;
    assert!(!outputs.is_empty());
    assert_eq!(summary().phase, "RecoveryPinned");
    assert!(
        root.join("pending.cbor").is_file(),
        "pending acknowledgement remains independent"
    );
    for id in &outputs {
        assert!(
            attempt
                .join("storage/blobs")
                .join(format!("{id}.blob"))
                .is_file()
        );
    }
    // One healthy destination cannot unpin any output while the other is unknown.
    primary.0.lock().unwrap().closure_readback = true;
    assert_eq!(writer.resume_original().unwrap(), proof);
    assert_eq!(summary().phase, "RecoveryPinned");
    // Same signed candidate with altered local proof bytes is not the exact
    // independently stored publication and cannot authorize source deletion.
    replica.0.lock().unwrap().closure_readback = true;
    let publication_path = root
        .join("published")
        .join(format!("{:020}.cbor", proof.decision.record.position));
    let exact: Published = read(&publication_path).unwrap();
    let mut altered = exact.clone();
    altered.proof.decision.primary.signature_hex = "00".repeat(64);
    durable_transaction::write_private_file_durable(&publication_path, &to_cbor(&altered).unwrap())
        .unwrap();
    writer.reclaim_published_attempts(&altered);
    assert_eq!(summary().phase, "RecoveryPinned");
    for id in &outputs {
        assert!(
            attempt
                .join("storage/blobs")
                .join(format!("{id}.blob"))
                .is_file()
        );
    }
    durable_transaction::write_private_file_durable(&publication_path, &to_cbor(&exact).unwrap())
        .unwrap();
    // A separate consumer may have retained an original output since the
    // publication became independently reconstructable. Reclamation must
    // respect that pin rather than treating "duplicate" as deletion authority.
    let attempt_store = oasis7_runtime::LocalCasStore::new(attempt.join("storage"));
    attempt_store.pin(&outputs[0]).unwrap();
    // Exercise the local retention gate with the modeled inventory identity;
    // the production readback/reopen path is exercised below after unpinning.
    let inventory =
        super::super::super::formal_attempt_lifecycle::candidate_digest(&exact.candidate).unwrap();
    let publication_digest = blake3::hash(&std::fs::read(&publication_path).unwrap())
        .to_hex()
        .to_string();
    let unrelated = oasis7_runtime::BlobStore::put_bytes(
        &attempt_store,
        b"unique recovery evidence outside the candidate",
    )
    .unwrap();
    attempt_store
        .replace_pin_scope_shard(
            "execution_bridge_v1",
            "unique-evidence",
            &std::collections::BTreeSet::from([unrelated.clone()]),
        )
        .unwrap();
    let lifecycle_path = attempt.join("attempt-lifecycle-v1.cbor");
    let original_lifecycle = std::fs::read(&lifecycle_path).unwrap();
    let mut damaged: serde_cbor::Value = serde_cbor::from_slice(&original_lifecycle).unwrap();
    let serde_cbor::Value::Map(ref mut fields) = damaged else {
        panic!("attempt map")
    };
    let Some(serde_cbor::Value::Array(ids)) =
        fields.get_mut(&serde_cbor::Value::Text("duplicate_outputs".into()))
    else {
        panic!("delete list")
    };
    ids.insert(0, serde_cbor::Value::Text(unrelated.clone()));
    durable_transaction::write_private_file_durable(
        &lifecycle_path,
        &serde_cbor::to_vec(&damaged).unwrap(),
    )
    .unwrap();
    assert_writer_attempt_err(
        &super::super::super::formal_attempt_lifecycle::reclaim(
            &attempt,
            &exact.candidate,
            &publication_digest,
            &[inventory.clone(), inventory.clone()],
        ),
        "super::super::super::formal_attempt_lifecycle::reclaim( &attempt, &ex...",
    );
    assert!(
        attempt_store.is_effectively_pinned(&unrelated).unwrap(),
        "invalid delete list must not revoke an unrelated internal pin"
    );
    assert_eq!(
        attempt_store.get_verified(&unrelated).unwrap(),
        b"unique recovery evidence outside the candidate"
    );
    durable_transaction::write_private_file_durable(&lifecycle_path, &original_lifecycle).unwrap();
    // Candidate membership alone is insufficient: corrupt source bytes must
    // fail before releasing the source's own recovery pin as well.
    attempt_store
        .replace_pin_scope_shard(
            "execution_bridge_v1",
            "source-byte-check",
            &std::collections::BTreeSet::from([outputs[0].clone()]),
        )
        .unwrap();
    let source = attempt
        .join("storage/blobs")
        .join(format!("{}.blob", outputs[0]));
    let original_source = std::fs::read(&source).unwrap();
    std::fs::write(&source, b"corrupt original output").unwrap();
    assert_writer_attempt_err(
        &super::super::super::formal_attempt_lifecycle::reclaim(
            &attempt,
            &exact.candidate,
            &publication_digest,
            &[inventory.clone(), inventory.clone()],
        ),
        "super::super::super::formal_attempt_lifecycle::reclaim( &attempt, &ex...",
    );
    let source_pin: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            attempt.join("storage/pin_scopes/execution_bridge_v1/source-byte-check.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(
        source_pin["pins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|id| id.as_str() == Some(outputs[0].as_str()))
    );
    std::fs::write(&source, &original_source).unwrap();
    assert!(
        !super::super::super::formal_attempt_lifecycle::reclaim(
            &attempt,
            &exact.candidate,
            &publication_digest,
            &[inventory.clone(), inventory]
        )
        .unwrap()
    );
    assert_eq!(summary().phase, "Reclaimable");
    assert!(oasis7_runtime::BlobStore::has(&attempt_store, &outputs[0]).unwrap());
    attempt_store.unpin(&outputs[0]).unwrap();
    // Retirement's original target is authenticated independently of the
    // writer's newer pending heartbeat. Tampered sidecars cannot move it.
    let target = root.join("retirement-target.cbor");
    let block = pending_test_block_hash(&root.join("pending.cbor")).unwrap();
    let digest =
        super::super::super::formal_attempt_lifecycle::candidate_digest(&exact.candidate).unwrap();
    let save_target = |position, block: &str, digest: &str| {
        durable_transaction::write_private_file_durable(
            &target,
            &to_cbor((1u32, position, block, digest)).unwrap(),
        )
        .unwrap();
    };
    save_target(proof.decision.record.position, &block, &digest);
    assert_eq!(
        retirement_test_target(&root, &target).unwrap(),
        (block.clone(), proof.decision.record.position)
    );
    save_target(proof.decision.record.position, &block, &"00".repeat(32));
    assert_writer_attempt_err(
        &retirement_test_target(&root, &target),
        "retirement_test_target(&root, &target)",
    );
    save_target(
        proof.decision.record.position,
        "other-original-block",
        &digest,
    );
    assert_writer_attempt_err(
        &retirement_test_target(&root, &target),
        "retirement_test_target(&root, &target)",
    );
    save_target(proof.decision.record.position + 1, &block, &digest);
    assert_writer_attempt_err(
        &retirement_test_target(&root, &target),
        "retirement_test_target(&root, &target)",
    );
    drop(writer);
    // Model interruption after an unlink: the durable exact delete list permits
    // retry, and independently stored material must be read again on reopening.
    let missing = attempt
        .join("storage/blobs")
        .join(format!("{}.blob", outputs[0]));
    std::fs::remove_file(missing).unwrap();
    let unique = attempt.join("unique-recovery-evidence");
    std::fs::write(&unique, b"unknown external delivery receipt").unwrap();
    replica.0.lock().unwrap().closure_readback = true;
    replica.0.lock().unwrap().release_failures = 1;
    let mut reopened = open().unwrap();
    assert_eq!(summary().phase, "ReleasePending");
    let hidden_publication = root.join("hidden-publication.cbor");
    std::fs::rename(&publication_path, &hidden_publication).unwrap();
    assert_writer_attempt_err(
        &reopened.advance_storage_maintenance_result(),
        "reopened.advance_storage_maintenance_result()",
    );
    assert_eq!(summary().phase, "ReleasePending");
    std::fs::rename(&hidden_publication, &publication_path).unwrap();
    assert_writer_attempt_err(
        &super::super::super::formal_attempt_lifecycle::release_pending(
            &attempt,
            &exact.candidate,
            &"00".repeat(32),
        ),
        "a changed publication cannot authorize release",
    );
    assert_writer_attempt_err(
        &super::super::super::formal_attempt_lifecycle::mark(
            &attempt,
            &digest,
            super::super::super::formal_attempt_lifecycle::Phase::RecoveryPinned,
            "release unavailable",
        ),
        "release debt cannot fall back to verification",
    );
    let verified_p = primary.0.lock().unwrap().closure_verifications;
    let verified_r = replica.0.lock().unwrap().closure_verifications;
    assert!(primary.0.lock().unwrap().release_calls > 0);
    // Only writer restarts: endpoints survive. Released jobs must never be
    // recreated merely to release the other endpoint's remaining pin.
    drop(reopened);
    primary.0.lock().unwrap().closure_readback = false;
    replica.0.lock().unwrap().closure_readback = false;
    let mut reopened = open().unwrap();
    for _ in 0..16 {
        if summary().phase == "Reclaimed" {
            break;
        }
        reopened.advance_storage_maintenance();
    }
    assert_eq!(summary().phase, "Reclaimed");
    assert_eq!(primary.0.lock().unwrap().closure_verifications, verified_p);
    assert_eq!(replica.0.lock().unwrap().closure_verifications, verified_r);
    for id in &outputs {
        assert!(
            !attempt
                .join("storage/blobs")
                .join(format!("{id}.blob"))
                .exists()
        );
    }
    assert_eq!(
        std::fs::read(&unique).unwrap(),
        b"unknown external delivery receipt"
    );
    assert!(attempt.join("world").is_dir());
    assert!(attempt.join("records").is_dir());
    assert!(root.join("pending.cbor").is_file());
    assert_eq!(
        reopened.resume_original().unwrap(),
        proof,
        "original publication works without attempt output"
    );
    reopened
        .acknowledge(&proof.decision.record.record_id().unwrap())
        .unwrap();
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn pending_attempt_finishes_while_new_attempt_directories_keep_arriving() {
    let policy = ReleaseSecurityPolicy::default();
    let (world, _, anchor, _) = fixtures::actual_world_initial_fixture_with_execution_policy(
        formal_package::execution_policy_material(&policy)
            .unwrap()
            .2,
    );
    let primary = endpoint(&anchor, EndpointRole::Primary, false);
    let replica = endpoint(&anchor, EndpointRole::Replica, false);
    let root = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("oasis7-attempt-scheduler-{}", std::process::id()));
    assert!(!root.exists());
    let mut writer = FormalWriter::open(
        root.clone(),
        fixtures::key(4),
        policy,
        world.clone(),
        anchor,
        primary.clone(),
        replica.clone(),
    )
    .unwrap();
    writer.prepare(&continuation(&world)).unwrap();
    writer.resume_original().unwrap();
    let attempt = std::fs::read_dir(root.join("attempts"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let manifest = std::fs::read(attempt.join("attempt-lifecycle-v1.cbor")).unwrap();
    primary.0.lock().unwrap().closure_readback = true;
    primary.0.lock().unwrap().closure_pending_pages = 6;
    replica.0.lock().unwrap().closure_readback = true;
    // Start genuine discovery with only the original present. This call must
    // consume one modeled P/R page and preserve that job's scheduling priority.
    writer.attempt_scan = None;
    writer.advance_storage_maintenance();
    assert_eq!(primary.0.lock().unwrap().closure_pending_pages, 5);
    for tick in 0..8 {
        // These are independently discovered durable attempt manifests, never
        // deletion authority. Arrival continues faster than one page per tick.
        for arrival in 0..3 {
            let added = root
                .join("attempts")
                .join(format!("arriving-{tick}-{arrival}"));
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&added)
                .unwrap();
            let mut arriving: serde_cbor::Value = serde_cbor::from_slice(&manifest).unwrap();
            let serde_cbor::Value::Map(ref mut fields) = arriving else {
                panic!("attempt map")
            };
            fields.insert(
                serde_cbor::Value::Text("attempt_id".into()),
                serde_cbor::Value::Text(added.file_name().unwrap().to_str().unwrap().into()),
            );
            durable_transaction::write_private_file_durable(
                &added.join("attempt-lifecycle-v1.cbor"),
                &serde_cbor::to_vec(&arriving).unwrap(),
            )
            .unwrap();
        }
        writer.advance_storage_maintenance();
    }
    #[derive(Deserialize)]
    struct Summary {
        phase: String,
    }
    let original: Summary =
        serde_cbor::from_slice(&std::fs::read(attempt.join("attempt-lifecycle-v1.cbor")).unwrap())
            .unwrap();
    assert_eq!(
        original.phase, "Reclaimed",
        "new arrivals cannot dilute a live original job"
    );
    drop(writer);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn stopped_maintenance_scans_release_debt_after_inherited_live_job_finishes() {
    let policy = ReleaseSecurityPolicy::default();
    let (world, _, anchor, _) = fixtures::actual_world_initial_fixture_with_execution_policy(
        formal_package::execution_policy_material(&policy)
            .unwrap()
            .2,
    );
    let primary = endpoint(&anchor, EndpointRole::Primary, false);
    let replica = endpoint(&anchor, EndpointRole::Replica, false);
    let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
        "oasis7-attempt-stopped-scan-{}",
        std::process::id(),
    ));
    assert!(!root.exists());
    let mut writer = FormalWriter::open(
        root.clone(),
        fixtures::key(4),
        policy,
        world.clone(),
        anchor,
        primary.clone(),
        replica.clone(),
    )
    .unwrap();
    assert!(
        writer.advance_storage_maintenance_result().unwrap(),
        "initial activation without a publication has no eligible reclaim work"
    );
    writer.prepare(&continuation(&world)).unwrap();
    writer.resume_original().unwrap();
    let attempts = root.join("attempts");
    let current = std::fs::read_dir(&attempts)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let manifest_name = "attempt-lifecycle-v1.cbor";
    let phase = |path: &Path| -> String {
        let value: serde_json::Value =
            serde_cbor::from_slice(&std::fs::read(path.join(manifest_name)).unwrap()).unwrap();
        value["phase"].as_str().unwrap().into()
    };
    // Model a second independently named attempt of the exact same original,
    // interrupted after its duplicate blobs were removed. Its durable manifest
    // still binds the original candidate; missing duplicate files are resumable.
    let debt = attempts.join("prior-release-debt");
    for path in [&debt, &debt.join("storage"), &debt.join("storage/blobs")] {
        super::super::super::controlled_live::private_directory(path).unwrap();
    }
    let mut manifest: serde_cbor::Value =
        serde_cbor::from_slice(&std::fs::read(current.join(manifest_name)).unwrap()).unwrap();
    let serde_cbor::Value::Map(ref mut fields) = manifest else {
        panic!("attempt map")
    };
    fields.insert(
        serde_cbor::Value::Text("attempt_id".into()),
        serde_cbor::Value::Text("prior-release-debt".into()),
    );
    durable_transaction::write_private_file_durable(
        &debt.join(manifest_name),
        &serde_cbor::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    primary.0.lock().unwrap().closure_readback = true;
    replica.0.lock().unwrap().closure_readback = true;
    replica.0.lock().unwrap().release_failures = 1;
    writer.attempt_reclaim_current = Some(debt.clone());
    writer.advance_storage_maintenance();
    assert_eq!(phase(&debt), "ReleasePending");

    // Pin the scheduler to a genuine unfinished modeled closure job without
    // relying on filesystem enumeration order. A stopped drain discards the
    // live iterator but must preserve this job's progress and then scan again.
    primary.0.lock().unwrap().closure_pending_pages = 1;
    writer.attempt_scan = Some(std::fs::read_dir(&attempts).unwrap());
    writer.attempt_reclaim_current = Some(current.clone());
    writer.maintenance_session_started = false;
    assert!(!writer.advance_storage_maintenance_result().unwrap());
    assert!(
        !writer.advance_storage_maintenance_result().unwrap(),
        "finishing one inherited job is not a complete stopped-session scan"
    );
    assert_eq!(phase(&current), "Reclaimed");
    assert_eq!(phase(&debt), "ReleasePending");
    let mut complete = false;
    for arrival in 0..32 {
        // New unmanaged evidence cannot reset or dilute the existing scan.
        super::super::super::controlled_live::private_directory(
            &attempts.join(format!("new-evidence-{arrival}")),
        )
        .unwrap();
        if writer.advance_storage_maintenance_result().unwrap() {
            complete = true;
            break;
        }
    }
    assert!(complete, "stopped maintenance must observe directory EOF");
    assert_eq!(phase(&debt), "Reclaimed");
    drop(writer);
    std::fs::remove_dir_all(root).unwrap();
}

fn assert_writer_attempt_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: &str,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
