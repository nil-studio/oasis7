//! Participant operations in the ordinary profile-v2 formal successor.
//! The relay knows the world, not the next qualified head. Freeze selects
//! the parent and execution height. Never take either from an HTTP request.
use super::{ControlPublisher, World, frozen::service_frame};
use crate::{
    CapabilityAuthorizationEvent, RuntimeCommittedTickContext, WorldEvent, WorldEventBody,
    blake3_hex,
};
use oasis7_client_api::{
    consensus_action_wire::{ConsensusActionPayloadBody, RuntimePayloadProjectionV1},
    world_service::{SubmitIntentRequest, WorldIdentity},
};
use oasis7_formal_protocol::controlled_authority::{
    formal::{
        FormalFrozenCertificateV1, FormalHeadRefV1, VerifiedAuthorityV1, VerifiedFormalCommitV1,
        verify_formal_reservation,
    },
    replicated_protocol::ArtifactRole,
};
use oasis7_world_state::service_admission::participant_control::{
    proof::{ControlProofV1, ProductionProofV1},
    transaction::check_proof_size,
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "payload",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum Command {
    RetainedParticipantControlV1(Box<ControlProofV1>),
    RetainedParticipantProductionV1(Box<ProductionProofV1>),
}

pub fn encode_control(
    identity: &WorldIdentity,
    proof: &ControlProofV1,
) -> Result<(u64, Vec<u8>), String> {
    check_proof_size(proof)?;
    service_frame(
        identity,
        &proof.signer.request,
        proof,
        Command::RetainedParticipantControlV1(Box::new(proof.clone())),
    )
}

pub fn encode_production(
    identity: &WorldIdentity,
    proof: &ProductionProofV1,
) -> Result<(u64, Vec<u8>), String> {
    let mut scratch = [0u8; 4096];
    serde_cbor::to_writer(&mut scratch[..], proof)
        .map_err(|_| "participant production proof size")?;
    service_frame(
        identity,
        &proof.request.control,
        proof,
        Command::RetainedParticipantProductionV1(Box::new(proof.clone())),
    )
}

fn decode(id: u64, bytes: &[u8]) -> Result<Option<SubmitIntentRequest<Command>>, String> {
    if bytes.len() > 16 * 1024 {
        return Ok(None);
    }
    let Ok(wire) = serde_cbor::from_slice::<RuntimePayloadProjectionV1>(bytes) else {
        return Ok(None);
    };
    let ConsensusActionPayloadBody::RuntimeAction {
        action: crate::Action::WorldServiceIntent { request },
    } = wire.body
    else {
        return Ok(None);
    };
    let Ok(request) = serde_json::from_value::<SubmitIntentRequest<Command>>(request) else {
        return Ok(None);
    };
    let identity = &request.correlation.key.world;
    let (expected, encoded) = match &request.signed_payload {
        Command::RetainedParticipantControlV1(proof) => encode_control(identity, proof)?,
        Command::RetainedParticipantProductionV1(proof) => encode_production(identity, proof)?,
    };
    if id != expected || encoded != bytes {
        return Err("participant frame differs from signed operation or correlation".into());
    }
    Ok(Some(request))
}

/// Routing only. A recognized frame does not grant publication authority.
pub fn recognizes(id: u64, bytes: &[u8]) -> Result<bool, String> {
    decode(id, bytes).map(|request| request.is_some())
}

// Consume the signed manifest bytes themselves, not a caller's list of
// decoded commands. Other Runtime and WorldService actions may be interleaved.
#[derive(Deserialize)]
struct Manifest {
    continuation: Continuation,
}

#[derive(Deserialize)]
struct Continuation {
    context: Context,
}

#[derive(Deserialize)]
struct Context {
    height: u64,
    slot: u64,
    epoch: u64,
    committed_at_unix_ms: i64,
    node_block_hash: String,
    action_root: String,
    node_id: String,
    world_id: String,
    committed_actions: Vec<Action>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Action {
    action_id: u64,
    submitter_player_id: String,
    payload_cbor: Vec<u8>,
    payload_hash: String,
}

pub struct Batch {
    snapshot: String,
    parent: FormalHeadRefV1,
    identity: WorldIdentity,
    journal: String,
    request: String,
    tick: Context,
    commands: Vec<Command>,
}

impl Batch {
    pub fn verify(
        authority: &VerifiedAuthorityV1,
        parent: &VerifiedFormalCommitV1,
        certificate: &FormalFrozenCertificateV1,
        manifest: &[u8],
    ) -> Result<Self, String> {
        let body = &certificate.reservation.body;
        verify_formal_reservation(&certificate.reservation, authority, parent)
            .map_err(|e| e.to_string())?;
        certificate
            .verify(authority.definition(), authority.activation_ref())
            .map_err(|e| e.to_string())?;
        if authority.definition().profile_version != 2
            || parent.record().world != body.world
            || blake3_hex(manifest) != body.runtime_manifest_digest
        {
            return Err("participant Frozen manifest mismatch".into());
        }
        let mut tick = serde_cbor::from_slice::<Manifest>(manifest)
            .map_err(|e| e.to_string())?
            .continuation
            .context;
        if tick.world_id != body.world.world_id
            || blake3_hex(&serde_cbor::to_vec(&tick.committed_actions).map_err(|e| e.to_string())?)
                != body.payload_digest
        {
            return Err("participant Frozen action binding mismatch".into());
        }
        let mut commands = Vec::new();
        let mut previous = 0;
        for action in std::mem::take(&mut tick.committed_actions) {
            if action.action_id <= previous
                || blake3_hex(&action.payload_cbor) != action.payload_hash
                || action.submitter_player_id.trim().is_empty()
            {
                return Err("participant Frozen action order or payload mismatch".into());
            }
            previous = action.action_id;
            if let Some(request) = decode(action.action_id, &action.payload_cbor)? {
                let world = request.correlation.key.world;
                if world.world_id != body.world.world_id
                    || world.genesis_digest != body.world.genesis_digest
                {
                    return Err("participant operation belongs to another world".into());
                }
                commands.push(request.signed_payload);
            }
        }
        if commands.is_empty() {
            return Err("participant input lacks a recognized operation".into());
        }
        Ok(Self {
            snapshot: body.pre_state_root.clone(),
            parent: body.parent.clone(),
            identity: WorldIdentity {
                world_id: body.world.world_id.clone(),
                genesis_digest: body.world.genesis_digest.clone(),
            },
            journal: parent
                .record()
                .artifact_roots
                .get(&ArtifactRole::Journal)
                .ok_or("participant parent Journal missing")?
                .clone(),
            request: body.request_digest.clone(),
            tick,
            commands,
        })
    }

    /// The driver holds a rollback copy. Apply the authenticated subset
    /// first, so no old-generation gameplay can race an accepted handover.
    pub fn begin(
        self,
        world: &mut World,
        tick: &RuntimeCommittedTickContext,
    ) -> Result<Evidence, String> {
        let manifest = world.chain_resource_manifest();
        if world.verified_participant_parent() != Some(&self.parent)
            || self.identity.world_id != manifest.world_id
            || manifest.genesis_ref.as_ref() != Some(&self.identity.genesis_digest)
            || self.tick.height != tick.height
            || self.tick.slot != tick.slot
            || self.tick.epoch != tick.epoch
            || self.tick.committed_at_unix_ms != tick.committed_at_unix_ms
            || self.tick.node_block_hash != tick.node_block_hash
            || self.tick.action_root != tick.action_root
            || self.tick.node_id != tick.authority_node_id
            || self.snapshot
                != blake3_hex(
                    &oasis7_world_state::codec::snapshot_cbor(&world.snapshot())
                        .map_err(|e| e.to_string())?,
                )
            || self.journal
                != blake3_hex(
                    &oasis7_world_state::codec::journal_cbor(world.journal())
                        .map_err(|e| e.to_string())?,
                )
        {
            return Err("participant Frozen execution parent or tick mismatch".into());
        }
        world
            .begin_formal_execution_tick(tick)
            .map_err(|e| format!("{e:?}"))?;
        let start = world.journal().events.len();
        for command in self.commands {
            apply(world, command)?;
        }
        let events = world
            .journal()
            .events
            .get(start..)
            .ok_or("participant journal was evicted")?;
        Ok(Evidence {
            request: self.request,
            rows: rows_digest(world)?,
            events: events.to_vec(),
        })
    }
}

fn apply(world: &mut World, command: Command) -> Result<(), String> {
    // Authentication, expiry, stale generations and spent quotes are
    // deterministic per-command refusals. A failed installation after a
    // valid proposal aborts the whole private attempt.
    match command {
        Command::RetainedParticipantControlV1(proof) => {
            let key = &proof.signer.request.account_key;
            if super::project_one(world, key, &proof).is_ok() {
                ControlPublisher { world }
                    .commit(key, &proof)
                    .map_err(|e| format!("{e:?}"))?;
            }
        }
        Command::RetainedParticipantProductionV1(proof) => {
            // Unreadable retained task data is an execution failure. It
            // must never look like a rejected or expired device proof.
            crate::service_admission::game_task::validate_history(world)?;
            if super::super::production::project(world, &proof).is_ok() {
                ControlPublisher { world }
                    .commit_production(&proof)
                    .map_err(|e| format!("{e:?}"))?;
            }
        }
    }
    Ok(())
}

fn rows_digest(world: &World) -> Result<String, String> {
    Ok(blake3_hex(
        &serde_cbor::to_vec(&world.capability_revocation_state().participant_controls)
            .map_err(|e| e.to_string())?,
    ))
}

/// Private execution evidence, never a durable participant receipt.
pub struct Evidence {
    request: String,
    rows: String,
    events: Vec<WorldEvent>,
}

fn is_control(event: &WorldEvent) -> bool {
    matches!(
        &event.body,
        WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::ParticipantControlCommittedV1 { .. }
        )
    )
}

/// Compare the unpruned execution stream with the exact committed prefix,
/// including the adjacent recipe start for each successful debit.
pub fn check_output(
    before: &World,
    after: &World,
    full: &crate::Journal,
    request: &str,
    evidence: Option<&Evidence>,
) -> Result<(), String> {
    let mut suffix = full
        .events
        .strip_prefix(before.journal().events.as_slice())
        .ok_or("participant execution lost predecessor events")?;
    if let Some(actual) = evidence {
        if actual.request != request || rows_digest(after)? != actual.rows {
            return Err("participant execution result mismatch".into());
        }
        suffix = suffix
            .strip_prefix(actual.events.as_slice())
            .ok_or("participant execution changed the authorized journal prefix")?;
    } else if before.capability_revocation_state().participant_controls
        != after.capability_revocation_state().participant_controls
    {
        return Err("participant rows changed without a Frozen command".into());
    }
    if suffix.iter().any(is_control) {
        return Err("unexpected participant event in ordinary execution".into());
    }
    Ok(())
}
