//! Private participant control evidence belongs to the normal qualified
//! publication. There is no second file, counter, local head or commit path.
//! A projection reconstructed from those records cannot replace the live World.
use super::*;
use oasis7_runtime::{
    CapabilityAuthorizationEvent, WorldEvent, WorldEventBody,
    service_admission::participant_handover::transaction::journal::DetachedControlJournal,
};

#[cfg(test)]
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
pub(super) fn check_saved_output(candidate: &FormalCandidateMaterialV1) -> Result<(), String> {
    let expanded =
        verify_record_material_retaining_snapshot(&candidate.candidate.record, &candidate.material)
            .map_err(|error| error.to_string())?;
    let snapshot = match expanded {
        Some(bytes) => oasis7_world_state::codec::snapshot_from_cbor(&bytes)
            .map_err(|error| error.to_string())?,
        None => capture::decode_snapshot_role(&candidate.material, ArtifactRole::Snapshot)?,
    };
    let journal = capture::decode_journal_role(&candidate.material, ArtifactRole::Journal)?;
    check_live_restore(&snapshot, &journal)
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

/// Rebuild the private control-only suffix from the exact qualified file.
/// The caller supplies a trusted World and *both* independently verified
/// cuts. No filesystem scan, local digest or submitted proof sets authority.
/// This currently handles one contiguous, unpruned segment at a frozen tick.
/// It never produces a live writer or transfers the reconstructed World.
// dark: #10349. Expose offline reconciliation before enabling live recovery.
#[allow(dead_code)]
pub(crate) fn recover(
    root: &Path,
    before: &World,
    origin: &VerifiedFormalReadAnchorV1,
    committed: &VerifiedFormalCommitV1,
) -> Result<DetachedControlJournal, String> {
    let parent = origin.head();
    let record = committed.record();
    let prior = parent.record();
    if record.kind != FormalRecordKindV1::Execution
        || record.world != prior.world
        || record.parent_record_id != parent.head().record_id
        || prior.position.checked_add(1) != Some(record.position)
        || record.before_state_root != prior.after_state_root
        || blake3_hex(&super::super::snapshot_to_cbor(&before.snapshot())?)
            != record.before_state_root
        || prior.artifact_roots.get(&ArtifactRole::Journal)
            != Some(&blake3_hex(&super::super::journal_to_cbor(
                before.journal(),
            )?))
    {
        return Err("participant control recovery predecessor mismatch".into());
    }
    let (candidate, proof) = read_published_candidate_at(root, record.position)?
        .ok_or("participant control publication missing")?;
    let verified = verify_formal_qualified(&proof, origin.authority(), Some(parent), None)
        .map_err(|e| e.to_string())?;
    if verified.head() != committed.head()
        || verified.finalizing_authority_id() != committed.finalizing_authority_id()
        || candidate.candidate.record != *record
        || candidate.candidate.writer_signature_hex != proof.decision.writer_signature_hex
        || candidate.frozen != proof.decision.frozen
        || candidate.branch != proof.decision.branch
    {
        return Err("participant control publication not anchored".into());
    }
    // Authenticate the journal object against the independently qualified
    // root before decoding. No other cached object enters detached execution.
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
        .strip_prefix(before.journal().events.as_slice())
        .ok_or("participant control journal prefix missing")?;
    if blake3_hex(&to_cbor(suffix)?) != record.event_root
        || super::super::journal_to_cbor(&journal)? != bytes
    {
        return Err("participant control journal event root mismatch".into());
    }
    DetachedControlJournal::recover(before, &journal, &record.after_state_root)
}
