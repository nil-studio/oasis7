//! Original case lifecycle decisions over latest borrowed facts.
use super::*;
use crate::world_rules::availability_work::allocation_limit;
use activity_close::activity_watermark;
use oasis7_proto::memory_budget::requested_btree_bytes;
use registration::check_approval;

type Result<T> = availability_work::Result<T>;

#[derive(Clone, Copy)]
struct OpenPlan<'a> {
    registration: &'a OrganizationRegistrationV1,
    manifest: deposit::ManifestView<'a>,
    organization_id: &'a str,
    origin: OrganizationCaseOriginV1,
    activity_receipt: Option<&'a str>,
    clock: u64,
}

fn paid_open(
    plan: OpenPlan<'_>,
    request: CaseRequest<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationCaseChange> {
    let refs = plan.manifest.refs;
    funding.add(
        meter,
        checked_sum(&[
            size_of::<OrganizationContinuityCaseV1>(),
            request.key.len(),
            plan.organization_id.len(),
            plan.registration.registration_receipt.len(),
            plan.manifest.root.len(),
            plan.activity_receipt.map_or(0, str::len),
            request.key.len(),
            size_of::<String>(),
            requested_btree_bytes::<String, ()>(refs.len()).ok_or_else(allocation_limit)?,
        ])?,
    )?;
    for id in refs {
        funding.add(meter, id.len())?;
    }
    Ok(OrganizationCaseChange::Open(Box::new(
        new_case_with_manifest(
            request.key,
            plan.organization_id,
            &plan.registration.registration_receipt,
            plan.manifest,
            plan.origin,
            plan.activity_receipt.map(str::to_owned),
            request.now,
            plan.clock,
        ),
    )))
}

fn dormant(
    facts: CaseFacts<'_>,
    request: CaseRequest<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationCaseChange> {
    let Command::OpenDormancyCase {
        organization_id,
        expected_manifest_root,
        trigger_activity_receipt,
    } = request.subject()
    else {
        unreachable!("dormancy command")
    };
    let registration = facts
        .read
        .registration_with_base(facts.continuity, organization_id, meter)?
        .ok_or_else(|| invalid("organization_continuity_not_enabled"))?;
    if !facts.has_evidence(registration, organization_id, request.now, meter)? {
        return Err(invalid("organization_activity_evidence_unavailable").into());
    }
    let manifest = facts.manifest(organization_id, registration, meter)?;
    no_open_case(facts, organization_id, meter)?;
    meter.charge(1, expected_manifest_root.len())?;
    // The original re-read used the same immutable manifest. The root above
    // already matched the registration before the open-case guard.
    if manifest.root != expected_manifest_root {
        return Err(invalid("organization_manifest_root_stale").into());
    }
    let latest = facts.activity(registration, organization_id, None, meter)?;
    meter.charge(1, trigger_activity_receipt.as_ref().map_or(0, String::len))?;
    if latest.map(|row| &row.source_ref) != trigger_activity_receipt.as_ref() {
        return Err(invalid("organization_activity_trigger_stale").into());
    }
    let clock = facts
        .clock(registration, organization_id, request.now, meter)?
        .0;
    let Some(observation_started) =
        activity_watermark(facts.read, registration, organization_id, meter)?.observation_started
    else {
        return Err(invalid("organization_activity_baseline_unavailable").into());
    };
    let baseline = facts
        .clock(registration, organization_id, observation_started, meter)?
        .0;
    let mut last_clock = baseline;
    if let Some(row) = latest {
        let (latest_clock, certified) =
            facts.clock(registration, organization_id, row.world_tick, meter)?;
        if certified {
            last_clock = baseline.max(latest_clock);
        }
    }
    if clock.saturating_sub(last_clock) < ORGANIZATION_INACTIVITY_TICKS_V1 {
        return Err(invalid("organization_inactivity_window_pending").into());
    }
    if !facts.holder(organization_id, request.actor, meter)? {
        return Err(invalid("organization_case_open_authority_required").into());
    }
    paid_open(
        OpenPlan {
            registration,
            manifest,
            organization_id,
            origin: OrganizationCaseOriginV1::Dormancy,
            activity_receipt: latest.map(|row| row.source_ref.as_str()),
            clock,
        },
        request,
        meter,
        funding,
    )
}

fn no_open_case(facts: CaseFacts<'_>, organization_id: &str, meter: &mut Meter<'_>) -> Result<()> {
    if has_open_case(facts.read, facts.continuity, organization_id, meter)? {
        return Err(invalid("organization_continuity_case_already_open").into());
    }
    Ok(())
}

fn voluntary(
    facts: CaseFacts<'_>,
    request: CaseRequest<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationCaseChange> {
    let Command::OpenVoluntaryCase {
        organization_id,
        expected_charter_hash,
        governance_proposal_key,
        kind,
    } = request.subject()
    else {
        unreachable!("voluntary case command")
    };
    let registration = facts
        .read
        .registration_with_base(facts.continuity, organization_id, meter)?
        .ok_or_else(|| invalid("organization_continuity_not_enabled"))?;
    let manifest = facts.manifest(organization_id, registration, meter)?;
    meter.charge(1, expected_charter_hash.len())?;
    let invalid_founder = || invalid("organization_founder_or_charter_confirmation_required");
    if registration.charter_hash != *expected_charter_hash
        || !facts.controller(registration, request.actor, meter)?
    {
        return Err(invalid_founder().into());
    }
    meter.lookup(facts.read.world.alliances.len(), organization_id.len())?;
    meter.charge(1, request.actor.len())?;
    if facts
        .read
        .world
        .alliances
        .get(organization_id)
        .is_none_or(|alliance| alliance.formed_by_agent_id != request.actor)
    {
        return Err(invalid_founder().into());
    }
    no_open_case(facts, organization_id, meter)?;
    check_approval(
        facts.read,
        request.actor,
        request.command,
        governance_proposal_key,
        meter,
    )?;
    let clock = facts
        .clock(registration, organization_id, request.now, meter)?
        .0;
    let origin = match kind {
        VoluntaryKind::Dissolution => OrganizationCaseOriginV1::VoluntaryDissolution,
        VoluntaryKind::Reorganization => OrganizationCaseOriginV1::VoluntaryReorganization,
    };
    paid_open(
        OpenPlan {
            registration,
            manifest,
            organization_id,
            origin,
            activity_receipt: None,
            clock,
        },
        request,
        meter,
        funding,
    )
}

pub(super) fn checked_case<'a>(
    facts: CaseFacts<'a>,
    key: &str,
    expected_revision: u64,
    meter: &mut Meter<'_>,
) -> Result<facts::CaseView<'a>> {
    let case = facts
        .get_case(key, meter)?
        .ok_or_else(|| invalid("organization_continuity_case_missing"))?;
    if case.revision != expected_revision
        || matches!(
            case.phase,
            OrganizationContinuityPhaseV1::Resolved | OrganizationContinuityPhaseV1::Cancelled
        )
    {
        return Err(invalid("organization_continuity_case_stale_or_terminal").into());
    }
    Ok(case)
}

fn set_equal(
    left: &BTreeSet<String>,
    right: &BTreeSet<String>,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    if left.len() != right.len() {
        return Ok(false);
    }
    for (expected, actual) in left.iter().zip(right) {
        meter.charge(1, expected.len())?;
        if expected != actual {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn registration_for_case<'a>(
    facts: CaseFacts<'a>,
    case: facts::CaseView<'_>,
    meter: &mut Meter<'_>,
) -> Result<&'a OrganizationRegistrationV1> {
    facts
        .read
        .registration_with_base(facts.continuity, &case.row.organization_id, meter)?
        .ok_or_else(|| invalid("organization_registration_missing").into())
}

pub(super) fn case_manifest(
    facts: CaseFacts<'_>,
    case: facts::CaseView<'_>,
    registration: &OrganizationRegistrationV1,
    meter: &mut Meter<'_>,
) -> Result<()> {
    let manifest = facts.manifest(&case.row.organization_id, registration, meter)?;
    meter.charge(1, manifest.root.len())?;
    if manifest.root != case.row.manifest_root
        || !set_equal(manifest.refs, &case.row.manifest_asset_refs, meter)?
    {
        return Err(invalid("organization_case_manifest_drift").into());
    }
    Ok(())
}

fn advance(
    facts: CaseFacts<'_>,
    request: CaseRequest<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationCaseChange> {
    use OrganizationContinuityPhaseV1::{
        Cancelled, CandidateCollection, Notice, Protected, Protection,
    };
    let Command::AdvancePhase {
        case_id,
        expected_revision,
    } = request.subject()
    else {
        unreachable!("advance case command")
    };
    let case = checked_case(facts, case_id, *expected_revision, meter)?;
    let registration = registration_for_case(facts, case, meter)?;
    let organization_id = &case.row.organization_id;
    case_manifest(facts, case, registration, meter)?;
    if case.row.origin == OrganizationCaseOriginV1::Dormancy
        && !facts.has_evidence(registration, organization_id, request.now, meter)?
    {
        return Err(invalid("organization_activity_evidence_unavailable").into());
    }
    meter.lookup(
        registration.appointment_authorities.len(),
        request.actor.len(),
    )?;
    meter.charge(1, request.actor.len())?;
    let controller = (registration.founder_id == request.actor
        || registration.appointment_authorities.contains(request.actor))
        && facts.controller(registration, request.actor, meter)?;
    if !controller && !facts.holder(organization_id, request.actor, meter)? {
        return Err(invalid("organization_phase_advance_authority_required").into());
    }

    let clock = facts
        .clock(registration, organization_id, request.now, meter)?
        .0;
    let mut start = None;
    let mut resume = None;
    let phase = match case.phase {
        Notice => {
            if let Some(activity) = facts.activity(
                registration,
                organization_id,
                Some(case.notified_at_clock.unwrap_or(case.row.opened_at_clock)),
                meter,
            )? {
                resume = Some(activity.source_ref.as_str());
                Cancelled
            } else if clock
                >= case
                    .notified_at_clock
                    .unwrap_or(clock)
                    .saturating_add(ORGANIZATION_NOTICE_TICKS_V1)
            {
                start = Some(clock);
                Protection
            } else {
                return Err(invalid("organization_notice_window_pending").into());
            }
        }
        Protection => {
            if case
                .candidate_window_starts_at_clock
                .is_none_or(|start| clock < start)
            {
                return Err(invalid("organization_protection_window_pending").into());
            }
            CandidateCollection
        }
        CandidateCollection => {
            if case.protection_ends_at_clock.is_none_or(|end| clock < end) {
                return Err(invalid("organization_candidate_window_pending").into());
            }
            Protected
        }
        _ => return Err(invalid("organization_phase_not_advanceable").into()),
    };
    funding.add(
        meter,
        checked_sum(&[request.key.len(), resume.map_or(0, str::len)])?,
    )?;
    Ok(OrganizationCaseChange::Advance(OrganizationPhaseChange {
        phase,
        revision: case.revision.saturating_add(1),
        protection_started_at_clock: start,
        candidate_window_starts_at_clock: start.map(|clock| {
            clock.saturating_add(
                ORGANIZATION_PROTECTION_TICKS_V1.saturating_sub(ORGANIZATION_CANDIDATE_TICKS_V1),
            )
        }),
        protection_ends_at_clock: start
            .map(|clock| clock.saturating_add(ORGANIZATION_PROTECTION_TICKS_V1)),
        resumed_activity_receipt: resume.map(str::to_owned),
        stage_receipt: request.key.to_owned(),
    }))
}

fn actions_match(
    actual: &BTreeSet<String>,
    expected: &[&str],
    meter: &mut Meter<'_>,
) -> Result<bool> {
    if actual.len() != expected.len() {
        return Ok(false);
    }
    for action in expected {
        meter.lookup(actual.len(), action.len())?;
        if !actual.contains(*action) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn evidence_contains(evidence: &[String], reference: &str, meter: &mut Meter<'_>) -> Result<bool> {
    for candidate in evidence {
        meter.charge(1, reference.len())?;
        if candidate == reference {
            return Ok(true);
        }
    }
    Ok(false)
}

fn notice(
    facts: CaseFacts<'_>,
    request: CaseRequest<'_>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationCaseChange> {
    let Command::PublishNotice {
        case_id,
        expected_revision,
        recipient_ids,
        scope_refs,
        reason_code,
        trigger_fact_ref,
        evidence_refs,
        allowed_actions,
        restricted_actions,
    } = request.subject()
    else {
        unreachable!("notice case command")
    };
    let case = checked_case(facts, case_id, *expected_revision, meter)?;
    if case.phase != OrganizationContinuityPhaseV1::AwaitingNotice {
        return Err(invalid("organization_notice_already_published").into());
    }
    let expected_reason = match case.row.origin {
        OrganizationCaseOriginV1::Dormancy => "organization_dormancy_continuity",
        OrganizationCaseOriginV1::VoluntaryDissolution => "organization_voluntary_dissolution",
        OrganizationCaseOriginV1::VoluntaryReorganization => {
            "organization_voluntary_reorganization"
        }
    };
    meter.charge(2, reason_code.len().saturating_add(trigger_fact_ref.len()))?;
    let organization_id = &case.row.organization_id;
    if !facts.recipients_match(organization_id, recipient_ids, meter)?
        || !set_equal(scope_refs, &case.row.manifest_asset_refs, meter)?
        || reason_code != expected_reason
        || trigger_fact_ref
            != case
                .row
                .trigger_activity_receipt
                .as_deref()
                .unwrap_or(&case.row.registration_receipt)
        || evidence_refs.len() > 32
        || !evidence_contains(evidence_refs, &case.row.manifest_root, meter)?
        || !evidence_contains(evidence_refs, &case.row.registration_receipt, meter)?
        || !actions_match(allowed_actions, NOTICE_ALLOWED_ACTIONS, meter)?
        || !actions_match(restricted_actions, NOTICE_RESTRICTED_ACTIONS, meter)?
    {
        return Err(invalid("organization_notice_content_incomplete_or_untrusted").into());
    }
    let registration = registration_for_case(facts, case, meter)?;
    meter.lookup(
        registration.appointment_authorities.len(),
        request.actor.len(),
    )?;
    let appointment = registration.appointment_authorities.contains(request.actor)
        && facts.controller(registration, request.actor, meter)?;
    if !facts.holder(organization_id, request.actor, meter)? && !appointment {
        return Err(invalid("organization_notice_authority_required").into());
    }
    let clock = facts
        .clock(registration, organization_id, request.now, meter)?
        .0;
    funding.add(
        meter,
        checked_sum(&[
            request.key.len(),
            request.key.len(),
            requested_btree_bytes::<String, ()>(recipient_ids.len())
                .ok_or_else(allocation_limit)?,
        ])?,
    )?;
    for id in recipient_ids {
        funding.add(meter, id.len())?;
    }
    Ok(OrganizationCaseChange::Notice(OrganizationNoticeChange {
        revision: case.revision.saturating_add(1),
        recipients: recipient_ids.clone(),
        notified_at_clock: clock,
        notified_at_world_tick: request.now,
        notice_receipt: request.key.to_owned(),
        stage_receipt: request.key.to_owned(),
    }))
}

pub(super) fn select(
    facts: CaseFacts<'_>,
    request: CaseRequest<'_>,
    ledgers: Option<&BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>>,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Result<OrganizationCaseChange> {
    match request.subject() {
        Command::OpenDormancyCase { .. } => dormant(facts, request, meter, funding),
        Command::OpenVoluntaryCase { .. } => voluntary(facts, request, meter, funding),
        Command::AdvancePhase { .. } => advance(facts, request, meter, funding),
        Command::PublishNotice { .. } => notice(facts, request, meter, funding),
        Command::SubmitSuccessor { .. } => handoff::submit(facts, request, meter, funding),
        Command::CommitHandoff { .. } => handoff::commit(facts, request, meter, funding),
        Command::SubmitRemedy { .. } => remedy::submit(facts, request, meter, funding),
        Command::ResolveRemedy { .. } => remedy::resolve(facts, request, meter, funding),
        Command::AdvanceDisposition { .. } => estate::advance(facts, request, meter, funding),
        Command::SettleEstateAsset { .. } => {
            estate::settle(facts, request, ledgers, meter, funding)
        }
        _ => unreachable!("organization case selector"),
    }
}
