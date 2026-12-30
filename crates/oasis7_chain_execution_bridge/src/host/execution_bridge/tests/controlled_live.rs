//! Real local engineering fixtures only. These directories do not establish
//! independent hardware fault domains, a formal world or production readiness.
use super::super::controlled_live::*;
use super::super::{controlled_bootstrap_anchor, controlled_live_history as history};
use crate::controlled_live_config::{ENGINEERING_SCOPE, GuardedAuthority, GuardedConfiguration};
use ed25519_dalek::SigningKey;
use oasis7_distfs::controlled_authority::replicated_protocol::{
    DurabilityEvidence, FixedTrust, HeadAnchor, verify_evidence,
};
use oasis7_node::{NodeConfig, NodeRole, NodeRuntime};
use oasis7_world_service::*;
use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

static SERIAL: AtomicU64 = AtomicU64::new(0);
struct Fixture {
    root: PathBuf,
    config: PathBuf,
    records: PathBuf,
    replica: PathBuf,
    trust: FixedTrust,
    initial: HeadAnchor,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "oasis7-guarded-live-fixture-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let root = fs::canonicalize(root).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let (config_bytes, evidence_bytes) = controlled_bootstrap_anchor::tests::live_cli_fixture();
        let evidence: DurabilityEvidence = serde_json::from_slice(&evidence_bytes).unwrap();
        let trust = evidence.proposal.body.trust.clone();
        let initial = verify_evidence(&evidence, &trust, &trust.genesis_anchor().unwrap()).unwrap();
        let primary = root.join("primary");
        let replica = root.join("replica");
        for (path, role, n) in [
            (&primary, EndpointRole::Primary, 2),
            (&replica, EndpointRole::Replica, 3),
        ] {
            drop(
                FileEndpoint::restore(
                    path,
                    trust.clone(),
                    role,
                    SigningKey::from_bytes(&[n; 32]),
                    &initial,
                    std::slice::from_ref(&evidence),
                )
                .unwrap(),
            );
        }
        for path in [&primary, &replica] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let trusted = root.join("trusted.json");
        let original = root.join("activation.json");
        fs::write(&trusted, config_bytes).unwrap();
        fs::write(&original, evidence_bytes).unwrap();
        let writer_key_file = root.join("writer.key");
        let primary_key_file = root.join("primary.key");
        let replica_key_file = root.join("replica.key");
        for (path, n) in [
            (&writer_key_file, 1),
            (&primary_key_file, 2),
            (&replica_key_file, 3),
        ] {
            fs::write(path, hex::encode([n; 32])).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let records = root.join("private-records");
        let config = root.join("engineering.json");
        fs::write(
            &config,
            serde_json::to_vec(&GuardedConfiguration {
                schema_version: 1,
                remote_endpoints: None,
                scope: ENGINEERING_SCOPE.into(),
                node_id: "node-a".into(),
                node_keypair_directory: root.join("node-identity"),
                records_directory: records.clone(),
                status_bind: "127.0.0.1:0".parse().unwrap(),
                node_tick_ms: 1000,
                trusted_bootstrap_config: trusted,
                activation_evidence: original,
                primary_directory: primary,
                replica_directory: replica.clone(),
                writer_key_file,
                primary_key_file,
                replica_key_file,
                minimum_runtime_head: initial.clone(),
            })
            .unwrap(),
        )
        .unwrap();
        Self {
            root,
            config,
            records,
            replica,
            trust,
            initial,
        }
    }
    fn driver(&self) -> GuardedExecutionDriver {
        GuardedExecutionDriver::new(
            GuardedAuthority::load(&self.config).unwrap(),
            self.records.clone(),
        )
        .unwrap()
    }
    fn request(&self) -> SubmitIntentRequest<WorldServicePayloadV1> {
        let owner = hex::encode([7; 32]);
        let change = AgentSignerDelegationChangeV1 {
            world_id: self.trust.world_id.clone(),
            branch_id: "main".into(),
            agent_id: "agent-a".into(),
            owner_binding: "owner-a".into(),
            agent_identity_generation: 1,
            generation: 1,
            delegate_public_key: sign_read_request("delegate", (), &hex::encode([8; 32]))
                .unwrap()
                .subject_public_key,
            revoked: false,
            nonce: 1,
        };
        let signed_payload = WorldServicePayloadV1::Delegation(
            sign_read_request("delegation", change, &owner).unwrap(),
        );
        SubmitIntentRequest {
            contract_version: 1,
            correlation: derive_correlation(
                WorldIdentity {
                    world_id: self.trust.world_id.clone(),
                    genesis_digest: self.trust.genesis_digest.clone(),
                },
                &signed_payload,
            )
            .unwrap(),
            deadline_unix_ms: None,
            signed_payload,
        }
    }
    fn node(&self, driver: GuardedExecutionDriver) -> NodeRuntime {
        let bootstrap = driver.bootstrap().unwrap();
        NodeRuntime::new(
            NodeConfig::new("node-a", &self.trust.world_id, NodeRole::Sequencer)
                .unwrap()
                .with_tick_interval(Duration::from_millis(1000))
                .unwrap()
                .with_auto_attest_all_validators(true)
                .with_require_execution_on_commit(true),
        )
        .with_bound_chain_id(self.trust.chain_id.clone())
        .with_local_execution_bootstrap(bootstrap)
        .with_execution_hook(driver)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
#[cfg(all(unix, feature = "wasmtime", feature = "test_tier_full"))]
fn file_image(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    fn visit(
        base: &Path,
        directory: &Path,
        output: &mut std::collections::BTreeMap<PathBuf, Vec<u8>>,
    ) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(base, &path, output);
            } else {
                output.insert(
                    path.strip_prefix(base).unwrap().to_owned(),
                    fs::read(path).unwrap(),
                );
            }
        }
    }
    let mut output = std::collections::BTreeMap::new();
    visit(root, root, &mut output);
    output
}
#[track_caller]
fn wait_until(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !predicate() {
        assert!(
            Instant::now() < deadline,
            "guarded fixture did not reach expected state"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[cfg(all(unix, feature = "wasmtime", feature = "test_tier_full"))]
fn actual_node_unknown_restart_preserves_original_signed_request_and_private_predecessor() {
    let fixture = Fixture::new();
    let authority = GuardedAuthority::load(&fixture.config).unwrap();
    let before = history::load_head(&authority, &fixture.records, None).unwrap();
    let original_world = fixture.root.join("original-world");
    before
        .world(&authority.release_policy)
        .unwrap()
        .save_to_dir(&original_world)
        .unwrap();
    let original_bytes = file_image(&original_world);
    let driver = fixture.driver();
    let fence = driver.read_authority();
    let displaced = fixture.root.join("fixture-unavailable-replica");
    fs::rename(&fixture.replica, &displaced).unwrap();
    // A real ENOTDIR I/O failure makes status unknown at any process privilege;
    // local missing-record absence alone would instead be a protocol rejection.
    fs::write(&fixture.replica, b"fixture transport unavailable").unwrap();
    let request = fixture.request();
    let action = oasis7_world_service::correlation::encode_consensus_intent(&request).unwrap();
    let mut node = fixture.node(driver);
    node.submit_consensus_action_payload(42, action).unwrap();
    node.start().unwrap();
    wait_until(|| {
        fs::read(pending_path(&fixture.records))
            .ok()
            .and_then(|b| capture::decode_generic::<PendingTransaction>(&b).ok())
            .is_some_and(|p| p.candidate_ref.is_some())
    });
    let pending_bytes = fs::read(pending_path(&fixture.records)).unwrap();
    let original: PendingTransaction = capture::decode_generic(&pending_bytes).unwrap();
    assert_eq!(original.continuation.context.height, 42);
    assert_eq!(node.snapshot().consensus.committed_height, 41);
    assert_eq!(fence.current().unwrap(), fixture.initial);
    assert!(!history::evidence_path(&fixture.records, 2).exists());
    assert_eq!(file_image(&original_world), original_bytes);
    let candidate = capture::load_package(
        &LocalCasStore::new(fixture.records.join("controlled-private-cas")),
        original.candidate_ref.as_deref().unwrap(),
    )
    .unwrap();
    let input = capture::object(
        &candidate,
        &candidate.roots
            [&oasis7_distfs::controlled_authority::replicated_protocol::ArtifactRole::Input],
    )
    .unwrap();
    assert_eq!(
        input,
        to_cbor(&original.continuation.context.committed_actions).unwrap()
    );
    let candidate_digest = oasis7_runtime::blake3_hex(&to_cbor(&candidate).unwrap());
    node.stop().unwrap();
    drop(node);
    fs::remove_file(&fixture.replica).unwrap();
    fs::rename(displaced, &fixture.replica).unwrap();
    let mut incomplete = original.clone();
    incomplete.candidate_ref = None;
    fs::write(
        pending_path(&fixture.records),
        to_cbor(&incomplete).unwrap(),
    )
    .unwrap();
    let blocked_bytes = file_image(&fixture.records);
    let incomplete_err = GuardedExecutionDriver::new(
        GuardedAuthority::load(&fixture.config).unwrap(),
        fixture.records.clone(),
    )
    .err()
    .expect("missing original candidate identity must reject startup");
    assert!(
        incomplete_err.contains("candidate") || incomplete_err.contains("original"),
        "{incomplete_err}"
    );
    assert_eq!(file_image(&fixture.records), blocked_bytes);
    fs::write(pending_path(&fixture.records), &pending_bytes).unwrap();
    let mut driver = fixture.driver();
    assert_eq!(
        driver.pending_local_continuation().unwrap().unwrap(),
        original.continuation
    );
    let fence = driver.read_authority();
    let mut restarted = fixture.node(driver);
    restarted.start().unwrap();
    let mut previous_error = None;
    wait_until(|| {
        let snapshot = restarted.snapshot();
        if snapshot.last_error != previous_error {
            eprintln!("guarded restart diagnostic: {:?}", snapshot.last_error);
            previous_error = snapshot.last_error;
        }
        snapshot.consensus.committed_height == 42
    });
    restarted.stop().unwrap();
    drop(restarted);
    let evidence_bytes = fs::read(history::evidence_path(&fixture.records, 2)).unwrap();
    let evidence: DurabilityEvidence = serde_json::from_slice(&evidence_bytes).unwrap();
    assert_eq!(
        oasis7_runtime::blake3_hex(&to_cbor(&evidence.proposal.body.record).unwrap()),
        candidate_digest
    );
    let completed: PendingTransaction =
        capture::decode_generic(&fs::read(pending_path(&fixture.records)).unwrap()).unwrap();
    assert_eq!(completed.continuation, original.continuation);
    assert_eq!(completed.candidate_ref, original.candidate_ref);
    assert!(completed.published_head.is_some());
    let qualified = history::load_head(&authority, &fixture.records, None).unwrap();
    assert_eq!(qualified.record.height, 42);
    assert_ne!(qualified.record.height, qualified.snapshot.state.time);
    let key = correlation::key_digest(&request.correlation.key).unwrap();
    assert!(
        qualified
            .snapshot
            .capability_revocation_state
            .world_service_results
            .contains_key(&key)
    );
    assert_eq!(fence.current().unwrap(), qualified.head);
    // Terminal consumption is process-local: reopening revalidates the exact
    // original checkpoint instead of trusting cleared Node counters.
    let mut retry = fixture.driver();
    assert_eq!(
        retry.pending_local_continuation().unwrap().unwrap(),
        original.continuation
    );
    let NodeExecutionCommitOutcome::Applied(result) = retry
        .on_commit_outcome_with_expected(original.continuation.context.clone(), None, None)
        .unwrap()
    else {
        panic!("retained qualified continuation must remain applied")
    };
    assert_eq!(result.execution_height, 42);
    assert_eq!(
        result.execution_block_hash,
        qualified.record.execution_block_hash
    );
    retry
        .complete_local_continuation(&original.continuation.context)
        .unwrap();
    assert!(retry.pending_local_continuation().unwrap().is_none());
    drop(retry);
    let mut reopened = fixture.driver();
    assert!(reopened.pending_local_continuation().unwrap().is_some());
    let evidence_path = history::evidence_path(&fixture.records, 2);
    fs::write(&evidence_path, b"corrupt retained proof").unwrap();
    let corrupt_err = reopened.pending_local_continuation().unwrap_err();
    assert!(
        corrupt_err.contains("controlled") || corrupt_err.contains("guarded"),
        "{corrupt_err}"
    );
    drop(reopened);
    fs::write(&evidence_path, &evidence_bytes).unwrap();
    fs::remove_file(history::evidence_path(&fixture.records, 2)).unwrap();
    let pin_err = super::super::world_service_read::pin_guarded(
        &fixture.records,
        &fixture.config,
        &fence,
        None,
        None,
    )
    .err()
    .expect("missing published tail must reject guarded read");
    assert_eq!(
        pin_err,
        "guarded current publication tail is missing or changed"
    );
    // Endpoint heads still retain the irreversible original decision. Prefix
    // truncation is never permission to execute another candidate from height41.
    let truncated_err = GuardedExecutionDriver::new(
        GuardedAuthority::load(&fixture.config).unwrap(),
        fixture.records.clone(),
    )
    .err()
    .expect("truncated published tail must reject driver startup");
    assert!(truncated_err.contains("guarded"), "{truncated_err}");
}

#[test]
#[cfg(all(unix, feature = "wasmtime"))]
fn guarded_read_capture_barrier_never_returns_unpublished_successor() {
    let fixture = Fixture::new();
    let authority = GuardedAuthority::load(&fixture.config).unwrap();
    let initial = history::load_head(&authority, &fixture.records, None).unwrap();
    let captured_fence = crate::controlled_live_config::GuardedReadAuthority::from_verified(
        initial.head.clone(),
        authority.configuration_digest.clone(),
    );
    let driver = fixture.driver();
    let request = fixture.request();
    let mut node = fixture.node(driver);
    node.submit_consensus_action_payload(
        42,
        oasis7_world_service::correlation::encode_consensus_intent(&request).unwrap(),
    )
    .unwrap();
    node.start().unwrap();
    wait_until(|| node.snapshot().consensus.committed_height == 42);
    node.stop().unwrap();
    drop(node);
    let successor = history::load_head(&authority, &fixture.records, None).unwrap();
    let successor_commit = successor.commit(&authority).unwrap();
    let path = history::evidence_path(&fixture.records, 2);
    let bytes = fs::read(&path).unwrap();
    for (fixed, height) in [
        (None, None),
        (Some(&successor_commit), None),
        (None, Some(42)),
    ] {
        fs::remove_file(&path).unwrap();
        // Deterministically stage the real Node-qualified successor after the
        // reader captures its predecessor, before advancing publication fence.
        // No fabricated record, wall-clock race or executor replay is involved.
        let result = super::super::world_service_read::pin_guarded_with_capture_barrier(
            &fixture.records,
            &fixture.config,
            &captured_fence,
            fixed,
            height,
            || durable_transaction::write_file_durable(&path, &bytes).unwrap(),
        );
        if fixed.is_none() && height.is_none() {
            assert_eq!(result.unwrap().record.height, 41);
        } else {
            let err = result
                .err()
                .expect("explicit pin crossed captured publication fence");
            assert_eq!(
                err,
                "guarded pin exceeds or conflicts with captured publication fence"
            );
        }
    }
}

#[test]
#[cfg(all(unix, feature = "wasmtime"))]
fn guarded_inputs_fail_closed_before_creating_private_records() {
    use crate::controlled_live_config::{read_existing_signing_key, require_private_owned};
    use std::os::unix::fs::{PermissionsExt, symlink};
    let fixture = Fixture::new();
    let bytes = fs::read(&fixture.config).unwrap();
    let original: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    for (field, value) in [
        ("schema_version", serde_json::json!(3)),
        ("scope", serde_json::json!("formal")),
        ("status_bind", serde_json::json!("0.0.0.0:0")),
        ("unexpected", serde_json::json!(true)),
    ] {
        let mut changed = original.clone();
        changed[field] = value;
        fs::write(&fixture.config, serde_json::to_vec(&changed).unwrap()).unwrap();
        let cfg_err = GuardedAuthority::load(&fixture.config)
            .err()
            .expect("invalid guarded configuration must reject");
        assert!(cfg_err.contains("guarded"), "{cfg_err}");
        assert!(!fixture.records.exists());
    }
    fs::write(&fixture.config, &bytes).unwrap();
    let key = fixture.root.join("writer.key");
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        read_existing_signing_key(&key).unwrap_err(),
        "guarded storage/key input requires an owned private regular path"
    );
    assert_eq!(
        GuardedExecutionDriver::new(
            GuardedAuthority::load(&fixture.config).unwrap(),
            fixture.records.clone()
        )
        .err()
        .expect("non-private writer key must reject driver startup"),
        "guarded storage/key input requires an owned private regular path"
    );
    assert!(!fixture.records.exists());
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let alias = fixture.root.join("key-alias");
    symlink(&key, &alias).unwrap();
    assert_eq!(
        read_existing_signing_key(&alias).unwrap_err(),
        "guarded private input symlink component refused"
    );
    fs::set_permissions(&fixture.replica, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        require_private_owned(&fixture.replica, true).unwrap_err(),
        "guarded storage/key input requires an owned private regular path"
    );
    assert_eq!(
        GuardedExecutionDriver::new(
            GuardedAuthority::load(&fixture.config).unwrap(),
            fixture.records.clone()
        )
        .err()
        .expect("non-private replica directory must reject driver startup"),
        "guarded storage/key input requires an owned private regular path"
    );
    assert!(!fixture.records.exists());
}

#[path = "controlled_live_remote.rs"]
mod remote;
