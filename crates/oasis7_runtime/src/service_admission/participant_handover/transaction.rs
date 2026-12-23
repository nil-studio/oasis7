//! Bounded signed transactions. Preparing or verifying a transaction alone
//! never installs it. Publication projects a single operation per journal event
//! under one exclusive World borrow. Longer batches remain simulations only.
use super::{ControlProofV1, ControlSimulation, Preview, World};
use oasis7_world_state::service_admission::participant_control::{
    Fingerprint, ParticipantControlV1,
    transaction::{
        ControlTransactionV1, ControlTransitionV1, MAX_OPERATIONS, MAX_TRANSACTION_BYTES,
        check_proof_size, history_digest, transaction_digest,
    },
};

#[path = "journal.rs"]
pub mod journal;

#[path = "frozen.rs"]
pub mod frozen;

#[path = "retained.rs"]
pub mod retained;

#[path = "settlement.rs"]
pub mod settlement;

pub struct Candidate {
    previews: Vec<Preview>,
    event_bytes: Option<Vec<u8>>,
}

impl Candidate {
    /// One result per supplied proof, in order. Historical outcomes still
    /// require independent read authorization before disclosure.
    pub fn previews(&self) -> &[Preview] {
        &self.previews
    }

    /// Private signed evidence for the prospective journal. No event is
    /// needed if every authenticated operation is a retry.
    pub fn event_bytes(&self) -> Option<&[u8]> {
        self.event_bytes.as_deref()
    }
}

pub fn prepare(world: &World, key: &str, proofs: &[ControlProofV1]) -> Result<Candidate, String> {
    project(world, key, proofs.iter()).map(|(candidate, _)| candidate)
}

fn project<'a>(
    world: &World,
    key: &str,
    proofs: impl ExactSizeIterator<Item = &'a ControlProofV1>,
) -> Result<(Candidate, Option<ParticipantControlV1>), String> {
    if !(1..=MAX_OPERATIONS).contains(&proofs.len()) {
        return Err("invalid participant control batch size".into());
    }
    let mut trial = ControlSimulation::new(world, key)?;
    let mut previews = Vec::with_capacity(proofs.len());
    let mut transitions = Vec::new();
    for proof in proofs {
        check_proof_size(proof)?;
        let preview = trial.apply(proof)?;
        if let Preview::Proposed(outcome) = preview {
            transitions.push(ControlTransitionV1 {
                proof: proof.clone(),
                outcome,
            });
        }
        previews.push(preview);
    }
    let event_bytes = if transitions.is_empty() {
        None
    } else {
        let previous = world
            .capability_revocation_state()
            .participant_controls
            .get(key);
        let event = ControlTransactionV1 {
            api_rev: 1,
            host_tick: trial.tick,
            previous_history: history_digest(previous)?,
            next_history: history_digest(trial.row.as_deref())?,
            transitions,
        };
        let bytes = serde_cbor::to_vec(&event).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_TRANSACTION_BYTES {
            return Err("participant control transaction too large".into());
        }
        Some(bytes)
    };
    // A borrowed predecessor means that every operation was a retry.
    // Never clone its full history just to return an original outcome.
    let update = match trial.row {
        Some(std::borrow::Cow::Owned(row)) => Some(row),
        _ => None,
    };
    Ok((
        Candidate {
            previews,
            event_bytes,
        },
        update,
    ))
}

/// Rehearse one exact journal entry, not an idempotent client resubmission.
/// The expected digest must come from an independently authenticated journal
/// position. A digest computed from the offered bytes cannot detect replacing
/// an entire transaction with another legitimately signed prefix. Checking
/// continuity between journal entries remains the publisher's responsibility.
pub fn verify_replay(
    world: &World,
    key: &str,
    bytes: &[u8],
    expected_digest: Fingerprint,
) -> Result<Vec<Preview>, String> {
    replay(world, key, bytes, expected_digest).map(|(candidate, _)| candidate.previews)
}

fn replay(
    world: &World,
    key: &str,
    bytes: &[u8],
    expected_digest: Fingerprint,
) -> Result<(Candidate, Option<ParticipantControlV1>), String> {
    if bytes.is_empty() || bytes.len() > MAX_TRANSACTION_BYTES {
        return Err("invalid participant control transaction size".into());
    }
    if transaction_digest(bytes) != expected_digest {
        return Err("participant control journal digest mismatch".into());
    }
    let claimed: ControlTransactionV1 = serde_cbor::from_slice(bytes).map_err(|e| e.to_string())?;
    if claimed.api_rev != 1 || claimed.host_tick != world.state().time {
        return Err("participant control transaction header mismatch".into());
    }
    let (actual, update) = project(
        world,
        key,
        claimed.transitions.iter().map(|entry| &entry.proof),
    )?;
    // Re-encoding also rejects alternate spellings, duplicate or old records,
    // edited receipts, stale pre-states and changes to same-generation order.
    if actual.event_bytes() != Some(bytes) {
        return Err("participant control transaction replay mismatch".into());
    }
    Ok((actual, update))
}

/// Private journal metadata. The storage adapter must authenticate the whole
/// position from its trusted log. Never derive this from an offered event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlJournalPosition {
    pub era: u64,
    pub event_id: crate::WorldEventId,
    pub tick: u64,
    pub previous_root: String,
    pub next_root: String,
    pub transaction_digest: Fingerprint,
}

/// A prepared event has no publication authority. The journal evidence is
/// private and cannot be returned over a public participant endpoint.
pub struct ControlPublication {
    pub event: crate::WorldEvent,
    pub position: ControlJournalPosition,
}

/// An exclusive writer for a World whose participant-control write fences
/// and journal authority have been established. Live execution requires authenticated
/// profile-v2 Frozen material and the exact retained parent.
/// No payload, restored state, feature flag or account login can construct it.
pub struct ControlPublisher<'world> {
    world: &'world mut World,
}

impl<'world> ControlPublisher<'world> {
    #[cfg(test)]
    pub(crate) fn for_test(world: &'world mut World) -> Self {
        Self { world }
    }

    pub(crate) fn target(&mut self) -> &mut World {
        self.world
    }
}

type EventChange = (Vec<u8>, ParticipantControlV1);

pub(crate) fn project_one(
    world: &World,
    key: &str,
    proof: &ControlProofV1,
) -> Result<(Preview, Option<EventChange>), String> {
    let (candidate, update) = project(world, key, std::iter::once(proof))?;
    let preview = candidate.previews[0];
    match (preview, candidate.event_bytes, update) {
        (Preview::Proposed(_), Some(bytes), Some(row)) => Ok((preview, Some((bytes, row)))),
        (Preview::Replayed(_), None, None) => Ok((preview, None)),
        _ => Err("inconsistent participant control projection".into()),
    }
}

pub(crate) fn replay_one(
    world: &World,
    key: &str,
    bytes: &[u8],
    expected_digest: Fingerprint,
) -> Result<ParticipantControlV1, String> {
    let (candidate, update) = replay(world, key, bytes, expected_digest)?;
    if !matches!(candidate.previews.as_slice(), [Preview::Proposed(_)]) {
        return Err("participant publication requires one new operation".into());
    }
    update.ok_or_else(|| "missing participant control projection".into())
}
