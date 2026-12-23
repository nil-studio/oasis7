//! Unsigned projections over a single World cut. Ordinary and formal
//! transports keep separate signature domains and read authorization.
use crate::formal_read_service::{FormalReadPublication, committed_reference};
use crate::projection::WorldServiceProjection;
use oasis7_agent_api::game::DecimalU64;
use oasis7_client_api::world_service::{
    CommitRef, ReadWorldViewResponse, SignedReadRequest,
    participant_discovery::{
        FormalParticipantObservationV1 as Observation, FormalParticipantQueryV1 as Query,
        FormalParticipantRequestV1, HandoverOfferV1, ParticipantBindingRequestV1,
        ParticipantBindingResponseV1, ParticipantBindingStateV1, ParticipantControlReadV1,
        ParticipantSlotResponseV1, ParticipantSlotStateV1, ProductionDeviceV1,
        participant_owner_key_digest,
    },
    request_digest,
};
use oasis7_runtime::World;
use oasis7_world_state::service_admission::{
    participant_control::{ApprovalV1, binding_digest},
    participant_policy::policy_digest,
};
use serde_json::json;

/// The caller first authenticates the formal request (including the service
/// key and purpose) and produces or verifies the public view. Its inclusion
/// proof alone cannot establish a private account record or absence. Derive
/// those facts only from the corresponding independently qualified World.
pub fn observation(
    publication: &FormalReadPublication,
    view: &ReadWorldViewResponse<WorldServiceProjection>,
    request: &FormalParticipantRequestV1,
) -> Result<Observation, String> {
    let world = publication.world();
    let commit = &view.version.commit;
    let expected =
        committed_reference(publication.anchor(), &view.view).map_err(|e| e.to_string())?;
    let binding = world
        .current_cognition_runtime_binding()
        .map_err(|_| "participant runtime unavailable")?;
    if *commit != expected
        || commit.world != request.read.request.world
        || view.logical_tick != world.state().time
        || commit.binding.provider_world_id != binding.world_id
        || commit.binding.branch_id != binding.branch_id
        || commit.binding.reorg_generation != binding.reorg_epoch
    {
        return Err("formal participant publication mismatch".into());
    }
    let state = world.capability_revocation_state();
    let registry = &state.participants;
    let policy = registry
        .policy
        .as_ref()
        .ok_or("participant policy unavailable")?;
    if !registry.devlocal_policy_history.is_empty()
        || registry.policy_history.last().map(|proof| &proof.policy) != Some(policy)
        || state.participant_controls.len() > registry.bindings.len()
        || policy.api_rev != 1
        || policy.generation != registry.policy_history.len() as u64
        || !(1..=256).contains(&policy.max_grant_ticks)
        || policy.max_participants == 0
        || registry.bindings.len() as u64 > policy.max_participants
        || policy.identity_namespace.instance_epoch.0 == 0
        || policy.identity_namespace.service_id.trim().is_empty()
        || policy.identity_namespace.environment_id.trim().is_empty()
        || !policy.registry_complete
        || policy.world_id != commit.world.world_id
        || policy.genesis_digest != commit.world.genesis_digest
        || policy.issuer_public_key != request.read.subject_public_key
    {
        return Err("formal participant issuer or governance unavailable".into());
    }
    match &request.query {
        Query::Policy(_) => {
            // A governed closed policy still supports same-owner recovery.
            let mut value = world.participant_policy_view();
            value["branch_id"] = json!(binding.branch_id);
            value["reorg_epoch"] = json!(binding.reorg_epoch.to_string());
            Ok(Observation::Policy(value))
        }
        Query::Binding(signed) => {
            project_binding(world, commit, signed, true).map(Observation::Binding)
        }
        Query::Slot(signed) => project_slot(world, commit, signed).map(Observation::Slot),
    }
}

// Shared unsigned projections. Each transport first authenticates its own
// request domain and supplies a World and commit from one qualified cut.
pub fn binding_projection(
    world: &World,
    commit: &CommitRef,
    request: &SignedReadRequest<ParticipantBindingRequestV1>,
) -> Result<ParticipantBindingResponseV1, String> {
    require_ordinary(world)?;
    project_binding(world, commit, request, false)
}

// Ordinary observations lack the independent formal verifier. Do not
// expand that surface when enabling qualified reads of control history.
fn require_ordinary(world: &World) -> Result<(), String> {
    if !world
        .capability_revocation_state()
        .participant_controls
        .is_empty()
    {
        return Err("participant control read not enabled".into());
    }
    Ok(())
}

fn project_binding(
    world: &World,
    commit: &CommitRef,
    request: &SignedReadRequest<ParticipantBindingRequestV1>,
    qualified: bool,
) -> Result<ParticipantBindingResponseV1, String> {
    let (state, control) = match resolve(world, commit, request, qualified)? {
        Some(owner) => (
            ParticipantBindingStateV1::Bound {
                agent_id: owner.agent_id,
                owner_key_digest: owner.owner_key_digest,
                owner_generation: owner.owner_generation,
                control_generation: owner
                    .control
                    .as_ref()
                    .map_or(DecimalU64(0), |c| c.generation),
            },
            owner.control,
        ),
        None => (ParticipantBindingStateV1::Unknown, None),
    };
    ParticipantBindingResponseV1::from_pin_with_control(
        request,
        DecimalU64(world.state().time),
        state,
        control,
    )
}

pub fn slot_projection(
    world: &World,
    commit: &CommitRef,
    request: &SignedReadRequest<ParticipantBindingRequestV1>,
) -> Result<ParticipantSlotResponseV1, String> {
    require_ordinary(world)?;
    project_slot(world, commit, request)
}

fn project_slot(
    world: &World,
    commit: &CommitRef,
    request: &SignedReadRequest<ParticipantBindingRequestV1>,
) -> Result<ParticipantSlotResponseV1, String> {
    let state = match resolve(world, commit, request, false)? {
        // Slot recovery checks only the original Owner. A transferred (even
        // since revoked) account must never re-enter that issuance path.
        Some(owner) if owner.control.is_some() => {
            return Err("participant requires control recovery".into());
        }
        Some(owner) => ParticipantSlotStateV1::Bound {
            agent_id: owner.agent_id,
            owner_key_digest: owner.owner_key_digest,
            owner_generation: owner.owner_generation,
            control_generation: DecimalU64(0),
        },
        None => {
            require_open_slot(world, &request.request)?;
            ParticipantSlotStateV1::Vacant
        }
    };
    ParticipantSlotResponseV1::from_pin(request, DecimalU64(world.state().time), state)
}

// Only after resolve checked the complete registry and found no committed
// row. A vacant pin says nothing about submissions en route to this world.
fn require_open_slot(world: &World, q: &ParticipantBindingRequestV1) -> Result<(), String> {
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
    control: Option<ParticipantControlReadV1>,
}

fn resolve(
    world: &World,
    commit: &CommitRef,
    request: &SignedReadRequest<ParticipantBindingRequestV1>,
    qualified: bool,
) -> Result<Option<CurrentBinding>, String> {
    let q = &request.request;
    let rev = world.capability_revocation_state();
    let registry = &rev.participants;
    let policy = registry
        .policy
        .as_ref()
        .ok_or("participant binding policy unavailable")?;
    let tick = world.state().time;
    let binding = &commit.binding;
    // 'enabled' controls new registration only. Returning players can still
    // discover a committed participant after registration closes.
    if policy.api_rev != 1
        || !policy.registry_complete
        || request.subject_public_key != policy.issuer_public_key
        || policy.identity_namespace != q.identity_namespace
        || policy.generation != q.policy_generation.0
        || policy.world_id != q.expected_world.world_id
        || policy.genesis_digest != q.expected_world.genesis_digest
        || commit.world != q.expected_world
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
    let control = rev.participant_controls.get(&key);
    let Some(receipt) = registry.bindings.get(&key) else {
        if control.is_some() {
            return Err("participant control has no binding".into());
        }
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
        .current_registered_participant_owner(&key)
        .ok_or("participant binding owner unavailable")?;
    if owner.player_id != receipt.owner_binding
        || owner.generation != receipt.owner_generation.0
        || owner.public_key.as_ref() != Some(&receipt.owner_public_key)
    {
        return Err("participant binding current owner mismatch".into());
    }
    // The issuer sees only this binding at the selected cut. Recompute on
    // both nodes. No old device, signature, private proof or history leaves
    // the World. A successor without remaining scope stays fenced.
    if let Some(row) = control {
        row.validate_binding(receipt, policy, tick)?;
    }
    let generation = control.map_or(0, |row| row.generation());
    let control = if qualified || generation != 0 {
        Some(ParticipantControlReadV1 {
            account_key: key,
            binding_digest: binding_digest(receipt)?,
            policy_digest: policy_digest(policy)?,
            generation: DecimalU64(generation),
            offer: control
                .and_then(|row| row.handover_offer(tick))
                .map(|offer| {
                    let (device_fingerprint, handover_id) = match &offer.grant.approval {
                        ApprovalV1::AuthenticatedDevice => (None, None),
                        ApprovalV1::Single {
                            device,
                            handover_id,
                        } => (Some(hex::encode(device)), Some(handover_id.clone())),
                    };
                    HandoverOfferV1 {
                        grant_id: offer.grant_id.to_owned(),
                        task_id: offer.grant.task_id.clone(),
                        remaining_batches: DecimalU64(offer.remaining_batches),
                        valid_until_tick: DecimalU64(offer.grant.valid_until),
                        device_fingerprint,
                        handover_id,
                    }
                }),
            current: control
                .and_then(|row| row.current_production(tick))
                .map(|scope| ProductionDeviceV1 {
                    device_fingerprint: hex::encode(scope.device),
                    grant_id: scope.grant_id.to_owned(),
                    task_id: scope.task_id.to_owned(),
                    remaining_batches: DecimalU64(scope.remaining_batches),
                    valid_until_tick: DecimalU64(scope.valid_until),
                }),
        })
    } else {
        None
    };
    Ok(Some(CurrentBinding {
        control,
        agent_id: receipt.agent_id.clone(),
        owner_key_digest: participant_owner_key_digest(&receipt.owner_public_key)?,
        owner_generation: receipt.owner_generation,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_client_api::world_service::{
        private_goal::verify_owner_signature_strict, sign_read_request,
    };
    use oasis7_world_state::service_admission::participant_control::proof::{
        ControlIntentV1, DEVICE_ACCEPT, FRESH_ADMISSION, OWNER_GRANT, OWNER_REVOKE,
        device_fingerprint,
    };

    #[test]
    fn browser_control_proposals_use_the_runtime_image_and_not_the_admission_domain() {
        let owner = "03".repeat(32);
        let device_key = "04".repeat(32);
        let public = sign_read_request("test", (), &device_key)
            .unwrap()
            .subject_public_key;
        let raw: [u8; 32] = hex::decode(public).unwrap().try_into().unwrap();
        let fingerprint = blake3::derive_key("oasis7.participant.control.device.v1", &raw);
        assert_eq!(device_fingerprint(&raw), fingerprint);
        let single = json!({"single":{"device":fingerprint,"handover_id":"takeover"}});
        let grant = |approval| {
            json!({"grant":{"approval":approval,"task_id":"smelt",
          "max_batches":2,"valid_from":24,"valid_until":90}})
        };
        for (domain, signer, change) in [
            (OWNER_GRANT, &owner, grant(single)),
            (OWNER_GRANT, &owner, grant(json!("authenticated_device"))),
            (
                OWNER_REVOKE,
                &owner,
                json!({"revoke":{"grant_id":"permit"}}),
            ),
            (
                DEVICE_ACCEPT,
                &device_key,
                json!({"handover":{"grant_id":"permit","device":fingerprint}}),
            ),
        ] {
            // Browser protocol signing accepts a JSON value. Runtime verifies
            // the typed control intent; both must encode identical bytes.
            let intent = json!({"account_key":"account","binding_digest":"binding","policy_digest":"policy",
                "branch_id":"main","reorg_epoch":1,"operation_id": if domain == DEVICE_ACCEPT {"takeover"} else {"next"},
                "expected_generation":2,"valid_from_tick":24,"valid_until_tick":30,"change":change});
            let signed = sign_read_request(domain, intent, signer).unwrap();
            let typed: ControlIntentV1 = serde_json::from_value(signed.request).unwrap();
            let verify = |purpose| {
                verify_owner_signature_strict(
                    purpose,
                    &typed,
                    &signed.subject_public_key,
                    &signed.signature_hex,
                )
            };
            verify(domain).unwrap();
            verify(FRESH_ADMISSION)
                .expect_err("device and Owner signatures cannot establish fresh admission");
        }
    }
}
