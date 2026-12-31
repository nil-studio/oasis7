use super::*;
use ed25519_dalek::SigningKey;
use oasis7_node::{
    BftBlockV1, BftCommitCertificateV1, BftHeightProposerScheduleV1, BftProposalHeaderV1,
    BftProposalV1, BftScopeV1, BftValidatorSetV1, BftValidatorV1, BftVotePhaseV1, BftVoteV1,
    BftVoteValueV1, NodeBftBuildContextV1, NodeBftExecutionConfigV1, NodeConsensusAction,
    NodeExecutionCommitContext, NodeExecutionHook, compute_consensus_action_root,
    verify_commit_certificate_token_v1,
};
use oasis7_runtime::{
    Action as RuntimeAction, ChainResourceDerivationContext, World as RuntimeWorld,
};
use oasis7_simulator::{Action as SimulatorAction, ActionSubmitter};
use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};
use oasis7_world_service::consensus_action_payload::{
    ConsensusActionPayloadEnvelope, encode_consensus_action_payload,
};
use oasis7_world_service::{
    RequestCorrelation, RequestKey, SubmitIntentRequest, WorldIdentity, WorldServicePayloadV1,
};

pub(super) fn keys() -> Vec<SigningKey> {
    (1..=4)
        .map(|seed| SigningKey::from_bytes(&[seed; 32]))
        .collect()
}

pub(super) fn scope() -> BftScopeV1 {
    BftScopeV1 {
        world_id: "driver-bft-world".into(),
        chain_id: "driver-bft-chain".into(),
        genesis_hash: "11".repeat(32),
    }
}

pub(super) fn validator_set(scope: &BftScopeV1, keys: &[SigningKey]) -> BftValidatorSetV1 {
    BftValidatorSetV1::new(
        scope.clone(),
        keys.iter()
            .enumerate()
            .map(|(index, key)| BftValidatorV1 {
                validator_id: format!("v{index}"),
                public_key_hex: hex::encode(key.verifying_key().to_bytes()),
                voting_power: 1,
            })
            .collect(),
    )
    .expect("valid fixed BFT set")
}

pub(super) fn bft_genesis_world(scope: &BftScopeV1) -> RuntimeWorld {
    let world = oasis7_runtime_world_host::world::new_production_hardened();
    let manifest = world.chain_resource_manifest();
    let snapshot = world.snapshot_with_chain_resource_context(
        ChainResourceDerivationContext {
            world_id: &scope.world_id,
            chain_id: &scope.chain_id,
            genesis_ref: Some(&scope.genesis_hash),
            created_at_height: 0,
            manifest_height: 0,
            commit_block_hash: Some(&scope.genesis_hash),
            tick: world.state().time,
        },
        manifest.world_config_hash.clone(),
        manifest.generation_algorithm_hash.clone(),
    );
    world
        .restore_candidate_snapshot_with_attached_formal_history(snapshot, world.journal().clone())
        .expect("bind the existing empty World genesis identity")
}

fn bft_temp_dir(prefix: &str) -> std::path::PathBuf {
    let allocated = temp_dir(prefix);
    let basename = allocated
        .file_name()
        .expect("generated BFT test directory has a basename");
    std::env::temp_dir()
        .canonicalize()
        .expect("canonical temporary directory")
        .join(basename)
}

fn runtime_action() -> NodeConsensusAction {
    let envelope =
        ConsensusActionPayloadEnvelope::from_runtime_action(RuntimeAction::RegisterAgent {
            agent_id: "bft-agent".into(),
            pos: oasis7_agent_api::world_action::GeoPos::new(1, 2, 3),
        });
    let payload = encode_consensus_action_payload(&envelope).expect("encode runtime action");
    NodeConsensusAction::from_payload(1, "v0", payload).expect("build consensus action")
}

fn world_service_request() -> SubmitIntentRequest<WorldServicePayloadV1> {
    SubmitIntentRequest {
        contract_version: 1,
        correlation: RequestCorrelation {
            key: RequestKey {
                world: WorldIdentity {
                    world_id: "bft-preflight-world".into(),
                    genesis_digest: "22".repeat(32),
                },
                verified_subject: "bft-preflight-subject".into(),
                operation_domain: "bft-preflight".into(),
                nonce_scope: "bft-preflight".into(),
                request_id_or_nonce: "bft-preflight-request".into(),
            },
            payload_digest: "33".repeat(32),
        },
        deadline_unix_ms: None,
        signed_payload: WorldServicePayloadV1::GameplayJson(b"{}".to_vec()),
    }
}

fn non_runtime_payloads() -> Vec<(&'static str, Vec<u8>)> {
    let simulator = ConsensusActionPayloadEnvelope::from_simulator_action(
        SimulatorAction::RegisterAgent {
            agent_id: "sim-agent".into(),
            location_id: "sim-location".into(),
        },
        ActionSubmitter::System,
    );
    let service_request = world_service_request();
    let service_envelope = ConsensusActionPayloadEnvelope {
        version: 1,
        gameplay_submission_origin: None,
        auth: None,
        body: oasis7_world_service::consensus_action_payload::ConsensusActionPayloadBody::WorldServiceIntent {
            request: service_request.clone(),
        },
    };
    let runtime_service =
        ConsensusActionPayloadEnvelope::from_runtime_action(RuntimeAction::WorldServiceIntent {
            request: serde_json::to_value(service_request).expect("serialize service request"),
        });
    let unknown_runtime = serde_cbor::to_vec(&serde_json::json!({
        "type": "future_runtime_action",
        "data": {}
    }))
    .expect("encode unknown runtime action shape");

    vec![
        (
            "simulator action",
            encode_consensus_action_payload(&simulator).expect("encode simulator action"),
        ),
        (
            "world service intent",
            encode_consensus_action_payload(&service_envelope)
                .expect("encode direct service intent"),
        ),
        (
            "runtime service intent",
            encode_consensus_action_payload(&runtime_service)
                .expect("encode runtime service intent"),
        ),
        ("unknown RuntimeAction", unknown_runtime),
    ]
}

fn consensus_action(payload: Vec<u8>) -> NodeConsensusAction {
    NodeConsensusAction::from_payload(1, "bft-preflight-submitter", payload)
        .expect("build BFT test action")
}

fn invalid_action_block(
    context: &oasis7_node::NodeBftExecutionContextV1,
    action: NodeConsensusAction,
) -> BftBlockV1 {
    let actions = vec![action];
    BftBlockV1 {
        scope: context.scope.clone(),
        height: context.height,
        parent_commit_ref: context.parent_commit_ref.clone(),
        authority_epoch: context.authority_epoch,
        manifest_hash: context.manifest_hash.clone(),
        actions_cbor: serde_cbor::to_vec(&actions).expect("encode invalid BFT actions"),
        action_root: compute_consensus_action_root(&actions).expect("root invalid BFT action"),
        event_root: "00".repeat(32),
        execution_block_hash: "00".repeat(32),
        execution_state_root: "00".repeat(32),
        state_root: "00".repeat(32),
    }
}

#[test]
fn bft_action_admission_is_closed_and_available_before_configuration() {
    let root = bft_temp_dir("bft-action-admission");
    let scope = scope();
    let mut driver = driver_for_world(&root, bft_genesis_world(&scope));

    assert!(
        driver
            .validate_bft_action_payload(runtime_action().payload_cbor.as_slice())
            .is_ok()
    );
    for (kind, payload) in non_runtime_payloads() {
        assert_driver_bft_err(
            &driver.validate_bft_action_payload(payload.as_slice()),
            format!("static BFT admission accepted {kind}"),
        );
    }
    let oversized = vec![0; oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1 + 1];
    assert_driver_bft_err(
        &driver.validate_bft_action_payload(oversized.as_slice()),
        "driver .validate_bft_action_payload(oversized.as_slice())",
    );

    let keys = keys();
    let set = validator_set(&scope, &keys);
    let config = NodeBftExecutionConfigV1::from_validator_set(&set, 9);
    driver
        .configure_bft_execution(&config)
        .expect("configure BFT after the pre-configuration checks");
    let context = driver
        .current_bft_execution_context(&scope, 1, &scope.genesis_hash, config.authority_epoch)
        .expect("current BFT context");
    for (kind, payload) in non_runtime_payloads() {
        let action = consensus_action(payload);
        assert_driver_bft_err(
            &driver.build_bft_candidate(NodeBftBuildContextV1 {
                execution: context.clone(),
                actions: vec![action.clone()],
            }),
            format!("BFT build accepted {kind}"),
        );
        let candidate = invalid_action_block(&context, action);
        assert_driver_bft_err(
            &driver.preview_bft_candidate(&context, &candidate),
            format!("BFT preview accepted {kind}"),
        );
    }

    drop(driver);
    let _ = fs::remove_dir_all(root);
}

fn signed_certificate(
    set: &BftValidatorSetV1,
    keys: &[SigningKey],
    schedule: &BftHeightProposerScheduleV1,
    block: BftBlockV1,
) -> BftCommitCertificateV1 {
    let mut priority = schedule.starting_priority().clone();
    let proposer = priority
        .next_proposer(set)
        .expect("deterministic height proposer");
    let proposer_index = proposer.validator_id[1..]
        .parse::<usize>()
        .expect("validator index");
    let block_id = block.block_id().expect("block ID");
    let proposal = BftProposalV1 {
        header: BftProposalHeaderV1::sign(
            set.scope().clone(),
            schedule.height(),
            0,
            set.set_hash().to_string(),
            proposer.validator_id,
            block_id.clone(),
            None,
            &keys[proposer_index],
        )
        .expect("sign proposal"),
        block,
        valid_round_evidence: None,
    };
    let precommits = keys
        .iter()
        .take(3)
        .enumerate()
        .map(|(index, key)| {
            BftVoteV1::sign(
                set.scope().clone(),
                schedule.height(),
                0,
                BftVotePhaseV1::Precommit,
                set.set_hash().to_string(),
                BftVoteValueV1::Block {
                    block_id: block_id.clone(),
                },
                format!("v{index}"),
                key,
            )
            .expect("sign precommit")
        })
        .collect();
    BftCommitCertificateV1 {
        proposal: Box::new(proposal),
        precommits,
    }
}

pub(super) fn driver_for_world(
    root: &std::path::Path,
    world: RuntimeWorld,
) -> NodeRuntimeExecutionDriver {
    NodeRuntimeExecutionDriver::new_with_sandbox(
        root.join("state.json"),
        root.join("world"),
        root.join("records"),
        root.join("cas"),
        ExecutionBridgeState::default(),
        world,
        Box::new(
            WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default())
                .expect("executor"),
        ),
        EXECUTION_BRIDGE_DEFAULT_HOT_WINDOW_HEIGHTS,
        EXECUTION_BRIDGE_DEFAULT_CHECKPOINT_INTERVAL_HEIGHTS,
        EXECUTION_BRIDGE_DEFAULT_CHECKPOINT_KEEP_LATEST,
    )
}

#[test]
fn fixed_set_bft_driver_previews_without_mutation_commits_and_replays_exact_qc_history() {
    let root = bft_temp_dir("bft-driver-replay");
    let scope = scope();
    let keys = keys();
    let set = validator_set(&scope, &keys);
    let config = NodeBftExecutionConfigV1::from_validator_set(&set, 9);
    let genesis_schedule =
        BftHeightProposerScheduleV1::genesis(&set, config.authority_epoch).expect("schedule");
    let mut driver = driver_for_world(&root, bft_genesis_world(&scope));
    driver
        .configure_bft_execution(&config)
        .expect("pin BFT config");

    let legacy_context = NodeExecutionCommitContext {
        world_id: scope.world_id.clone(),
        node_id: "v0".into(),
        proposer_id: "v0".into(),
        height: 1,
        slot: 0,
        epoch: 9,
        node_block_hash: "22".repeat(32),
        action_root: compute_consensus_action_root(&[]).expect("empty root"),
        committed_actions: Vec::new(),
        committed_at_unix_ms: 1,
    };
    let legacy_commit = driver
        .on_commit(legacy_context.clone())
        .expect_err("the Pos commit path must remain fenced");
    assert!(legacy_commit.contains("BFT mode fence"));
    assert!(
        driver
            .retained_local_commit_time(&legacy_context)
            .expect_err("legacy retained time recovery must remain fenced")
            .contains("BFT mode fence")
    );

    let action = runtime_action();
    let context = driver
        .current_bft_execution_context(&scope, 1, &scope.genesis_hash, config.authority_epoch)
        .expect("current authenticated execution context");
    let before_snapshot = driver.execution_world.snapshot();
    let before_journal = driver.execution_world.journal().clone();
    let candidate = driver
        .build_bft_candidate(NodeBftBuildContextV1 {
            execution: context.clone(),
            actions: vec![action.clone()],
        })
        .expect("build deterministic candidate");
    driver
        .preview_bft_candidate(&context, &candidate)
        .expect("independent candidate replay");
    assert_eq!(driver.execution_world.snapshot(), before_snapshot);
    assert_eq!(driver.execution_world.journal(), &before_journal);
    assert!(
        !root.join("world").exists(),
        "preview must not persist World files"
    );

    let certificate = signed_certificate(&set, &keys, &genesis_schedule, candidate.clone());
    let token = verify_commit_certificate_token_v1(&set, &genesis_schedule, &certificate)
        .expect("independently verified fixed-set QC");
    let committed = driver
        .commit_bft_certificate(token)
        .expect("apply certified BFT execution");
    assert_eq!(committed.height, 1);
    assert_eq!(
        committed.bft_commit_ref,
        candidate.block_id().expect("block ID")
    );
    assert_eq!(driver.execution_world.state().time, 1);
    assert!(
        driver
            .execution_world
            .state()
            .agents
            .contains_key("bft-agent")
    );
    assert!(
        root.join("records/bft-execution-v1/height-00000000000000000001.cbor")
            .is_file()
    );
    assert!(!root.join("records/00000000000000000001.json").exists());
    assert!(!root.join("records/latest.json").exists());

    let repeated = verify_commit_certificate_token_v1(&set, &genesis_schedule, &certificate)
        .expect("retry token is reverified from the same fixed schedule");
    let idempotent = driver
        .commit_bft_certificate(repeated)
        .expect("exact QC retry returns original result");
    assert_eq!(idempotent, committed);
    assert_eq!(driver.execution_world.state().time, 1);

    let mut forked_first = candidate.clone();
    forked_first.event_root = "aa".repeat(32);
    let fork_certificate = signed_certificate(&set, &keys, &genesis_schedule, forked_first);
    let fork_token = verify_commit_certificate_token_v1(&set, &genesis_schedule, &fork_certificate)
        .expect("a separately valid QC chain is cryptographically valid");
    let fork_next_schedule = fork_token.next_height_schedule().clone();
    assert_driver_bft_err(
        &driver.commit_bft_certificate(fork_token),
        "driver.commit_bft_certificate(fork_token)",
    );
    let mut forked_second = candidate;
    forked_second.height = 2;
    forked_second.parent_commit_ref = fork_next_schedule.parent_commit_ref().to_string();
    let fork_second_certificate =
        signed_certificate(&set, &keys, &fork_next_schedule, forked_second);
    let fork_second_token =
        verify_commit_certificate_token_v1(&set, &fork_next_schedule, &fork_second_certificate)
            .expect("fork continuation has its own valid schedule and QC");
    assert_driver_bft_err(
        &driver.commit_bft_certificate(fork_second_token),
        "driver.commit_bft_certificate(fork_second_token)",
    );
    assert_eq!(driver.execution_world.state().time, 1);

    let mut changed_config = config.clone();
    changed_config.authority_epoch += 1;
    assert_driver_bft_err(
        &driver.configure_bft_execution(&changed_config),
        "driver.configure_bft_execution(&changed_config)",
    );
    assert_eq!(driver.execution_world.state().time, 1);

    let stopped_restart_head = driver
        .configure_bft_execution(&config)
        .expect("same-instance stop/start keeps the open ledger and pinned config");
    assert_eq!(
        stopped_restart_head.as_ref().map(|head| head.height),
        Some(1)
    );
    assert_eq!(
        stopped_restart_head
            .as_ref()
            .map(|head| head.block_id.as_str()),
        Some(committed.bft_commit_ref.as_str())
    );
    assert_eq!(driver.execution_world.state().time, 0);
    let replay_page = driver
        .load_bft_commit_history_page(&config, 0, 64)
        .expect("same-instance restart replays raw history from genesis");
    let replay_token = verify_commit_certificate_token_v1(&set, &genesis_schedule, &replay_page[0])
        .expect("reverify original fixed-set QC");
    driver
        .commit_bft_certificate(replay_token)
        .expect("same-instance restart installs the exact original execution");
    assert_eq!(driver.execution_world.state().time, 1);

    drop(driver);
    let mut restarted = NodeRuntimeExecutionDriver::new_with_storage_profile(
        root.join("state.json"),
        root.join("world"),
        root.join("records"),
        root.join("cas"),
        &oasis7_proto::storage_profile::StorageProfileConfig::for_profile(
            oasis7_proto::storage_profile::StorageProfile::ReleaseDefault,
        ),
    )
    .expect("BFT marker must select the BFT-aware inert startup path");
    let head = restarted
        .configure_bft_execution(&config)
        .expect("reopen exact fixed BFT config");
    assert_eq!(head.as_ref().map(|value| value.height), Some(1));
    let page = restarted
        .load_bft_commit_history_page(&config, 0, 64)
        .expect("load raw BFT evidence");
    assert_eq!(page, vec![certificate.clone()]);
    let cold_token = verify_commit_certificate_token_v1(&set, &genesis_schedule, &page[0])
        .expect("cold recovery independently re-verifies the raw QC");
    restarted
        .commit_bft_certificate(cold_token)
        .expect("replay exact committed execution from genesis");
    assert_eq!(restarted.execution_world.state().time, 1);
    assert!(
        restarted
            .execution_world
            .state()
            .agents
            .contains_key("bft-agent")
    );

    drop(restarted);
    let _ = fs::remove_dir_all(root);
}

fn assert_driver_bft_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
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
