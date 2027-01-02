//! Deterministic participant admission. No session or external service is authority here.
use super::SignedReadRequest;
use crate::World;
use oasis7_agent_api::game::*;
use oasis7_client_api::world_service::private_goal::verify_owner_signature_strict;
pub use oasis7_world_state::service_admission::participant::*;
pub fn validate_admission(
    world: &World,
    owner: &SignedReadRequest<GameParticipantRegisterV1>,
    admission: &SignedReadRequest<GameParticipantAdmissionV1>,
    current_branch: &str,
    current_reorg: u64,
) -> Result<(), String> {
    validate_admission_with_registry(
        world,
        world.capability_revocation_state(),
        owner,
        admission,
        current_branch,
        current_reorg,
    )
}

/// Historical lookup and replay check: authenticates a previously issued
/// registration original against current or historical authorized policies and
/// verifies current canonical owner authority when the account is bound.
pub fn validate_receipt_owner(
    world: &World,
    owner: &SignedReadRequest<GameParticipantRegisterV1>,
    admission: &SignedReadRequest<GameParticipantAdmissionV1>,
    current_branch: &str,
    current_reorg: u64,
) -> Result<(), String> {
    validate_receipt_owner_with_registry(
        world,
        world.capability_revocation_state(),
        owner,
        admission,
        current_branch,
        current_reorg,
    )
}

fn authorized_policy_matches(
    rev: &crate::capability_authorization::CapabilityRevocationState,
    mut predicate: impl FnMut(&ParticipantEntryPolicyV1) -> bool,
) -> bool {
    let registry = &rev.participants;
    registry.policy.iter().any(&mut predicate)
        || registry
            .policy_history
            .iter()
            .map(|entry| &entry.policy)
            .any(&mut predicate)
        || registry
            .devlocal_policy_history
            .iter()
            .map(|entry| &entry.request.policy)
            .any(&mut predicate)
}

pub(crate) fn validate_receipt_owner_with_registry(
    world: &World,
    registry: &crate::capability_authorization::CapabilityRevocationState,
    owner: &SignedReadRequest<GameParticipantRegisterV1>,
    admission: &SignedReadRequest<GameParticipantAdmissionV1>,
    current_branch: &str,
    current_reorg: u64,
) -> Result<(), String> {
    let r = &owner.request;
    r.validate()?;
    if owner.subject_public_key != r.owner_public_key {
        return Err("participant owner signer mismatch".into());
    }
    verify_owner_signature_strict(
        GAME_PARTICIPANT_REGISTER_DOMAIN,
        r,
        &owner.subject_public_key,
        &owner.signature_hex,
    )?;
    verify_owner_signature_strict(
        GAME_PARTICIPANT_ADMISSION_DOMAIN,
        &admission.request,
        &admission.subject_public_key,
        &admission.signature_hex,
    )?;
    let policy = registry
        .participants
        .policy
        .as_ref()
        .ok_or("participant policy unavailable")?;
    let a = &admission.request;
    let binding = world
        .current_cognition_runtime_binding()
        .map_err(|e| format!("{e:?}"))?;
    if !namespace_was_authorized_in_state(registry, &r.identity_namespace) {
        return Err("participant request namespace epoch unavailable".into());
    }
    let business = business_digest(r)?;
    let policy_matched = authorized_policy_matches(registry, |candidate| {
        candidate.registry_complete
            && candidate.api_rev == 1
            && candidate
                .identity_namespace
                .same_authority(&r.identity_namespace)
            && candidate.world_id == r.world_id
            && candidate.genesis_digest == r.genesis_digest
            && admission.subject_public_key == candidate.issuer_public_key
            && a.policy_generation.0 == candidate.generation
            && a.identity_namespace == candidate.identity_namespace
            && a.valid_until_tick
                .0
                .checked_sub(a.valid_from_tick.0)
                .is_some_and(|n| n <= candidate.max_grant_ticks)
    });
    if !policy.registry_complete
        || policy.api_rev != 1
        || !policy
            .identity_namespace
            .same_authority(&r.identity_namespace)
        || policy.world_id != r.world_id
        || policy.genesis_digest != r.genesis_digest
        || a.api_rev != 1
        || !policy_matched
        || a.account_id != r.account_id
        || a.world_id != r.world_id
        || a.genesis_digest != r.genesis_digest
        || a.owner_public_key != r.owner_public_key
        || a.business_digest != business
        || a.branch_id != current_branch
        || a.reorg_epoch.0 != current_reorg
        || binding.world_id != r.world_id
        || binding.branch_id != current_branch
        || binding.reorg_epoch != current_reorg
        || world.chain_resource_manifest().genesis_ref.as_ref() != Some(&r.genesis_digest)
    {
        return Err("participant admission policy, identity, history or tick mismatch".into());
    }
    if let Some(old) = registry.participants.bindings.get(&account_key(r)?) {
        let identity = world
            .current_agent_identity_with_revocation_state(registry, &old.agent_id)
            .ok_or("participant identity unavailable")?;
        let current_owner = world
            .current_participant_owner(registry, old)
            .ok_or("participant canonical owner unavailable")?;
        if old.owner_public_key != r.owner_public_key
            || identity.owner_binding != old.owner_binding
            || identity.generation != old.owner_generation.0
            || current_owner.public_key.as_ref() != Some(&r.owner_public_key)
            || current_owner.player_id != old.owner_binding
            || current_owner.generation != old.owner_generation.0
        {
            return Err("participant current owner mismatch".into());
        }
    }
    Ok(())
}

/// The same admission checks against the registry already proposed by the
/// original event batch. All other immutable inputs remain the real World.
pub(crate) fn validate_admission_with_registry(
    world: &World,
    registry: &crate::capability_authorization::CapabilityRevocationState,
    owner: &SignedReadRequest<GameParticipantRegisterV1>,
    admission: &SignedReadRequest<GameParticipantAdmissionV1>,
    current_branch: &str,
    current_reorg: u64,
) -> Result<(), String> {
    validate_receipt_owner_with_registry(
        world,
        registry,
        owner,
        admission,
        current_branch,
        current_reorg,
    )?;
    let policy = registry
        .participants
        .policy
        .as_ref()
        .ok_or("participant policy unavailable")?;
    let a = &admission.request;
    let tick = world.state().time;
    if admission.subject_public_key != policy.issuer_public_key
        || a.policy_generation.0 != policy.generation
        || a.identity_namespace != policy.identity_namespace
        || a.valid_from_tick.0 > tick
        || a.valid_until_tick.0 < tick
        || a.valid_until_tick
            .0
            .checked_sub(a.valid_from_tick.0)
            .is_none_or(|n| n > policy.max_grant_ticks)
    {
        return Err("participant admission policy, identity, history or tick mismatch".into());
    }
    Ok(())
}
/// Revalidate durable binding evidence, even when the admission window is historical.
pub fn validate_registry(world: &World) -> Result<(), String> {
    let registry = &world.capability_revocation_state().participants;
    if registry.policy.is_none()
        && (!registry.bindings.is_empty() || !registry.operations.is_empty())
    {
        return Err("participant registry missing policy".into());
    }
    if let Some(policy) = &registry.policy {
        if policy.api_rev != 1
            || policy.generation == 0
            || !policy.registry_complete
            || policy.max_grant_ticks == 0
            || policy.max_grant_ticks > 256
            || policy.max_participants == 0
            || policy.world_id != world.chain_resource_manifest().world_id
            || world.chain_resource_manifest().genesis_ref.as_ref() != Some(&policy.genesis_digest)
            || policy.identity_namespace.instance_epoch.0 == 0
            || policy.identity_namespace.service_id.trim().is_empty()
            || policy.identity_namespace.environment_id.trim().is_empty()
            || registry.bindings.len() as u64 > policy.max_participants
        {
            return Err("participant checkpoint policy invalid".into());
        }
        let bytes: [u8; 32] = hex::decode(&policy.issuer_public_key)
            .map_err(|e| e.to_string())?
            .try_into()
            .map_err(|_| "participant checkpoint issuer key invalid")?;
        if ed25519_dalek::VerifyingKey::from_bytes(&bytes)
            .map_err(|e| e.to_string())?
            .is_weak()
        {
            return Err("participant checkpoint issuer key weak".into());
        }
    }
    let mut agents = std::collections::BTreeSet::new();
    for (key, receipt) in &registry.bindings {
        let r = GameParticipantRegisterV1 {
            api_rev: 1,
            client_operation_id: receipt.client_operation_id.clone(),
            identity_namespace: receipt.identity_namespace.clone(),
            account_id: receipt.account_id.clone(),
            world_id: receipt.world_id.clone(),
            genesis_digest: receipt.genesis_digest.clone(),
            owner_public_key: receipt.owner_public_key.clone(),
            owner_key_version: DecimalU64(1),
        };
        r.validate()?;
        let policy = registry
            .policy
            .as_ref()
            .ok_or("participant policy missing")?;
        let expected_agent = format!("participant:{}", key.strip_prefix("blake3:").unwrap_or(key));
        if !agents.insert(&receipt.agent_id)
            || receipt.api_rev != 1
            || (receipt.imported != registry.migrated_bindings.contains_key(key))
            || (!receipt.imported
                && (receipt.agent_id != expected_agent
                    || receipt.owner_binding != *key
                    || receipt.owner_generation.0 != 1))
            || receipt.registered_tick.0 > world.state().time
            || !policy
                .identity_namespace
                .same_authority(&receipt.identity_namespace)
            || !namespace_was_authorized(world, &receipt.identity_namespace)
            || receipt.world_id != policy.world_id
            || receipt.genesis_digest != policy.genesis_digest
            || account_key(&r)? != *key
            || business_digest(&r)? != receipt.business_digest
            || !world.state().agents.contains_key(&receipt.agent_id)
            || world.current_agent_identity(&receipt.agent_id).is_none()
            || registry
                .operations
                .get(&operation_key(&r)?)
                .map(|op| &op.receipt)
                != Some(receipt)
        {
            return Err("participant registry evidence invalid".into());
        }
    }
    for (key, op) in &registry.operations {
        op.request.validate()?;
        if operation_key(&op.request)? != *key
            || registry.bindings.get(&account_key(&op.request)?) != Some(&op.receipt)
            || op.request.owner_public_key != op.receipt.owner_public_key
        {
            return Err("participant operation without matching binding".into());
        }
    }
    // The unique Agent check above permits direct lookup by the already
    // authenticated account key, including for imported participants.
    // A valid receipt history alone is never authority.
    // Never treat a deserialized local map as a qualified controller.
    let controls = &world.capability_revocation_state().participant_controls;
    if !controls.is_empty() {
        let policy = registry
            .policy
            .as_ref()
            .ok_or("participant control policy missing")?;
        for (key, row) in controls {
            let binding = registry
                .bindings
                .get(key)
                .ok_or("participant control without registration")?;
            row.validate_binding(binding, policy, world.state().time)?;
            let identity = world
                .current_agent_identity(&binding.agent_id)
                .ok_or("participant control identity missing")?;
            if identity.owner_binding != binding.owner_binding
                || identity.generation != binding.owner_generation.0
            {
                return Err("participant control identity mismatch".into());
            }
            let owner = world
                .current_participant_owner(world.capability_revocation_state(), binding)
                .ok_or("participant control owner missing")?;
            if owner.player_id != binding.owner_binding
                || owner.generation != binding.owner_generation.0
                || owner.public_key.as_ref() != Some(&binding.owner_public_key)
            {
                return Err("participant control owner mismatch".into());
            }
        }
        if world.verified_participant_parent().is_none() {
            return Err("participant control enforcement not enabled".into());
        }
    }
    Ok(())
}

pub fn namespace_was_authorized(world: &World, namespace: &GameIdentityNamespaceV1) -> bool {
    namespace_was_authorized_in_state(world.capability_revocation_state(), namespace)
}
pub(crate) fn namespace_was_authorized_in_state(
    rev: &crate::capability_authorization::CapabilityRevocationState,
    namespace: &GameIdentityNamespaceV1,
) -> bool {
    match namespace_was_authorized_with(rev, namespace, |left, right| {
        Ok::<_, std::convert::Infallible>(left == right)
    }) {
        Ok(result) => result,
        Err(never) => match never {},
    }
}

pub(crate) fn namespace_was_authorized_with<E>(
    rev: &crate::capability_authorization::CapabilityRevocationState,
    namespace: &GameIdentityNamespaceV1,
    mut equal: impl FnMut(&GameIdentityNamespaceV1, &GameIdentityNamespaceV1) -> Result<bool, E>,
) -> Result<bool, E> {
    let registry = &rev.participants;
    if let Some(policy) = &registry.policy
        && equal(&policy.identity_namespace, namespace)?
    {
        return Ok(true);
    }
    for policy in &registry.policy_history {
        if equal(&policy.policy.identity_namespace, namespace)? {
            return Ok(true);
        }
    }
    for policy in &registry.devlocal_policy_history {
        if equal(&policy.request.policy.identity_namespace, namespace)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// New effects additionally require enabled registration; receipt reads do not.
pub fn validate_registration(
    world: &World,
    owner: &SignedReadRequest<GameParticipantRegisterV1>,
    admission: &SignedReadRequest<GameParticipantAdmissionV1>,
    current_branch: &str,
    current_reorg: u64,
) -> Result<(), String> {
    validate_admission(world, owner, admission, current_branch, current_reorg)?;
    let registry = &world.capability_revocation_state().participants;
    if !registry
        .policy
        .as_ref()
        .ok_or("participant policy unavailable")?
        .enabled
        && !registry
            .bindings
            .contains_key(&account_key(&owner.request)?)
    {
        return Err("participant new registration disabled".into());
    }
    Ok(())
}
