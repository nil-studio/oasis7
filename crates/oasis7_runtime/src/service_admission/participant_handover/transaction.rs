//! Dark, single-participant transaction rehearsal for #10349.
//!
//! The World supplies the entire pre-state. No candidate row escapes, and
//! there is no event publication or installation here. A future journal
//! projector must run this process at its actual, serialized commit boundary.
//! Batched simulation does not replace the independently recoverable grant,
//! handover and first production commits required for a live transfer.
use super::{ControlProofV1, ControlSimulation, Preview, World};
use oasis7_world_state::service_admission::participant_control::{
    Fingerprint,
    transaction::{
        ControlTransactionV1, ControlTransitionV1, MAX_OPERATIONS, MAX_TRANSACTION_BYTES,
        check_proof_size, history_digest, transaction_digest,
    },
};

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
    project(world, key, proofs.iter())
}

fn project<'a>(
    world: &World,
    key: &str,
    proofs: impl ExactSizeIterator<Item = &'a ControlProofV1>,
) -> Result<Candidate, String> {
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
    Ok(Candidate {
        previews,
        event_bytes,
    })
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
    let actual = project(
        world,
        key,
        claimed.transitions.iter().map(|entry| &entry.proof),
    )?;
    // Re-encoding also rejects alternate spellings, duplicate or old records,
    // edited receipts, stale pre-states and changes to same-generation order.
    if actual.event_bytes() != Some(bytes) {
        return Err("participant control transaction replay mismatch".into());
    }
    Ok(actual.previews)
}
