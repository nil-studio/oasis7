use super::*;
use crate::replication::GossipReplicationMessage;
use oasis7_proto::distributed_net::DistributedNetwork;

fn source_lineage_attach_fixture() -> (
    std::path::PathBuf,
    ReplicationRuntime,
    CheckpointLineageEnvelopeV1,
) {
    let world_id = "world-lineage-source-attach-gate";
    let source_dir = temp_dir("lineage-source-attach-gate");
    let pos_config = signed_pos_config_with_signer_seeds(
        vec![PosValidator {
            validator_id: "node-a".to_string(),
            stake: 100,
        }],
        &[("node-a", 230)],
    );
    let replication_config = signed_replication_config(source_dir.clone(), 230);
    let config = NodeConfig::new("node-a", world_id, NodeRole::Sequencer)
        .expect("source config")
        .with_pos_config(pos_config.clone())
        .expect("source pos config")
        .with_replication(replication_config.clone());
    let mut replication = ReplicationRuntime::new(
        config
            .replication
            .as_ref()
            .expect("source replication config"),
        "node-a",
    )
    .expect("source replication runtime");
    let checkpoint_height = 64;
    let checkpoint_block_hash = "checkpoint-block-64";
    let execution_block_hash = "execution-block-64";
    let execution_state_root = "execution-state-64";
    let checkpoint_message = replication
        .build_local_commit_message_with_checkpoint(
            "node-a",
            world_id,
            checkpoint_height as i64,
            &committed_decision_with_block_hash(checkpoint_height, checkpoint_block_hash),
            Some(execution_block_hash),
            Some(execution_state_root),
            Some(lineage_checkpoint_bundle(
                world_id,
                checkpoint_height,
                checkpoint_block_hash,
                execution_block_hash,
                execution_state_root,
            )),
        )
        .expect("build source checkpoint")
        .expect("source checkpoint message");
    let payload = super::replication_state_reconcile::parse_replication_commit_payload(
        checkpoint_message.payload.as_slice(),
    )
    .expect("parse source checkpoint payload");
    let descriptor = payload
        .execution_checkpoint
        .as_ref()
        .expect("source checkpoint descriptor")
        .clone();
    let engine = PosNodeEngine::new(&config).expect("source signer engine");
    let head = signed_lineage_head(world_id, "node-a", 230, 128);
    let descriptor_digest = checkpoint_lineage_descriptor_digest(
        world_id,
        descriptor.height,
        payload.block_hash.as_str(),
        descriptor.execution_block_hash.as_str(),
        descriptor.execution_state_root.as_str(),
        descriptor.manifest_ref.as_str(),
        descriptor.manifest_size_bytes,
        &descriptor
            .blobs
            .iter()
            .map(|blob| (blob.content_hash.clone(), blob.size_bytes))
            .collect::<Vec<_>>(),
    )
    .expect("source descriptor digest");
    let checkpoint = CheckpointLineageCheckpointV1 {
        height: descriptor.height,
        block_hash: payload.block_hash.clone(),
        state_root: descriptor.execution_state_root.clone(),
        execution_block_hash: descriptor.execution_block_hash.clone(),
        execution_state_root: descriptor.execution_state_root.clone(),
        descriptor_digest,
        manifest_size: descriptor.manifest_size_bytes,
    };
    let head = CheckpointLineageHeadV1 {
        height: head.height,
        block_hash: head.block_hash,
        state_root: head.execution_state_root.clone().expect("head state root"),
        execution_block_hash: head
            .execution_block_hash
            .clone()
            .expect("head execution block"),
        execution_state_root: head.execution_state_root.expect("head execution state"),
    };
    let round_id = "source-attach-gate-round".to_string();
    let vote = engine
        .build_local_checkpoint_lineage_vote(
            world_id,
            checkpoint.clone(),
            head.clone(),
            round_id.clone(),
        )
        .expect("source lineage vote")
        .vote;
    let envelope = CheckpointLineageEnvelopeV1 {
        schema_version: CHECKPOINT_LINEAGE_ENVELOPE_SCHEMA_V1,
        claim_boundary: CHECKPOINT_LINEAGE_CLAIM_BOUNDARY_V1.to_string(),
        world_id: world_id.to_string(),
        checkpoint,
        head,
        validator_set_hash: engine.validator_set_hash,
        total_stake: engine.total_stake,
        required_stake: engine.required_stake,
        round_id,
        votes: vec![vote],
    };
    (source_dir, replication, envelope)
}

fn attach_insufficient_nonfresh_lineage_envelope(
    source_replication: &mut ReplicationRuntime,
    source_config: &NodeConfig,
    world_id: &str,
    checkpoint_height: u64,
    checkpoint_block_hash: &str,
    execution_block_hash: &str,
    execution_state_root: &str,
) {
    let message = source_replication
        .load_commit_message_by_height(world_id, checkpoint_height)
        .expect("load retained checkpoint for insufficient envelope")
        .expect("retained checkpoint persisted");
    let payload = super::replication_state_reconcile::parse_replication_commit_payload(
        message.payload.as_slice(),
    )
    .expect("parse retained checkpoint for insufficient envelope");
    let descriptor = payload
        .execution_checkpoint
        .as_ref()
        .expect("retained checkpoint descriptor")
        .clone();
    let descriptor_digest = checkpoint_lineage_descriptor_digest(
        world_id,
        descriptor.height,
        payload.block_hash.as_str(),
        descriptor.execution_block_hash.as_str(),
        descriptor.execution_state_root.as_str(),
        descriptor.manifest_ref.as_str(),
        descriptor.manifest_size_bytes,
        &descriptor
            .blobs
            .iter()
            .map(|blob| (blob.content_hash.clone(), blob.size_bytes))
            .collect::<Vec<_>>(),
    )
    .expect("compute retained descriptor digest");
    assert_eq!(payload.block_hash, checkpoint_block_hash);
    assert_eq!(descriptor.execution_block_hash, execution_block_hash);
    assert_eq!(descriptor.execution_state_root, execution_state_root);
    let checkpoint = CheckpointLineageCheckpointV1 {
        height: descriptor.height,
        block_hash: payload.block_hash.clone(),
        state_root: descriptor.execution_state_root.clone(),
        execution_block_hash: descriptor.execution_block_hash.clone(),
        execution_state_root: descriptor.execution_state_root.clone(),
        descriptor_digest,
        manifest_size: descriptor.manifest_size_bytes,
    };
    let head = CheckpointLineageHeadV1 {
        height: checkpoint_height,
        block_hash: checkpoint_block_hash.to_string(),
        state_root: execution_state_root.to_string(),
        execution_block_hash: execution_block_hash.to_string(),
        execution_state_root: execution_state_root.to_string(),
    };
    let engine = PosNodeEngine::new(source_config).expect("source authority engine");
    let round_id = "nonfresh-insufficient-lineage-round".to_string();
    let vote = engine
        .build_local_checkpoint_lineage_vote(
            world_id,
            checkpoint.clone(),
            head.clone(),
            round_id.clone(),
        )
        .expect("build insufficient stake vote")
        .vote;
    let envelope = CheckpointLineageEnvelopeV1 {
        schema_version: CHECKPOINT_LINEAGE_ENVELOPE_SCHEMA_V1,
        claim_boundary: CHECKPOINT_LINEAGE_CLAIM_BOUNDARY_V1.to_string(),
        world_id: world_id.to_string(),
        checkpoint,
        head,
        validator_set_hash: engine.validator_set_hash,
        total_stake: engine.total_stake,
        required_stake: engine.required_stake,
        round_id,
        // node-a's 60 stake is below the two-validator 67 stake threshold.
        votes: vec![vote],
    };
    source_replication
        .attach_checkpoint_lineage_envelope("node-a", world_id, &envelope)
        .expect("attach insufficient lineage sidecar")
        .expect("source checkpoint sidecar attached");
    let attached = source_replication
        .load_commit_message_by_height(world_id, checkpoint_height)
        .expect("reload sidecar checkpoint")
        .expect("sidecar checkpoint remains persisted");
    let attached_payload = super::replication_state_reconcile::parse_replication_commit_payload(
        attached.payload.as_slice(),
    )
    .expect("parse sidecar checkpoint");
    assert!(
        attached_payload.lineage_envelope.is_some(),
        "insufficient lineage sidecar must be present in the signed source payload"
    );
}

fn local_lineage_envelope_for_message(
    engine: &PosNodeEngine,
    world_id: &str,
    message: &super::replication::GossipReplicationMessage,
    head_height: u64,
    head_block_hash: &str,
    head_execution_block_hash: &str,
    head_execution_state_root: &str,
) -> CheckpointLineageEnvelopeV1 {
    let payload = super::replication_state_reconcile::parse_replication_commit_payload(
        message.payload.as_slice(),
    )
    .expect("parse local lineage message");
    let descriptor = payload
        .execution_checkpoint
        .as_ref()
        .expect("local lineage checkpoint descriptor");
    let descriptor_digest = checkpoint_lineage_descriptor_digest(
        world_id,
        descriptor.height,
        payload.block_hash.as_str(),
        descriptor.execution_block_hash.as_str(),
        descriptor.execution_state_root.as_str(),
        descriptor.manifest_ref.as_str(),
        descriptor.manifest_size_bytes,
        &descriptor
            .blobs
            .iter()
            .map(|blob| (blob.content_hash.clone(), blob.size_bytes))
            .collect::<Vec<_>>(),
    )
    .expect("compute local lineage descriptor digest");
    let checkpoint = CheckpointLineageCheckpointV1 {
        height: descriptor.height,
        block_hash: payload.block_hash.clone(),
        state_root: descriptor.execution_state_root.clone(),
        execution_block_hash: descriptor.execution_block_hash.clone(),
        execution_state_root: descriptor.execution_state_root.clone(),
        descriptor_digest,
        manifest_size: descriptor.manifest_size_bytes,
    };
    let head = CheckpointLineageHeadV1 {
        height: head_height,
        block_hash: head_block_hash.to_string(),
        state_root: head_execution_state_root.to_string(),
        execution_block_hash: head_execution_block_hash.to_string(),
        execution_state_root: head_execution_state_root.to_string(),
    };
    let round_id = format!("retention-round-{}-{}", checkpoint.height, head.height);
    let vote = engine
        .build_local_checkpoint_lineage_vote(
            world_id,
            checkpoint.clone(),
            head.clone(),
            round_id.clone(),
        )
        .expect("build local retention lineage vote")
        .vote;
    CheckpointLineageEnvelopeV1 {
        schema_version: CHECKPOINT_LINEAGE_ENVELOPE_SCHEMA_V1,
        claim_boundary: CHECKPOINT_LINEAGE_CLAIM_BOUNDARY_V1.to_string(),
        world_id: world_id.to_string(),
        checkpoint,
        head,
        validator_set_hash: engine.validator_set_hash.clone(),
        total_stake: engine.total_stake,
        required_stake: engine.required_stake,
        round_id,
        votes: vec![vote],
    }
}

#[test]
fn source_attach_rejects_any_canonical_checkpoint_identity_mismatch_before_resigning() {
    let mut accepted_mismatches = Vec::new();
    for mismatch in [
        "block_hash",
        "state_root",
        "execution_block_hash",
        "execution_state_root",
        "descriptor_digest",
        "manifest_size",
    ] {
        let (source_dir, mut replication, mut envelope) = source_lineage_attach_fixture();
        match mismatch {
            "block_hash" => envelope.checkpoint.block_hash = "tampered-block".to_string(),
            "state_root" => envelope.checkpoint.state_root = "tampered-state".to_string(),
            "execution_block_hash" => {
                envelope.checkpoint.execution_block_hash = "tampered-execution-block".to_string()
            }
            "execution_state_root" => {
                envelope.checkpoint.execution_state_root = "tampered-execution-state".to_string()
            }
            "descriptor_digest" => {
                envelope.checkpoint.descriptor_digest = "tampered-descriptor".to_string()
            }
            "manifest_size" => envelope.checkpoint.manifest_size += 1,
            _ => unreachable!(),
        }
        let result = replication.attach_checkpoint_lineage_envelope(
            "node-a",
            "world-lineage-source-attach-gate",
            &envelope,
        );
        if matches!(result, Ok(Some(_))) {
            accepted_mismatches.push(mismatch);
            let _ = fs::remove_dir_all(source_dir);
            continue;
        }
        let stored = replication
            .load_commit_message_by_height("world-lineage-source-attach-gate", 64)
            .expect("inspect source checkpoint")
            .expect("source checkpoint remains persisted");
        let stored_payload = super::replication_state_reconcile::parse_replication_commit_payload(
            stored.payload.as_slice(),
        )
        .expect("parse persisted source checkpoint");
        assert!(
            stored_payload.lineage_envelope.is_none(),
            "rejected {mismatch} mismatch must not persist a lineage sidecar"
        );
        let _ = fs::remove_dir_all(source_dir);
    }
    assert!(
        accepted_mismatches.is_empty(),
        "source attach accepted canonical C mismatches before re-signing: {accepted_mismatches:?}"
    );
}

#[test]
fn unsigned_exact_height_fetch_head_cannot_install_checkpoint_without_lineage_authority_for_fresh_or_nonfresh_observer()
 {
    for (label, source_seed, observer_seed, nonfresh_observer) in [
        ("unsigned-exact-head", 231_u8, 232_u8, false),
        ("nonfresh-unsigned-exact-head", 234_u8, 235_u8, true),
    ] {
        let _nonce_lock = lock_checkpoint_probe_nonce();
        let _probe_nonce = CheckpointProbeNonceGuard::install();
        let world_id = format!("world-{label}-lineage-gate");
        let source_dir = temp_dir(&format!("{label}-source"));
        let observer_dir = temp_dir(&format!("{label}-observer"));
        let (_, source_public_key) = deterministic_keypair_hex(source_seed);
        let (_, observer_public_key) = deterministic_keypair_hex(observer_seed);
        let pos_config = signed_pos_config_with_signer_seeds(
            vec![PosValidator {
                validator_id: "node-a".to_string(),
                stake: 100,
            }],
            &[("node-a", source_seed)],
        );
        let source_replication_config = signed_replication_config(source_dir.clone(), source_seed)
            .with_remote_writer_allowlist(vec![observer_public_key.clone()])
            .expect("source writer allowlist")
            .with_fetch_requester_allowlist(vec![observer_public_key])
            .expect("source fetch allowlist");
        let observer_replication_config =
            signed_replication_config(observer_dir.clone(), observer_seed)
                .with_remote_writer_allowlist(vec![source_public_key.clone()])
                .expect("observer writer allowlist")
                .with_fetch_requester_allowlist(vec![source_public_key])
                .expect("observer fetch allowlist");
        let source_config = NodeConfig::new("node-a", world_id.as_str(), NodeRole::Sequencer)
            .expect("source config")
            .with_pos_config(pos_config.clone())
            .expect("source pos config")
            .with_replication(source_replication_config.clone());
        let observer_config = NodeConfig::new("node-b", world_id.as_str(), NodeRole::Observer)
            .expect("observer config")
            .with_pos_config(pos_config)
            .expect("observer pos config")
            .with_require_execution_on_commit(true)
            .with_replication(observer_replication_config);
        let mut source_replication = ReplicationRuntime::new(
            source_config
                .replication
                .as_ref()
                .expect("source replication"),
            "node-a",
        )
        .expect("source runtime");
        let checkpoint_height = 64;
        let checkpoint_block_hash = format!("{label}-checkpoint-block-64");
        let execution_block_hash = format!("{label}-execution-block-64");
        let execution_state_root = format!("{label}-execution-state-64");
        source_replication
            .build_local_commit_message_with_checkpoint(
                "node-a",
                world_id.as_str(),
                checkpoint_height as i64,
                &committed_decision_with_block_hash(
                    checkpoint_height,
                    checkpoint_block_hash.as_str(),
                ),
                Some(execution_block_hash.as_str()),
                Some(execution_state_root.as_str()),
                Some(lineage_checkpoint_bundle(
                    world_id.as_str(),
                    checkpoint_height,
                    checkpoint_block_hash.as_str(),
                    execution_block_hash.as_str(),
                    execution_state_root.as_str(),
                )),
            )
            .expect("build unsigned-head checkpoint")
            .expect("unsigned-head checkpoint message");
        let network: Arc<
            dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
        > = Arc::new(AdvertisedHeadRetainedCheckpointNetwork {
            inner: Arc::new(TestInMemoryNetwork::default()),
            advertised_head: super::replication::FetchHeadResponse {
                found: true,
                head: Some(super::replication::ReplicationHeadSummary {
                    world_id: world_id.clone(),
                    height: checkpoint_height,
                    block_hash: checkpoint_block_hash,
                    state_root: execution_state_root,
                    timestamp_ms: checkpoint_height as i64,
                }),
            },
        });
        register_replication_fetch_handlers(
            &NodeReplicationNetworkHandle::new(Arc::clone(&network)),
            &source_replication_config,
            world_id.as_str(),
            &source_config.network_policy,
        )
        .expect("register unsigned-head checkpoint provider");
        let handle = NodeReplicationNetworkHandle::new(Arc::clone(&network));
        let mut endpoint = ReplicationNetworkEndpoint::new(
            &handle,
            world_id.as_str(),
            true,
            &observer_config.network_policy,
        )
        .expect("observer endpoint");
        let mut observer_replication = ReplicationRuntime::new(
            observer_config
                .replication
                .as_ref()
                .expect("observer replication"),
            "node-b",
        )
        .expect("observer runtime");
        let mut observer_engine = PosNodeEngine::new(&observer_config).expect("observer engine");
        let mut execution_hook = RetainedBoundaryExecutionHook {
            installed: Vec::new(),
            incremental_commits: Vec::new(),
        };
        let expected_height = if nonfresh_observer {
            observer_engine.committed_height = 1;
            observer_engine.replication_persisted_height = 1;
            observer_engine.last_execution_height = 1;
            observer_engine.next_height = 2;
            observer_engine.network_committed_height = checkpoint_height;
            observer_engine
                .sync_missing_replication_commits(
                    &endpoint,
                    "node-b",
                    world_id.as_str(),
                    Some(&mut observer_replication),
                    Some(&mut execution_hook),
                )
                .expect("nonfresh unsigned exact-height sync must fail closed without error");
            1
        } else {
            observer_engine
                .tick(
                    "node-b",
                    world_id.as_str(),
                    100,
                    None,
                    Some(&mut observer_replication),
                    Some(&mut endpoint),
                    None,
                    Vec::new(),
                    Some(&mut execution_hook),
                )
                .expect("unsigned exact-height preflight tick");
            0
        };
        assert!(
            execution_hook.installed.is_empty(),
            "signature-empty exact-height FetchHead must not install C without H-to-C lineage ({label}): {:?}",
            execution_hook.installed
        );
        assert!(execution_hook.incremental_commits.is_empty());
        assert_eq!(observer_engine.committed_height, expected_height);
        assert_eq!(
            observer_engine.replication_persisted_height,
            expected_height
        );
        assert!(
            !observer_dir
                .join("checkpoint-verification")
                .join(format!("{checkpoint_height}.json"))
                .exists(),
            "{label} FetchHead must not produce a checkpoint receipt"
        );
        let _ = fs::remove_dir_all(source_dir);
        let _ = fs::remove_dir_all(observer_dir);
    }
}

#[path = "tests_checkpoint_lineage_authority_tail.rs"]
mod tail;
