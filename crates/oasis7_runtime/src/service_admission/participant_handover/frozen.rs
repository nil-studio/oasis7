//! Participant control commands use the ordinary World Service node frame.
//! An authenticated Runtime replay must still validate all signatures against
//! the parent World. The relay, key and envelope grant no write authority.
use super::{ControlPublisher, MAX_OPERATIONS, World};
use oasis7_client_api::consensus_action_wire::{
    ConsensusActionPayloadBody, RuntimePayloadProjectionV1,
};
use oasis7_client_api::world_service::{
    RequestCorrelation, RequestKey, SubmitIntentRequest, WORLD_SERVICE_CONTRACT_VERSION,
    WorldIdentity, request_digest,
};
use oasis7_formal_protocol::controlled_authority::formal::{
    FormalHeadRefV1, VerifiedFormalCommitV1,
};
use oasis7_formal_protocol::controlled_authority::{
    formal::{FormalFrozenCertificateV1, VerifiedFormalReadAnchorV1, verify_formal_reservation},
    replicated_protocol::ArtifactRole,
};
use oasis7_world_state::service_admission::participant_control::{
    ControlOutcomeV1,
    proof::{ControlIntentV1, ControlProofV1, ProductionProofV1},
    transaction::check_proof_size,
};
use serde::{Deserialize, Serialize};

const DOMAIN: &str = "participant_control_v1";
const MAX_FRAME_BYTES: usize = 16 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "payload",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum Command {
    ParticipantProductionV1 {
        parent: FormalHeadRefV1,
        proof: ProductionProofV1,
    },
    ParticipantControlV1 {
        parent: FormalHeadRefV1,
        proof: ControlProofV1,
    },
}

/// Use the stable operation key across retries and devices. A re-proposal
/// on another parent changes consensus bytes, never the player's operation.
/// The parent is selected by the writer, not part of the Owner's signature.
pub fn encode(
    parent: &VerifiedFormalCommitV1,
    proof: &ControlProofV1,
) -> Result<(u64, Vec<u8>), String> {
    check_proof_size(proof)?;
    frame(
        parent,
        &proof.signer.request,
        proof,
        Command::ParticipantControlV1 {
            parent: parent.head(),
            proof: proof.clone(),
        },
    )
}

pub fn encode_production(
    parent: &VerifiedFormalCommitV1,
    proof: &ProductionProofV1,
) -> Result<(u64, Vec<u8>), String> {
    let mut scratch = [0_u8; 4096];
    serde_cbor::to_writer(&mut scratch[..], proof)
        .map_err(|_| "participant production proof size")?;
    frame(
        parent,
        &proof.request.control,
        proof,
        Command::ParticipantProductionV1 {
            parent: parent.head(),
            proof: proof.clone(),
        },
    )
}

fn frame<T: Serialize>(
    parent: &VerifiedFormalCommitV1,
    intent: &ControlIntentV1,
    proof: &T,
    command: Command,
) -> Result<(u64, Vec<u8>), String> {
    let identity = &parent.record().world;
    service_frame(
        &WorldIdentity {
            world_id: identity.world_id.clone(),
            genesis_digest: identity.genesis_digest.clone(),
        },
        intent,
        proof,
        command,
    )
}

pub(super) fn service_frame<T: Serialize>(
    identity: &WorldIdentity,
    intent: &ControlIntentV1,
    proof: &T,
    command: impl Serialize,
) -> Result<(u64, Vec<u8>), String> {
    let key = RequestKey {
        world: identity.clone(),
        // One operation space per account across Owner and successor devices.
        verified_subject: intent.account_key.clone(),
        operation_domain: DOMAIN.into(),
        nonce_scope: DOMAIN.into(),
        request_id_or_nonce: intent.operation_id.clone(),
    };
    // Same key-to-Node mapping as formal_live_service::submit.
    let digest = blake3::hash(crate::service_admission::correlation::key_digest(&key)?.as_bytes());
    let id = u64::from_be_bytes(digest.as_bytes()[..8].try_into().expect("hash width")).max(1);
    let request = SubmitIntentRequest {
        contract_version: WORLD_SERVICE_CONTRACT_VERSION,
        correlation: RequestCorrelation {
            key,
            payload_digest: request_digest(DOMAIN, proof)?,
        },
        deadline_unix_ms: None,
        signed_payload: command,
    };
    request.validate().map_err(|e| e.to_string())?;
    let wire = RuntimePayloadProjectionV1::from_runtime_action(crate::Action::WorldServiceIntent {
        request: serde_json::to_value(request).map_err(|e| e.to_string())?,
    });
    let bytes = serde_cbor::to_vec(&wire).map_err(|e| e.to_string())?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err("participant control frame too large".into());
    }
    Ok((id, bytes))
}

/// Strictly match the producer, including correlation, parent, metadata,
/// original proof and exact encoding. Never fall back to a legacy payload.
pub fn decode(
    parent: &VerifiedFormalCommitV1,
    action_id: u64,
    bytes: &[u8],
) -> Result<ControlProofV1, String> {
    match exact(parent, action_id, bytes)? {
        Command::ParticipantControlV1 { proof, .. } => Ok(proof),
        _ => Err("control proof required".into()),
    }
}

fn exact(parent: &VerifiedFormalCommitV1, action_id: u64, bytes: &[u8]) -> Result<Command, String> {
    if bytes.is_empty() || bytes.len() > MAX_FRAME_BYTES {
        return Err("participant frame size".into());
    }
    let wire: RuntimePayloadProjectionV1 =
        serde_cbor::from_slice(bytes).map_err(|_| "invalid participant wire")?;
    let ConsensusActionPayloadBody::RuntimeAction {
        action: crate::Action::WorldServiceIntent { request },
    } = wire.body
    else {
        return Err("expected participant service intent".into());
    };
    let request: SubmitIntentRequest<Command> =
        serde_json::from_value(request).map_err(|_| "invalid participant command")?;
    let (id, expected) = match &request.signed_payload {
        Command::ParticipantControlV1 { proof, .. } => encode(parent, proof)?,
        Command::ParticipantProductionV1 { proof, .. } => encode_production(parent, proof)?,
    };
    if id != action_id || expected != bytes {
        return Err("participant service frame mismatch".into());
    }
    Ok(request.signed_payload)
}

// A minimal projection of the immutable Node input. Host verifies action
// ordering, reserved identities and the complete Node continuation. Runtime
// reconstructs the actual payload digest, never trusting a detached proof.
#[derive(Serialize)]
struct Action<'a> {
    action_id: u64,
    submitter_player_id: &'a str,
    payload_cbor: &'a [u8],
    payload_hash: String,
}

pub type Frame<'a> = (u64, &'a str, &'a [u8]);

fn digest(frames: &[Frame<'_>]) -> Result<String, String> {
    if frames.len() > MAX_OPERATIONS {
        return Err("too many participant frames".into());
    }
    let mut actions = Vec::new();
    let mut previous = 0;
    for &(id, relay, bytes) in frames {
        if bytes.len() > MAX_FRAME_BYTES
            || id <= previous
            || relay.trim() != relay
            || relay.is_empty()
            || relay.len() > 256
        {
            return Err("participant action metadata".into());
        }
        previous = id;
        actions.push(Action {
            action_id: id,
            submitter_player_id: relay,
            payload_cbor: bytes,
            payload_hash: crate::blake3_hex(bytes),
        });
    }
    Ok(crate::blake3_hex(
        &serde_cbor::to_vec(&actions).map_err(|e| e.to_string())?,
    ))
}

/// Signed input and replayed debit from a single frozen production start.
/// Evidence only. This is not a durable result until the Host verifies the
/// publication and the entire chain through its independently pinned head.
pub struct ProductionStart {
    pub proof: ProductionProofV1,
    pub position: crate::service_admission::participant_handover::production::ProductionPosition,
    pub debit: ControlOutcomeV1,
}

pub struct Executed {
    pub world: World,
    pub production: Option<ProductionStart>,
}

fn evaluate(
    world: &World,
    head: &VerifiedFormalCommitV1,
    frames: &[Frame<'_>],
    execute: bool,
) -> Result<Executed, String> {
    if head.record().position > MAX_OPERATIONS as u64
        || (!frames.is_empty() && !world.state().pending_recipe_jobs.is_empty())
        || world.state().retained_history_root.is_some()
    {
        return Err("unsupported participant batch".into());
    }
    let mut copy = world.clone();
    let mut production = None;
    for &(id, _, bytes) in frames {
        match exact(head, id, bytes)? {
            Command::ParticipantControlV1 { proof, .. } => {
                let mut publisher = ControlPublisher { world: &mut copy };
                publisher
                    .commit(&proof.signer.request.account_key, &proof)
                    .map_err(|e| format!("{e:?}"))?
                    .1
                    .ok_or("participant control already committed")?;
            }
            Command::ParticipantProductionV1 { proof, .. } => {
                if frames.len() != 1
                    || head.record().position >= MAX_OPERATIONS as u64
                    || !world.state().pending_recipe_jobs.is_empty()
                {
                    return Err("production requires an isolated start".into());
                }
                let mut publisher = ControlPublisher { world: &mut copy };
                let (debit, publication) = publisher
                    .commit_production(&proof)
                    .map_err(|e| format!("{e:?}"))?;
                let position = publication
                    .ok_or("participant production already committed")?
                    .position;
                let id = position.action_id;
                production = Some(ProductionStart {
                    proof,
                    position,
                    debit,
                });
                super::settlement::check_next(
                    &mut copy,
                    id,
                    head.record().position,
                    true,
                    execute,
                )?;
            }
        }
    }
    if frames.is_empty() {
        let mut jobs = world.state().pending_recipe_jobs.keys();
        let id = *jobs.next().ok_or("no participant production to settle")?;
        if jobs.next().is_some()
            || world
                .capability_revocation_state()
                .participant_controls
                .is_empty()
        {
            return Err("ambiguous production continuation".into());
        }
        super::settlement::check_next(&mut copy, id, head.record().position, false, execute)?;
    }
    if !copy.journal().events.starts_with(&world.journal().events)
        || copy.runtime_backpressure_stats().journal_events_evicted != 0
    {
        return Err("participant execution requires unpruned history".into());
    }
    Ok(Executed {
        world: copy,
        production,
    })
}
/// Reject a bad batch before reserving either endpoint. No proposed state escapes.
pub fn preflight(
    world: &World,
    parent: &VerifiedFormalCommitV1,
    frames: &[Frame<'_>],
) -> Result<String, String> {
    let digest = digest(frames)?;
    evaluate(world, parent, frames, false).map(|_| digest)
}

/// Re-execute on the pinned parent only after both endpoints closed this
/// exact input. A caller cannot supply a result, mutate a World in place, or
/// convert any preview into a commit. Publication still requires qualification.
pub fn execute(
    world: &World,
    anchor: &VerifiedFormalReadAnchorV1,
    certificate: &FormalFrozenCertificateV1,
    frames: &[Frame<'_>],
) -> Result<Executed, String> {
    let authority = anchor.authority();
    let head = anchor.head();
    let record = head.record();
    let body = &certificate.reservation.body;
    verify_formal_reservation(&certificate.reservation, authority, head)
        .map_err(|e| e.to_string())?;
    certificate
        .verify(authority.definition(), authority.activation_ref())
        .map_err(|e| e.to_string())?;
    if authority.definition().profile_version != 1
        || body.schema_version != 1
        || body.handoff.is_some()
        || body.pre_state_root
            != crate::blake3_hex(
                &oasis7_world_state::codec::snapshot_cbor(&world.snapshot())
                    .map_err(|e| e.to_string())?,
            )
        || record.artifact_roots.get(&ArtifactRole::Journal)
            != Some(&crate::blake3_hex(
                &oasis7_world_state::codec::journal_cbor(world.journal())
                    .map_err(|e| e.to_string())?,
            ))
    {
        return Err("participant frozen parent mismatch".into());
    }
    if digest(frames)? != body.payload_digest {
        return Err("participant frozen actions mismatch".into());
    }
    evaluate(world, head, frames, true)
}

/// Locate a control operation only in its own already re-executed block.
/// Production also appends an authorization event, followed by a recipe
/// start. Neither it nor an empty settlement frame is a control batch.
/// The caller verifies the entire succession and terminal before disclosure.
pub fn control_receipt(
    before: &World,
    head: &VerifiedFormalCommitV1,
    frames: &[Frame<'_>],
    after: &World,
    after_state_root: &str,
    command: &ControlProofV1,
) -> Result<Option<(super::ControlJournalPosition, ControlOutcomeV1)>, String> {
    let (target, bytes) = encode(head, command)?;
    if !frames
        .iter()
        .any(|&(id, _, payload)| id == target && payload == bytes)
    {
        return Ok(None);
    }
    let controls =
        super::journal::DetachedControlJournal::recover(before, after.journal(), after_state_root)?;
    let (index, outcome) = controls.original_in_segment(command)?;
    Ok(Some((controls.positions()[index].clone(), outcome)))
}
