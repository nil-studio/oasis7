//! Successor and handoff decisions shared by Hot and paid case preparation.
use super::*;
use crate::world_rules::availability_work::allocation_limit;
use availability::member_matches;
use oasis7_proto::memory_budget::requested_btree_bytes;
use reducer::{case_manifest, checked_case, registration_for_case};
use registration::{check_approval, own_owner};
use successor_facts::{
    budget_matches, conflicted, current_owner, in_alliance, member_qualified, member_since,
    organization_scope_blocked, pending_remedy, positive_budget, qualified_deliveries, quarantined,
};

type Result<T> = availability_work::Result<T>;

fn list_contains(ids: &[String], id: &str, meter: &mut Meter<'_>) -> Result<bool> {
    for known in ids {
        meter.charge(1, id.len())?;
        if known == id {
            return Ok(true);
        }
    }
    Ok(false)
}

fn listed(
    registration: &OrganizationRegistrationV1,
    id: &str,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    Ok(
        list_contains(&registration.designated_successors, id, meter)?
            || list_contains(&registration.neutral_maintainers, id, meter)?,
    )
}

fn actor_exists(facts: CaseFacts<'_>, id: &str, meter: &mut Meter<'_>) -> Result<bool> {
    meter.lookup(facts.read.world.agents.len(), id.len())?;
    Ok(facts.read.world.agents.contains_key(id))
}

fn blocked(facts: CaseFacts<'_>, id: &str, meter: &mut Meter<'_>) -> Result<bool> {
    list_contains(&facts.read.world.gameplay_policy.blocked_agents, id, meter)
}

fn subset(
    refs: &BTreeSet<String>,
    allowed: &BTreeSet<String>,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    for item in refs {
        meter.lookup(allowed.len(), item.len())?;
        if !allowed.contains(item) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn budget_ref_matches(budget: &str, id: &str, meter: &mut Meter<'_>) -> Result<bool> {
    meter.charge(1, id.len().saturating_add("agent:".len()))?;
    Ok(budget.strip_prefix("agent:") == Some(id))
}

fn fund_set<'a>(
    refs: impl ExactSizeIterator<Item = &'a str>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<()> {
    let count = refs.len();
    funding.add(
        meter,
        requested_btree_bytes::<String, ()>(count).ok_or_else(allocation_limit)?,
    )?;
    for item in refs {
        meter.lookup(count, item.len())?;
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
    let Command::SubmitSuccessor {
        case_id,
        expected_revision,
        candidate_id,
        scope_refs,
        budget_ref,
        qualification_receipts,
        conflict_disclosures,
        acceptance_receipt,
    } = request.subject()
    else {
        unreachable!("submit successor command")
    };
    let case = checked_case(facts, case_id, *expected_revision, meter)?;
    let registration = registration_for_case(facts, case, meter)?;
    case_manifest(facts, case, registration, meter)?;
    let organization_id = &case.row.organization_id;
    let (clock, _) = facts.clock(registration, organization_id, request.now, meter)?;
    let controller = facts.controller(registration, candidate_id, meter)?;
    let charter = listed(registration, candidate_id, meter)? && controller;
    let member = in_alliance(facts, organization_id, candidate_id, meter)?;
    meter.charge(
        2,
        candidate_id.len().saturating_add(acceptance_receipt.len()),
    )?;
    if case.phase != OrganizationContinuityPhaseV1::CandidateCollection
        || request.actor != candidate_id
        || !actor_exists(facts, candidate_id, meter)?
        || blocked(facts, candidate_id, meter)?
        || (!controller
            && !member_matches(
                facts.read,
                facts.continuity,
                registration,
                candidate_id,
                meter,
            )?)
        || (!charter && !member)
        || scope_refs.is_empty()
        || !subset(scope_refs, &case.row.manifest_asset_refs, meter)?
        || !budget_ref_matches(budget_ref, candidate_id, meter)?
        || qualification_receipts.len() < 2
        || conflict_disclosures.is_empty()
        || acceptance_receipt.trim().is_empty()
        || acceptance_receipt.len() > 256
    {
        return Err(invalid("organization_successor_not_eligible_or_scope_invalid").into());
    }
    if member && !charter && !member_qualified(facts, registration, case, candidate_id, meter)? {
        return Err(invalid("organization_member_tenure_unverified").into());
    }
    if !qualified_deliveries(
        facts,
        registration,
        organization_id,
        candidate_id,
        case.notified_at_clock.unwrap_or(clock),
        qualification_receipts.iter().map(String::as_str),
        meter,
    )? {
        return Err(invalid("organization_successor_qualification_unverified").into());
    }
    let budget_count = positive_budget(facts, candidate_id, meter, |_, _, _| Ok(()))?
        .ok_or_else(|| invalid("organization_successor_budget_missing"))?;
    if budget_count == 0 {
        return Err(invalid("organization_successor_budget_empty").into());
    }
    if case.candidate(case_id, candidate_id, meter)?.is_some() {
        return Err(invalid("organization_successor_already_submitted").into());
    }
    let owner = current_owner(facts, candidate_id, meter)?
        .ok_or_else(|| invalid("organization_successor_controller_unavailable"))?;
    let mut candidate_count = 0_usize;
    case.for_each_candidate_key(case_id, meter, |_, _, _| {
        candidate_count += 1;
        Ok(())
    })?;
    funding.add(
        meter,
        checked_sum(&[
            size_of::<OrganizationSuccessorCandidateV1>(),
            candidate_id.len(),
            candidate_id.len(),
            budget_ref.len(),
            acceptance_receipt.len(),
            request.key.len(),
            requested_btree_bytes::<String, i64>(budget_count).ok_or_else(allocation_limit)?,
        ])?,
    )?;
    fund_set(scope_refs.iter().map(String::as_str), meter, funding)?;
    fund_set(
        qualification_receipts.iter().map(String::as_str),
        meter,
        funding,
    )?;
    fund_set(
        conflict_disclosures.iter().map(String::as_str),
        meter,
        funding,
    )?;
    let mut budget_snapshot = BTreeMap::new();
    positive_budget(facts, candidate_id, meter, |kind, amount, meter| {
        meter.lookup(budget_snapshot.len(), kind.len())?;
        funding.add(meter, kind.len())?;
        budget_snapshot.insert(kind.to_owned(), amount);
        Ok(())
    })?;
    let owner = own_owner(owner, meter, funding)?;
    Ok(OrganizationCaseChange::Successor(
        OrganizationSuccessorChange {
            candidate_key: candidate_id.clone(),
            candidate: Box::new(OrganizationSuccessorCandidateV1 {
                candidate_id: candidate_id.clone(),
                controller_root_id: owner.root_agent_id,
                controller_player_id: owner.player_id,
                controller_source_id: owner.source_id,
                controller_generation: owner.generation,
                scope_refs: scope_refs.clone(),
                budget_ref: budget_ref.clone(),
                budget_snapshot,
                qualification_receipts: qualification_receipts.iter().cloned().collect(),
                conflict_disclosures: conflict_disclosures.clone(),
                acceptance_receipt: acceptance_receipt.clone(),
                submitted_at_clock: clock,
                submission_order: candidate_count.saturating_add(1) as u32,
                appointed: false,
            }),
            revision: case.revision.saturating_add(1),
            stage_receipt: request.key.to_owned(),
        },
    ))
}

fn still_qualified(
    facts: CaseFacts<'_>,
    registration: &OrganizationRegistrationV1,
    case: CaseView<'_>,
    candidate: &OrganizationSuccessorCandidateV1,
    clock: u64,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    let id = &candidate.candidate_id;
    let Some(owner) = current_owner(facts, id, meter)? else {
        return Ok(false);
    };
    meter.charge(
        1,
        checked_sum(&[
            candidate.controller_root_id.len(),
            candidate.controller_player_id.len(),
            candidate.controller_source_id.len(),
        ])?,
    )?;
    if candidate.controller_root_id.is_empty()
        || candidate.controller_player_id.is_empty()
        || candidate.controller_source_id.is_empty()
        || owner.primary_agent_id != candidate.controller_root_id
        || owner.player_id != candidate.controller_player_id
        || !owner.source_id_matches(&candidate.controller_source_id)
        || owner.generation != candidate.controller_generation
        || !qualified_deliveries(
            facts,
            registration,
            &case.row.organization_id,
            id,
            clock,
            candidate.qualification_receipts.iter().map(String::as_str),
            meter,
        )?
        || !actor_exists(facts, id, meter)?
        || blocked(facts, id, meter)?
    {
        return Ok(false);
    }
    Ok(
        (listed(registration, id, meter)? && facts.controller(registration, id, meter)?)
            || member_qualified(facts, registration, case, id, meter)?,
    )
}

pub(in super::super) fn hot_candidate_still_qualified(
    state: &WorldState,
    continuity: &OrganizationContinuityStateV1,
    registration: &OrganizationRegistrationV1,
    case: &OrganizationContinuityCaseV1,
    candidate: &OrganizationSuccessorCandidateV1,
    clock: u64,
) -> bool {
    still_qualified(
        CaseFacts {
            read: OrganizationAvailabilityRead::from_world(state),
            continuity: Some(continuity),
            manifest_rules: state.world_rules.as_ref(),
        },
        registration,
        CaseView::from_row(case),
        candidate,
        clock,
        &mut Meter {
            work: &mut |_, _| Ok(()),
            memory: None,
        },
    )
    .unwrap_or(false)
}

fn next_candidate<'a>(
    facts: CaseFacts<'_>,
    registration: &'a OrganizationRegistrationV1,
    case: CaseView<'a>,
    case_id: &str,
    clock: u64,
    meter: &mut Meter<'_>,
) -> Result<Option<&'a str>> {
    let organization_id = &case.row.organization_id;
    let eligible = |id: &str, meter: &mut Meter<'_>| -> Result<bool> {
        let Some(candidate) = case.candidate(case_id, id, meter)? else {
            return Ok(false);
        };
        Ok(
            still_qualified(facts, registration, case, candidate, clock, meter)?
                && budget_ref_matches(&candidate.budget_ref, id, meter)?
                && budget_matches(facts, id, &candidate.budget_snapshot, meter)? == Some(true)
                && !pending_remedy(case_id, case, &candidate.scope_refs, false, meter)?
                && !organization_scope_blocked(
                    facts,
                    organization_id,
                    &candidate.scope_refs,
                    pending_remedy,
                    meter,
                )?
                && !organization_scope_blocked(
                    facts,
                    organization_id,
                    &candidate.scope_refs,
                    quarantined,
                    meter,
                )?
                && !conflicted(case_id, case, id, &candidate.scope_refs, meter)?,
        )
    };
    for id in &registration.designated_successors {
        if eligible(id, meter)? {
            return Ok(Some(id));
        }
    }
    if let Some(notice) = case.notified_at_world_tick {
        let mut best = None;
        case.for_each_candidate_key(case_id, meter, |_, candidate, meter| {
            let id = &candidate.candidate_id;
            if !listed(registration, id, meter)?
                && eligible(id, meter)?
                && let Some(joined) = member_since(facts, organization_id, id, notice, meter)?
            {
                meter.charge(1, id.len())?;
                let position = (joined, candidate.submission_order, id.as_str());
                if best.is_none_or(|prior| position < prior) {
                    best = Some(position);
                }
            }
            Ok(())
        })?;
        if let Some((_, _, id)) = best {
            return Ok(Some(id));
        }
    }
    for id in &registration.neutral_maintainers {
        if eligible(id, meter)? {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

pub(super) fn commit(
    facts: CaseFacts<'_>,
    request: CaseRequest<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationCaseChange> {
    let Command::CommitHandoff {
        case_id,
        expected_revision,
        candidate_id,
        scope_refs,
        governance_proposal_key,
    } = request.subject()
    else {
        unreachable!("commit handoff command")
    };
    let case = checked_case(facts, case_id, *expected_revision, meter)?;
    let registration = registration_for_case(facts, case, meter)?;
    case_manifest(facts, case, registration, meter)?;
    let organization_id = &case.row.organization_id;
    let (clock, _) = facts.clock(registration, organization_id, request.now, meter)?;
    if case.any_handoff_scope(case_id, meter, |_, _| Ok(true))?
        && case
            .handoff_expires_at_clock
            .is_none_or(|expires| clock < expires)
    {
        return Err(invalid("organization_handoff_already_active").into());
    }
    let candidate = case
        .candidate(case_id, candidate_id, meter)?
        .ok_or_else(|| invalid("organization_successor_candidate_missing"))?;
    let denied = || invalid("organization_handoff_authority_or_qualification_invalid");
    if !matches!(
        case.phase,
        OrganizationContinuityPhaseV1::CandidateCollection
            | OrganizationContinuityPhaseV1::Protected
    ) || !subset(scope_refs, &candidate.scope_refs, meter)?
        || scope_refs.is_empty()
        || quarantined(case_id, case, scope_refs, false, meter)?
        || pending_remedy(case_id, case, scope_refs, false, meter)?
        || organization_scope_blocked(facts, organization_id, scope_refs, quarantined, meter)?
        || organization_scope_blocked(facts, organization_id, scope_refs, pending_remedy, meter)?
        || conflicted(case_id, case, candidate_id, scope_refs, meter)?
        || !budget_ref_matches(&candidate.budget_ref, candidate_id, meter)?
    {
        return Err(denied().into());
    }
    if !budget_matches(facts, candidate_id, &candidate.budget_snapshot, meter)?
        .ok_or_else(|| invalid("organization_successor_budget_missing"))?
        || !still_qualified(
            facts,
            registration,
            case,
            candidate,
            case.notified_at_clock.unwrap_or(clock),
            meter,
        )?
        || next_candidate(facts, registration, case, case_id, clock, meter)?
            != Some(candidate_id.as_str())
    {
        return Err(denied().into());
    }
    meter.lookup(
        registration.appointment_authorities.len(),
        request.actor.len(),
    )?;
    meter.charge(1, request.actor.len())?;
    if !registration.appointment_authorities.contains(request.actor)
        || !facts.controller(registration, request.actor, meter)?
        || request.actor == candidate_id
    {
        return Err(denied().into());
    }
    check_approval(
        facts.read,
        request.actor,
        request.command,
        governance_proposal_key,
        meter,
    )?;
    fund_set(scope_refs.iter().map(String::as_str), meter, funding)?;
    funding.add(
        meter,
        checked_sum(&[
            case.handoff_candidate_id.map_or(0, str::len),
            candidate_id.len(),
            request.key.len(),
        ])?,
    )?;
    Ok(OrganizationCaseChange::Handoff(OrganizationHandoffChange {
        previous_candidate_id: case.handoff_candidate_id.map(str::to_owned),
        candidate_id: candidate_id.clone(),
        scope_refs: scope_refs.clone(),
        expires_at_clock: clock.saturating_add(ORGANIZATION_GRANT_TICKS_V1),
        revision: case.revision.saturating_add(1),
        stage_receipt: request.key.to_owned(),
    }))
}
