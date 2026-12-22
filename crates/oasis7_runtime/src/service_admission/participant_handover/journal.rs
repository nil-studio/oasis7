//! A bounded, detached replay between a trusted World and a private Host
//! journal. A control-only suffix is interpreted at the exact parent tick.
//! No mutable reference to either the caller's World or this copy escapes.
//! Even a successful audit cannot authorize a live command.
use super::{ControlJournalPosition, ControlProofV1, ControlPublisher, Preview, World};
use crate::{CapabilityAuthorizationEvent, Journal, WorldEvent, WorldEventBody};
use oasis7_world_state::service_admission::participant_control::transaction::{
    ControlTransactionV1, MAX_OPERATIONS, MAX_TRANSACTION_BYTES,
};

/// The exclusive writer only mutates `copy`. Retain it briefly to reconcile
/// original requests after restart; never use it as a source of live state.
pub struct DetachedControlJournal {
    copy: World,
    positions: Vec<ControlJournalPosition>,
}

impl DetachedControlJournal {
    /// Prepare one canonical event per new, independently signed operation.
    /// Clients retry by querying a recovered operation; a retry is not a new
    /// journal event. Failing at any index discards the entire private copy.
    pub fn stage(parent: &World, proofs: &[ControlProofV1]) -> Result<Self, String> {
        let mut run = Self::start(parent, proofs.len())?;
        for proof in proofs {
            run.append(proof, None)?;
        }
        Ok(run)
    }

    /// The Host must authenticate both cuts, including the entire journal,
    /// independently. This layer checks deterministic execution, not finality.
    pub fn recover(
        parent: &World,
        journal: &Journal,
        after_state_root: &str,
    ) -> Result<Self, String> {
        let prefix = &parent.journal().events;
        let suffix = journal
            .events
            .strip_prefix(prefix.as_slice())
            .ok_or("control journal changed the previous event prefix")?;
        let mut run = Self::start(parent, suffix.len())?;
        for event in suffix {
            let WorldEventBody::CapabilityAuthorization(
                CapabilityAuthorizationEvent::ParticipantControlCommittedV1 {
                    account_key,
                    transaction_bytes,
                },
            ) = &event.body
            else {
                return Err("mixed participant control journal".into());
            };
            if transaction_bytes.is_empty() || transaction_bytes.len() > MAX_TRANSACTION_BYTES {
                return Err("control journal transaction size".into());
            }
            let claimed: ControlTransactionV1 = serde_cbor::from_slice(transaction_bytes)
                .map_err(|_| "control journal transaction encoding")?;
            let [operation] = claimed.transitions.as_slice() else {
                return Err("control journal requires exactly one operation per position".into());
            };
            if operation.proof.signer.request.account_key != *account_key {
                return Err("control journal account mismatch".into());
            }
            // Re-derive era, cursor, both authorization roots, and the full
            // transaction from the previous verified state and signed intent.
            run.append(&operation.proof, Some(event))?;
        }
        if run.journal() != journal || run.after_state_root()? != after_state_root {
            return Err("control journal differs from the committed state".into());
        }
        Ok(run)
    }

    fn start(parent: &World, count: usize) -> Result<Self, String> {
        if !(1..=MAX_OPERATIONS).contains(&count) {
            return Err("control journal segment outside bound".into());
        }
        Ok(Self {
            copy: parent.clone(),
            positions: Vec::with_capacity(count),
        })
    }

    fn append(
        &mut self,
        proof: &ControlProofV1,
        expected: Option<&WorldEvent>,
    ) -> Result<(), String> {
        let key = &proof.signer.request.account_key;
        let mut writer = ControlPublisher {
            world: &mut self.copy,
        };
        let (_, publication) = writer.commit(key, proof).map_err(|e| format!("{e:?}"))?;
        let change = publication.ok_or("control journal contains a duplicate operation")?;
        if expected.is_some_and(|event| event != &change.event) {
            return Err("control journal event differs from signed execution".into());
        }
        self.positions.push(change.position);
        Ok(())
    }

    /// Private artifact for the Host's existing journal role, never a public response.
    pub fn journal(&self) -> &Journal {
        self.copy.journal()
    }

    pub fn positions(&self) -> &[ControlJournalPosition] {
        &self.positions
    }

    pub fn after_state_root(&self) -> Result<String, String> {
        let bytes = oasis7_world_state::codec::snapshot_cbor(&self.copy.snapshot())
            .map_err(|e| e.to_string())?;
        Ok(crate::blake3_hex(&bytes))
    }

    /// Verify a caller's signed original without retaining any hypothetical
    /// new change. A proof for a new operation cannot be answered as success.
    /// Independent read authorization is required before disclosure.
    pub fn original(
        &self,
        proof: &ControlProofV1,
    ) -> Result<oasis7_world_state::service_admission::participant_control::ControlOutcomeV1, String>
    {
        let key = &proof.signer.request.account_key;
        let prepared = super::prepare(&self.copy, key, std::slice::from_ref(proof))?;
        match prepared.previews() {
            [Preview::Replayed(outcome)] => Ok(*outcome),
            _ => Err("control operation not committed".into()),
        }
    }
}
