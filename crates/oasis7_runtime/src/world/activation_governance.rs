//! Check the existing signed governance certificate against the historical
//! pre-application World. No certificate is built from Applied metadata.
use super::*;

pub(super) fn check<C: FnMut() -> bool>(
    core: &Core,
    input: &Evidence<'_>,
    limits: &mut Limits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<RuleHashV1> {
    let bytes = input.governance_receipt;
    core.governance_receipt_ref
        .check(bytes, limits.receipt_bytes, ctx)?;
    // Recognize only the exact canonical CBOR of the existing certificate.
    // Envelope versions with different payloads require a separate reader.
    let cert: GovernanceFinalityCertificate =
        serde_cbor::from_slice(bytes).map_err(|_| Invalid("governance certificate shape"))?;
    if cert.signatures.is_empty()
        || cert.signatures.keys().any(|v| !id(v))
        || (cert.threshold != 0 && cert.threshold != cert.effective_min_unique_signers())
        || encode_canonical_cbor(&cert).map_err(|_| Invalid("certificate encoding"))? != bytes
    {
        return Err(Invalid("noncanonical governance certificate"));
    }
    let world = input.before;
    let epoch = world.current_governance_epoch();
    // A bare decimal proposal ID cannot disambiguate reuse across eras.
    if world.next_proposal_id_era != 0
        || core.proposal_id != cert.proposal_id.to_string()
        || world.governance_finality_signer_registry().is_none()
        || cert.epoch_id != epoch
    {
        return Err(Invalid("governance proposal, epoch or registry mismatch"));
    }
    lookup(ctx, world.governance_finality_epoch_snapshots.len(), 8)?;
    let snapshot = world
        .governance_finality_epoch_snapshots
        .get(&epoch)
        .filter(|s| s.epoch_id == epoch)
        .ok_or(Invalid("missing historical finality snapshot"))?;
    lookup(ctx, world.proposals.len(), 8)?;
    let proposal = world
        .proposals
        .get(&cert.proposal_id)
        .ok_or(Invalid("missing original proposal"))?;
    let ProposalStatus::Approved {
        manifest_hash: approved,
        ..
    } = &proposal.status
    else {
        return Err(Invalid("missing governance approval"));
    };
    if proposal.id != cert.proposal_id
        || world.is_governance_emergency_brake_active()
        || proposal
            .not_before_tick
            .is_none_or(|tick| world.state.time < tick)
        || proposal.activate_epoch.is_none_or(|start| epoch < start)
    {
        return Err(Invalid("governance application unavailable"));
    }
    let remaining = &mut limits.total_manifest_bytes;
    let approved_hash = manifest_hash(&proposal.manifest, remaining, ctx)?;
    if Hash32::hex(approved)?.0 != approved_hash
        || manifest_hash(world.manifest(), remaining, ctx)? != core.base_manifest_hash.0
    {
        return Err(Invalid("governance approved or base manifest mismatch"));
    }
    {
        let mut work = FinalityAdmission::paid(ctx)?;
        let result = world.validate_finality_certificate_with_admission(
            proposal.id,
            approved,
            epoch,
            &cert,
            snapshot,
            &mut work,
        );
        work.finish(result)?;
    }
    // The approved digest can include module_changes. Strip only a parsed
    // change set, exactly like prepare_proposal_with_finality.
    let applied_hash = if strip_empty_changes(&proposal.manifest)? {
        manifest_hash(&proposal.manifest.without_module_changes()?, remaining, ctx)?
    } else {
        approved_hash
    };
    let GovernanceEvent::Applied {
        proposal_id,
        manifest_hash: Some(recorded),
        consensus_height: Some(height),
        threshold: Some(threshold),
        signer_node_ids,
    } = input.applied
    else {
        return Err(Invalid("missing original governance application"));
    };
    if applied_hash != core.new_manifest_hash.0
        || Hash32::hex(recorded)?.0 != applied_hash
        || *proposal_id != cert.proposal_id
        || *height != cert.consensus_height
        || *threshold != cert.effective_min_unique_signers()
        || !signer_node_ids.iter().eq(cert.signatures.keys())
    {
        return Err(Invalid("governance application mismatch"));
    }
    lookup(ctx, input.after.proposals.len(), 8)?;
    let published = input
        .after
        .proposals
        .get(proposal_id)
        .ok_or(Invalid("applied proposal absent from historical World"))?;
    if published.id != *proposal_id
        || !matches!(&published.status, ProposalStatus::Applied { manifest_hash } if manifest_hash == recorded)
        || manifest_hash(&published.manifest, remaining, ctx)? != approved_hash
        || manifest_hash(input.after.manifest(), remaining, ctx)? != applied_hash
    {
        return Err(Invalid("historical publication and proposal mismatch"));
    }
    Ok(approved_hash)
}

// The ordinary change validator can scan gameplay slots and decode historical
// storage components. No such scan is authorized by this evidence budget.
// Inspect at most four known empty lists after charging the submitted
// manifest. Even an unknown empty field cannot grant a no-change projection.
pub(super) fn strip_empty_changes(manifest: &crate::Manifest) -> Result<bool> {
    use serde_json::Value;
    match manifest.content.get("module_changes") {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Object(fields))
            if fields.len() <= 4
                && fields.iter().all(|(key, value)| {
                    matches!(
                        key.as_str(),
                        "register" | "activate" | "deactivate" | "upgrade"
                    ) && matches!(value, Value::Array(items) if items.is_empty())
                }) =>
        {
            Ok(true)
        }
        _ => Err(Invalid(
            "module changes require a bounded publication projection",
        )),
    }
}
