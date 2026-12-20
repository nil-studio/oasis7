//! Check the existing signed governance certificate against the historical
//! pre-application World. No certificate is built from Applied metadata.
use super::*;

#[path = "activation_module_changes.rs"]
pub(super) mod module_changes;
pub(super) use module_changes::{BoundedModuleChanges, manifest_json_matches_typed};

pub(super) fn check<'a, C: FnMut() -> bool>(
    core: &Core,
    input: &'a Evidence<'_>,
    reader: &PlanReader,
    limits: &mut Limits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(RuleHashV1, Reference, BoundedModuleChanges<'a>)> {
    let (approved, commitment, changes) =
        check_with_optional_reader(core, input, Some(reader), limits, ctx)?;
    Ok((
        approved,
        commitment.ok_or(Invalid("missing plan reference"))?,
        changes,
    ))
}

pub(super) fn check_without_plan<'a, C: FnMut() -> bool>(
    core: &Core,
    input: &'a Evidence<'_>,
    limits: &mut Limits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(RuleHashV1, BoundedModuleChanges<'a>)> {
    let (approved, _, changes) = check_with_optional_reader(core, input, None, limits, ctx)?;
    Ok((approved, changes))
}

pub(in crate::world) fn ensure_no_governed_plan_carrier<C: FnMut() -> bool>(
    manifest: &crate::Manifest,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    use oasis7_wasm_abi::rule_plan::{GOVERNED_EXECUTION_VERSION_SPECS_V1, RulePlanCarrierKindV1};
    ctx.charge_work(4, 64)?;
    let Some(object) = manifest.content.as_object() else {
        return Ok(());
    };
    for spec in GOVERNED_EXECUTION_VERSION_SPECS_V1 {
        let RulePlanCarrierKindV1::ContentAddressedRefV1 = spec.carrier;
        for name in object.keys() {
            ctx.charge_work(1, spec.manifest_field.len() as u64)?;
            if name == spec.manifest_field {
                return Err(Invalid("unexpected rule plan carrier in native manifest"));
            }
        }
    }
    Ok(())
}

fn check_with_optional_reader<'a, C: FnMut() -> bool>(
    core: &Core,
    input: &'a Evidence<'_>,
    reader: Option<&PlanReader>,
    limits: &mut Limits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(RuleHashV1, Option<Reference>, BoundedModuleChanges<'a>)> {
    let bytes = input.governance_receipt;
    core.governance_receipt_ref
        .check(bytes, limits.receipt_bytes, ctx)?;
    // The typed reader preflights the original and compares the canonical
    // encoding on the same context. Keep its owner through the last check.
    let owner = ctx.decode_governance_certificate(bytes).map_err(|error| {
        use oasis7_world_state::control_page_cbor::ControlPageError;
        match error {
            ControlPageError::Invalid("Action original encoding") => {
                Invalid("governance certificate shape")
            }
            ControlPageError::Invalid("noncanonical control bytes") => {
                Invalid("noncanonical governance certificate")
            }
            other => StageError::Control(other),
        }
    })?;
    let cert: &GovernanceFinalityCertificate = &owner;
    if cert.signatures.is_empty()
        || cert.signatures.keys().any(|v| !id(v))
        || (cert.threshold != 0 && cert.threshold != cert.effective_min_unique_signers())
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
            cert,
            snapshot,
            &mut work,
        );
        work.finish(result)?;
    }
    // The approved digest can include module_changes. Strip only a parsed,
    // bounded non-gameplay/non-legacy-storage change set, matching prepare_proposal_with_finality.
    let applied_hash = if let Some(applied) = applied_projection(&proposal.manifest)? {
        manifest_hash(&applied, remaining, ctx)?
    } else {
        approved_hash
    };
    let changes = module_changes::parse_and_verify_bounded_module_changes(
        &proposal.manifest,
        &proposal.author,
        world,
        input.after,
        remaining,
        ctx,
    )?;
    let GovernanceEvent::Applied {
        proposal_id,
        manifest_hash: Some(recorded),
        consensus_height: Some(height),
        threshold: Some(threshold),
        signer_node_ids,
    } = publication(
        world,
        input.after,
        proposal.id,
        &changes,
        applied_hash,
        remaining,
        ctx,
    )?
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
    let commitment = if let Some(reader) = reader {
        let submitted = reader.reference(&proposal.manifest, ctx)?;
        let applied = reader.reference(input.after.manifest(), ctx)?;
        if submitted.byte_length != applied.byte_length || submitted.digest != applied.digest {
            return Err(Invalid("plan commitment changed during publication"));
        }
        Some(submitted)
    } else {
        ensure_no_governed_plan_carrier(&proposal.manifest, ctx)?;
        ensure_no_governed_plan_carrier(input.after.manifest(), ctx)?;
        None
    };
    Ok((approved_hash, commitment, changes))
}

fn publication<'a, C: FnMut() -> bool>(
    before: &World,
    after: &'a World,
    proposal_id: crate::ProposalId,
    changes: &BoundedModuleChanges<'_>,
    expected: RuleHashV1,
    remaining: &mut u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<&'a GovernanceEvent> {
    use crate::WorldEventBody;
    ctx.charge_work(4, 0)?;
    let k = changes.event_count();
    let tail_len = k + 2;
    let all_events = after.journal.events.as_slice();
    if all_events.len() < tail_len {
        return Err(Invalid("missing publication events"));
    }
    let split = all_events.len() - tail_len;
    let prefix = &all_events[..split];
    let module_events = &all_events[split..split + k];
    let update = &all_events[split + k];
    let applied = &all_events[split + k + 1];

    let (first, mut cursor, mut era) =
        World::preview_next_event_id(before.next_event_id, before.next_event_id_era);
    let wrong_predecessor = |event: &crate::WorldEvent| {
        event.id == 0
            || event.time > before.state.time
            || (first == 1 && before.next_event_id_era == 0)
            || World::preview_next_event_id(event.id, 0).1 != first
    };
    if before.next_event_id == 0
        || before.journal.events.last().is_some_and(wrong_predecessor)
        || prefix.last().is_some_and(wrong_predecessor)
    {
        return Err(Invalid("publication boundary mismatch"));
    }

    let mut expected_id = first;
    for (idx, event) in all_events[split..].iter().enumerate() {
        if idx > 0 {
            ctx.charge_work(1, 16)?;
            let (id, next_id, next_era) = World::preview_next_event_id(cursor, era);
            expected_id = id;
            cursor = next_id;
            era = next_era;
        }
        if event.id != expected_id || event.time != before.state.time || event.caused_by.is_some() {
            return Err(Invalid("publication boundary mismatch"));
        }
    }
    if era == u64::MAX
        || (after.next_event_id_era, after.next_event_id) != (era, cursor)
        || after.next_proposal_id_era != 0
        || after.next_proposal_id != before.next_proposal_id
        || before.state.time != after.state.time
    {
        return Err(Invalid("publication boundary mismatch"));
    }

    if k > 0 {
        module_changes::verify_published_module_events(module_events, proposal_id, changes, ctx)?;
    }

    let (WorldEventBody::ManifestUpdated(change), WorldEventBody::Governance(event)) =
        (&update.body, &applied.body)
    else {
        return Err(Invalid("unexpected publication events"));
    };
    if Hash32::hex(&change.manifest_hash)?.0 != expected
        || manifest_hash(&change.manifest, remaining, ctx)? != expected
    {
        return Err(Invalid("publication manifest mismatch"));
    }
    Ok(event)
}

// The ordinary change validator can scan gameplay slots and decode historical
// storage components. Admit only bounded non-Gameplay / non-legacy-storage
// module change sets after charging the submitted manifest.
pub(super) fn applied_projection(
    manifest: &crate::Manifest,
) -> Result<Option<impl Serialize + '_>> {
    use serde_json::Value;
    let crate::Manifest { version, content } = manifest;
    let Some(map) = content.as_object() else {
        return Ok(None);
    };
    match map.get("module_changes") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(fields))
            if module_changes::validate_module_changes_fields(fields).is_some() =>
        {
            Ok(Some(AppliedManifest {
                version: *version,
                content: AppliedContent(map),
            }))
        }
        _ => Err(Invalid(
            "module changes require a bounded publication projection",
        )),
    }
}

// Borrow the original values, including any nested module_changes. The
// locked serde_json Map is sorted, so skipping one top-level entry preserves
// the order of Manifest::without_module_changes. Keep its exact wire shape.
#[derive(Serialize)]
struct AppliedManifest<'a> {
    version: u64,
    content: AppliedContent<'a>,
}

struct AppliedContent<'a>(&'a serde_json::Map<String, serde_json::Value>);

impl Serialize for AppliedContent<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        // Only constructed after finding the entry and checking its shape.
        let mut out = serializer.serialize_map(Some(self.0.len() - 1))?;
        for (key, value) in self.0 {
            if key != "module_changes" {
                out.serialize_entry(key, value)?;
            }
        }
        out.end()
    }
}
