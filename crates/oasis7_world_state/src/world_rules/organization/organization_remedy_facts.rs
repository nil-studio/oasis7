//! Borrowed remedies, evidence and ownership facts with ordered case effects.
use super::*;
use facts::{staged_asset, staged_receipt};
use successor_facts::{current_owner, in_alliance};

type Result<T> = availability_work::Result<T>;

fn case_change<'a>(
    stage: &'a OrganizationActivityStage<'a>,
    key: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<&'a OrganizationCaseChange>> {
    meter.charge(1, key.len())?;
    Ok(match stage {
        OrganizationActivityStage::Case(delta) if delta.case_key == key => Some(&delta.change),
        _ => None,
    })
}

#[derive(Clone, Copy)]
pub(super) struct RemedyView<'a> {
    pub(super) row: &'a OrganizationRemedyRequestV1,
    pub(super) outcome: Option<RemedyOutcome>,
}

impl<'a> CaseView<'a> {
    fn remedy_row(
        self,
        case_key: &str,
        request: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<(Option<usize>, RemedyView<'a>)>> {
        let mut resolution = None;
        for (position, stage) in self.after_open.iter().enumerate().rev() {
            meter.charge(1, request.len())?;
            match case_change(stage, case_key, meter)? {
                Some(OrganizationCaseChange::Remedy(change)) if change.request_key == request => {
                    return Ok(Some((
                        Some(position),
                        RemedyView {
                            row: &change.row,
                            outcome: resolution.or(change.row.outcome),
                        },
                    )));
                }
                Some(OrganizationCaseChange::Resolution(change))
                    if change.request_key == request && resolution.is_none() =>
                {
                    resolution = Some(change.outcome);
                }
                _ => {}
            }
        }
        meter.lookup(self.row.remedies.len(), request.len())?;
        Ok(self.row.remedies.get(request).map(|row| {
            (
                None,
                RemedyView {
                    row,
                    outcome: resolution.or(row.outcome),
                },
            )
        }))
    }

    pub(super) fn remedy(
        self,
        case_key: &str,
        request: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<RemedyView<'a>>> {
        Ok(self
            .remedy_row(case_key, request, meter)?
            .map(|(_, row)| row))
    }

    pub(super) fn for_each_remedy(
        self,
        case_key: &str,
        meter: &mut Meter<'_>,
        mut visit: impl FnMut(RemedyView<'a>, &mut Meter<'_>) -> Result<bool>,
    ) -> Result<bool> {
        meter.scan(self.row.remedies.len())?;
        for key in self.row.remedies.keys() {
            let row = self.remedy(case_key, key, meter)?.expect("stored remedy");
            if visit(row, meter)? {
                return Ok(true);
            }
        }
        for (position, stage) in self.after_open.iter().enumerate() {
            if let Some(OrganizationCaseChange::Remedy(change)) =
                case_change(stage, case_key, meter)?
            {
                let key = &change.request_key;
                meter.lookup(self.row.remedies.len(), key.len())?;
                if self.row.remedies.contains_key(key) {
                    continue;
                }
                let (current, view) = self
                    .remedy_row(case_key, key, meter)?
                    .expect("staged remedy");
                if current == Some(position) && visit(view, meter)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(super) fn for_each_quarantine(
        self,
        case_key: &str,
        meter: &mut Meter<'_>,
        mut visit: impl FnMut(&str, &mut Meter<'_>) -> Result<bool>,
    ) -> Result<bool> {
        for item in &self.row.quarantined_scope_refs {
            meter.charge(1, 0)?;
            if visit(item, meter)? {
                return Ok(true);
            }
        }
        for stage in self.after_open {
            if let Some(OrganizationCaseChange::Resolution(change)) =
                case_change(stage, case_key, meter)?
            {
                for item in &change.quarantine_additions {
                    meter.charge(1, 0)?;
                    if visit(item, meter)? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    pub(super) fn any_handoff_scope(
        self,
        case_key: &str,
        meter: &mut Meter<'_>,
        mut satisfies: impl FnMut(&str, &mut Meter<'_>) -> Result<bool>,
    ) -> Result<bool> {
        'scopes: for scope in self.handoff_scope_refs {
            meter.charge(1, scope.len())?;
            for stage in self.after_handoff {
                if let Some(OrganizationCaseChange::Resolution(change)) =
                    case_change(stage, case_key, meter)?
                    && let Some(reclaim) = &change.reclaim
                {
                    if reclaim.clears_handoff {
                        return Ok(false);
                    }
                    meter.lookup(change.supported_scope_refs.len(), scope.len())?;
                    if change.supported_scope_refs.contains(scope) {
                        continue 'scopes;
                    }
                }
            }
            if satisfies(scope, meter)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

pub(super) fn asset<'a>(
    facts: CaseFacts<'a>,
    key: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<&'a OrganizationManifestAssetV1>> {
    if let Some(row) = staged_asset(facts.read, key, meter)? {
        return Ok(Some(row));
    }
    let Some(continuity) = facts.continuity else {
        return Ok(None);
    };
    meter.lookup(continuity.assets.len(), key.len())?;
    Ok(continuity.assets.get(key))
}

fn any_asset<'a>(
    facts: CaseFacts<'a>,
    meter: &mut Meter<'_>,
    mut visit: impl FnMut(&'a OrganizationManifestAssetV1, &mut Meter<'_>) -> Result<bool>,
) -> Result<bool> {
    if let Some(continuity) = facts.continuity {
        meter.scan(continuity.assets.len())?;
        for (key, row) in &continuity.assets {
            if visit(staged_asset(facts.read, key, meter)?.unwrap_or(row), meter)? {
                return Ok(true);
            }
        }
    }
    for prior in facts.read.staged_registrations(meter)? {
        meter.charge(1, 0)?;
        if let OrganizationRegistrationChange::Enable { assets, .. } = &prior.change {
            for (key, _) in assets {
                meter.charge(1, key.len())?;
                if visit(
                    staged_asset(facts.read, key, meter)?.expect("staged enable asset"),
                    meter,
                )? {
                    return Ok(true);
                }
            }
        }
    }
    for stage in facts.read.activity {
        meter.charge(1, 0)?;
        if let OrganizationActivityStage::Asset { key, .. } = stage
            && visit(
                staged_asset(facts.read, key, meter)?.expect("staged asset"),
                meter,
            )?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn known_evidence(
    facts: CaseFacts<'_>,
    case: CaseView<'_>,
    case_key: &str,
    reference: &str,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    meter.charge(3, reference.len().saturating_mul(3))?;
    if [
        case.row.case_id.as_str(),
        &case.row.registration_receipt,
        &case.row.manifest_root,
    ]
    .contains(&reference)
        || case.has_stage_receipt(case_key, "", reference, meter)?
    {
        return Ok(true);
    }
    if let Some(asset) = asset(facts, reference, meter)? {
        meter.lookup(case.row.manifest_asset_refs.len(), asset.asset_ref.len())?;
        if case.row.manifest_asset_refs.contains(&asset.asset_ref) {
            return Ok(true);
        }
    }
    let organization = &case.row.organization_id;
    if staged_receipt(facts.read, organization, reference, meter)?.is_some() {
        return Ok(true);
    }
    if let Some(continuity) = facts.continuity {
        meter.lookup(continuity.activity_receipts.len(), organization.len())?;
        if let Some(rows) = continuity.activity_receipts.get(organization) {
            meter.lookup(rows.len(), reference.len())?;
            if rows.contains_key(reference) {
                return Ok(true);
            }
        }
    }
    let mut found = false;
    facts
        .read
        .for_each_receipt(facts.manifest_rules, meter, |_, row, meter| {
            meter.charge(2, reference.len().saturating_mul(2))?;
            found = row.request_id == reference || row.result_id == reference;
            Ok(found)
        })?;
    Ok(found)
}

pub(super) fn requester_affected(
    facts: CaseFacts<'_>,
    case: CaseView<'_>,
    actor: &str,
    kind: RemedyKind,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    meter.lookup(facts.read.world.agents.len(), actor.len())?;
    if !facts.read.world.agents.contains_key(actor) {
        return Ok(false);
    }
    let organization = &case.row.organization_id;
    match kind {
        RemedyKind::Reclaim => {
            meter.lookup(facts.read.world.alliances.len(), organization.len())?;
            meter.charge(1, actor.len())?;
            Ok(facts
                .read
                .world
                .alliances
                .get(organization)
                .is_some_and(|alliance| alliance.formed_by_agent_id == actor))
        }
        RemedyKind::Appeal => {
            if in_alliance(facts, organization, actor, meter)? {
                return Ok(true);
            }
            any_asset(facts, meter, |row, meter| {
                meter.charge(1, organization.len().saturating_add(actor.len()))?;
                Ok(row.organization_id == *organization && row.contributor_id == actor)
            })
        }
    }
}

fn blocked() -> Failure {
    invalid("organization_remedy_review_blocked").into()
}

/// Visit the exact recognized disputed-party sources without cloning names.
fn parties(
    facts: CaseFacts<'_>,
    case: CaseView<'_>,
    case_key: &str,
    remedy: &OrganizationRemedyRequestV1,
    receipt: &WorldRuleReceiptV1,
    meter: &mut Meter<'_>,
    mut visit: impl FnMut(&str, &mut Meter<'_>) -> Result<()>,
) -> Result<()> {
    let id = &case.row.case_id;
    meter.charge(1, id.len())?;
    match &receipt.command {
        WorldRuleCommandV1::OrganizationContinuity {
            command:
                Command::CommitHandoff {
                    case_id,
                    candidate_id,
                    ..
                }
                | Command::SubmitSuccessor {
                    case_id,
                    candidate_id,
                    ..
                },
        } if case_id == id => visit(candidate_id, meter)?,
        WorldRuleCommandV1::OrganizationContinuity {
            command:
                Command::SettleEstateAsset {
                    case_id,
                    asset_ref,
                    allocations,
                    ..
                },
        } if case_id == id => {
            meter.lookup(case.row.manifest_asset_refs.len(), asset_ref.len())?;
            if !case.row.manifest_asset_refs.contains(asset_ref) {
                return Err(blocked());
            }
            meter.scan(allocations.len())?;
            for recipient in allocations.keys() {
                visit(recipient, meter)?;
            }
            if let Some(asset) = asset(facts, asset_ref, meter)? {
                visit(&asset.contributor_id, meter)?;
            }
        }
        WorldRuleCommandV1::OrganizationContinuity {
            command: Command::AdvanceDisposition { case_id, .. },
        } if case_id == id => {
            meter.scan(case.recipients.len())?;
            for recipient in case.recipients {
                visit(recipient, meter)?;
            }
            case.for_each_candidate_key(case_key, meter, |key, _, meter| visit(key, meter))?;
            any_asset(facts, meter, |asset, meter| {
                meter.lookup(case.row.manifest_asset_refs.len(), asset.asset_ref.len())?;
                if case.row.manifest_asset_refs.contains(&asset.asset_ref) {
                    visit(&asset.contributor_id, meter)?;
                }
                Ok(false)
            })?;
        }
        WorldRuleCommandV1::OrganizationContinuity {
            command:
                Command::PublishNotice {
                    case_id,
                    recipient_ids,
                    ..
                },
        } if case_id == id => {
            meter.scan(recipient_ids.len())?;
            for id in recipient_ids {
                visit(id, meter)?;
            }
        }
        WorldRuleCommandV1::OrganizationContinuity {
            command:
                Command::ResolveRemedy {
                    case_id,
                    request_id,
                    ..
                },
        } if case_id == id => {
            let prior = case
                .remedy(case_key, request_id, meter)?
                .ok_or_else(blocked)?;
            visit(&prior.row.requester_id, meter)?;
        }
        _ => return Err(blocked()),
    }
    visit(&receipt.actor_id, meter)?;
    visit(&remedy.requester_id, meter)?;
    if let Some(id) = case.handoff_candidate_id {
        visit(id, meter)?;
    }
    Ok(())
}

pub(super) fn independent_adjudicator(
    facts: CaseFacts<'_>,
    case: CaseView<'_>,
    case_key: &str,
    remedy: &OrganizationRemedyRequestV1,
    adjudicator: &str,
    meter: &mut Meter<'_>,
) -> Result<()> {
    let mut disputed = None;
    facts
        .read
        .for_each_receipt(facts.read.rules, meter, |key, row, meter| {
            meter.charge(3, remedy.fact_ref.len().saturating_mul(3))?;
            if (key == remedy.fact_ref
                || row.request_id == remedy.fact_ref
                || row.result_id == remedy.fact_ref)
                && disputed.replace(row).is_some()
            {
                return Err(blocked());
            }
            Ok(false)
        })?;
    let receipt = disputed.ok_or_else(blocked)?;
    parties(
        facts,
        case,
        case_key,
        remedy,
        receipt,
        meter,
        |party, meter| {
            meter.charge(1, adjudicator.len())?;
            if party == adjudicator {
                Err(blocked())
            } else {
                Ok(())
            }
        },
    )?;
    let own = current_owner(facts, adjudicator, meter)?.ok_or_else(blocked)?;
    parties(
        facts,
        case,
        case_key,
        remedy,
        receipt,
        meter,
        |party, meter| {
            let other = current_owner(facts, party, meter)?.ok_or_else(blocked)?;
            meter.charge(
                2,
                own.primary_agent_id
                    .len()
                    .saturating_add(own.player_id.len()),
            )?;
            if other.primary_agent_id == own.primary_agent_id || other.player_id == own.player_id {
                return Err(blocked());
            }
            Ok(())
        },
    )
}
