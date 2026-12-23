//! A bounded, detached replay between a trusted World and a private Host
//! journal. A control-only suffix is interpreted at the exact parent tick.
//! No mutable reference to either the caller's World or this copy escapes.
//! Even a successful audit cannot authorize a live command.
use super::{ControlJournalPosition, ControlProofV1, ControlPublisher, Preview, World};
use crate::{CapabilityAuthorizationEvent, Journal, WorldEvent, WorldEventBody};
use oasis7_world_state::service_admission::participant_control::transaction::{
    ControlTransactionV1, MAX_OPERATIONS, MAX_TRANSACTION_BYTES,
};
use oasis7_world_state::service_admission::participant_control::{
    ControlOutcomeV1, proof::ProductionProofV1,
};

/// The exclusive writer only mutates `copy`. Retain it briefly to reconcile
/// original requests after restart; never use it as a source of live state.
pub struct DetachedControlJournal {
    copy: World,
    positions: Vec<ControlJournalPosition>,
    // Bound to this segment only. A receipt already present on the parent
    // must never be attributed to a new formal position.
    operations: Vec<(String, String)>,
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
        let count = journal
            .events
            .len()
            .saturating_sub(parent.journal().events.len());
        Self::start(parent, count)?.recover_next(journal, after_state_root)
    }

    /// The next independently qualified cut must strictly extend the same
    /// unpruned journal, still within the original per-run operation limit.
    /// Consuming the projection prevents continuation from a partial failure.
    pub fn recover_next(
        mut self,
        journal: &Journal,
        after_state_root: &str,
    ) -> Result<Self, String> {
        let suffix = journal
            .events
            .strip_prefix(self.journal().events.as_slice())
            .ok_or("control journal changed the previous event prefix")?;
        if suffix.is_empty() || suffix.len() > MAX_OPERATIONS - self.positions.len() {
            return Err("control journal continuation outside bound".into());
        }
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
            self.append(&operation.proof, Some(event))?;
        }
        if self.journal() != journal || self.after_state_root()? != after_state_root {
            return Err("control journal differs from the committed state".into());
        }
        Ok(self)
    }

    fn start(parent: &World, count: usize) -> Result<Self, String> {
        if !(1..=MAX_OPERATIONS).contains(&count) {
            return Err("control journal segment outside bound".into());
        }
        Ok(Self {
            copy: parent.clone(),
            positions: Vec::with_capacity(count),
            operations: Vec::with_capacity(count),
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
        self.operations
            .push((key.clone(), proof.signer.request.operation_id.clone()));
        Ok(())
    }

    /// Resume one signed start on this private control history, optionally
    /// followed by an immediate handover. The Host must independently pin
    /// the parent and interrupted checkpoint. No live state is restored.
    pub fn recover_production<'a>(
        self,
        proof: &'a ProductionProofV1,
        handover: Option<&ControlProofV1>,
        checkpoint: super::settlement::ProductionCheckpoint<'_>,
    ) -> Result<super::settlement::PendingProduction<'a>, String> {
        super::settlement::PendingProduction::recover(
            Box::new(self.copy),
            proof,
            handover,
            checkpoint,
        )
    }

    /// Private artifact for the Host's existing journal role, never a public response.
    pub fn journal(&self) -> &Journal {
        self.copy.journal()
    }

    pub fn positions(&self) -> &[ControlJournalPosition] {
        &self.positions
    }

    /// Canonical Snapshot bytes for the Host's private artifact store.
    /// Includes authorization state. Never expose these bytes in a receipt
    /// or use them alone as evidence of finality or permission to resume.
    pub fn snapshot_cbor(&self) -> Result<Vec<u8>, String> {
        oasis7_world_state::codec::snapshot_cbor(&self.copy.snapshot()).map_err(|e| e.to_string())
    }

    pub fn after_state_root(&self) -> Result<String, String> {
        Ok(crate::blake3_hex(&self.snapshot_cbor()?))
    }

    /// Return the segment-local offset only for a verified original in this
    /// exact suffix. Reading the old outcome never reauthorizes its holder.
    pub fn original_in_segment(
        &self,
        proof: &ControlProofV1,
    ) -> Result<(usize, ControlOutcomeV1), String> {
        let outcome = self.original(proof)?;
        let intent = &proof.signer.request;
        let index = self
            .operations
            .iter()
            .position(|(account, operation)| {
                account == &intent.account_key && operation == &intent.operation_id
            })
            .ok_or("control command absent from recovered segment")?;
        Ok((index, outcome))
    }

    /// Verify a caller's signed original without retaining any hypothetical
    /// new change. A proof for a new operation cannot be answered as success.
    /// Independent read authorization is required before disclosure.
    pub fn original(&self, proof: &ControlProofV1) -> Result<ControlOutcomeV1, String> {
        let key = &proof.signer.request.account_key;
        let prepared = super::prepare(&self.copy, key, std::slice::from_ref(proof))?;
        match prepared.previews() {
            [Preview::Replayed(outcome)] => Ok(*outcome),
            _ => Err("control operation not committed".into()),
        }
    }
}
