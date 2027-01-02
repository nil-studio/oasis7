use super::*;
use crate::submit_api_test_support::assert_non_empty_debug_err;

// tier_full(network): live loopback management status and migration HTTP endpoint suite
#[cfg(feature = "test_tier_full")]
#[test]
fn data_directory_migration_preserves_identity_and_retries_only_from_receipt() {
    let (_fixture, config, handle, current) = operation_fixture();
    let binding = actions::binding(&config).unwrap();
    let stopped =
        actions::stop(&binding.data_dir, "stop-before-migration", &current, 2000).unwrap();
    handle.join().unwrap().unwrap();
    let destination = config
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("migrated-node-data");
    let request = Request {
        api_version: "oasis7.local-operation/v1".into(),
        operation_id: "migration-once".into(),
        world_id: binding.world_id.clone(),
        chain_id: binding.chain_id.clone(),
        kind: Kind::MigrateDataDirectory,
        config: config.clone(),
        expected_generation: stopped.target.generation,
        expected_config_digest: binding.config_digest.clone(),
        expected_instance: Some(stopped.target.clone()),
        managed_target: None,
        migration: Some(super::super::model::DataDirectoryMigrationV1 {
            source: binding.data_dir.clone(),
            destination: destination.clone(),
        }),
        authorization: None,
        package_upgrade: None,
    };
    let mut store = Store::open(&binding.data_dir.join("management")).unwrap();
    let admitted = store
        .admit(planner::plan(request.clone()).unwrap())
        .unwrap();
    let migrated = executor::resume(&mut store, &request.operation_id, admitted.revision).unwrap();
    assert_eq!(migrated.state, "succeeded");
    let receipt = migrated.migration_receipt.clone().unwrap();
    assert_eq!(receipt.world_id, binding.world_id);
    assert_eq!(receipt.chain_id, binding.chain_id);
    assert!(!receipt.peer_id.is_empty());
    assert!(config.exists(), "source directory remains available");
    assert_eq!(
        actions::binding(&destination.join("node.json"))
            .unwrap()
            .data_dir,
        destination.clone()
    );
    let recovered = super::super::recover::reconstruct(request.clone()).unwrap();
    assert_eq!(recovered.state, "succeeded");
    assert_eq!(recovered.migration_receipt, Some(receipt.clone()));
    std::fs::remove_dir_all(&destination).unwrap();
    let unknown = super::super::super::node_lifecycle::migration::query_data_directory_migration(
        &config,
        &destination,
        &request.operation_id,
        &migrated.request_digest,
        &stopped.target,
    )
    .unwrap_err();
    assert!(unknown.contains("ORIGINAL_OUTCOME_UNKNOWN"));
}

// tier_full(network): live loopback management status and migration HTTP endpoint suite
#[cfg(feature = "test_tier_full")]
#[test]
fn migration_dispatch_without_source_intent_stays_query_only() {
    let (_fixture, config, handle, current) = operation_fixture();
    let binding = actions::binding(&config).unwrap();
    let stopped = actions::stop(
        &binding.data_dir,
        "stop-before-unknown-migration",
        &current,
        2000,
    )
    .unwrap();
    handle.join().unwrap().unwrap();
    let destination = config
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("migration-unknown-destination");
    let request = Request {
        api_version: "oasis7.local-operation/v1".into(),
        operation_id: "migration-no-intent".into(),
        world_id: binding.world_id,
        chain_id: binding.chain_id,
        kind: Kind::MigrateDataDirectory,
        config: config.clone(),
        expected_generation: stopped.target.generation,
        expected_config_digest: binding.config_digest,
        expected_instance: Some(stopped.target),
        managed_target: None,
        migration: Some(super::super::model::DataDirectoryMigrationV1 {
            source: binding.data_dir.clone(),
            destination: destination.clone(),
        }),
        authorization: None,
        package_upgrade: None,
    };
    let mut admitted = planner::plan(request.clone()).unwrap();
    admitted.dispatched = true;
    let migration_action = admitted.action_id("migration");
    admitted.action_attempts.push(migration_action);
    let mut store = Store::open(&binding.data_dir.join("management")).unwrap();
    let admitted = store.admit(admitted).unwrap();
    let result = executor::resume(&mut store, &request.operation_id, admitted.revision).unwrap();
    assert_eq!(result.state, "reconciling");
    assert!(result.blocker.unwrap().contains("query only"));
    assert!(!destination.exists());
    assert!(!binding.data_dir.join("management-migrations").exists());
    assert_non_empty_debug_err(
        &super::super::recover::reconstruct(request),
        "super::super::recover::reconstruct(request)",
    );
}

// tier_full(network): live loopback management status and migration HTTP endpoint suite
#[cfg(feature = "test_tier_full")]
#[test]
fn package_plan_rejects_non_symlink_current_before_operation_admission() {
    use super::super::super::node_lifecycle::package::{
        LOCAL_NATIVE_PROFILE, LocalNativePackageArtifactV1, PackageUpgradeV1,
    };
    use std::fs;

    let (_fixture, config, handle, current) = operation_fixture();
    let binding = actions::binding(&config).unwrap();
    let node_root = config.parent().unwrap().join("package-plan-preimage");
    fs::create_dir_all(node_root.join("current")).unwrap();

    let runtime_binary = fs::canonicalize("/usr/bin/true").unwrap();
    let buildinfo = config.parent().unwrap().join("package-candidate-BUILDINFO");
    fs::write(&buildinfo, "candidate package provenance\n").unwrap();
    let helper_script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/p2p-public-testnet-package-node-upgrade.sh")
        .canonicalize()
        .unwrap();
    let package_upgrade = PackageUpgradeV1 {
        api_version: "oasis7.local-package-upgrade-request/v1".into(),
        profile: LOCAL_NATIVE_PROFILE.into(),
        node_root: node_root.canonicalize().unwrap(),
        helper_script: Some(helper_script.clone()),
        helper_sha256: Some(io::sha256(&helper_script).unwrap()),
        package_deb: None,
        package_deb_sha256: None,
        ops_tools_tar: None,
        ops_tools_tar_sha256: None,
        native_artifact: Some(LocalNativePackageArtifactV1 {
            runtime_sha256: io::sha256(&runtime_binary).unwrap(),
            runtime_binary,
            buildinfo_sha256: io::sha256(&buildinfo).unwrap(),
            buildinfo,
        }),
        candidate_chain_config: None,
        package_version: "0.0.1+preimage-test".into(),
        commit: "0123456789abcdef0123456789abcdef01234567".into(),
        run_id: "preimage-test-run".into(),
        artifact_ref: Some("local-test-artifact".into()),
    };
    let request = Request {
        api_version: "oasis7.local-operation/v1".into(),
        operation_id: "package-plan-nonsymlink".into(),
        world_id: binding.world_id,
        chain_id: binding.chain_id,
        kind: Kind::PackageUpgrade,
        config: config.clone(),
        expected_generation: current.generation,
        expected_config_digest: binding.config_digest,
        expected_instance: Some(current.clone()),
        managed_target: None,
        migration: None,
        authorization: None,
        package_upgrade: Some(package_upgrade),
    };

    let result = planner::plan(request);
    let cleanup = actions::stop(
        &binding.data_dir,
        "package-plan-nonsymlink-cleanup",
        &current,
        2_000,
    );
    let receiver_result = handle.join().unwrap();

    assert!(result.unwrap_err().contains("current to be a symlink"));
    cleanup.unwrap();
    receiver_result.unwrap();
    assert!(!node_root.join("package-upgrade-operations").exists());
}

// tier_full(network): live loopback management status and migration HTTP endpoint suite
#[cfg(feature = "test_tier_full")]
#[test]
fn operation_result_binds_verified_formal_read_to_exact_operation_and_instance() {
    use crate::formal_read_fixtures as fixtures;
    use oasis7_client_api::world_service::{
        ReadWorldViewRequest, WORLD_SERVICE_CONTRACT_VERSION, WorldIdentity,
    };
    use oasis7_world_service::{
        authority,
        client::{
            FormalReadTrustConfigV1, RemoteWorldServiceClient, WorldServiceClientConfig,
            WorldServicePort,
        },
        formal_read::FormalReadHistoryV1,
        formal_read_service::{FormalCommittedReadService, FormalReadPublication},
        wire::SignedReadRequest,
    };
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };

    let (world, trust, anchor, _) = fixtures::actual_world_initial_fixture();
    let origin = FormalReadPublication::new(anchor.clone(), world.clone()).unwrap();
    let service = FormalCommittedReadService::new(
        trust.clone(),
        FormalReadPublication::new(anchor.clone(), world).unwrap(),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let (offset, length) = loop {
            let mut chunk = [0; 4096];
            let n = stream.read(&mut chunk).unwrap();
            assert!(n > 0, "formal client closed before its signed read");
            bytes.extend_from_slice(&chunk[..n]);
            if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                let header = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                assert!(header.starts_with("post /v1/world/view "));
                let length = header
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .unwrap()
                    .trim()
                    .parse::<usize>()
                    .unwrap();
                if bytes.len() >= end + 4 + length {
                    break (end + 4, length);
                }
            }
        };
        let signed: SignedReadRequest<ReadWorldViewRequest> =
            serde_json::from_slice(&bytes[offset..offset + length]).unwrap();
        authority::verify_read_request("/v1/world/view", &signed).unwrap();
        let payload = service
            .read(
                &signed,
                &origin,
                &FormalReadHistoryV1 {
                    schema_version: 1,
                    steps: vec![],
                },
            )
            .unwrap();
        let digest = authority::request_digest("/v1/world/view", &signed).unwrap();
        let reply =
            authority::sign_service_response("/v1/world/view", digest, payload, &fixtures::h(9))
                .unwrap();
        let body = serde_json::to_vec(&reply).unwrap();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(&body).unwrap();
    });
    let checkpoint = anchor.checkpoint();
    let client = RemoteWorldServiceClient::new(WorldServiceClientConfig {
        formal_read_trust: Some(FormalReadTrustConfigV1 {
            initial_trust: trust.clone(),
            checkpoint_digest: checkpoint.digest().unwrap(),
            checkpoint,
        }),
        endpoint,
        trusted_service_public_key: fixtures::public(9),
        expected_world: WorldIdentity {
            world_id: trust.world.world_id.clone(),
            genesis_digest: trust.world.genesis_digest.clone(),
        },
        scope_id: "public".into(),
        read_private_key_hex: fixtures::h(7),
        timeout: Duration::from_secs(5),
        max_response_bytes: 16 * 1024 * 1024,
    })
    .unwrap();
    let view = client
        .read_view(ReadWorldViewRequest {
            observation_nonce: None,
            formal_anchor: None,
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            world: WorldIdentity {
                world_id: trust.world.world_id.clone(),
                genesis_digest: trust.world.genesis_digest.clone(),
            },
            scope_id: "public".into(),
            min_commit: None,
            fixed_commit: None,
            deadline_unix_ms: None,
        })
        .unwrap();
    server.join().unwrap();

    let instance = super::super::super::node_lifecycle::LocalInstance {
        api_version: "oasis7.local-node-instance/v1".into(),
        action_id: "op:verified-operation:start".into(),
        generation: 4,
        incarnation: "0123456789abcdef0123456789abcdef".into(),
        config_digest: "b".repeat(64),
        supervisor_pid: 77,
        runtime_pid: Some(78),
        started_unix_ms: 99,
        state: "running".into(),
        exit_code: None,
    };
    let local_result = super::super::super::node_lifecycle::LocalActionRecord {
        api_version: "oasis7.local-node-action/v1".into(),
        action_id: instance.action_id.clone(),
        payload_digest: io::digest(&("start", instance.config_digest.clone(), 3_u64)).unwrap(),
        kind: "start".into(),
        expected_generation: 3,
        target: instance.clone(),
        runtime_artifact: None,
    };
    let observation =
        super::super::super::node_lifecycle::operation_read::VerifiedOperationReadV1 {
            view,
            node_id: "node-a".into(),
            world_id: trust.world.world_id.clone(),
            chain_id: trust.world.chain_id.clone(),
            instance: instance.clone(),
        };
    let request = Request {
        api_version: "oasis7.local-operation/v1".into(),
        operation_id: "verified-operation".into(),
        world_id: trust.world.world_id.clone(),
        chain_id: trust.world.chain_id.clone(),
        kind: Kind::Start,
        config: std::path::PathBuf::from("/tmp/verified-node.json"),
        expected_generation: 3,
        expected_config_digest: "b".repeat(64),
        expected_instance: None,
        managed_target: None,
        migration: None,
        authorization: None,
        package_upgrade: None,
    };
    let request_digest = io::digest(&request).unwrap();
    let record = Record {
        request,
        request_digest,
        revision: 1,
        state: "succeeded".into(),
        stage: "local_process_started".into(),
        dispatched: true,
        cancel_requested: false,
        recovered: false,
        blocker: None,
        results: vec![local_result],
        remote_results: vec![],
        action_attempts: vec!["op:verified-operation:start".into()],
        migration_receipt: None,
        migration_capacity_plan: None,
        protected_handoff_plan: None,
        formal_handoff: None,
        healthy_durable_set_plan: None,
        healthy_durable_set_progress: None,
        operation_result: None,
        package_upgrade_progress: None,
    };
    let mut result = super::super::result::OperationResultV1::collect(&record).unwrap();
    result
        .attach_verified_world_view(&record, &observation)
        .unwrap();
    assert!(result.protocol.is_some());
    assert!(
        result
            .protocol
            .as_ref()
            .unwrap()
            .verified_commitment_digest
            .starts_with("blake3:")
    );
    result.validate_record_binding(&record).unwrap();

    let private_temp_root = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let store_path = private_temp_root.join(format!(
        "oasis7-operation-result-{}",
        io::random_id().unwrap()
    ));
    io::private_dir(&store_path).unwrap();
    let mut store = Store::open(&store_path).unwrap();
    store.admit(record.clone()).unwrap();
    let mut record_with_observation = record.clone();
    record_with_observation.operation_result = Some(result.clone());
    let persisted = store.cas(record_with_observation, 1).unwrap();
    assert_eq!(
        persisted
            .operation_result
            .as_ref()
            .unwrap()
            .protocol
            .as_ref(),
        result.protocol.as_ref()
    );
    let reopened = Store::snapshot(&store_path, "verified-operation").unwrap();
    assert_eq!(
        reopened
            .operation_result
            .as_ref()
            .unwrap()
            .protocol
            .as_ref(),
        result.protocol.as_ref()
    );
    std::fs::remove_dir_all(&store_path).unwrap();

    let mut changed = record.clone();
    changed.request.operation_id.push_str("-other");
    assert_non_empty_debug_err(
        &result.validate_record_binding(&changed),
        "result.validate_record_binding(&changed)",
    );
    let wrong_instance = super::super::super::node_lifecycle::LocalInstance {
        generation: instance.generation + 1,
        ..instance.clone()
    };
    let wrong_observation =
        super::super::super::node_lifecycle::operation_read::VerifiedOperationReadV1 {
            view: observation.view.clone(),
            node_id: observation.node_id.clone(),
            world_id: observation.world_id.clone(),
            chain_id: observation.chain_id.clone(),
            instance: wrong_instance,
        };
    let mut wrong_result = super::super::result::OperationResultV1::collect(&record).unwrap();
    assert_non_empty_debug_err(
        &wrong_result.attach_verified_world_view(&record, &wrong_observation),
        "wrong_result .attach_verified_world_view(&record, &wrong_observation)",
    );
}

// tier_full(network): live loopback management status and migration HTTP endpoint suite
#[cfg(feature = "test_tier_full")]
#[test]
fn protected_handoff_admission_persists_exact_plan_in_shared_result() {
    use super::super::super::formal_live_runtime::FormalRuntimeInstanceV1;
    use super::super::{
        model::OperationAuthorizationV1, protected_handoff::ProtectedSignerHandoffPlanV1,
    };

    let predecessor = FormalRuntimeInstanceV1 {
        api_version: "oasis7.formal-runtime-owner/v1".into(),
        operation_id: "old-runtime-op".into(),
        request_digest: "a".repeat(64),
        incarnation: "0".repeat(32),
        config_digest: "b".repeat(64),
        node_id: "node-a".into(),
        world_id: "world-a".into(),
        chain_id: "chain-a".into(),
        authority_id: "c".repeat(64),
        authority_epoch: 7,
        profile_version: 2,
        process_id: 123,
    };
    let request = Request {
        api_version: "oasis7.local-operation/v1".into(),
        operation_id: "handoff-op".into(),
        world_id: predecessor.world_id.clone(),
        chain_id: predecessor.chain_id.clone(),
        kind: Kind::ProtectedSignerMigration,
        config: std::path::PathBuf::from("/private/old/formal.json"),
        expected_generation: predecessor.authority_epoch,
        expected_config_digest: predecessor.config_digest.clone(),
        expected_instance: None,
        managed_target: None,
        migration: None,
        authorization: Some(OperationAuthorizationV1::ProtectedSignerTransfer {
            formal_live_config_file: std::path::PathBuf::from("/private/new/formal.json"),
            target_signer_public_key: "d".repeat(64),
            expected_predecessor_instance: Some(Box::new(predecessor.clone())),
        }),
        package_upgrade: None,
    };
    let request_digest = io::digest(&request).unwrap();
    let plan = ProtectedSignerHandoffPlanV1 {
        api_version: "oasis7.protected-signer-handoff-plan/v1".into(),
        request_digest: request_digest.clone(),
        predecessor_config_file: request.config.clone(),
        predecessor_config_digest: predecessor.config_digest.clone(),
        predecessor_input_bundle_digest: "e".repeat(64),
        predecessor_recovery_digest: None,
        predecessor_writer_directory: std::path::PathBuf::from("/private/old/writer"),
        predecessor_instance: predecessor,
        successor_config_file: std::path::PathBuf::from("/private/new/formal.json"),
        successor_config_digest: "f".repeat(64),
        successor_input_bundle_digest: "1".repeat(64),
        recovery_permission_digest: "2".repeat(64),
        recovery_cut_position: 10,
        successor_writer_directory: std::path::PathBuf::from("/private/new/writer"),
        target_signer_public_key: "d".repeat(64),
    };
    let record = Record {
        request,
        request_digest,
        revision: 1,
        state: "queued".into(),
        stage: "prepared".into(),
        dispatched: false,
        cancel_requested: false,
        recovered: false,
        blocker: None,
        results: vec![],
        remote_results: vec![],
        action_attempts: vec![],
        migration_receipt: None,
        migration_capacity_plan: None,
        protected_handoff_plan: Some(plan),
        formal_handoff: None,
        healthy_durable_set_plan: None,
        healthy_durable_set_progress: None,
        operation_result: None,
        package_upgrade_progress: None,
    };
    let private_temp_root = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let store_path = private_temp_root.join(format!(
        "oasis7-protected-handoff-{}",
        io::random_id().unwrap()
    ));
    io::private_dir(&store_path).unwrap();
    let mut store = Store::open(&store_path).unwrap();
    let admitted = store.admit(record).unwrap();
    let envelope = admitted.operation_result.as_ref().unwrap();
    assert_eq!(envelope.target_id, "node-a");
    assert!(envelope.instance.is_none());
    assert!(envelope.formal_handoff.is_none());
    drop(store);
    let persisted = Store::snapshot(&store_path, "handoff-op").unwrap();
    assert_eq!(persisted.state, "queued");
    assert_eq!(persisted.operation_result.unwrap().target_id, "node-a");
    std::fs::remove_dir_all(&store_path).unwrap();
}
