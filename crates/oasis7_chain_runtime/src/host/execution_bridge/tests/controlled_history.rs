use super::super::controlled_capture as capture;
use super::super::controlled_history::{
    TrustedHistoryConfiguration, request_identity, verify_history,
};
use super::*;
use oasis7_distfs::controlled_authority::replicated_protocol::{
    EndpointRole, FileEndpoint, FixedTrust, ProtocolOutcome, ReplicatedCoordinator,
};
use oasis7_node::NodeExecutionHook;
use oasis7_runtime::{
    Action, ModuleKind, ModuleLimits, ModuleManifest, ModuleRole, ModuleSubscription,
    ModuleSubscriptionStage,
};
use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};
use oasis7_world_service::consensus_action_payload::{
    ConsensusActionPayloadEnvelope, encode_consensus_action_payload,
};

fn key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}
fn trust() -> FixedTrust {
    FixedTrust {
        world_id: "w1".into(),
        chain_id: "c1".into(),
        genesis_digest: "a".repeat(64),
        authority_epoch: 4,
        writer_key: hex::encode(key(1).verifying_key().to_bytes()),
        primary_id: "p".into(),
        primary_key: hex::encode(key(2).verifying_key().to_bytes()),
        replica_id: "r".into(),
        replica_key: hex::encode(key(3).verifying_key().to_bytes()),
    }
}
fn context(height: u64, nonce: u64) -> NodeExecutionCommitContext {
    let action = Action::ScheduleRecipe {
        requester_agent_id: "agent-0".into(),
        factory_id: "absent-factory".into(),
        recipe_id: "recipe.test".into(),
        plan: oasis7_agent_api::RecipeExecutionPlan::accepted(1, vec![], vec![], vec![], 0, 1),
        logistics_route_ids: vec![],
        logistics_path_ids: vec![],
    };
    let origin = oasis7_runtime::GameplaySubmissionOrigin {
        verified_player_id: "player".into(),
        public_key: "b".repeat(64),
        auth_nonce: nonce,
        hosted_registration_nonce: Some("registration".into()),
        requester_agent_id: "agent-0".into(),
        factory_id: "absent-factory".into(),
        recipe_id: "recipe.test".into(),
    };
    let envelope = ConsensusActionPayloadEnvelope::from_recipe_submission(action, origin);
    let action = oasis7_node::NodeConsensusAction::from_payload(
        nonce,
        "node-transport",
        encode_consensus_action_payload(&envelope).unwrap(),
    )
    .unwrap();
    NodeExecutionCommitContext {
        world_id: "w1".into(),
        node_id: "node-a".into(),
        proposer_id: "node-a".into(),
        height,
        slot: height,
        epoch: 4,
        node_block_hash: format!("node-{height}"),
        action_root: compute_consensus_action_root(std::slice::from_ref(&action)).unwrap(),
        committed_actions: vec![action],
        committed_at_unix_ms: height as i64 * 1000,
    }
}
#[test]
fn controlled_history_rejects_decodable_service_envelopes_without_dropping_them() {
    use oasis7_world_service::*;
    let legacy = context(1, 1);
    let original = capture::supported_origin(&legacy).unwrap();
    assert_eq!(original.submission.auth_nonce, 1);
    let world = oasis7_runtime_world_host::world::new();
    capture::prepare(&world, &legacy).unwrap();
    let signed = sign_read_request(
        "scheduler",
        SchedulerIntentV1 {
            task_prefix_binding_revision: 0,
            agent_id: "agent-0".into(),
            request_id: "service-history-boundary".into(),
            delegation_generation: 0,
            captured_base_binding: oasis7_runtime::RuntimeCognitionBaseBindingV1 {
                world_id: "w1".into(),
                branch_id: "main".into(),
                finality_epoch: 0,
                finality_block_hash: None,
                finality_status: "pending".into(),
                base_tick: 0,
                base_world_hash: "0".repeat(64),
                reorg_epoch: 0,
                runtime_manifest_hash: "0".repeat(64),
            },
            operation: SchedulerOperationV1::ReleaseLease {
                lease_id: "original-lease".into(),
            },
        },
        &hex::encode(key(1).to_bytes()),
    )
    .unwrap();
    verify_read_request("scheduler", &signed).unwrap();
    let payload = WorldServicePayloadV1::Scheduler(signed);
    let request = SubmitIntentRequest {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        correlation: derive_correlation(
            WorldIdentity {
                world_id: "w1".into(),
                genesis_digest: "a".repeat(64),
            },
            &payload,
        )
        .unwrap(),
        deadline_unix_ms: None,
        signed_payload: payload,
    };
    request.validate().unwrap();
    // Both service encodings accepted by the shared execution decoder stay
    // outside the single legacy origin-bearing ScheduleRecipe history scope.
    for envelope in [
        oasis7_world_service::correlation::encode_consensus_intent(&request).unwrap(),
        encode_consensus_action_payload(&ConsensusActionPayloadEnvelope {
            version: 1,
            auth: None,
            gameplay_submission_origin: None,
            body:
                oasis7_world_service::consensus_action_payload::ConsensusActionPayloadBody::WorldServiceIntent {
                    request: request.clone(),
                },
        })
        .unwrap(),
    ] {
        let action =
            oasis7_node::NodeConsensusAction::from_payload(2, "node-transport", envelope).unwrap();
        let mut service = legacy.clone();
        service.committed_actions = vec![action];
        service.action_root = compute_consensus_action_root(&service.committed_actions).unwrap();
        let (actions, simulator, bootstrap, intents) =
            super::super::driver_replicated_input::decode_committed_actions(&service).unwrap();
        assert!(actions.is_empty() && simulator.is_empty() && bootstrap.is_none());
        let intents = intents
            .into_iter()
            .map(|(id, intent)| match intent {
                super::super::world_service_cleanup_v2::RegisteredServiceIntent::LegacyV1(request) => {
                    (id, *request)
                }
                super::super::world_service_cleanup_v2::RegisteredServiceIntent::CleanupV2(_) => {
                    panic!("legacy controlled history decoded as cleanup V2")
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(intents, vec![(2, request.clone())]);
        assert_eq!(
            capture::supported_origin(&service).unwrap_err(),
            "unsupported capture operation"
        );
        assert_eq!(
            capture::prepare(&world, &service).unwrap_err(),
            "unsupported capture operation"
        );
    }
    assert_eq!(capture::supported_origin(&legacy).unwrap(), original);
}

fn leb(mut n: u64) -> Vec<u8> {
    let mut out = vec![];
    loop {
        let mut b = (n & 127) as u8;
        n >>= 7;
        if n > 0 {
            b |= 128;
        }
        out.push(b);
        if n == 0 {
            break;
        }
    }
    out
}
fn section(wasm: &mut Vec<u8>, tag: u8, data: Vec<u8>) {
    wasm.push(tag);
    wasm.extend(leb(data.len() as u64));
    wasm.extend(data);
}
fn export(name: &str, kind: u8, index: u8) -> Vec<u8> {
    let mut v = leb(name.len() as u64);
    v.extend(name.as_bytes());
    v.extend([kind, index]);
    v
}
/// Real WASM module with no imports, returning a canonical ModuleOutput.
fn real_tick_wasm() -> Vec<u8> {
    let output = serde_cbor::to_vec(&ModuleOutput {
        new_state: Some(vec![42]),
        effects: vec![],
        emits: vec![],
        tick_lifecycle: None,
        output_bytes: 0,
    })
    .unwrap();
    let mut w = b"\0asm\x01\0\0\0".to_vec();
    section(
        &mut w,
        1,
        vec![
            2, 0x60, 1, 0x7f, 1, 0x7f, 0x60, 2, 0x7f, 0x7f, 2, 0x7f, 0x7f,
        ],
    );
    section(&mut w, 3, vec![2, 0, 1]);
    section(&mut w, 5, vec![1, 0, 1]);
    let mut exports = vec![3];
    exports.extend(export("memory", 2, 0));
    exports.extend(export("alloc", 0, 0));
    exports.extend(export("reduce", 0, 1));
    section(&mut w, 7, exports);
    let alloc = vec![0, 0x41, 0x80, 0x08, 0x0b];
    let mut reduce = vec![0, 0x41, 16, 0x41];
    let mut len = leb(output.len() as u64);
    if len.last().unwrap() & 0x40 != 0 {
        *len.last_mut().unwrap() |= 0x80;
        len.push(0);
    }
    reduce.extend(len);
    reduce.push(0x0b);
    let mut code = vec![2];
    code.extend(leb(alloc.len() as u64));
    code.extend(alloc);
    code.extend(leb(reduce.len() as u64));
    code.extend(reduce);
    section(&mut w, 10, code);
    let mut data = vec![1, 0, 0x41, 16, 0x0b];
    data.extend(leb(output.len() as u64));
    data.extend(output);
    section(&mut w, 11, data);
    w
}
fn module_world() -> RuntimeWorld {
    let bytes = real_tick_wasm();
    let hash = sha256_hex(&bytes);
    let manifest = ModuleManifest {
        module_id: "m.history.tick".into(),
        name: "Real Tick".into(),
        version: "0.1.0".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Domain,
        wasm_hash: hash.clone(),
        interface_version: "wasm-1".into(),
        abi_contract: oasis7_wasm_abi::ModuleAbiContract::default(),
        exports: vec!["reduce".into()],
        subscriptions: vec![ModuleSubscription {
            event_kinds: vec![],
            action_kinds: vec![],
            stage: Some(ModuleSubscriptionStage::Tick),
            filters: None,
        }],
        required_caps: vec![],
        artifact_identity: Some(signed_test_artifact_identity(&hash)),
        limits: ModuleLimits {
            max_mem_bytes: 1024 * 1024,
            max_gas: 1_000_000,
            max_call_rate: 128,
            max_output_bytes: 1024 * 1024,
            max_effects: 16,
            max_emits: 16,
        },
    };
    let mut world = oasis7_runtime_world_host::world::new();
    world
        .bind_node_identity(
            TEST_MODULE_ARTIFACT_SIGNER_NODE_ID,
            &hex::encode(
                test_module_artifact_signing_key()
                    .verifying_key()
                    .to_bytes(),
            ),
        )
        .unwrap();
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-0".into(),
        pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
    });
    world.step().unwrap();
    world
        .set_agent_resource_balance(
            "agent-0",
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            256,
        )
        .unwrap();
    world
        .set_agent_resource_balance(
            "agent-0",
            oasis7_agent_api::world_action::ResourceKind::Data,
            256,
        )
        .unwrap();
    world.submit_action(Action::DeployModuleArtifact {
        publisher_agent_id: "agent-0".into(),
        wasm_hash: hash,
        wasm_bytes: bytes,
    });
    world.step().unwrap();
    world.submit_action(Action::InstallModuleFromArtifact {
        installer_agent_id: "agent-0".into(),
        manifest,
        activate: true,
    });
    world.step().unwrap();
    world
}

#[test]
#[cfg(feature = "wasmtime")]
fn controlled_history_first_intent_write_retains_original_preparation_on_reopen() {
    let dir = temp_dir("controlled-history-marker-first");
    let world = oasis7_runtime_world_host::world::new();
    let before = to_cbor(world.snapshot()).unwrap();
    let ctx = context(1, 1);
    let preparation = capture::prepare(&world, &ctx).unwrap();
    let store = LocalCasStore::new(dir.join("store"));
    let reference = capture::persist_preparation(&store, &preparation).unwrap();
    persist_execution_world(&dir.join("world"), &world).unwrap();
    let effect =
        build_execution_external_effect_materialization_with_pre_step_root(&world, &ctx, None)
            .unwrap();
    let mut staged = world.clone();
    staged.submit_action(Action::RegisterAgent {
        agent_id: "staged-test-agent".into(),
        pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
    });
    staged.step().unwrap();
    super::super::product_validation_intent::persist_product_validation_intent_for_staged_world(
        &dir.join("records"),
        &staged,
        &ctx,
        &blake3_hex(&before),
        effect,
        Some(reference.clone()),
    )
    .unwrap();
    // The first marker publication already includes the original pre-state.
    // Simulate process death before any staged world publication.
    let marker = load_product_validation_intent(&dir.join("records"))
        .unwrap()
        .unwrap();
    assert_eq!(
        marker.controlled_preparation_ref.as_deref(),
        Some(reference.as_str())
    );
    assert_eq!(
        capture::load_preparation(&store, &reference, &ctx).unwrap(),
        preparation
    );
    let mut reopened = NodeRuntimeExecutionDriver::new(
        dir.join("state"),
        dir.join("world"),
        dir.join("records"),
        dir.join("store"),
    )
    .unwrap();
    reopened.set_controlled_capture_enabled(true).unwrap();
    assert!(reopened.pending_product_validation_intent.is_none());
    assert_eq!(
        to_cbor(reopened.execution_world.snapshot()).unwrap(),
        before
    );
    assert_eq!(
        capture::load_preparation(&store, &reference, &context(1, 2)).unwrap_err(),
        "original capture preparation context mismatch"
    );
    drop(reopened);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[cfg(unix)]
fn controlled_history_capture_durability_rejects_existing_corruption_and_symlink() {
    let dir = temp_dir("controlled-history-corrupt-cas");
    let store = LocalCasStore::new(dir.join("store"));
    let reference = capture::persist_capture_bytes(&store, b"capture material").unwrap();
    let path = store.blobs_dir().join(format!("{reference}.blob"));
    fs::write(&path, b"corrupt material").unwrap();
    let corrupt_err = capture::persist_capture_bytes(&store, b"capture material").unwrap_err();
    assert!(
        corrupt_err == "capture CAS content mismatch" || corrupt_err.contains("capture CAS"),
        "{corrupt_err}"
    );
    assert_eq!(fs::read(&path).unwrap(), b"corrupt material");
    fs::remove_file(&path).unwrap();
    let target = dir.join("target");
    fs::write(&target, b"capture material").unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let symlink_err = capture::persist_capture_bytes(&store, b"capture material").unwrap_err();
    assert!(
        symlink_err.contains("symlink")
            || symlink_err.contains("regular")
            || symlink_err.contains("capture CAS")
            || symlink_err.contains("durable"),
        "{symlink_err}"
    );
    assert_eq!(fs::read(&target).unwrap(), b"capture material");
    fs::remove_dir_all(dir).unwrap();
}

/// Explicit manual probe for a fresh, opt-in producer capture. Never runs as a
/// default fixture and never modifies the supplied world, records, or CAS.
#[test]
#[ignore = "requires actual captured records and external diagnostic trust/keys"]
fn controlled_history_actual_operator_probe() {
    use super::super::controlled_history::validate_capture_prefix;
    use serde::Deserialize;
    use std::path::{Path, PathBuf};
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Probe {
        diagnostic_only: bool,
        trusted_config: PathBuf,
        signing_keys: PathBuf,
        records: Vec<PathBuf>,
        store: PathBuf,
        output: PathBuf,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Keys {
        writer_seed: String,
        primary_seed: String,
        replica_seed: String,
    }
    fn read(path: &Path, maximum: u64) -> Vec<u8> {
        crate::controlled_history_cli::read_bounded(path, maximum).unwrap()
    }
    fn signing_key(seed: &str) -> SigningKey {
        let bytes: [u8; 32] = hex::decode(seed)
            .expect("diagnostic key encoding")
            .try_into()
            .expect("diagnostic key width");
        SigningKey::from_bytes(&bytes)
    }
    let path = PathBuf::from(
        std::env::var("OASIS7_CONTROLLED_HISTORY_PROBE")
            .expect("explicit operator probe configuration required"),
    );
    let probe: Probe = serde_json::from_slice(&read(&path, 64 * 1024)).unwrap();
    assert!(probe.diagnostic_only, "this probe cannot activate a world");
    assert!(!probe.records.is_empty() && probe.records.len() <= 64);
    let mut config: TrustedHistoryConfiguration =
        serde_json::from_slice(&read(&probe.trusted_config, 64 * 1024)).unwrap();
    let genesis = config.trust.genesis_anchor().unwrap();
    assert_eq!(
        config.minimum_head, genesis,
        "new isolated diagnostic endpoints only"
    );
    let keys: Keys = serde_json::from_slice(&read(&probe.signing_keys, 4096)).unwrap();
    let writer = signing_key(&keys.writer_seed);
    let primary = signing_key(&keys.primary_seed);
    let replica = signing_key(&keys.replica_seed);
    assert_eq!(
        hex::encode(writer.verifying_key().to_bytes()),
        config.trust.writer_key
    );
    assert_eq!(
        hex::encode(primary.verifying_key().to_bytes()),
        config.trust.primary_key
    );
    assert_eq!(
        hex::encode(replica.verifying_key().to_bytes()),
        config.trust.replica_key
    );
    let store = LocalCasStore::new(probe.store);
    let packages: Vec<_> = probe
        .records
        .iter()
        .map(|path| {
            let bytes = read(path, 64 * 1024);
            let record: ExecutionBridgeRecord = serde_json::from_slice(&bytes).unwrap();
            capture::load_package(
                &store,
                record
                    .controlled_capture_ref
                    .as_ref()
                    .expect("actual opt-in producer capture required"),
            )
            .unwrap()
        })
        .collect();
    // No receipt is signed until every original module, typed closure, prefix,
    // and initial external execution anchor passes actual in-memory reexecution.
    validate_capture_prefix(&config, &packages.iter().collect::<Vec<_>>()).unwrap();
    fs::create_dir(&probe.output).expect("output must be a new exclusive directory");
    let p = FileEndpoint::open(
        probe.output.join("primary"),
        config.trust.clone(),
        EndpointRole::Primary,
        primary,
        &genesis,
    )
    .unwrap();
    let r = FileEndpoint::open(
        probe.output.join("replica"),
        config.trust.clone(),
        EndpointRole::Replica,
        replica,
        &genesis,
    )
    .unwrap();
    let mut coordinator = ReplicatedCoordinator::new(p, r, writer).unwrap();
    let mut evidence = Vec::new();
    for package in packages {
        let manifest: capture::CaptureManifest = capture::decode_role(&package,
            oasis7_distfs::controlled_authority::replicated_protocol::ArtifactRole::ExecutionManifest).unwrap();
        let origin = capture::supported_origin(&manifest.context).unwrap();
        let parent = coordinator.heads().0;
        let ProtocolOutcome::DurabilityQualified(receipt) = coordinator
            .submit(
                config.trust.authority_epoch,
                &parent,
                request_identity(&origin.submission).unwrap(),
                package,
            )
            .unwrap()
        else {
            panic!("diagnostic dual endpoint qualification failed")
        };
        evidence.push(*receipt);
    }
    config.minimum_head = coordinator.heads().0;
    verify_history(&config, &evidence).unwrap();
    let trust_path = probe.output.join("trusted-config.json");
    let evidence_path = probe.output.join("evidence.json");
    super::super::durable_transaction::write_file_durable(
        &trust_path,
        &serde_json::to_vec_pretty(&config).unwrap(),
    )
    .unwrap();
    super::super::durable_transaction::write_file_durable(
        &evidence_path,
        &serde_json::to_vec_pretty(&evidence).unwrap(),
    )
    .unwrap();
    crate::controlled_history_cli::run(
        [
            "--trusted-config",
            trust_path.to_str().unwrap(),
            "--evidence",
            evidence_path.to_str().unwrap(),
        ]
        .into_iter(),
    )
    .unwrap();
}

#[path = "controlled_history_real_wasm_tests.rs"]
mod controlled_history_real_wasm_tests;
