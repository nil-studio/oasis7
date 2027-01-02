//! Production-hardened governed participant policy preparation, assembly, and application.
//! Never downgrades `ReleaseSecurityPolicy` or writes `devlocal_policy_history`.

use std::collections::BTreeMap;

use ed25519_dalek::{Signer, SigningKey};
use oasis7_agent_api::game::{DecimalU64, GameIdentityNamespaceV1};
use oasis7_client_api::world_service::{
    CommitRef, SignedReadRequest, WorldIdentity, participant_identity_snapshot::IdentitySnapshot,
    sign_read_request,
};
use oasis7_runtime::service_admission::{
    participant::ParticipantEntryPolicyV1,
    participant_policy::{
        PARTICIPANT_MIGRATION_MANIFEST_DOMAIN, PARTICIPANT_POLICY_INSTALL_DOMAIN,
        PARTICIPANT_POLICY_UPDATE_DOMAIN, ParticipantMigrationBindingV1,
        ParticipantMigrationManifestV1, ParticipantPolicyProofV1, policy_digest,
        policy_proposal_commitment, policy_signing_payload,
    },
};
use oasis7_runtime::{
    GovernanceFinalityCertificate, Manifest, ProposalDecision, ProposalStatus,
    ReleaseSecurityPolicy, World,
};
use serde::{Deserialize, Serialize};

pub const GOVERNED_PARTICIPANT_PREPARED_SCHEMA_REV: u32 = 1;
pub const GOVERNED_PARTICIPANT_BUNDLE_SCHEMA_REV: u32 = 1;
pub const DEFAULT_GOVERNED_POLICY_PROPOSAL_AUTHOR: &str = "governed-participant-policy-admin";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GovernedResourceCountsV1 {
    pub agents: usize,
    pub tasks: usize,
    pub goals: usize,
    pub grants: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparedGovernedParticipantPolicyV1 {
    pub schema_revision: u32,
    pub canonical_commit: CommitRef,
    pub world: WorldIdentity,
    pub branch_id: String,
    pub reorg_epoch: u64,
    pub next_policy_generation: u64,
    pub finality_epoch_id: u64,
    pub validator_set_hash: String,
    pub stake_root: String,
    pub threshold_bps: u16,
    pub min_unique_signers: u16,
    pub threshold: u16,
    pub eligible_governors: BTreeMap<String, String>,
    pub proposal_manifest_version: u64,
    pub consensus_height: u64,
    pub registry_digest: String,
    pub legacy_owner_state_digest: String,
    pub snapshot_digest: String,
    pub resource_counts: GovernedResourceCountsV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GovernedParticipantPolicyBundleV1 {
    pub schema_revision: u32,
    pub world: WorldIdentity,
    pub expected_head: CommitRef,
    pub finality_epoch_id: u64,
    pub proposal_author: String,
    pub proposal_manifest_version: u64,
    pub policy: ParticipantEntryPolicyV1,
    pub proof: ParticipantPolicyProofV1,
}

pub fn require_production_hardened_governed_world(
    world: &World,
    expected_world: &WorldIdentity,
) -> Result<(), String> {
    expected_world.validate().map_err(|e| e.to_string())?;
    if !world.release_security_policy().is_production_hardened() {
        return Err(
            "governed participant policy requires ReleaseSecurityPolicy::production_hardened()"
                .into(),
        );
    }
    if world.devlocal_participant_authority().is_some()
        || !world
            .capability_revocation_state()
            .participants
            .devlocal_policy_history
            .is_empty()
    {
        return Err(
            "governed participant policy refuses DevLocal participant authority or history".into(),
        );
    }
    let manifest = world.chain_resource_manifest();
    if manifest.world_id != expected_world.world_id
        || manifest.genesis_ref.as_deref() != Some(expected_world.genesis_digest.as_str())
    {
        return Err(
            "governed participant policy requires an exact world and genesis binding".into(),
        );
    }
    Ok(())
}

fn detached_hardened_clone(world: &World) -> Result<World, String> {
    oasis7_runtime_world_host::world::from_snapshot_with_release_security_policy(
        world.snapshot(),
        world.journal().clone(),
        ReleaseSecurityPolicy::production_hardened(),
    )
    .map_err(|e| format!("detached production_hardened world restore failed: {e:?}"))
}

fn count_resources(world: &World) -> Result<GovernedResourceCountsV1, String> {
    let mut tasks = 0usize;
    let mut goals = 0usize;
    for agent in world.state().agents.keys() {
        if let Some(task) =
            oasis7_runtime::service_admission::game_task::current_control(world, agent)?
        {
            tasks += 1;
            goals += usize::from(task.latest_goal_revision.0 > 0);
        }
    }
    let grants = world
        .capability_revocation_state()
        .agent_signer_delegations
        .values()
        .filter(|g| !g.revoked)
        .count();
    Ok(GovernedResourceCountsV1 {
        agents: world.state().agents.len(),
        tasks,
        goals,
        grants,
    })
}

fn resolve_eligible_governors(
    world: &World,
    finality_epoch_id: u64,
) -> Result<
    (
        oasis7_runtime::GovernanceFinalityEpochSnapshot,
        BTreeMap<String, String>,
    ),
    String,
> {
    let snapshot = world
        .governance_finality_epoch_snapshots()
        .get(&finality_epoch_id)
        .cloned()
        .ok_or_else(|| {
            format!(
                "governed participant policy finality snapshot missing for epoch {finality_epoch_id}"
            )
        })?;
    let effective_registry = world
        .resolve_governance_effective_finality_signer_registry()
        .map_err(|e| format!("resolve finality signer registry failed: {e:?}"))?;
    let mut governors = BTreeMap::new();
    for node_id in &snapshot.signer_node_ids {
        let node_key = world
            .node_identity_public_key(node_id)
            .ok_or_else(|| format!("governor node identity binding missing for {node_id}"))?;
        if let Some(reg) = &effective_registry {
            let finality_key = reg
                .signer_bindings
                .get(node_id)
                .ok_or_else(|| format!("governor finality binding missing for {node_id}"))?;
            if finality_key != node_key {
                return Err(format!(
                    "governor {node_id} finality signer differs from bound node identity key"
                ));
            }
        }
        governors.insert(node_id.clone(), node_key.to_owned());
    }
    if governors.is_empty() {
        return Err("governed participant policy finality snapshot has no governors".into());
    }
    Ok((snapshot, governors))
}

pub fn prepare_governed_policy(
    world: &World,
    expected_world: &WorldIdentity,
    canonical_commit: &CommitRef,
    finality_epoch_id: u64,
) -> Result<PreparedGovernedParticipantPolicyV1, String> {
    canonical_commit.validate().map_err(|e| e.to_string())?;
    if &canonical_commit.world != expected_world {
        return Err("canonical prepare commit world differs from expected world".into());
    }
    require_production_hardened_governed_world(world, expected_world)?;
    let binding = world
        .current_cognition_runtime_binding()
        .map_err(|e| format!("cognition runtime binding unavailable: {e:?}"))?;
    let (epoch_snapshot, eligible_governors) =
        resolve_eligible_governors(world, finality_epoch_id)?;
    let snapshot_bytes =
        serde_cbor::to_vec(&world.snapshot()).map_err(|_| "world snapshot CBOR unavailable")?;
    let next_policy_generation = u64::try_from(
        world
            .capability_revocation_state()
            .participants
            .policy_history
            .len(),
    )
    .ok()
    .and_then(|n| n.checked_add(1))
    .ok_or("participant policy generation overflow")?;
    let proposal_manifest_version = world
        .manifest()
        .version
        .checked_add(1)
        .ok_or("world manifest version overflow")?;
    let consensus_height = (world.journal().events.len() as u64)
        .checked_add(1)
        .ok_or("world journal height overflow")?;
    let min_unique_signers = epoch_snapshot.effective_min_unique_signers();
    Ok(PreparedGovernedParticipantPolicyV1 {
        schema_revision: GOVERNED_PARTICIPANT_PREPARED_SCHEMA_REV,
        canonical_commit: canonical_commit.clone(),
        world: expected_world.clone(),
        branch_id: binding.branch_id,
        reorg_epoch: binding.reorg_epoch,
        next_policy_generation,
        finality_epoch_id,
        validator_set_hash: epoch_snapshot.validator_set_hash,
        stake_root: epoch_snapshot.stake_root,
        threshold_bps: epoch_snapshot.threshold_bps,
        min_unique_signers,
        threshold: min_unique_signers,
        eligible_governors,
        proposal_manifest_version,
        consensus_height,
        registry_digest: world.participant_registry_digest()?,
        legacy_owner_state_digest: world.participant_legacy_owner_state_digest()?,
        snapshot_digest: format!("blake3:{}", blake3::hash(&snapshot_bytes)),
        resource_counts: count_resources(world)?,
    })
}

fn validate_migration_inputs(
    prepared: &PreparedGovernedParticipantPolicyV1,
    world_identity_scope: &str,
    snapshot: &IdentitySnapshot,
    policy: &ParticipantEntryPolicyV1,
    entries: &[SignedReadRequest<ParticipantMigrationBindingV1>],
    issuer_seed: &[u8; 32],
) -> Result<GameIdentityNamespaceV1, String> {
    if world_identity_scope.trim().is_empty() {
        return Err("world_identity_scope must be non-empty".into());
    }
    snapshot.verify().map_err(|e| e.to_string())?;
    let namespace = GameIdentityNamespaceV1 {
        service_id: snapshot.identity_namespace.identity_service_id.clone(),
        environment_id: snapshot.identity_namespace.environment_id.clone(),
        instance_epoch: DecimalU64(snapshot.rp_config.identity_instance_epoch),
    };
    let issuer_public = hex::encode(
        SigningKey::from_bytes(issuer_seed)
            .verifying_key()
            .to_bytes(),
    );
    if policy.identity_namespace != namespace
        || policy.world_id != prepared.world.world_id
        || policy.genesis_digest != prepared.world.genesis_digest
        || policy.generation != prepared.next_policy_generation
        || policy.issuer_public_key != issuer_public
    {
        return Err(
            "snapshot, policy generation, world identity or issuer key differs from prepared target"
                .into(),
        );
    }
    if policy.generation > 1 && !entries.is_empty() {
        return Err(
            "policy updates above generation 1 cannot repeat owner migration entries".into(),
        );
    }
    for entry in entries {
        let account = &entry.request.registration.account_id;
        let has_account = snapshot.accounts.iter().any(|a| &a.account_id == account);
        let has_binding = snapshot.bindings.iter().any(|b| {
            &b.account_id == account
                && b.world_identity_scope == world_identity_scope
                && b.player_id == entry.request.owner_binding
        });
        if !has_account || !has_binding {
            return Err("owner migration is absent from the complete identity snapshot".into());
        }
    }
    Ok(namespace)
}

fn approve_commitment_proposal(
    world: &mut World,
    proposal_author: &str,
    expected_manifest_version: u64,
    commitment: serde_json::Value,
) -> Result<(oasis7_runtime::ProposalId, String), String> {
    if proposal_author.trim().is_empty() || proposal_author.len() > 128 {
        return Err("governed participant policy proposal author invalid".into());
    }
    let next_version = world
        .manifest()
        .version
        .checked_add(1)
        .ok_or("world manifest version overflow")?;
    if next_version != expected_manifest_version {
        return Err("world manifest version changed since governed policy preparation".into());
    }
    let proposal_id = world
        .propose_manifest_update(
            Manifest {
                version: next_version,
                content: serde_json::json!({
                    "participant_policy_authorization": commitment
                }),
            },
            proposal_author,
        )
        .map_err(|e| format!("propose participant policy manifest failed: {e:?}"))?;
    world
        .shadow_proposal(proposal_id)
        .map_err(|e| format!("shadow participant policy proposal failed: {e:?}"))?;
    world
        .approve_proposal(proposal_id, proposal_author, ProposalDecision::Approve)
        .map_err(|e| format!("approve participant policy proposal failed: {e:?}"))?;
    let manifest_hash = match &world
        .proposals()
        .get(&proposal_id)
        .ok_or("approved participant policy proposal missing")?
        .status
    {
        ProposalStatus::Approved { manifest_hash, .. }
        | ProposalStatus::Applied { manifest_hash } => manifest_hash.clone(),
        _ => return Err("participant policy proposal did not reach approved status".into()),
    };
    Ok((proposal_id, manifest_hash))
}

#[allow(clippy::too_many_arguments)]
pub fn assemble_governed_policy(
    world: &World,
    prepared: &PreparedGovernedParticipantPolicyV1,
    world_identity_scope: &str,
    snapshot: &IdentitySnapshot,
    policy: ParticipantEntryPolicyV1,
    entries: Vec<SignedReadRequest<ParticipantMigrationBindingV1>>,
    issuer_seed: &[u8; 32],
    governor_seeds: &BTreeMap<String, [u8; 32]>,
    proposal_author: &str,
) -> Result<GovernedParticipantPolicyBundleV1, String> {
    if prepared.schema_revision != GOVERNED_PARTICIPANT_PREPARED_SCHEMA_REV {
        return Err("unsupported governed participant policy prepared schema".into());
    }
    let live_prepared = prepare_governed_policy(
        world,
        &prepared.world,
        &prepared.canonical_commit,
        prepared.finality_epoch_id,
    )?;
    if &live_prepared != prepared {
        return Err("world changed since prepare; collect fresh governed authorization".into());
    }
    if governor_seeds.is_empty() {
        return Err("at least one governor signing key is required".into());
    }
    for (node_id, seed) in governor_seeds {
        let expected_pub = prepared
            .eligible_governors
            .get(node_id)
            .ok_or_else(|| format!("governor {node_id} is not in finality epoch snapshot"))?;
        let actual_pub = hex::encode(SigningKey::from_bytes(seed).verifying_key().to_bytes());
        if &actual_pub != expected_pub {
            return Err(format!(
                "governor {node_id} signing key differs from world binding"
            ));
        }
    }
    let namespace = validate_migration_inputs(
        prepared,
        world_identity_scope,
        snapshot,
        &policy,
        &entries,
        issuer_seed,
    )?;
    let manifest_body = ParticipantMigrationManifestV1 {
        api_rev: 1,
        policy_digest: policy_digest(&policy)?,
        world_id: policy.world_id.clone(),
        genesis_digest: policy.genesis_digest.clone(),
        branch_id: prepared.branch_id.clone(),
        reorg_epoch: prepared.reorg_epoch,
        identity_namespace: namespace,
        source_snapshot_epoch: snapshot.source_snapshot_epoch,
        source_watermark: snapshot.source_watermark.clone(),
        source_snapshot_digest: snapshot.source_snapshot_digest.clone(),
        complete: true,
        previous_registry_digest: prepared.registry_digest.clone(),
        legacy_owner_state_digest: prepared.legacy_owner_state_digest.clone(),
        entries,
    };
    let issuer_hex = ZeroizedString::from_hex_seed(issuer_seed);
    let signed_manifest = sign_read_request(
        PARTICIPANT_MIGRATION_MANIFEST_DOMAIN,
        manifest_body,
        issuer_hex.as_str(),
    )?;
    let commitment = policy_proposal_commitment(&policy, &signed_manifest)?;
    let mut candidate = detached_hardened_clone(world)?;
    let (proposal_id, manifest_hash) = approve_commitment_proposal(
        &mut candidate,
        proposal_author,
        prepared.proposal_manifest_version,
        commitment,
    )?;
    let proof = sign_governed_proof(
        prepared,
        &policy,
        signed_manifest,
        proposal_id,
        manifest_hash,
        governor_seeds,
    )?;
    candidate
        .install_participant_policy_with_finality_proof(policy.clone(), proof.clone())
        .map_err(|e| format!("governed participant policy candidate rejected: {e:?}"))?;
    let _restored = detached_hardened_clone(&candidate)?;
    Ok(GovernedParticipantPolicyBundleV1 {
        schema_revision: GOVERNED_PARTICIPANT_BUNDLE_SCHEMA_REV,
        world: prepared.world.clone(),
        expected_head: prepared.canonical_commit.clone(),
        finality_epoch_id: prepared.finality_epoch_id,
        proposal_author: proposal_author.to_owned(),
        proposal_manifest_version: prepared.proposal_manifest_version,
        policy,
        proof,
    })
}

struct ZeroizedString(String);

impl ZeroizedString {
    fn from_hex_seed(seed: &[u8; 32]) -> Self {
        Self(hex::encode(seed))
    }

    fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl Drop for ZeroizedString {
    fn drop(&mut self) {
        let len = self.0.len();
        if len > 0 {
            self.0.replace_range(.., &"0".repeat(len));
            std::hint::black_box(self.0.as_bytes());
            self.0.clear();
        }
    }
}

fn sign_governed_proof(
    prepared: &PreparedGovernedParticipantPolicyV1,
    policy: &ParticipantEntryPolicyV1,
    manifest: SignedReadRequest<ParticipantMigrationManifestV1>,
    proposal_id: oasis7_runtime::ProposalId,
    manifest_hash: String,
    governor_seeds: &BTreeMap<String, [u8; 32]>,
) -> Result<ParticipantPolicyProofV1, String> {
    let mut certificate = GovernanceFinalityCertificate {
        proposal_id,
        manifest_hash,
        consensus_height: prepared.consensus_height,
        epoch_id: prepared.finality_epoch_id,
        validator_set_hash: prepared.validator_set_hash.clone(),
        stake_root: prepared.stake_root.clone(),
        threshold_bps: prepared.threshold_bps,
        min_unique_signers: prepared.min_unique_signers,
        threshold: prepared.threshold,
        signatures: BTreeMap::new(),
    };
    for (node_id, seed) in governor_seeds {
        let key = SigningKey::from_bytes(seed);
        let payload = GovernanceFinalityCertificate::signing_payload_v1(
            proposal_id,
            &certificate.manifest_hash,
            certificate.consensus_height,
            certificate.epoch_id,
            &certificate.validator_set_hash,
            &certificate.stake_root,
            certificate.threshold_bps,
            certificate.min_unique_signers,
            node_id,
        );
        certificate.signatures.insert(
            node_id.clone(),
            format!(
                "{}{}",
                GovernanceFinalityCertificate::SIGNATURE_PREFIX_ED25519_V1,
                hex::encode(key.sign(&payload).to_bytes())
            ),
        );
    }
    let mut proof = ParticipantPolicyProofV1 {
        manifest,
        certificate,
        signatures: BTreeMap::new(),
    };
    let signing_payload = policy_signing_payload(policy, &proof);
    let domain = if policy.generation == 1 {
        PARTICIPANT_POLICY_INSTALL_DOMAIN
    } else {
        PARTICIPANT_POLICY_UPDATE_DOMAIN
    };
    for (node_id, seed) in governor_seeds {
        let governor_hex = ZeroizedString::from_hex_seed(seed);
        let signed = sign_read_request(domain, signing_payload.clone(), governor_hex.as_str())?;
        proof
            .signatures
            .insert(node_id.clone(), signed.signature_hex);
    }
    Ok(proof)
}

pub fn is_governed_bundle_already_installed(
    world: &World,
    bundle: &GovernedParticipantPolicyBundleV1,
) -> bool {
    world
        .capability_revocation_state()
        .participants
        .policy_history
        .last()
        .is_some_and(|last| last.policy == bundle.policy && last.proof == bundle.proof)
}

pub fn apply_governed_policy_bundle(
    world: &mut World,
    bundle: &GovernedParticipantPolicyBundleV1,
) -> Result<bool, String> {
    if bundle.schema_revision != GOVERNED_PARTICIPANT_BUNDLE_SCHEMA_REV {
        return Err("unsupported governed participant policy bundle schema".into());
    }
    bundle.expected_head.validate().map_err(|e| e.to_string())?;
    if bundle.expected_head.world != bundle.world {
        return Err("governed policy bundle head world differs from bundle world".into());
    }
    require_production_hardened_governed_world(world, &bundle.world)?;
    if is_governed_bundle_already_installed(world, bundle) {
        return Ok(false);
    }
    let commitment = policy_proposal_commitment(&bundle.policy, &bundle.proof.manifest)?;
    let mut candidate = world.clone();
    let (proposal_id, manifest_hash) = approve_commitment_proposal(
        &mut candidate,
        &bundle.proposal_author,
        bundle.proposal_manifest_version,
        commitment,
    )?;
    if proposal_id != bundle.proof.certificate.proposal_id
        || manifest_hash != bundle.proof.certificate.manifest_hash
        || bundle.proof.certificate.epoch_id != bundle.finality_epoch_id
    {
        return Err(
            "governed participant policy bundle proposal or finality certificate differs from world state"
                .into(),
        );
    }
    candidate
        .install_participant_policy_with_finality_proof(bundle.policy.clone(), bundle.proof.clone())
        .map_err(|e| format!("install governed participant policy failed: {e:?}"))?;
    *world = candidate;
    Ok(true)
}

#[cfg(test)]
#[path = "governed_participant_policy_tests.rs"]
mod tests;
