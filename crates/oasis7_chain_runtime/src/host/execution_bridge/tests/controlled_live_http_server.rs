//! HTTP pure-client integration check against `handle_guarded_connection`.
use super::super::controlled_live::GuardedExecutionDriver;
use crate::controlled_live_config::{ENGINEERING_SCOPE, GuardedAuthority, GuardedConfiguration};
use ed25519_dalek::SigningKey;
use oasis7_distfs::controlled_authority::{
    activation::{InitialActivationPolicy, issue_initial_activation},
    replicated_protocol::{
        ArtifactObject, ArtifactRole, ClosedRecord, DurabilityEvidence, EndpointRole, FileEndpoint,
        FixedTrust, HeadAnchor, ProposalBody, SignedProposal, verify_evidence,
    },
};
use oasis7_node::{NodeConfig, NodeRole, NodeRuntime};
use oasis7_runtime::ChainResourceDerivationContext;
use oasis7_world_service::*;
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

static SERIAL: AtomicU64 = AtomicU64::new(0);

fn wait_until(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("condition did not converge before deadline");
}

fn build_live_cli_fixture() -> (Vec<u8>, Vec<u8>) {
    let writer = SigningKey::from_bytes(&[1; 32]);
    let primary = SigningKey::from_bytes(&[2; 32]);
    let replica = SigningKey::from_bytes(&[3; 32]);
    let issuer = SigningKey::from_bytes(&[9; 32]);
    let trust = FixedTrust {
        world_id: "world-guarded-live".into(),
        chain_id: "chain-guarded-live".into(),
        genesis_digest: "genesis-guarded-live".into(),
        authority_epoch: 1,
        writer_public_key: hex::encode(writer.verifying_key().to_bytes()),
        primary_public_key: hex::encode(primary.verifying_key().to_bytes()),
        replica_public_key: hex::encode(replica.verifying_key().to_bytes()),
    };
    let owner_pub = sign_read_request("owner", (), &hex::encode([7; 32]))
        .unwrap()
        .subject_public_key;
    let world = super::world_service::live_fixture_world(&trust.world_id, &owner_pub);
    let snapshot = world.snapshot_with_chain_resource_context(
        ChainResourceDerivationContext {
            world_id: &trust.world_id,
            chain_id: &trust.chain_id,
            genesis_ref: Some(&trust.genesis_digest),
            created_at_height: 0,
            manifest_height: 41,
            commit_block_hash: Some("fixture-block"),
            tick: world.state().time,
        },
        "fixture-config",
        "fixture-generation",
    );
    let snap_bytes = oasis7_world_state::codec::snapshot_cbor(&snapshot).unwrap();
    let jour_bytes = oasis7_world_state::codec::journal_cbor(world.journal()).unwrap();
    let manifest_bytes = serde_cbor::to_vec(&serde_json::json!({"height": 41})).unwrap();
    let snap_hash = oasis7_runtime::blake3_hex(&snap_bytes);
    let jour_hash = oasis7_runtime::blake3_hex(&jour_bytes);
    let man_hash = oasis7_runtime::blake3_hex(&manifest_bytes);
    let mut roots = BTreeMap::new();
    roots.insert(ArtifactRole::Snapshot, snap_hash.clone());
    roots.insert(ArtifactRole::Journal, jour_hash.clone());
    roots.insert(ArtifactRole::ExecutionManifest, man_hash.clone());
    let mut objects = vec![
        ArtifactObject {
            content_hash: snap_hash.clone(),
            bytes: snap_bytes,
            references: vec![],
        },
        ArtifactObject {
            content_hash: jour_hash,
            bytes: jour_bytes,
            references: vec![],
        },
        ArtifactObject {
            content_hash: man_hash.clone(),
            bytes: manifest_bytes,
            references: vec![],
        },
    ];
    objects.sort_by(|a, b| a.content_hash.cmp(&b.content_hash));
    let record = ClosedRecord {
        world_id: trust.world_id.clone(),
        chain_id: trust.chain_id.clone(),
        genesis_digest: trust.genesis_digest.clone(),
        authority_epoch: 1,
        height: 41,
        before_state_root: snap_hash.clone(),
        after_state_root: snap_hash.clone(),
        payload_digest: oasis7_runtime::blake3_hex(b"activation"),
        roots,
        objects,
    };
    let genesis = trust.genesis_anchor().unwrap();
    let proposal = SignedProposal::sign(
        ProposalBody {
            schema_version: 1,
            trust: trust.clone(),
            parent: genesis.clone(),
            record,
        },
        &writer,
    )
    .unwrap();
    let root_tmp = super::temp_dir("guarded-http-act");
    fs::create_dir_all(&root_tmp).unwrap();
    let p_ep = FileEndpoint::initialize(
        root_tmp.join("p"),
        trust.clone(),
        EndpointRole::Primary,
        primary,
    )
    .unwrap();
    let r_ep = FileEndpoint::initialize(
        root_tmp.join("r"),
        trust.clone(),
        EndpointRole::Replica,
        replica,
    )
    .unwrap();
    let p_rec = p_ep.accept(&proposal).unwrap();
    let r_rec = r_ep.accept(&proposal).unwrap();
    let evidence = DurabilityEvidence {
        proposal,
        primary_receipt: p_rec,
        replica_receipt: r_rec,
    };
    let _ = fs::remove_dir_all(&root_tmp);
    let cert =
        issue_initial_activation(&trust, &snap_hash, &man_hash, 41, &evidence, &issuer).unwrap();
    let policy = InitialActivationPolicy {
        trust,
        issuer_public_key: hex::encode(issuer.verifying_key().to_bytes()),
        initial_state_root: snap_hash,
        execution_manifest_root: man_hash,
        activation_height: 41,
    };
    let anchor = verify_evidence(&evidence, &policy.trust, &genesis).unwrap();
    let cfg = serde_json::json!({
        "schema_version": 1,
        "issuer_policy": {
            "trust": policy.trust,
            "issuer_public_key": policy.issuer_public_key,
            "initial_state_root": policy.initial_state_root,
            "execution_manifest_root": policy.execution_manifest_root,
            "activation_height": policy.activation_height,
        },
        "minimum_head": anchor,
        "release_security_policy": {
            "allow_builtin_manifest_fallback": true,
            "allow_identity_hash_signature": true,
            "require_trusted_signer_allowlist": false,
            "trusted_module_signers": {},
        }
    });
    let _ = cert;
    (
        serde_json::to_vec(&cfg).unwrap(),
        serde_json::to_vec(&evidence).unwrap(),
    )
}

struct Fixture {
    root: PathBuf,
    config: PathBuf,
    records: PathBuf,
    trust: FixedTrust,
}

impl Fixture {
    fn new() -> Self {
        let root = super::temp_dir(&format!(
            "guarded-live-http-{}",
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let root = fs::canonicalize(root).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let (config_bytes, evidence_bytes) = build_live_cli_fixture();
        let evidence: DurabilityEvidence = serde_json::from_slice(&evidence_bytes).unwrap();
        let trust = evidence.proposal.body.trust.clone();
        let initial: HeadAnchor =
            verify_evidence(&evidence, &trust, &trust.genesis_anchor().unwrap()).unwrap();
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
                replica_directory: replica,
                writer_key_file,
                primary_key_file,
                replica_key_file,
                minimum_runtime_head: initial,
            })
            .unwrap(),
        )
        .unwrap();
        Self {
            root,
            config,
            records,
            trust,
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

#[test]
#[cfg(all(unix, feature = "wasmtime"))]
fn signed_http_pure_client_requires_explicit_prerequisite_policy_for_all_operations() {
    use oasis7_world_service::client::{
        RemoteWorldServiceClient, WorldServiceClientConfig, WorldServicePort,
    };
    use oasis7_world_service::verified_view::ReadEvidencePolicy;
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        sync::{Arc, Mutex},
    };
    let fixture = Fixture::new();
    let driver = fixture.driver();
    let fence = driver.read_authority();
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
    let runtime = Arc::new(Mutex::new(node));
    let context = crate::controlled_live_runtime::GuardedConnectionContext {
        world_id: fixture.trust.world_id.clone(),
        config_path: fixture.config.clone(),
        read_authority: fence,
    };
    let private = hex::encode([9; 32]);
    let signer = crate::FeedbackSubmitSigner {
        public_key_hex: hex::encode(SigningKey::from_bytes(&[9; 32]).verifying_key().to_bytes()),
        private_key_hex: private,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let config = WorldServiceClientConfig {
        formal_read_trust: None,
        endpoint: format!("http://{address}"),
        trusted_service_public_key: signer.public_key_hex.clone(),
        expected_world: request.correlation.key.world.clone(),
        scope_id: "agent:agent-a".into(),
        read_private_key_hex: hex::encode([7; 32]),
        timeout: Duration::from_secs(5),
        max_response_bytes: 4 * 1024 * 1024,
    };
    let records = fixture.records.clone();
    let server = thread::spawn(move || {
        for _ in 0..17 {
            let (stream, _) = listener.accept().unwrap();
            crate::status_server_support::handle_guarded_connection(
                stream, &runtime, &context, &records, &signer,
            )
            .unwrap();
        }
    });
    let mut public_config = config.clone();
    public_config.scope_id = "public".into();
    let ordinary_public = RemoteWorldServiceClient::new(public_config.clone()).unwrap();
    let diagnostic_public = RemoteWorldServiceClient::new_with_evidence_policy(
        public_config,
        ReadEvidencePolicy::AllowControlledPrerequisite,
    )
    .unwrap();
    let ordinary = RemoteWorldServiceClient::new(config.clone()).unwrap();
    let engineering = RemoteWorldServiceClient::new_with_evidence_policy(
        config,
        ReadEvidencePolicy::AllowControlledPrerequisite,
    )
    .unwrap();
    assert_ne!(
        ordinary.read_authority_identity().unwrap(),
        engineering.read_authority_identity().unwrap()
    );
    let view_request = ReadWorldViewRequest {
        observation_nonce: None,
        formal_anchor: None,
        contract_version: 1,
        world: request.correlation.key.world.clone(),
        scope_id: "agent:agent-a".into(),
        min_commit: None,
        fixed_commit: None,
        deadline_unix_ms: None,
    };
    let initial = engineering.read_view(view_request.clone()).unwrap();
    let changes = ReadWorldChangesRequest {
        contract_version: 1,
        cursor: initial.continuation().clone(),
        max_items: 32,
        max_bytes: 1024 * 1024,
    };
    let lookup = LookupIntentRequest {
        contract_version: 1,
        key: request.correlation.key.clone(),
    };
    assert!(matches!(
        ordinary.describe(),
        Err(oasis7_world_service::client::WorldServiceClientError::Assurance(_))
    ));
    assert!(matches!(
        ordinary.submit(request.clone()),
        Err(oasis7_world_service::client::WorldServiceClientError::Assurance(_))
    ));
    assert!(matches!(
        ordinary.lookup(lookup.clone(), request.signed_payload.clone()),
        Err(oasis7_world_service::client::WorldServiceClientError::Assurance(_))
    ));
    assert!(matches!(
        ordinary.read_view(view_request.clone()),
        Err(oasis7_world_service::client::WorldServiceClientError::Assurance(_))
    ));
    assert!(matches!(
        ordinary.read_changes(changes.clone()),
        Err(oasis7_world_service::client::WorldServiceClientError::Assurance(_))
    ));
    assert_eq!(
        engineering
            .describe()
            .unwrap()
            .execution_evidence_scope
            .as_deref(),
        Some(oasis7_distfs::controlled_authority::replicated_protocol::EVIDENCE_SCOPE)
    );
    let SubmitObservation::Response(response) = engineering.submit(request.clone()).unwrap() else {
        panic!("qualified fixture should have immutable result")
    };
    assert!(matches!(response.outcome, IntentOutcome::Committed { .. }));
    assert!(matches!(
        engineering
            .lookup(lookup, request.signed_payload)
            .unwrap()
            .outcome,
        IntentOutcome::Committed { .. }
    ));
    assert_eq!(
        engineering
            .read_view(view_request)
            .unwrap()
            .evidence_policy(),
        ReadEvidencePolicy::AllowControlledPrerequisite
    );
    assert_eq!(
        engineering
            .read_changes(changes)
            .unwrap()
            .execution_evidence_scope
            .as_deref(),
        Some(oasis7_distfs::controlled_authority::replicated_protocol::EVIDENCE_SCOPE)
    );
    let membership_request = ReadMembershipRequest {
        contract_version: 1,
        world: request.correlation.key.world.clone(),
        min_commit: Some(initial.version().commit.clone()),
        fixed_commit: None,
    };
    assert!(matches!(
        ordinary_public.read_membership(membership_request.clone()),
        Err(oasis7_world_service::client::WorldServiceClientError::Assurance(_))
    ));
    let membership = diagnostic_public
        .read_membership(membership_request)
        .unwrap();
    assert_eq!(membership.response().commit, initial.version().commit);
    assert_eq!(
        membership.response().execution_evidence_scope.as_deref(),
        Some(verified_view::CONTROLLED_PREREQUISITE_READ_SCOPE)
    );
    assert_eq!(membership.response().applied_consensus_membership, None);
    assert!(!membership.response().supports_safe_runtime_update);
    for (path, expected) in [
        ("/checkpoint", "404"),
        (VIEW_PATH, "503"),
        (MEMBERSHIP_PATH, "503"),
    ] {
        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(stream, "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(response.starts_with(&format!("HTTP/1.1 {expected}")));
    }
    server.join().unwrap();
}
