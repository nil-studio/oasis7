//! Dark candidate payload for #10349. This is untrusted evidence, never a
//! WorldEvent, a snapshot entry, a receipt for external use or a capability.
//! Persist only new transitions. A retry cannot extend the ordered history.
//! Before journal integration, pin the CBOR encoding and field order of the
//! payload and persisted history with compatibility vectors. Future changes
//! to either encoding require a distinct version.
use super::{ControlOutcomeV1, Fingerprint, ParticipantControlV1, proof::ControlProofV1};
use serde::de::{Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

pub const MAX_OPERATIONS: usize = 16;
pub const MAX_TRANSACTION_BYTES: usize = 64 * 1024;
const MAX_PROOF_BYTES: usize = 4096;

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlTransitionV1 {
    pub proof: ControlProofV1,
    pub outcome: ControlOutcomeV1,
}

/// A single participant at a single host tick. Each signed intent pins the
/// participant, policy, branch and epoch. The two history commitments include
/// *all* ordered outcomes, even for grants that do not advance generation.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlTransactionV1 {
    pub api_rev: u16,
    pub host_tick: u64,
    pub previous_history: Fingerprint,
    pub next_history: Fingerprint,
    #[serde(deserialize_with = "bounded_transitions")]
    pub transitions: Vec<ControlTransitionV1>,
}

// Ignore untrusted CBOR sequence size hints and cap indefinite arrays too.
fn bounded_transitions<'de, D>(decoder: D) -> Result<Vec<ControlTransitionV1>, D::Error>
where
    D: Deserializer<'de>,
{
    struct Transitions;

    impl<'de> Visitor<'de> for Transitions {
        type Value = Vec<ControlTransitionV1>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "1..={MAX_OPERATIONS} participant control transitions")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut entries = Vec::new();
            while let Some(entry) = seq.next_element()? {
                if entries.len() == MAX_OPERATIONS {
                    return Err(A::Error::invalid_length(entries.len() + 1, &self));
                }
                entries.push(entry);
            }
            if entries.is_empty() {
                return Err(A::Error::invalid_length(0, &self));
            }
            Ok(entries)
        }
    }
    decoder.deserialize_seq(Transitions)
}

/// Bound every typed input before cloning it or building signing bytes.
/// The wire decoder must separately check the total byte length before decode.
pub fn check_proof_size(proof: &ControlProofV1) -> Result<(), String> {
    let mut scratch = [0; MAX_PROOF_BYTES];
    serde_cbor::to_writer(&mut scratch[..], proof)
        .map_err(|_| "participant control proof exceeds encoding budget".into())
}

/// Stream the authoritative row, excluding its derived indexes. Called at
/// batch boundaries only, never per transition or on a retry-only request.
pub fn history_digest(row: Option<&ParticipantControlV1>) -> Result<Fingerprint, String> {
    let mut state = blake3::Hasher::new_derive_key("oasis7.participant.control.history.v1");
    serde_cbor::to_writer(&mut state, &row).map_err(|e| e.to_string())?;
    Ok(*state.finalize().as_bytes())
}

/// This digest identifies exact bytes. It is not evidence of publication.
pub fn transaction_digest(bytes: &[u8]) -> Fingerprint {
    blake3::derive_key("oasis7.participant.control.transaction.v1", bytes)
}
