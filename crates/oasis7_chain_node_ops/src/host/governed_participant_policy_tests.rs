use super::*;
use oasis7_client_api::world_service::{
    ExecutionBinding,
    participant_identity_snapshot::{
        SnapshotAccount, SnapshotBinding, SnapshotIdentityNamespace, SnapshotRpConfig,
    },
};
use oasis7_proto::storage_profile::StorageProfile;
use oasis7_runtime::{
    ChainResourceDerivationContext, DevLocalParticipantAuthority, GovernanceFinalityEpochSnapshot,
};

fn governor_seed(index: u8) -> [u8; 32] {
    [41 + index; 32]
}

fn public_hex(seed: &[u8; 32]) -> String {
    hex::encode(SigningKey::from_bytes(seed).verifying_key().to_bytes())
}

fn sample_commit(world: &WorldIdentity, position: u64) -> CommitRef {
    CommitRef {
        world: world.clone(),
        binding: ExecutionBinding {
            provider_world_id: world.world_id.clone(),
            branch_id: "main".into(),
            finality_ref: "stage-s1-finality".into(),
            reorg_generation: 0,
            governing_manifest_ref: "stage-s1-manifest".into(),
            authority_generation: 1,
            permission_generation: 1,
        },
        position,
        execution_block_hash: format!("blake3:{position:064x}"),
        state_root_ref: format!("blake3:{}", "b".repeat(64)),
    }
}

fn sample_namespace(epoch: u64) -> GameIdentityNamespaceV1 {
    GameIdentityNamespaceV1 {
        service_id: "stage-s1-identity".into(),
        environment_id: "production-b1".into(),
        instance_epoch: DecimalU64(epoch),
    }
}

fn sample_snapshot(epoch: u64, accounts: Vec<(&str, &str)>, scope: &str) -> IdentitySnapshot {
    let mut snapshot = IdentitySnapshot {
        api_rev: 1,
        identity_namespace: SnapshotIdentityNamespace {
            identity_service_id: "stage-s1-identity".into(),
            environment_id: "production-b1".into(),
        },
        rp_config: SnapshotRpConfig {
            rp_id: "b1.zicui.net".into(),
            allowed_origins: vec!["https://b1.zicui.net".into()],
            version: 1,
            identity_instance_epoch: epoch,
        },
        source_snapshot_epoch: epoch,
        source_watermark: format!("sqlite-content-v1:{epoch}:{}", "c".repeat(64)),
        source_snapshot_digest: String::new(),
        complete: true,
        source_kind: "sqlite_single_read_transaction_v1".into(),
        account_count: accounts.len(),
        binding_count: accounts.len(),
        accounts: accounts
            .iter()
            .map(|(account_id, _)| SnapshotAccount {
                account_id: (*account_id).into(),
                status: "active".into(),
                security_epoch: 1,
                row_version: 1,
            })
            .collect(),
        bindings: accounts
            .iter()
            .map(|(account_id, player_id)| SnapshotBinding {
                account_id: (*account_id).into(),
                world_identity_scope: scope.into(),
                player_id: (*player_id).into(),
                binding_version: 1,
                row_version: 1,
            })
            .collect(),
    };
    snapshot.source_snapshot_digest = snapshot.computed_digest().expect("digest");
    snapshot.verify().expect("valid snapshot");
    snapshot
}

fn sample_policy(
    identity: &WorldIdentity,
    epoch: u64,
    generation: u64,
    issuer_seed: &[u8; 32],
    enabled: bool,
) -> ParticipantEntryPolicyV1 {
    ParticipantEntryPolicyV1 {
        api_rev: 1,
        world_id: identity.world_id.clone(),
        genesis_digest: identity.genesis_digest.clone(),
        identity_namespace: sample_namespace(epoch),
        issuer_public_key: public_hex(issuer_seed),
        generation,
        max_grant_ticks: 256,
        max_participants: 64,
        registry_complete: true,
        enabled,
    }
}

fn hardened_governed_world() -> (World, WorldIdentity, BTreeMap<String, [u8; 32]>) {
    let (mut world, _) =
        oasis7_runtime_world_host::bootstrap::bootstrap_formal_release_runtime_world()
            .expect("bootstrap formal release world");
    let identity = WorldIdentity {
        world_id: "stage-s1-unified-world".into(),
        genesis_digest: format!("blake3:{}", "a".repeat(64)),
    };
    let governors = BTreeMap::from([
        ("stage-s1-gov-a".to_owned(), governor_seed(0)),
        ("stage-s1-gov-b".to_owned(), governor_seed(1)),
    ]);
    for (node_id, seed) in &governors {
        world
            .bind_node_identity(node_id, &public_hex(seed))
            .expect("bind governor");
    }
    world
        .set_governance_finality_epoch_snapshot(GovernanceFinalityEpochSnapshot {
            epoch_id: 0,
            threshold: 2,
            min_unique_signers: 2,
            threshold_bps: 10_000,
            signer_node_ids: governors.keys().cloned().collect(),
            validator_stakes: governors.keys().map(|n| (n.clone(), 100)).collect(),
            ..Default::default()
        })
        .expect("set finality epoch snapshot");
    world
        .bind_cognition_runtime(&identity.world_id, "main", 0, None, "pending", 0)
        .expect("bind cognition runtime");
    let height = world.state().time;
    let manifest_hash = world.current_manifest_hash().expect("manifest hash");
    let snapshot = world.snapshot_with_chain_resource_context(
        ChainResourceDerivationContext {
            world_id: &identity.world_id,
            chain_id: &identity.world_id,
            genesis_ref: Some(&identity.genesis_digest),
            created_at_height: height,
            manifest_height: height,
            commit_block_hash: None,
            tick: height,
        },
        manifest_hash,
        "stage-s1-governed-init-v1",
    );
    let hardened = oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
        snapshot,
        world.journal().clone(),
        ReleaseSecurityPolicy::production_hardened(),
    )
    .expect("restore production_hardened world");
    (hardened, identity, governors)
}

#[test]
fn governed_policy_installs_rotates_and_cold_restores_under_production_hardened() {
    let (mut world, identity, governors) = hardened_governed_world();
    let commit_1 = sample_commit(&identity, 1);
    let issuer_1 = [71u8; 32];
    let snapshot_1 = sample_snapshot(1, vec![], "stage-s1-scope");

    let prepared_1 =
        prepare_governed_policy(&world, &identity, &commit_1, 0).expect("prepare generation 1");
    assert_eq!(prepared_1.next_policy_generation, 1);
    let policy_1 = sample_policy(&identity, 1, 1, &issuer_1, true);
    let bundle_1 = assemble_governed_policy(
        &world,
        &prepared_1,
        "stage-s1-scope",
        &snapshot_1,
        policy_1.clone(),
        vec![],
        &issuer_1,
        &governors,
        DEFAULT_GOVERNED_POLICY_PROPOSAL_AUTHOR,
    )
    .expect("assemble generation 1");
    // Off-line assembly never mutates the input World.
    assert!(
        world
            .capability_revocation_state()
            .participants
            .policy_history
            .is_empty()
    );

    assert!(apply_governed_policy_bundle(&mut world, &bundle_1).expect("apply generation 1"));
    // Re-applying the exact installed bundle is idempotent.
    assert!(!apply_governed_policy_bundle(&mut world, &bundle_1).expect("idempotent reapply"));
    assert_eq!(
        world
            .capability_revocation_state()
            .participants
            .policy_history
            .len(),
        1
    );
    assert!(
        world
            .capability_revocation_state()
            .participants
            .devlocal_policy_history
            .is_empty()
    );

    // Generation 2 policy rotation + cold snapshot restore under production_hardened().
    let commit_2 = sample_commit(&identity, 2);
    let issuer_2 = [73u8; 32];
    let snapshot_2 = sample_snapshot(2, vec![], "stage-s1-scope");
    let prepared_2 =
        prepare_governed_policy(&world, &identity, &commit_2, 0).expect("prepare generation 2");
    assert_eq!(prepared_2.next_policy_generation, 2);
    let policy_2 = sample_policy(&identity, 2, 2, &issuer_2, true);
    let bundle_2 = assemble_governed_policy(
        &world,
        &prepared_2,
        "stage-s1-scope",
        &snapshot_2,
        policy_2.clone(),
        vec![],
        &issuer_2,
        &governors,
        DEFAULT_GOVERNED_POLICY_PROPOSAL_AUTHOR,
    )
    .expect("assemble generation 2");
    assert!(apply_governed_policy_bundle(&mut world, &bundle_2).expect("apply generation 2"));

    let restored = oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
        world.snapshot(),
        world.journal().clone(),
        ReleaseSecurityPolicy::production_hardened(),
    )
    .expect("cold restore rotated governed world");
    assert!(restored.release_security_policy().is_production_hardened());
    assert_eq!(
        restored
            .capability_revocation_state()
            .participants
            .policy
            .as_ref(),
        Some(&policy_2)
    );
    assert_eq!(
        restored
            .capability_revocation_state()
            .participants
            .policy_history
            .len(),
        2
    );
}

#[test]
fn governed_policy_rejects_non_hardened_devlocal_and_quorum_or_snapshot_violations() {
    let (world, identity, governors) = hardened_governed_world();
    let commit = sample_commit(&identity, 1);

    // 1. Non-hardened ReleaseSecurityPolicy::default() must fail closed.
    let unhardened = world
        .clone()
        .with_release_security_policy(ReleaseSecurityPolicy::default());
    crate::assert_nonempty_err(
        &prepare_governed_policy(&unhardened, &identity, &commit, 0),
        "default non-hardened release policy must reject",
    );

    // 2. DevLocalParticipantAuthority attachment must fail closed.
    let devlocal_auth = DevLocalParticipantAuthority::new(
        StorageProfile::DevLocal,
        &ReleaseSecurityPolicy::default(),
        public_hex(&[99u8; 32]),
    )
    .expect("devlocal authority");
    let devlocal_world = World::new()
        .with_devlocal_participant_authority(devlocal_auth)
        .expect("attach devlocal");
    crate::assert_nonempty_err(
        &require_production_hardened_governed_world(&devlocal_world, &identity),
        "devlocal authority must reject",
    );

    // 3. Insufficient governor quorum (1 of 2 required signers) must fail closed.
    let prepared = prepare_governed_policy(&world, &identity, &commit, 0).expect("prepare");
    let issuer = [71u8; 32];
    let snapshot = sample_snapshot(1, vec![], "stage-s1-scope");
    let policy = sample_policy(&identity, 1, 1, &issuer, true);
    let partial_governors = BTreeMap::from([("stage-s1-gov-a".to_owned(), governor_seed(0))]);
    crate::assert_nonempty_err(
        &assemble_governed_policy(
            &world,
            &prepared,
            "stage-s1-scope",
            &snapshot,
            policy.clone(),
            vec![],
            &issuer,
            &partial_governors,
            DEFAULT_GOVERNED_POLICY_PROPOSAL_AUTHOR,
        ),
        "insufficient governor quorum must reject",
    );

    // 4. Tampered IdentitySnapshot digest must fail closed.
    let mut tampered_snapshot = snapshot;
    tampered_snapshot.account_count = 1;
    crate::assert_nonempty_err(
        &assemble_governed_policy(
            &world,
            &prepared,
            "stage-s1-scope",
            &tampered_snapshot,
            policy,
            vec![],
            &issuer,
            &governors,
            DEFAULT_GOVERNED_POLICY_PROPOSAL_AUTHOR,
        ),
        "tampered identity snapshot must reject",
    );
}

#[test]
fn apply_governed_policy_bundle_rolls_back_on_invalid_certificate_preserving_retry() {
    let (mut world, identity, governors) = hardened_governed_world();
    let commit = sample_commit(&identity, 1);
    let prepared = prepare_governed_policy(&world, &identity, &commit, 0).expect("prepare");
    let issuer = [71u8; 32];
    let snapshot = sample_snapshot(1, vec![], "stage-s1-scope");
    let policy = sample_policy(&identity, 1, 1, &issuer, true);
    let valid_bundle = assemble_governed_policy(
        &world,
        &prepared,
        "stage-s1-scope",
        &snapshot,
        policy,
        vec![],
        &issuer,
        &governors,
        DEFAULT_GOVERNED_POLICY_PROPOSAL_AUTHOR,
    )
    .expect("assemble valid bundle");

    let mut invalid_bundle = valid_bundle.clone();
    invalid_bundle.proof.certificate.proposal_id += 99;
    let before_journal_len = world.journal().len();
    let before_snapshot = world.snapshot();
    crate::assert_nonempty_err(
        &apply_governed_policy_bundle(&mut world, &invalid_bundle),
        "mismatched certificate proposal_id must reject without mutating caller world",
    );
    assert_eq!(world.journal().len(), before_journal_len);
    assert_eq!(world.snapshot(), before_snapshot);

    // Retrying with the original valid bundle still matches the exact proposal_id and succeeds.
    assert!(apply_governed_policy_bundle(&mut world, &valid_bundle).expect("retry valid bundle"));
}
