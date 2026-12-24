//! Private participant control evidence belongs to the normal qualified
//! publication. There is no second file, counter, local head or commit path.
//! A projection reconstructed from those records cannot replace the live World.
use super::*;
use oasis7_runtime::{
    CapabilityAuthorizationEvent, WorldEvent, WorldEventBody,
    service_admission::participant_handover::transaction::{
        ControlJournalPosition, journal::DetachedControlJournal,
    },
};

use oasis7_world_state::service_admission::participant_control::{
    ControlOutcomeV1,
    proof::ControlProofV1,
    transaction::{MAX_OPERATIONS, check_proof_size},
};

#[path = "formal_control_restart.rs"]
pub(crate) mod restart;

#[path = "formal_writer_control_input.rs"]
mod input;

#[path = "formal_control_session.rs"]
pub(in super::super) mod session;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "formal_writer_control_tests.rs"]
mod tests;

pub(super) fn proof_digest(proof: &FormalQualifiedCommitProofV1) -> Result<String, String> {
    formal_qualified_proof_digest(proof).map_err(|error| error.to_string())
}

fn has_control(event: &WorldEvent) -> bool {
    matches!(
        &event.body,
        WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::ParticipantControlCommittedV1 { .. }
        )
    )
}

/// Inspect the new unpruned events before signing. An unrecognized request
/// cannot acquire a controller by putting a valid transition in its output.
/// Even an authentic control operation still needs a supported action and
/// the complete write fences of #10349.
pub(in super::super) fn check_live_output(
    before: &World,
    after: &World,
    full: &Journal,
) -> Result<(), String> {
    let suffix = full
        .events
        .get(before.journal().events.len()..)
        .ok_or("formal participant journal lost predecessor")?;
    if !before
        .capability_revocation_state()
        .participant_controls
        .is_empty()
        || !after
            .capability_revocation_state()
            .participant_controls
            .is_empty()
        || suffix.iter().any(has_control)
    {
        return Err("formal participant control admission not enabled".into());
    }
    Ok(())
}

/// Also check restored/cached candidates. A lone event in an otherwise
/// empty snapshot must not bypass the nonempty-state recovery gate.
pub(super) fn check_live_restore(snapshot: &Snapshot, journal: &Journal) -> Result<(), String> {
    if !snapshot
        .capability_revocation_state
        .participant_controls
        .is_empty()
        || journal.events.iter().any(has_control)
    {
        return Err("formal participant control recovery not enabled".into());
    }
    Ok(())
}

/// A locally saved candidate bypasses ordinary execution on restart. Apply
/// the same admission barrier before either coordinator can accept it.
pub(super) fn check_saved_output(
    candidate: &FormalCandidateMaterialV1,
    original: &VerifiedAuthorityV1,
    parent: &VerifiedFormalCommitV1,
    before: &World,
) -> Result<(), String> {
    let expanded =
        verify_record_material_retaining_snapshot(&candidate.candidate.record, &candidate.material)
            .map_err(|error| error.to_string())?;
    let snapshot = match expanded {
        Some(bytes) => oasis7_world_state::codec::snapshot_from_cbor(&bytes)
            .map_err(|error| error.to_string())?,
        None => capture::decode_snapshot_role(&candidate.material, ArtifactRole::Snapshot)?,
    };
    let journal = capture::decode_journal_role(&candidate.material, ArtifactRole::Journal)?;
    if original.definition().profile_version != 2 {
        return check_live_restore(&snapshot, &journal);
    }

    // A prepared recovery may be signed by the old writer. Never re-sign,
    // re-run gameplay or promote it from the local cache. Check its original
    // Frozen participant prefix against the current qualified parent.
    use oasis7_runtime::service_admission::participant_handover::transaction::retained;
    let material = candidate
        .frozen_material
        .as_ref()
        .ok_or("saved Frozen material missing")?;
    let certificate = candidate
        .frozen
        .as_ref()
        .ok_or("saved Frozen certificate missing")?;
    let context = formal_package::decode_receipt_continuation(material, None)?.context;
    let has_input = super::super::driver_replicated_input::has_participant_batch(&context)?;
    let full = saved_journal(candidate, journal)?;
    let suffix = full
        .events
        .strip_prefix(before.journal().events.as_slice())
        .ok_or("saved candidate lost the original participant journal prefix")?;
    if blake3_hex(&to_cbor(suffix)?) != candidate.candidate.record.event_root {
        return Err("saved candidate differs from its signed unpruned event root".into());
    }
    let observed = &snapshot.capability_revocation_state.participant_controls;
    if !has_input {
        if &before.capability_revocation_state().participant_controls != observed
            || suffix.iter().any(has_control)
        {
            return Err("saved control output without a Frozen command".into());
        }
        return Ok(());
    }
    let manifest = capture::role_bytes(material, ArtifactRole::ExecutionManifest)?;
    let batch = retained::Batch::verify(original, parent, certificate, &manifest)?;
    let tick = oasis7_runtime::RuntimeCommittedTickContext {
        height: context.height,
        slot: context.slot,
        epoch: context.epoch,
        node_block_hash: context.node_block_hash,
        action_root: context.action_root,
        authority_node_id: context.node_id,
        committed_at_unix_ms: context.committed_at_unix_ms,
    };
    let mut expected = before.clone();
    let evidence = batch.begin(&mut expected, &tick)?;
    if &expected.capability_revocation_state().participant_controls != observed {
        return Err("saved participant receipts differ from the original command".into());
    }
    retained::check_output(
        before,
        &expected,
        &full,
        &certificate.reservation.body.request_digest,
        Some(&evidence),
    )
}

// A prefix can cross the archive boundary anywhere, including between
// a debit and its recipe. Restore the exact events removed by this one
// signed candidate. Never conclude that a missing hot event was archived.
fn saved_journal(
    candidate: &FormalCandidateMaterialV1,
    mut hot: Journal,
) -> Result<Journal, String> {
    use oasis7_world_state::formal_retained_history::{RetainedHistoryLeafV1, retained_key_digest};
    let envelope = super::super::formal_business_package::envelope(&candidate.material, true)?
        .ok_or("saved participant candidate lacks a business envelope")?;
    let Some(delta) = envelope.retained_history_delta else {
        return Ok(hot);
    };
    let mut prefix = std::collections::BTreeMap::new();
    for update in delta.updates {
        let leaf: RetainedHistoryLeafV1 =
            serde_cbor::from_slice(&update.canonical_value).map_err(|error| error.to_string())?;
        if let RetainedHistoryLeafV1::JournalEvent(archived) = leaf {
            let cursor = (archived.event_id_era, archived.event_id);
            if retained_key_digest("world-journal-event", &cursor).map_err(|e| e.to_string())?
                != update.key_digest
                || prefix.insert(cursor, archived.decode()?).is_some()
            {
                return Err("saved participant archive cursor mismatch".into());
            }
        }
    }
    hot.events.splice(..0, prefix.into_values());
    Ok(hot)
}

/// The caller has independently verified the dual-endpoint proof. Keep its
/// identity in memory only after the actual publication is durable.
pub(super) fn publish(
    root: &Path,
    stored: &Published,
    head: &VerifiedFormalCommitV1,
) -> Result<String, String> {
    if stored.schema_version != 1
        || &stored.proof.decision.record != head.record()
        || &stored.candidate.candidate.record != head.record()
    {
        return Err("formal publication differs from qualified head".into());
    }
    let digest = proof_digest(&stored.proof)?;
    let bytes = to_cbor(stored)?;
    if bytes.len() > 64 * 1024 * 1024 {
        return Err("formal writer publication exceeds bound".into());
    }
    durable_transaction::write_private_file_durable(
        &root
            .join("published")
            .join(format!("{:020}.cbor", head.record().position)),
        &bytes,
    )?;
    Ok(digest)
}

/// Losing a response does not permit a cache file to substitute a different
/// finality proof, even one carrying the same candidate and journal bytes.
pub(super) fn terminal(
    root: &Path,
    head: &VerifiedFormalCommitV1,
    digest: Option<&str>,
    expected: &FormalCandidateMaterialV1,
) -> Result<Published, String> {
    let (candidate, proof) = read_published_candidate_at(root, head.record().position)?
        .ok_or("formal writer terminal publication missing")?;
    if &candidate != expected
        || &proof.decision.record != head.record()
        || digest != Some(proof_digest(&proof)?.as_str())
    {
        return Err("formal writer original publication mismatch".into());
    }
    Ok(Published {
        schema_version: 1,
        candidate,
        proof,
    })
}

/// A private audit result, not a credential. Never send the journal or
/// authorization roots to a caller on the strength of this lookup alone.
// dark: #10349. Control commands still need the production write fences.
#[allow(dead_code)]
pub(crate) struct ControlReceipt {
    pub(crate) commit: FormalHeadRefV1,
    pub(crate) position: ControlJournalPosition,
    pub(crate) outcome: ControlOutcomeV1,
}

struct RecoveredControls {
    run: DetachedControlJournal,
    cuts: Vec<FormalHeadRefV1>,
    terminal_digest: String,
}

impl RecoveredControls {
    fn receipt(&self, command: &ControlProofV1, expected: &str) -> Result<ControlReceipt, String> {
        if self.terminal_digest != expected {
            return Err("participant terminal proof changed".into());
        }
        let (index, outcome) = self.run.original_in_segment(command)?;
        Ok(ControlReceipt {
            commit: self.cuts[index].clone(),
            position: self.run.positions()[index].clone(),
            outcome,
        })
    }
}

/// Only commitments retained from a private execution. No proof material,
/// live World, signing capability, controller or tentative outcome escapes.
// dark: #10349. Qualify the input before enabling the live dispatcher.
#[allow(dead_code)]
pub(crate) struct ControlPreview {
    pub(crate) payload_digest: String,
    pub(crate) action_root: String,
    pub(crate) parent: FormalHeadRefV1,
    pub(crate) journal_root: String,
    pub(crate) event_root: String,
    pub(crate) after_state_root: String,
}

/// No signed reservation, private material or receipt leaves the check.
// dark: #10349. These commitments are not an execution capability.
#[allow(dead_code)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ControlMaterialCheck {
    pub(crate) parent: FormalHeadRefV1,
    pub(crate) request_digest: String,
    pub(crate) payload_digest: String,
    pub(crate) runtime_manifest_digest: String,
    pub(crate) frozen_material_digest: String,
    pub(crate) action_root: String,
    pub(crate) after_state_root: String,
    pub(crate) journal_root: String,
    pub(crate) event_root: String,
}

impl<P: FormalDurabilityEndpoint, R: FormalDurabilityEndpoint> FormalWriter<P, R> {
    pub(in super::super) fn check_control_material(
        &mut self,
        original: &super::super::formal_node_hook::ControlOriginal<'_>,
    ) -> Result<ControlMaterialCheck, String> {
        let authority = self.anchor.authority();
        let record = self.anchor.head().record();
        if authority.definition().profile_version != 1
            || authority.definition().world != record.world
            || authority.authority_id().map_err(|e| e.to_string())? != record.original_authority_id
            || record
                .artifact_roots
                .contains_key(&ArtifactRole::NativeExecutionEnvironment)
            || self.business_reader.is_some()
            || self.world.state().retained_history_root.is_some()
            || !self
                .world
                .capability_revocation_state()
                .participant_controls
                .is_empty()
            || self.world.journal().events.iter().any(has_control)
        {
            return Err("control material requires a plain profile 1 predecessor".into());
        }
        let preview =
            self.preview_control_commands(&original.continuation().context.committed_actions)?;
        let parent = self.anchor.head();
        let (candidate, proof) = read_published_candidate_at(&self.root, parent.record().position)?
            .ok_or("missing control parent publication")?;
        if proof_digest(&proof)?
            != self
                .qualified_digest
                .as_deref()
                .ok_or("control parent not pinned")?
            || &proof.decision.record != parent.record()
            || &candidate.candidate.record != parent.record()
            || candidate.candidate.writer_signature_hex != proof.decision.writer_signature_hex
            || candidate.frozen != proof.decision.frozen
            || candidate.branch != proof.decision.branch
        {
            return Err("control parent publication changed".into());
        }
        verify_record_material(parent.record(), &candidate.material).map_err(|e| e.to_string())?;
        drop(candidate);
        let body = formal_package::control_material::check(
            self.anchor.authority(),
            parent,
            original,
            &self.world,
            &self.release,
            &preview,
        )?;
        Ok(ControlMaterialCheck {
            parent: body.parent,
            request_digest: body.request_digest,
            payload_digest: body.payload_digest,
            runtime_manifest_digest: body.runtime_manifest_digest,
            frozen_material_digest: body.frozen_material_digest,
            action_root: preview.action_root,
            after_state_root: preview.after_state_root,
            journal_root: preview.journal_root,
            event_root: preview.event_root,
        })
    }

    /// Rehearse grant, handover and revocation on this writer's own World.
    /// This never freezes a decision, reserves a position or creates a file.
    /// Actual publication still requires authenticated consensus input.
    // dark: #10349. The default executor refuses participant controls.
    #[allow(dead_code)]
    pub(crate) fn preview_control_commands(
        &mut self,
        actions: &[oasis7_node::NodeConsensusAction],
    ) -> Result<ControlPreview, String> {
        if self.poisoned || self.pending.is_some() || self.recovery.is_some() {
            return Err("formal writer unavailable for new control command".into());
        }
        let parent = self.anchor.head();
        let batch = input::verify(parent, actions)?;
        check_parent(&self.world, parent.record())?;
        let run = DetachedControlJournal::stage(&self.world, &batch.commands)?;
        let suffix = run
            .journal()
            .events
            .strip_prefix(self.world.journal().events.as_slice())
            .ok_or("participant control preview lost predecessor")?;
        if suffix.len() != batch.commands.len() {
            return Err("participant control preview event count".into());
        }
        Ok(ControlPreview {
            parent: parent.head(),
            payload_digest: batch.payload_digest,
            action_root: batch.action_root,
            journal_root: blake3_hex(&super::super::journal_to_cbor(run.journal())?),
            event_root: blake3_hex(&to_cbor(suffix)?),
            after_state_root: run.after_state_root()?,
        })
    }

    /// Finish the specific invocation only after its private preview matches
    /// this writer's qualified successor and the durable publication replays.
    /// A node advancing beyond that successor must use historical lookup.
    // dark: #10349. No live submit route before production fencing is complete.
    #[allow(dead_code)]
    pub(crate) fn finish_control_command(
        &self,
        before: &World,
        origin: &VerifiedFormalReadAnchorV1,
        preview: &ControlPreview,
        command: &ControlProofV1,
    ) -> Result<ControlReceipt, String> {
        let record = self.anchor.head().record();
        if origin.head().head() != preview.parent
            || record.parent_record_id != preview.parent.record_id
            || preview.parent.position.checked_add(1) != Some(record.position)
            || record.payload_digest != preview.payload_digest
            || record.action_root != preview.action_root
            || record.artifact_roots.get(&ArtifactRole::Journal) != Some(&preview.journal_root)
            || record.event_root != preview.event_root
            || record.after_state_root != preview.after_state_root
        {
            return Err("participant control publication differs from preview".into());
        }
        self.participant_control_receipt(before, origin, command)
    }

    /// Only the locked writer chooses the directory, terminal cut, and exact
    /// proof identity. No saved candidate, missing publication or uncertain
    /// resume can release a receipt. A caller must still authorize disclosure.
    // dark: #10349. Internal reconciliation before enabling a public route.
    #[allow(dead_code)]
    pub(crate) fn participant_control_receipt(
        &self,
        before: &World,
        origin: &VerifiedFormalReadAnchorV1,
        command: &ControlProofV1,
    ) -> Result<ControlReceipt, String> {
        if self.poisoned {
            return Err("OutcomeUnknown: reopen before participant control lookup".into());
        }
        check_proof_size(command)?;
        let digest = self
            .qualified_digest
            .as_deref()
            .ok_or("participant publication unavailable")?;
        if let Some(session) = &self.participant_boundary {
            return session::receipt(self, session, before, origin, command, digest);
        }
        let verified = recover(&self.root, before, origin, self.anchor.head())?;
        verified.receipt(command, digest)
    }
}

fn check_parent(before: &World, prior: &CanonicalRecordV1) -> Result<(), String> {
    if prior.handoff.is_some()
        || prior.durable_set_transition_digest.is_some()
        || blake3_hex(&super::super::snapshot_to_cbor(&before.snapshot())?)
            != prior.after_state_root
        || prior.artifact_roots.get(&ArtifactRole::Journal)
            != Some(&blake3_hex(&super::super::journal_to_cbor(
                before.journal(),
            )?))
    {
        return Err("participant control recovery predecessor mismatch".into());
    }
    Ok(())
}

/// Follow contiguous qualified publications, never a local head or file
/// listing. Intermediate checkpoints come only from verified predecessor
/// links. No prefix result escapes if the independently pinned end differs.
fn recover(
    root: &Path,
    before: &World,
    origin: &VerifiedFormalReadAnchorV1,
    committed: &VerifiedFormalCommitV1,
) -> Result<RecoveredControls, String> {
    let prior = origin.head().record();
    let end = committed.record().position;
    let count = end
        .checked_sub(prior.position)
        .ok_or("participant control cut reversed")?;
    if !(1..=MAX_OPERATIONS as u64).contains(&count) || committed.record().world != prior.world {
        return Err("participant control cut outside bound".into());
    }
    check_parent(before, prior)?;
    let mut parent = origin.head().clone();
    let mut run: Option<DetachedControlJournal> = None;
    let mut cuts = Vec::new();
    for position in (prior.position + 1)..=end {
        let (candidate, proof) = read_published_candidate_at(root, position)?
            .ok_or("participant control publication missing")?;
        let (verified, next) = replay_publication(
            origin.authority(),
            &parent,
            before,
            run,
            position,
            &candidate,
            &proof,
        )?;
        cuts.resize(next.positions().len(), verified.head());
        if position == end {
            if verified.head() != committed.head()
                || verified.finalizing_authority_id() != committed.finalizing_authority_id()
            {
                return Err("participant terminal cut differs from qualified head".into());
            }
            return Ok(RecoveredControls {
                run: next,
                cuts,
                terminal_digest: proof_digest(&proof)?,
            });
        }
        parent = verified;
        run = Some(next);
    }
    Err("participant control history empty".into())
}

fn checked_journal(
    candidate: &FormalCandidateMaterialV1,
    record: &CanonicalRecordV1,
    previous: &Journal,
) -> Result<Journal, String> {
    let reference = record
        .artifact_roots
        .get(&ArtifactRole::Journal)
        .ok_or("participant control publication lacks journal")?;
    let bytes = capture::object(&candidate.material, reference)?;
    if blake3_hex(bytes) != *reference
        || candidate.material.roots.get(&ArtifactRole::Journal) != Some(reference)
    {
        return Err("participant control journal artifact mismatch".into());
    }
    let journal = oasis7_world_state::codec::journal_from_cbor(bytes).map_err(|e| e.to_string())?;
    let suffix = journal
        .events
        .strip_prefix(previous.events.as_slice())
        .ok_or("participant control journal prefix missing")?;
    if !(1..=MAX_OPERATIONS).contains(&suffix.len())
        || blake3_hex(&to_cbor(suffix)?) != record.event_root
        || super::super::journal_to_cbor(&journal)? != bytes
    {
        return Err("participant control journal event root mismatch".into());
    }
    Ok(journal)
}

fn replay_publication(
    authority: &VerifiedAuthorityV1,
    parent: &VerifiedFormalCommitV1,
    before: &World,
    run: Option<DetachedControlJournal>,
    position: u64,
    candidate: &FormalCandidateMaterialV1,
    proof: &FormalQualifiedCommitProofV1,
) -> Result<(VerifiedFormalCommitV1, DetachedControlJournal), String> {
    let verified =
        verify_formal_qualified(proof, authority, Some(parent), None).map_err(|e| e.to_string())?;
    let record = verified.record();
    if record.kind != FormalRecordKindV1::Execution
        || record.position != position
        || record.world != parent.record().world
        || record.parent_record_id != parent.head().record_id
        || record.before_state_root != parent.record().after_state_root
        || record.handoff.is_some()
        || record.durable_set_transition_digest.is_some()
        || candidate.candidate.record != *record
        || candidate.candidate.writer_signature_hex != proof.decision.writer_signature_hex
        || candidate.frozen != proof.decision.frozen
        || candidate.branch != proof.decision.branch
    {
        return Err("participant control publication not anchored".into());
    }
    let previous = run
        .as_ref()
        .map_or(before.journal(), DetachedControlJournal::journal);
    let journal = checked_journal(candidate, record, previous)?;
    input::check_publication(
        parent,
        candidate,
        record,
        &journal.events[previous.events.len()..],
    )?;
    let next = match run {
        None => DetachedControlJournal::recover(before, &journal, &record.after_state_root)?,
        Some(run) => run.recover_next(&journal, &record.after_state_root)?,
    };
    Ok((verified, next))
}
