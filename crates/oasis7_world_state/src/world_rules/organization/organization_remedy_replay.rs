//! The original remedy selectors with sparse, funded updates.
use super::*;
use crate::world_rules::availability_work::allocation_limit;
use oasis7_proto::memory_budget::requested_btree_bytes;
use reducer::{case_manifest, checked_case, registration_for_case};
use registration::check_approval;
use remedy_facts::{independent_adjudicator, known_evidence, requester_affected};

type Result<T> = availability_work::Result<T>;

fn fund_set(scope: &BTreeSet<String>, meter: &mut Meter<'_>, funding: &mut Funding) -> Result<()> {
    funding.add(
        meter,
        requested_btree_bytes::<String, ()>(scope.len()).ok_or_else(allocation_limit)?,
    )?;
    for item in scope {
        funding.add(meter, item.len())?;
    }
    Ok(())
}

pub(super) fn submit(
    facts: CaseFacts<'_>,
    request: CaseRequest<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationCaseChange> {
    let Command::SubmitRemedy {
        case_id,
        expected_revision,
        request_id,
        kind,
        scope_refs,
        fact_ref,
        evidence_refs,
    } = request.subject()
    else {
        unreachable!("submit remedy command")
    };
    let case = checked_case(facts, case_id, *expected_revision, meter)?;
    let registration = registration_for_case(facts, case, meter)?;
    case_manifest(facts, case, registration, meter)?;
    let invalid_content = || invalid("organization_remedy_evidence_or_scope_invalid");
    if request_id.is_empty() || request_id.len() > 128 || scope_refs.is_empty() {
        return Err(invalid_content().into());
    }
    for scope in scope_refs {
        meter.charge(1, case_id.len().saturating_add("case:".len()))?;
        if scope.strip_prefix("case:") != Some(case_id.as_str()) {
            meter.lookup(case.row.manifest_asset_refs.len(), scope.len())?;
            if !case.row.manifest_asset_refs.contains(scope) {
                return Err(invalid_content().into());
            }
        }
    }
    if fact_ref.is_empty() || evidence_refs.is_empty() || evidence_refs.len() > 32 {
        return Err(invalid_content().into());
    }
    for evidence in evidence_refs.iter().chain(std::iter::once(fact_ref)) {
        if !known_evidence(facts, case, case_id, evidence, meter)? {
            return Err(invalid_content().into());
        }
    }
    if !requester_affected(facts, case, request.actor, *kind, meter)? {
        return Err(invalid("organization_remedy_requester_not_affected").into());
    }
    if case.remedy(case_id, request_id, meter)?.is_some() {
        return Err(invalid("organization_remedy_request_duplicate").into());
    }
    let mut case_pending = 0;
    let mut actor_pending = 0;
    if case.for_each_remedy(case_id, meter, |remedy, meter| {
        if remedy.outcome.is_none() {
            case_pending += 1;
            meter.charge(1, request.actor.len())?;
            actor_pending += usize::from(remedy.row.requester_id == request.actor);
        }
        Ok(case_pending >= MAX_ACTIVE_REMEDIES_PER_CASE
            || actor_pending >= MAX_ACTIVE_REMEDIES_PER_ACTOR)
    })? {
        return Err(invalid("organization_remedy_capacity_exhausted").into());
    }
    let (clock, _) = facts.clock(registration, &case.row.organization_id, request.now, meter)?;
    funding.add(
        meter,
        checked_sum(&[
            size_of::<OrganizationRemedyRequestV1>(),
            request_id.len(),
            request_id.len(),
            request.actor.len(),
            fact_ref.len(),
            request.key.len(),
            size_of::<String>()
                .checked_mul(evidence_refs.len())
                .ok_or_else(allocation_limit)?,
        ])?,
    )?;
    fund_set(scope_refs, meter, funding)?;
    for evidence in evidence_refs {
        funding.add(meter, evidence.len())?;
    }
    Ok(OrganizationCaseChange::Remedy(OrganizationRemedyChange {
        request_key: request_id.clone(),
        row: Box::new(OrganizationRemedyRequestV1 {
            request_id: request_id.clone(),
            requester_id: request.actor.to_owned(),
            kind: *kind,
            scope_refs: scope_refs.clone(),
            fact_ref: fact_ref.clone(),
            evidence_refs: evidence_refs.clone(),
            admitted_at_clock: clock,
            deadline_clock: clock.saturating_add(ORGANIZATION_APPEAL_TICKS_V1),
            outcome: None,
            supported_scope_refs: BTreeSet::new(),
            adjudication_ref: None,
            resolved_by: None,
        }),
        revision: case.revision.saturating_add(1),
        stage_receipt: request.key.to_owned(),
    }))
}

fn reclaim(
    case: CaseView<'_>,
    case_key: &str,
    remedy: &OrganizationRemedyRequestV1,
    registration: &OrganizationRegistrationV1,
    supported: &BTreeSet<String>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationReclaimChange> {
    meter.charge(1, registration.founder_id.len())?;
    if remedy.requester_id != registration.founder_id {
        return Err(invalid("organization_reclaim_requires_current_founder").into());
    }
    let phase = if case.phase == OrganizationContinuityPhaseV1::Notice {
        OrganizationContinuityPhaseV1::Cancelled
    } else {
        OrganizationContinuityPhaseV1::Protected
    };
    let mut all = false;
    for item in supported {
        meter.charge(1, case.row.case_id.len().saturating_add("case:".len()))?;
        if item.strip_prefix("case:") == Some(case.row.case_id.as_str()) {
            all = true;
            break;
        }
    }
    let clears_handoff = all
        || !case.any_handoff_scope(case_key, meter, |scope, meter| {
            meter.lookup(supported.len(), scope.len())?;
            Ok(!supported.contains(scope))
        })?;
    let unappoint = if clears_handoff {
        case.handoff_candidate_id
    } else {
        None
    };
    funding.add(meter, unappoint.map_or(0, str::len))?;
    Ok(OrganizationReclaimChange {
        phase,
        clears_handoff,
        unappoint: unappoint.map(str::to_owned),
    })
}

fn quarantine_additions(
    case: CaseView<'_>,
    case_key: &str,
    scope: &BTreeSet<String>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<BTreeSet<String>> {
    let known = |reference: &str, meter: &mut Meter<'_>| {
        case.for_each_quarantine(case_key, meter, |prior, meter| {
            meter.charge(1, reference.len())?;
            Ok(prior == reference)
        })
    };
    let mut added = 0;
    for reference in scope {
        added += usize::from(!known(reference, meter)?);
    }
    funding.add(
        meter,
        requested_btree_bytes::<String, ()>(added).ok_or_else(allocation_limit)?,
    )?;
    let mut additions = BTreeSet::new();
    for reference in scope {
        if !known(reference, meter)? {
            meter.lookup(additions.len(), reference.len())?;
            funding.add(meter, reference.len())?;
            additions.insert(reference.clone());
        }
    }
    Ok(additions)
}

pub(super) fn resolve(
    facts: CaseFacts<'_>,
    request: CaseRequest<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationCaseChange> {
    let Command::ResolveRemedy {
        case_id,
        expected_revision,
        request_id,
        outcome,
        supported_scope_refs,
        adjudication_ref,
        governance_proposal_key,
    } = request.subject()
    else {
        unreachable!("resolve remedy command")
    };
    // Cancelled cases retain their remedy rights.
    let case = facts
        .get_case(case_id, meter)?
        .ok_or_else(|| invalid("organization_continuity_case_missing"))?;
    if case.revision != *expected_revision || case.phase == OrganizationContinuityPhaseV1::Resolved
    {
        return Err(invalid("organization_continuity_case_stale_or_terminal").into());
    }
    let registration = registration_for_case(facts, case, meter)?;
    let remedy = case
        .remedy(case_id, request_id, meter)?
        .ok_or_else(|| invalid("organization_remedy_missing"))?;
    let invalid_adjudication = || invalid("organization_remedy_adjudication_invalid");
    let supported = matches!(
        outcome,
        RemedyOutcome::Supported | RemedyOutcome::PartiallySupported
    );
    meter.lookup(registration.remedy_adjudicators.len(), request.actor.len())?;
    meter.charge(2, request.actor.len().saturating_mul(2))?;
    if remedy.outcome.is_some()
        || !registration.remedy_adjudicators.contains(request.actor)
        || !facts.controller(registration, request.actor, meter)?
        || request.actor == remedy.row.requester_id
        || case.handoff_candidate_id == Some(request.actor)
        || adjudication_ref.is_empty()
        || !known_evidence(facts, case, case_id, adjudication_ref, meter)?
    {
        return Err(invalid_adjudication().into());
    }
    for item in supported_scope_refs {
        meter.lookup(remedy.row.scope_refs.len(), item.len())?;
        if !remedy.row.scope_refs.contains(item) {
            return Err(invalid_adjudication().into());
        }
    }
    if supported && supported_scope_refs.is_empty() {
        return Err(invalid_adjudication().into());
    }
    independent_adjudicator(facts, case, case_id, remedy.row, request.actor, meter)?;
    check_approval(
        facts.read,
        request.actor,
        request.command,
        governance_proposal_key,
        meter,
    )?;
    let reclaim = if supported
        && remedy.row.kind == RemedyKind::Reclaim
        && case.phase != OrganizationContinuityPhaseV1::Cancelled
    {
        Some(reclaim(
            case,
            case_id,
            remedy.row,
            registration,
            supported_scope_refs,
            meter,
            funding,
        )?)
    } else {
        None
    };
    fund_set(supported_scope_refs, meter, funding)?;
    funding.add(
        meter,
        checked_sum(&[
            request_id.len(),
            adjudication_ref.len(),
            request.key.len(),
            request.key.len(),
        ])?,
    )?;
    let quarantine_additions = if supported {
        quarantine_additions(case, case_id, supported_scope_refs, meter, funding)?
    } else {
        BTreeSet::new()
    };
    Ok(OrganizationCaseChange::Resolution(
        OrganizationRemedyResolution {
            request_key: request_id.clone(),
            outcome: *outcome,
            supported_scope_refs: supported_scope_refs.clone(),
            quarantine_additions,
            adjudication_ref: adjudication_ref.clone(),
            reclaim,
            revision: case.revision.saturating_add(1),
            stage_receipt: request.key.to_owned(),
            resolved_by: request.key.to_owned(),
        },
    ))
}
