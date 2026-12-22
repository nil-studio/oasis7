//! A read-only reopen of the first control-only publication. The caller
//! supplies an external activation, qualified terminal pin, exact proof
//! digest and Node original. Files cannot choose a head or grant authority.
use super::super::super::formal_node_hook::restored_control_body;
use super::*;

/// Recover an original operation, including an earlier operation in the
/// same batch. This returns neither a World nor a resumable writer. Higher
/// layers must separately authorize disclosure and source the external pins.
// dark: #10349. Control commits and online recovery remain disabled.
#[allow(dead_code)]
pub(crate) fn receipt(
    root: &Path,
    release: &ReleaseSecurityPolicy,
    origin: &VerifiedFormalReadAnchorV1,
    terminal: &VerifiedFormalReadAnchorV1,
    proof_pin: &str,
    original: &NodeLocalExecutionContinuation,
    command: &ControlProofV1,
) -> Result<ControlReceipt, String> {
    check_proof_size(command)?;
    let record = terminal.head().record();
    if record.position != 2 || record.schema_version != 3 || proof_pin.len() != 64 {
        return Err("control reopen requires the first plain successor".into());
    }
    crate::controlled_live_config::require_private_owned(root, true)?;
    let _lock = restoration::lock_writer(root, false)?;
    match std::fs::symlink_metadata(root.join("pending.cbor")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err("control reopen requires resolved pending state".into()),
    }
    let (before, bootstrap) = read_genesis(root, release, origin)?;
    input::verify(origin.head(), &original.context.committed_actions)?;
    let (candidate, proof) =
        read_published_candidate_at(root, 2)?.ok_or("control successor publication missing")?;
    if proof_digest(&proof)? != proof_pin
        || &proof.decision.record != record
        || candidate.branch != FormalCompletionBranchV1::Normal
    {
        return Err("control successor differs from pinned proof".into());
    }
    let (head, run) = replay_publication(
        origin.authority(),
        origin.head(),
        &before,
        None,
        2,
        &candidate,
        &proof,
    )?;
    let derived = origin
        .after_verified_commit(origin.authority().clone(), head)
        .map_err(|e| e.to_string())?;
    if derived.checkpoint() != terminal.checkpoint() {
        return Err("control successor checkpoint differs".into());
    }
    let snapshot = verify_record_material_retaining_snapshot(record, &candidate.material)
        .map_err(|e| e.to_string())?
        .ok_or("control successor missing versioned snapshot")?;
    if snapshot != run.snapshot_cbor()?
        || record.artifact_roots.get(&ArtifactRole::Result) != Some(&record.result_root)
        || record.artifact_roots.get(&ArtifactRole::ExecutionManifest)
            != Some(&record.runtime_manifest_digest)
    {
        return Err("control publication differs from replayed state or original manifest".into());
    }

    let preview = ControlPreview {
        parent: origin.head().head(),
        payload_digest: record.payload_digest.clone(),
        action_root: record.action_root.clone(),
        journal_root: blake3_hex(&super::super::super::journal_to_cbor(run.journal())?),
        event_root: record.event_root.clone(),
        after_state_root: record.after_state_root.clone(),
    };
    let expected = restored_control_body(origin, &bootstrap, original, &before, release, &preview)?;
    let frozen = candidate
        .frozen
        .as_ref()
        .ok_or("missing control Frozen certificate")?;
    let material = candidate
        .frozen_material
        .as_ref()
        .ok_or("missing control Frozen original")?;
    if frozen.reservation.body != expected {
        return Err("control publication differs from original Node request".into());
    }
    verify_frozen_material(&expected, material).map_err(|e| e.to_string())?;
    let (index, outcome) = run.original_in_segment(command)?;
    Ok(ControlReceipt {
        commit: terminal.head().head(),
        position: run.positions()[index].clone(),
        outcome,
    })
}

fn read_genesis(
    root: &Path,
    release: &ReleaseSecurityPolicy,
    origin: &VerifiedFormalReadAnchorV1,
) -> Result<(World, oasis7_node::NodeExecutionBootstrap), String> {
    let record = origin.head().record();
    if origin.authority().definition().profile_version != 1
        || record.kind != FormalRecordKindV1::InitialActivation
        || record.schema_version != 1
        || record.position != 1
    {
        return Err("control reopen requires plain profile 1 genesis".into());
    }
    let (candidate, proof) =
        read_published_candidate_at(root, 1)?.ok_or("control genesis publication missing")?;
    let verified = verify_formal_qualified(&proof, origin.authority(), None, None)
        .map_err(|e| e.to_string())?;
    if verified.record() != record
        || verified.finalizing_authority_id() != origin.head().finalizing_authority_id()
        || candidate.candidate.writer_signature_hex != proof.decision.writer_signature_hex
        || candidate.branch != proof.decision.branch
        || candidate.frozen.is_some()
        || candidate.frozen_material.is_some()
    {
        return Err("control genesis differs from trusted activation".into());
    }
    let before = restore(&candidate, release)?;
    check_parent(&before, record)?;
    let bootstrap = restoration::initial_bootstrap(&candidate.material, &before, origin)?;
    if bootstrap.height != 0 || before.state().retained_history_root.is_some() {
        return Err("control reopen requires a zero-height plain genesis".into());
    }
    Ok((before, bootstrap))
}
