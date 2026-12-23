//! Read-only replay from an authenticated activation. Each later cut has a
//! separately supplied proof pin and Node original. Do not select a head
//! from a directory listing or use a local file to derive the expected pin.
use super::super::super::{
    ExecutionBridgeRecord, execution_hash::ExecutionHashPayload,
    external_effect::build_execution_external_effect_materialization_with_pre_step_root,
    formal_node_hook::restored_control_body,
};
use super::*;
use oasis7_node::NodeExecutionBootstrap;

pub(crate) struct PinnedControl<'a> {
    pub(crate) proof_digest: &'a str,
    pub(crate) original: &'a NodeLocalExecutionContinuation,
}

/// Recover a receipt at its original position only after authenticating the
/// entire suffix up to the externally specified terminal. This returns neither
/// a World nor a resumable writer. Disclosure requires separate authorization.
// dark: #10349. Generic online recovery remains disabled.
#[allow(dead_code)]
pub(crate) fn receipt(
    root: &Path,
    release: &ReleaseSecurityPolicy,
    origin: &VerifiedFormalReadAnchorV1,
    terminal: &VerifiedFormalReadAnchorV1,
    pins: &[PinnedControl<'_>],
    command: &ControlProofV1,
) -> Result<ControlReceipt, String> {
    check_proof_size(command)?;
    if !(1..=MAX_OPERATIONS).contains(&pins.len())
        || terminal.head().record().position != 1 + pins.len() as u64
        || pins.iter().any(|pin| pin.proof_digest.len() != 64)
    {
        return Err("control reopen requires a bounded pin per publication".into());
    }
    crate::controlled_live_config::require_private_owned(root, true)?;
    let _lock = restoration::lock_writer(root, false)?;
    match std::fs::symlink_metadata(root.join("pending.cbor")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err("control reopen requires resolved pending state".into()),
    }
    let (before, mut bootstrap) = read_genesis(root, release, origin)?;
    let mut parent = origin.clone();
    let mut run = None;
    let mut cuts = Vec::new();
    for (i, pin) in pins.iter().enumerate() {
        let position = 2 + i as u64;
        let original = pin.original;
        input::verify(parent.head(), &original.context.committed_actions)?;
        let (candidate, proof) = read_published_candidate_at(root, position)?
            .ok_or("control successor publication missing")?;
        if proof_digest(&proof)? != pin.proof_digest
            || proof.decision.record.schema_version != 3
            || candidate.branch != FormalCompletionBranchV1::Normal
        {
            return Err("control successor differs from pinned proof".into());
        }
        let record = &proof.decision.record;
        let preview = ControlPreview {
            parent: parent.head().head(),
            payload_digest: record.payload_digest.clone(),
            action_root: record.action_root.clone(),
            journal_root: record
                .artifact_roots
                .get(&ArtifactRole::Journal)
                .ok_or("control journal absent")?
                .clone(),
            event_root: record.event_root.clone(),
            after_state_root: record.after_state_root.clone(),
        };
        // Borrow the preceding private replay before consuming it below.
        // The Node context is independently checked on every iteration.
        let expected = restored_control_body(
            &parent,
            &bootstrap,
            original,
            &before,
            release,
            &preview,
            run.as_ref(),
        )?;
        let (head, next) = replay_publication(
            parent.authority(),
            parent.head(),
            &before,
            run,
            position,
            &candidate,
            &proof,
        )?;
        let boundary = verify_boundary(&before, original, &candidate, &next, &expected)?;
        cuts.resize(next.positions().len(), head.head());
        parent = parent
            .after_verified_commit(parent.authority().clone(), head)
            .map_err(|e| e.to_string())?;
        if i + 1 == pins.len() {
            if parent.checkpoint() != terminal.checkpoint()
                || parent.head().record() != terminal.head().record()
            {
                return Err("control successor checkpoint differs".into());
            }
            return RecoveredControls {
                run: next,
                cuts,
                terminal_digest: proof_digest(&proof)?,
            }
            .receipt(command, pin.proof_digest);
        }
        // Continue the same bounded detached replay. No control-bearing
        // snapshot becomes a World, including at intermediate positions.
        bootstrap = boundary;
        run = Some(next);
    }
    Err("empty control history".into())
}

fn verify_boundary(
    before: &World,
    original: &NodeLocalExecutionContinuation,
    candidate: &FormalCandidateMaterialV1,
    run: &DetachedControlJournal,
    expected: &FormalFrozenBodyV1,
) -> Result<NodeExecutionBootstrap, String> {
    let record = &candidate.candidate.record;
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

    let frozen = candidate
        .frozen
        .as_ref()
        .ok_or("missing control Frozen certificate")?;
    let material = candidate
        .frozen_material
        .as_ref()
        .ok_or("missing control Frozen original")?;
    if &frozen.reservation.body != expected {
        return Err("control publication differs from original Node request".into());
    }
    verify_frozen_material(expected, material).map_err(|e| e.to_string())?;

    // A frozen placeholder Result cannot justify a later Node transition.
    // Recompute both artifacts rather than trusting the next input to supply
    // its own predecessor execution hash.
    let (result, effect) = execution_result(before, original, record, run.journal())?;
    let effect_ref = result
        .external_effect_ref
        .as_deref()
        .ok_or("control effect absent")?;
    if capture::object(&candidate.material, &record.result_root)? != to_cbor(&result)?
        || capture::object(&candidate.material, effect_ref)? != effect
    {
        return Err("control execution result or effect differs from replay".into());
    }
    Ok(NodeExecutionBootstrap {
        height: original.context.height,
        consensus_block_hash: original.context.node_block_hash.clone(),
        execution_block_hash: result.execution_block_hash,
        execution_state_root: record.after_state_root.clone(),
    })
}

/// Same execution identity as controlled_live_package::validate_transition.
/// The control input grammar is checked separately by restored_control_body.
pub(super) fn execution_result(
    before: &World,
    original: &NodeLocalExecutionContinuation,
    record: &CanonicalRecordV1,
    journal: &Journal,
) -> Result<(ExecutionBridgeRecord, Vec<u8>), String> {
    result_for_roots(
        before,
        original,
        &record.before_state_root,
        &record.after_state_root,
        record
            .artifact_roots
            .get(&ArtifactRole::Journal)
            .ok_or("control journal absent")?
            .clone(),
        journal,
    )
}

pub(super) fn result_for_roots(
    before: &World,
    original: &NodeLocalExecutionContinuation,
    before_root: &str,
    after_root: &str,
    journal_root: String,
    journal: &Journal,
) -> Result<(ExecutionBridgeRecord, Vec<u8>), String> {
    let ctx = &original.context;
    let effect = to_cbor(
        build_execution_external_effect_materialization_with_pre_step_root(
            before,
            ctx,
            Some(before_root),
        )?,
    )?;
    let execution_hash = blake3_hex(&to_cbor(ExecutionHashPayload {
        world_id: &ctx.world_id,
        height: ctx.height,
        prev_execution_block_hash: original
            .predecessor_execution_block_hash
            .as_deref()
            .ok_or("control execution predecessor absent")?,
        execution_state_root: after_root,
        journal_len: journal.len(),
    })?);
    let result = ExecutionBridgeRecord::new_v3(
        ctx.world_id.clone(),
        ctx.height,
        Some(ctx.node_block_hash.clone()),
        original.predecessor_node_block_hash.clone(),
        ctx.proposer_id.clone(),
        ctx.action_root.clone(),
        execution_hash,
        after_root.to_owned(),
        journal.len(),
        after_root.to_owned(),
        journal_root,
        Some(blake3_hex(&effect)),
        None,
        ctx.committed_at_unix_ms,
    );
    Ok((result, effect))
}

pub(in super::super) fn read_genesis(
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
