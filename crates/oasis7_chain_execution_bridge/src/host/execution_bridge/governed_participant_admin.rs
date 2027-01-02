//! Production-hardened offline pinning and detached governed participant policy staging.
//! Never attaches `DevLocalParticipantAuthority` or downgrades `ReleaseSecurityPolicy`.

use std::path::Path;

use oasis7_chain_node_ops::governed_participant_policy::{
    GovernedParticipantPolicyBundleV1, apply_governed_policy_bundle,
    require_production_hardened_governed_world,
};
use oasis7_client_api::world_service::{CommitRef, WorldIdentity};
use oasis7_runtime::{ReleaseSecurityPolicy, World};

use super::world_service_read::{self, PinnedWorld, RestoreContext};

pub fn production_hardened_restore_context() -> Result<RestoreContext, String> {
    RestoreContext::new(ReleaseSecurityPolicy::production_hardened(), None)
}

pub fn pin_offline_current_production_hardened(
    records: &Path,
    storage: &Path,
    identity: &WorldIdentity,
    expected: Option<&CommitRef>,
) -> Result<PinnedWorld, String> {
    let context = production_hardened_restore_context()?;
    let pinned = world_service_read::pin_offline_current_with_context(
        records, storage, identity, expected, &context,
    )?;
    require_production_hardened_governed_world(&pinned.world, identity)?;
    Ok(pinned)
}

pub fn stage_governed_policy_candidate(
    world: &World,
    bundle: &GovernedParticipantPolicyBundleV1,
) -> Result<Option<World>, String> {
    require_production_hardened_governed_world(world, &bundle.world)?;
    let mut candidate =
        oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
            world.snapshot(),
            world.journal().clone(),
            ReleaseSecurityPolicy::production_hardened(),
        )
        .map_err(|e| format!("governed participant detached candidate restore failed: {e:?}"))?;
    let changed = apply_governed_policy_bundle(&mut candidate, bundle)?;
    if !changed {
        return Ok(None);
    }
    let verified = oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
        candidate.snapshot(),
        candidate.journal().clone(),
        ReleaseSecurityPolicy::production_hardened(),
    )
    .map_err(|e| format!("governed participant post-install snapshot check failed: {e:?}"))?;
    Ok(Some(verified))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ed25519_dalek::SigningKey;
    use oasis7_agent_api::game::{DecimalU64, GameIdentityNamespaceV1};
    use oasis7_chain_node_ops::governed_participant_policy::{
        DEFAULT_GOVERNED_POLICY_PROPOSAL_AUTHOR, assemble_governed_policy, prepare_governed_policy,
    };
    use oasis7_client_api::world_service::{
        ExecutionBinding,
        participant_identity_snapshot::{
            IdentitySnapshot, SnapshotIdentityNamespace, SnapshotRpConfig,
        },
    };
    use oasis7_distfs::controlled_authority::formal::FormalWorldIdentityV1;
    use oasis7_runtime::{ChainResourceDerivationContext, GovernanceFinalityEpochSnapshot};
    use oasis7_world_state::service_admission::participant::ParticipantEntryPolicyV1;

    use super::*;
    use crate::execution_bridge::formal_initial::InitialWorldClosure;

    fn public_hex(seed: &[u8; 32]) -> String {
        hex::encode(SigningKey::from_bytes(seed).verifying_key().to_bytes())
    }

    fn sample_snapshot(epoch: u64) -> IdentitySnapshot {
        let mut s = IdentitySnapshot {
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
            source_watermark: format!("sqlite-content-v1:{epoch}:{}", "d".repeat(64)),
            source_snapshot_digest: String::new(),
            complete: true,
            source_kind: "sqlite_single_read_transaction_v1".into(),
            account_count: 0,
            binding_count: 0,
            accounts: vec![],
            bindings: vec![],
        };
        s.source_snapshot_digest = s.computed_digest().expect("digest");
        s
    }

    fn hardened_bridge_fixture() -> (World, WorldIdentity, BTreeMap<String, [u8; 32]>) {
        let (mut world, _) =
            oasis7_runtime_world_host::bootstrap::bootstrap_formal_release_runtime_world()
                .expect("bootstrap formal release world");
        let identity = WorldIdentity {
            world_id: "stage-s1-bridge-world".into(),
            genesis_digest: "e".repeat(64),
        };
        let governors = BTreeMap::from([
            ("gov-a".to_owned(), [51u8; 32]),
            ("gov-b".to_owned(), [52u8; 32]),
        ]);
        for (node, seed) in &governors {
            world
                .bind_node_identity(node, &public_hex(seed))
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
            .expect("set finality epoch");
        world
            .bind_cognition_runtime(&identity.world_id, "main", 0, None, "pending", 0)
            .expect("bind cognition");
        let h = world.state().time;
        let m_hash = world.current_manifest_hash().expect("manifest hash");
        let snap = world.snapshot_with_chain_resource_context(
            ChainResourceDerivationContext {
                world_id: &identity.world_id,
                chain_id: &identity.world_id,
                genesis_ref: Some(&identity.genesis_digest),
                created_at_height: h,
                manifest_height: h,
                commit_block_hash: None,
                tick: h,
            },
            m_hash,
            "stage-s1-bridge-init-v1",
        );
        let world = oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
            snap,
            world.journal().clone(),
            ReleaseSecurityPolicy::production_hardened(),
        )
        .expect("hardened restore");
        (world, identity, governors)
    }

    #[test]
    fn staged_governed_candidate_passes_formal_initial_closure_under_production_hardened() {
        let (world, identity, governors) = hardened_bridge_fixture();
        let commit = CommitRef {
            world: identity.clone(),
            binding: ExecutionBinding {
                provider_world_id: identity.world_id.clone(),
                branch_id: "main".into(),
                finality_ref: "stage-s1-finality".into(),
                reorg_generation: 0,
                governing_manifest_ref: "stage-s1-manifest".into(),
                authority_generation: 1,
                permission_generation: 1,
            },
            position: 1,
            execution_block_hash: format!("blake3:{}", "1".repeat(64)),
            state_root_ref: format!("blake3:{}", "2".repeat(64)),
        };
        let prepared = prepare_governed_policy(&world, &identity, &commit, 0).expect("prepare");
        let issuer = [61u8; 32];
        let policy = ParticipantEntryPolicyV1 {
            api_rev: 1,
            world_id: identity.world_id.clone(),
            genesis_digest: identity.genesis_digest.clone(),
            identity_namespace: GameIdentityNamespaceV1 {
                service_id: "stage-s1-identity".into(),
                environment_id: "production-b1".into(),
                instance_epoch: DecimalU64(1),
            },
            issuer_public_key: public_hex(&issuer),
            generation: 1,
            max_grant_ticks: 256,
            max_participants: 32,
            registry_complete: true,
            enabled: true,
        };
        let bundle = assemble_governed_policy(
            &world,
            &prepared,
            "stage-s1-scope",
            &sample_snapshot(1),
            policy,
            vec![],
            &issuer,
            &governors,
            DEFAULT_GOVERNED_POLICY_PROPOSAL_AUTHOR,
        )
        .expect("assemble");

        let staged = stage_governed_policy_candidate(&world, &bundle)
            .expect("stage candidate")
            .expect("freshly installed candidate");
        assert!(
            stage_governed_policy_candidate(&staged, &bundle)
                .expect("idempotent stage")
                .is_none()
        );

        let formal_identity = FormalWorldIdentityV1 {
            chain_id: identity.world_id.clone(),
            world_id: identity.world_id,
            genesis_digest: identity.genesis_digest,
        };
        InitialWorldClosure::from_existing_world(
            &staged,
            &formal_identity,
            &ReleaseSecurityPolicy::production_hardened(),
        )
        .expect("formal Stage S1 InitialWorldClosure accepts staged governed world");

        // Verify NodeRuntimeExecutionDriver pins genesis_ref on governed policy worlds even without ordinary_starter offers.
        assert!(world.ordinary_starter_status(None).offers.is_empty());
        let mut rnd = [0u8; 12];
        getrandom::fill(&mut rnd).expect("rng");
        // keep(raw_temp_dir): isolated unit test driver directory
        let dir = std::env::temp_dir().join(format!("o7-gov-driver-pin-{}", hex::encode(rnd)));
        std::fs::create_dir_all(dir.join("world")).expect("mkdir world");
        std::fs::create_dir_all(dir.join("records")).expect("mkdir records");
        std::fs::create_dir_all(dir.join("store")).expect("mkdir store");
        let h = world.state().time;
        let m_hash = world.current_manifest_hash().expect("manifest hash");
        world
            .save_to_dir_with_chain_resource_context(
                dir.join("world"),
                ChainResourceDerivationContext {
                    world_id: &identity.world_id,
                    chain_id: &identity.world_id,
                    genesis_ref: Some(&identity.genesis_digest),
                    created_at_height: h,
                    manifest_height: h,
                    commit_block_hash: None,
                    tick: h,
                },
                m_hash,
                "stage-s1-bridge-init-v1",
            )
            .expect("save world");
        let profile = oasis7_proto::storage_profile::StorageProfileConfig::for_profile(
            oasis7_proto::storage_profile::StorageProfile::ReleaseDefault,
        );
        let bootstrap = crate::execution_bridge::derive_local_execution_bootstrap(
            &dir.join("world"),
            &dir.join("records"),
            &identity.world_id,
            h,
            "stage-s1-boundary-hash",
            &ReleaseSecurityPolicy::production_hardened(),
        )
        .expect("bootstrap");
        let mut driver =
            crate::execution_bridge::NodeRuntimeExecutionDriver::new_with_local_bootstrap(
                dir.join("state.json"),
                dir.join("world"),
                dir.join("records"),
                dir.join("store"),
                &profile,
                bootstrap,
            )
            .expect("driver")
            .with_staged_governed_policy_bundle(bundle.clone())
            .expect("stage bundle on driver");
        let pinned_id = driver
            .resource_identity
            .as_ref()
            .expect("governed resource_identity pinned before starter offers exist");
        assert_eq!(pinned_id.chain_id, identity.world_id);
        assert_eq!(pinned_id.genesis_ref, identity.genesis_digest);
        driver
            .apply_staged_governed_policy_bundle()
            .expect("apply staged governed bundle");
        driver
            .apply_staged_governed_policy_bundle()
            .expect("idempotent second apply short-circuits");
        assert_eq!(
            driver
                .execution_world
                .capability_revocation_state()
                .participants
                .policy_history
                .len(),
            1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
