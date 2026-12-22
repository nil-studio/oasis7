//! Minimal issuer-authorized account lookup. Registration and owner reads
//! keep their own proof domains. Nothing in this endpoint submits an intent.
use super::{PinnedWorld, Service};
use oasis7_agent_api::game::DecimalU64;
pub(super) use oasis7_client_api::world_service::participant_discovery::{
    PARTICIPANT_BINDING_PATH, PARTICIPANT_SLOT_PATH,
};
use oasis7_client_api::world_service::{
    SignedReadRequest,
    participant_discovery::{
        ParticipantBindingRequestV1, ParticipantBindingResponseV1, ParticipantBindingStateV1,
        ParticipantSlotResponseV1, ParticipantSlotStateV1, participant_owner_key_digest,
    },
    private_goal::verify_owner_signature_strict,
    request_digest,
};
use serde_json::Value;

pub(super) fn observe(
    path: &str,
    service: &Service<'_>,
    request: SignedReadRequest<ParticipantBindingRequestV1>,
) -> Result<Value, String> {
    if !matches!(path, PARTICIPANT_BINDING_PATH | PARTICIPANT_SLOT_PATH) {
        return Err("unsupported participant observation".into());
    }
    let q = &request.request;
    q.validate()?;
    if q.expected_world != service.identity || q.trust_config_ref != service.signer.public_key_hex {
        return Err("participant binding trust mismatch".into());
    }
    verify_owner_signature_strict(path, q, &request.subject_public_key, &request.signature_hex)?;
    // One pin for issuer, policy, branch, durable binding and current owner.
    // The key is authoritative only if it matches this pin's current issuer.
    let pinned = service.pin(None)?;
    let owner = resolve(&pinned, &request)?;
    let tick = DecimalU64(pinned.world.state().time);
    let view = if path == PARTICIPANT_SLOT_PATH {
        let state = match owner {
            Some(owner) => ParticipantSlotStateV1::Bound {
                agent_id: owner.agent_id,
                owner_key_digest: owner.owner_key_digest,
                owner_generation: owner.owner_generation,
                control_generation: DecimalU64(0),
            },
            None => {
                require_open_slot(&pinned, q)?;
                ParticipantSlotStateV1::Vacant
            }
        };
        serde_json::to_value(ParticipantSlotResponseV1::from_pin(&request, tick, state)?)
    } else {
        let state = match owner {
            Some(owner) => ParticipantBindingStateV1::Bound {
                agent_id: owner.agent_id,
                owner_key_digest: owner.owner_key_digest,
                owner_generation: owner.owner_generation,
                control_generation: DecimalU64(0),
            },
            None => ParticipantBindingStateV1::Unknown,
        };
        serde_json::to_value(ParticipantBindingResponseV1::from_pin(
            &request, tick, state,
        )?)
    }
    .map_err(|e| e.to_string())?;
    service.signed(path, &request, view)
}

// Only after resolve checked the complete registry and found no committed
// row. A vacant pin says nothing about submissions en route to this world.
fn require_open_slot(pinned: &PinnedWorld, q: &ParticipantBindingRequestV1) -> Result<(), String> {
    let world = &pinned.world;
    let registry = &world.capability_revocation_state().participants;
    let policy = registry
        .policy
        .as_ref()
        .ok_or("participant policy unavailable")?;
    let binding = world
        .current_cognition_runtime_binding()
        .map_err(|_| "participant runtime unavailable")?;
    if !policy.enabled
        || registry.bindings.len() as u64 >= policy.max_participants
        || binding.world_id != q.expected_world.world_id
        || binding.branch_id != q.branch_id
        || binding.reorg_epoch != q.reorg_epoch.0
        || world.chain_resource_manifest().genesis_ref.as_ref()
            != Some(&q.expected_world.genesis_digest)
    {
        return Err("participant registration unavailable".into());
    }
    Ok(())
}

struct CurrentBinding {
    agent_id: String,
    owner_key_digest: String,
    owner_generation: DecimalU64,
}

fn resolve(
    pinned: &PinnedWorld,
    request: &SignedReadRequest<ParticipantBindingRequestV1>,
) -> Result<Option<CurrentBinding>, String> {
    let q = &request.request;
    let world = &pinned.world;
    let rev = world.capability_revocation_state();
    let registry = &rev.participants;
    let policy = registry
        .policy
        .as_ref()
        .ok_or("participant binding policy unavailable")?;
    let tick = world.state().time;
    let binding = &pinned.commit.binding;
    // 'enabled' controls new registration only. Returning players can still
    // discover a committed participant after registration closes.
    if policy.api_rev != 1
        || !policy.registry_complete
        || request.subject_public_key != policy.issuer_public_key
        || policy.identity_namespace != q.identity_namespace
        || policy.generation != q.policy_generation.0
        || policy.world_id != q.expected_world.world_id
        || policy.genesis_digest != q.expected_world.genesis_digest
        || pinned.commit.world != q.expected_world
        || binding.provider_world_id != q.expected_world.world_id
        || binding.branch_id != q.branch_id
        || binding.reorg_generation != q.reorg_epoch.0
        || !(q.valid_from_tick.0..=q.valid_until_tick.0).contains(&tick)
        || q.valid_until_tick
            .0
            .checked_sub(q.valid_from_tick.0)
            .is_none_or(|n| n > policy.max_grant_ticks)
    {
        return Err("participant binding policy, issuer or history mismatch".into());
    }
    // #10349: replace this guard with a verified control generation when the
    // runtime accepts populated control checkpoints and enforces all fences.
    if !rev.participant_controls.is_empty() {
        return Err("participant control read not enabled".into());
    }
    // Same stable scope as participant::account_key, excluding the issuer
    // instance epoch. Never fabricate an owner registration just to read it.
    let key = request_digest(
        "participant-account-world",
        &(
            &q.identity_namespace.service_id,
            &q.identity_namespace.environment_id,
            &q.account_id,
            &q.expected_world.world_id,
            &q.expected_world.genesis_digest,
        ),
    )?;
    let Some(receipt) = registry.bindings.get(&key) else {
        // An accepted submit can still be volatile or queued on a different
        // provider. A missing row is never evidence that a new Owner is safe.
        return Ok(None);
    };
    if receipt.api_rev != 1
        || receipt.account_id != q.account_id
        || !receipt
            .identity_namespace
            .same_authority(&q.identity_namespace)
        || receipt.identity_namespace.instance_epoch.0 > q.identity_namespace.instance_epoch.0
        || receipt.world_id != q.expected_world.world_id
        || receipt.genesis_digest != q.expected_world.genesis_digest
        || receipt.registered_tick.0 > tick
    {
        return Err("participant binding receipt mismatch".into());
    }
    // The canonical owner resolver checks the current Agent identity, claim
    // sources and the receipt's historical issuer namespace on the same world.
    let owner = world
        .current_agent_owner(&receipt.agent_id)
        .ok_or("participant binding owner unavailable")?;
    if owner.player_id != receipt.owner_binding
        || owner.generation != receipt.owner_generation.0
        || owner.public_key.as_ref() != Some(&receipt.owner_public_key)
    {
        return Err("participant binding current owner mismatch".into());
    }
    Ok(Some(CurrentBinding {
        agent_id: receipt.agent_id.clone(),
        owner_key_digest: participant_owner_key_digest(&receipt.owner_public_key)?,
        owner_generation: receipt.owner_generation,
    }))
}
