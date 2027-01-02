//! Paid command selection at the post-activity-close organization snapshot.
use super::*;
use crate::world_rules::availability_work::allocation_limit;
use activity_close::activity_watermark;
use oasis7_proto::memory_budget::{ReservedValue, requested_btree_bytes};
use std::fmt::Write;

type PlannedCommand = (String, String, Command);
type Selected<T> = availability_work::Result<T>;

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Select one immutable census before the caller applies any plan.
    /// Earlier accepted activity and case changes are borrowed in Tick order.
    // dark: #8600
    pub fn prepare_organization_lifecycle_census(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        now: u64,
        maximum_owned_bytes: usize,
    ) -> Result<ReservedValue<Vec<PlannedCommand>>, OrganizationAvailabilityError> {
        match self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let memory = ctx.memory_budget().clone();
            let diagnostic = memory.reserve(1024, MemoryClass::Ordinary)?;
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: Some(&memory),
            };
            let mut funding = Funding::new(&meter, maximum_owned_bytes)?;
            let facts = CaseFacts {
                read,
                continuity: read.rules.map(|rules| &rules.organization_continuity),
                manifest_rules: read.rules,
            };
            match select_census(facts, now, &mut meter, &mut funding) {
                Ok(commands) => Ok(Ok(funding
                    .fee
                    .take()
                    .expect("paid census funding")
                    .retain(commands))),
                Err(Failure::Rule(error)) => Ok(Err(diagnostic.retain(error))),
                Err(Failure::Control(error)) => Err(error),
            }
        }) {
            Ok(Ok(commands)) => Ok(commands),
            Ok(Err(error)) => Err(OrganizationAvailabilityError::Rejected(error)),
            Err(error) => Err(OrganizationAvailabilityError::Control(error)),
        }
    }
}

fn select_census(
    facts: CaseFacts<'_>,
    now: u64,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Selected<Vec<PlannedCommand>> {
    let mut selected = Vec::new();
    visit_registrations(facts.read, meter, |key, registration, meter| {
        if let Some((request, command)) = select(facts, key, registration, now, meter, funding)? {
            funding.add(
                meter,
                checked_sum(&[size_of::<PlannedCommand>(), registration.founder_id.len()])?,
            )?;
            // Keep the old backing covered while the replacement is allocated.
            let _old_backing = meter.reserve(
                selected
                    .capacity()
                    .checked_mul(size_of::<PlannedCommand>())
                    .ok_or_else(allocation_limit)?,
            )?;
            selected
                .try_reserve_exact(1)
                .map_err(|_| allocation_limit())?;
            selected.push((registration.founder_id.clone(), request, command));
        }
        Ok(())
    })?;
    Ok(selected)
}

pub(in super::super) fn visit_registrations<'a>(
    read: OrganizationAvailabilityRead<'a>,
    meter: &mut Meter<'_>,
    mut visit: impl FnMut(&'a str, &'a OrganizationRegistrationV1, &mut Meter<'_>) -> Selected<()>,
) -> Selected<()> {
    let registrations = read
        .rules
        .map(|rules| &rules.organization_continuity.registrations);
    let mut count = 0;
    for delta in read.staged_registrations(meter)? {
        meter.charge(1, 0)?;
        if matches!(delta.change, OrganizationRegistrationChange::Enable { .. }) {
            count += 1;
        }
    }
    let _fee = meter.reserve(
        requested_btree_bytes::<&str, &OrganizationRegistrationV1>(count)
            .ok_or_else(allocation_limit)?,
    )?;
    let mut staged = BTreeMap::new();
    for delta in read.staged_registrations(meter)? {
        meter.charge(1, 0)?;
        if let OrganizationRegistrationChange::Enable { registration, .. } = &delta.change {
            let key = delta.organization_id.as_str();
            meter.lookup(staged.len(), key.len())?;
            staged.insert(key, registration.as_ref());
        }
    }
    availability::for_each_effective(registrations, &staged, meter, |key, registration, meter| {
        visit(key, registration, meter)?;
        Ok::<_, Failure>(false)
    })?;
    Ok(())
}

fn select(
    facts: CaseFacts<'_>,
    key: &str,
    registration: &OrganizationRegistrationV1,
    now: u64,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Selected<Option<(String, Command)>> {
    let id = registration.organization_id.as_str();
    let last = facts.read.last_interval(facts.continuity, id, meter)?;
    let accounted =
        accounted_through_interval(last.as_ref().map(|last| last.through), registration)
            .max(facts.read.last_accounted(key, meter)?.unwrap_or_default());
    if accounted < now {
        funding.add(meter, id.len())?;
        let request = request_id(meter, funding, "availability-unknown", id, now, None)?;
        return Ok(Some((
            request,
            Command::FinalizeAvailabilityUnknown {
                organization_id: id.into(),
                through_world_tick: now,
            },
        )));
    }
    meter.charge(
        1,
        checked_sum(&[
            registration.world_binding.len(),
            registration.registration_receipt.len(),
        ])?,
    )?;
    if !last.is_some_and(|last| {
        last.through == now && certified_for_registration(registration, last.row)
    }) {
        return Ok(None);
    }

    // The native indexed clock lookup uses the embedded organization ID,
    // which may differ from the current registration's outer census key.
    let clock_registration = facts
        .read
        .registration_with_base(facts.continuity, id, meter)?;
    let clock = match clock_registration {
        Some(row) => facts.clock(row, id, now, meter)?.0,
        None => 0,
    };
    let mut first_case = None;
    facts::for_each_case(
        facts.read,
        facts.continuity,
        meter,
        |case_key, case, meter| {
            let prior_width =
                first_case.map_or(0, |(prior, _): (&str, facts::CaseView<'_>)| prior.len());
            meter.charge(1, checked_sum(&[id.len(), case_key.len(), prior_width])?)?;
            if case.row.organization_id == id
                && !matches!(
                    case.phase,
                    OrganizationContinuityPhaseV1::Resolved
                        | OrganizationContinuityPhaseV1::Cancelled
                )
                && first_case.is_none_or(|(prior, _): (&str, facts::CaseView<'_>)| case_key < prior)
            {
                first_case = Some((case_key, case));
            }
            Ok(false)
        },
    )?;
    if let Some((_, case)) = first_case {
        if case.row.origin == OrganizationCaseOriginV1::Dormancy
            && !facts.has_evidence(registration, key, now, meter)?
        {
            return Ok(None);
        }
        return select_case(facts, clock_registration, case, clock, meter, funding);
    }

    if !facts.has_evidence(registration, key, now, meter)? {
        return Ok(None);
    }
    let manifest = match facts.manifest(key, registration, meter) {
        Ok(manifest) => manifest,
        Err(Failure::Rule(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    let watermark = activity_watermark(facts.read, registration, key, meter)?;
    let Some(started) = watermark.observation_started else {
        return Ok(None);
    };
    let latest = match clock_registration {
        Some(row) => latest_certified_activity(facts, id, row, meter)?,
        None => None,
    };
    let start_clock = match clock_registration {
        Some(row) => facts.clock(row, id, started, meter)?.0,
        None => 0,
    };
    let idle_from = latest.map_or(start_clock, |(last, _)| last.max(start_clock));
    if clock.saturating_sub(idle_from) < ORGANIZATION_INACTIVITY_TICKS_V1 {
        return Ok(None);
    }
    let trigger = latest.map(|(_, row)| row.source_ref.as_str());
    funding.add(
        meter,
        checked_sum(&[id.len(), manifest.root.len(), trigger.map_or(0, str::len)])?,
    )?;
    let request = request_id(meter, funding, "dormancy", id, clock, None)?;
    Ok(Some((
        request,
        Command::OpenDormancyCase {
            organization_id: id.into(),
            expected_manifest_root: manifest.root.into(),
            trigger_activity_receipt: trigger.map(str::to_owned),
        },
    )))
}

fn select_case<'a>(
    facts: CaseFacts<'a>,
    registration: Option<&'a OrganizationRegistrationV1>,
    case: facts::CaseView<'a>,
    clock: u64,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Selected<Option<(String, Command)>> {
    let row = case.row;
    let command = if case.phase == OrganizationContinuityPhaseV1::AwaitingNotice {
        notice(facts, row, case.revision, meter, funding)?
    } else {
        let resumed = if case.phase == OrganizationContinuityPhaseV1::Notice {
            match registration {
                Some(registration) => facts
                    .activity(
                        registration,
                        &row.organization_id,
                        Some(case.notified_at_clock.unwrap_or(row.opened_at_clock)),
                        meter,
                    )?
                    .is_some(),
                None => false,
            }
        } else {
            false
        };
        if !phase_is_due(
            case.phase,
            clock,
            resumed,
            case.notified_at_clock,
            case.candidate_window_starts_at_clock,
            case.protection_ends_at_clock,
        ) {
            return Ok(None);
        }
        funding.add(meter, row.case_id.len())?;
        Command::AdvancePhase {
            case_id: row.case_id.clone(),
            expected_revision: case.revision,
        }
    };
    let request = request_id(
        meter,
        funding,
        "lifecycle",
        &row.case_id,
        case.revision,
        Some(command_kind(&command)),
    )?;
    Ok(Some((request, command)))
}

pub(in super::super) fn phase_is_due(
    phase: OrganizationContinuityPhaseV1,
    clock: u64,
    resumed: bool,
    notified: Option<u64>,
    candidate_window: Option<u64>,
    protection_end: Option<u64>,
) -> bool {
    match phase {
        OrganizationContinuityPhaseV1::Notice => {
            resumed
                || clock
                    >= notified
                        .unwrap_or(clock)
                        .saturating_add(ORGANIZATION_NOTICE_TICKS_V1)
        }
        OrganizationContinuityPhaseV1::Protection => {
            candidate_window.is_some_and(|start| clock >= start)
        }
        OrganizationContinuityPhaseV1::CandidateCollection => {
            protection_end.is_some_and(|end| clock >= end)
        }
        _ => false,
    }
}

fn request_id(
    meter: &mut Meter<'_>,
    funding: &mut Funding,
    selection: &str,
    id: &str,
    tick_or_revision: u64,
    kind: Option<&str>,
) -> Selected<String> {
    let _digest = meter.reserve(80)?;
    meter.charge(1, id.len())?;
    let id = short_id(id);
    // All branch labels and command kinds are fixed literals. A u64
    // has at most 20 decimal digits.
    const REQUEST_CAPACITY: usize = 96;
    funding.add(meter, REQUEST_CAPACITY)?;
    let mut out = String::with_capacity(REQUEST_CAPACITY);
    write!(
        out,
        "organization-continuity:{selection}:{id}:{tick_or_revision}"
    )
    .expect("string writer");
    if let Some(kind) = kind {
        write!(out, ":{kind}").expect("string writer");
    }
    Ok(out)
}

fn latest_certified_activity<'a>(
    facts: CaseFacts<'a>,
    id: &str,
    registration: &'a OrganizationRegistrationV1,
    meter: &mut Meter<'_>,
) -> Selected<Option<(u64, &'a OrganizationActivityReceiptV1)>> {
    let base = if let Some(continuity) = facts.continuity {
        meter.lookup(continuity.activity_receipts.len(), id.len())?;
        continuity.activity_receipts.get(id)
    } else {
        None
    };
    let watermark = activity_watermark(facts.read, registration, id, meter)?.complete_through;
    let mut count = 0;
    for stage in facts.read.activity {
        meter.charge(1, id.len())?;
        if matches!(stage, OrganizationActivityStage::Settlement { organization_id, receipt: Some(_), .. } if *organization_id == id)
        {
            count += 1;
        }
    }
    let _fee = meter.reserve(
        requested_btree_bytes::<&str, &OrganizationActivityReceiptV1>(count)
            .ok_or_else(allocation_limit)?,
    )?;
    let mut staged = BTreeMap::new();
    for stage in facts.read.activity {
        meter.charge(1, id.len())?;
        if let OrganizationActivityStage::Settlement {
            organization_id,
            receipt: Some((key, row)),
            ..
        } = stage
            && *organization_id == id
        {
            meter.lookup(staged.len(), key.len())?;
            staged.insert(*key, *row);
        }
    }
    let mut latest = None;
    availability::for_each_effective(base, &staged, meter, |_, row, meter| {
        meter.charge(1, 0)?;
        if row.world_tick <= watermark {
            let (clock, covered) = facts.clock(registration, id, row.world_tick, meter)?;
            // Native max_by_key selects the last row on equal clock.
            if covered && latest.is_none_or(|(prior, _)| clock >= prior) {
                latest = Some((clock, row));
            }
        }
        Ok::<_, Failure>(false)
    })?;
    Ok(latest)
}

fn notice(
    facts: CaseFacts<'_>,
    case: &OrganizationContinuityCaseV1,
    revision: u64,
    meter: &mut Meter<'_>,
    funding: &mut Funding,
) -> Selected<Command> {
    let id = case.organization_id.as_str();
    let (mut count, mut bytes) = (0, 0);
    facts.visit_recipients(id, meter, |key, meter| {
        meter.charge(1, key.len())?;
        count = checked_sum(&[count, 1])?;
        bytes = checked_sum(&[bytes, key.len()])?;
        Ok(true)
    })?;
    let reason = match case.origin {
        OrganizationCaseOriginV1::Dormancy => "organization_dormancy_continuity",
        OrganizationCaseOriginV1::VoluntaryDissolution => "organization_voluntary_dissolution",
        OrganizationCaseOriginV1::VoluntaryReorganization => {
            "organization_voluntary_reorganization"
        }
    };
    let trigger = case
        .trigger_activity_receipt
        .as_deref()
        .unwrap_or(&case.registration_receipt);
    for refs in [
        NOTICE_ALLOWED_ACTIONS.iter().copied(),
        NOTICE_RESTRICTED_ACTIONS.iter().copied(),
    ] {
        for item in refs {
            meter.charge(1, item.len())?;
            bytes = checked_sum(&[bytes, item.len()])?;
        }
    }
    for key in &case.manifest_asset_refs {
        meter.charge(1, key.len())?;
        bytes = checked_sum(&[bytes, key.len()])?;
    }
    let nodes = [
        count,
        case.manifest_asset_refs.len(),
        NOTICE_ALLOWED_ACTIONS.len(),
        NOTICE_RESTRICTED_ACTIONS.len(),
    ]
    .into_iter()
    .try_fold(0, |total, len| {
        let size = requested_btree_bytes::<String, ()>(len).ok_or_else(allocation_limit)?;
        checked_sum(&[total, size])
    })?;
    funding.add(
        meter,
        checked_sum(&[
            nodes,
            bytes,
            case.case_id.len(),
            reason.len(),
            trigger.len(),
            case.manifest_root.len(),
            case.registration_receipt.len(),
            2 * size_of::<String>(),
        ])?,
    )?;
    let mut recipient_ids = BTreeSet::new();
    facts.visit_recipients(id, meter, |key, meter| {
        meter.lookup(recipient_ids.len(), key.len())?;
        if !recipient_ids.contains(key) {
            meter.lookup(recipient_ids.len(), key.len())?;
            recipient_ids.insert(key.to_owned());
        }
        Ok(true)
    })?;
    Ok(Command::PublishNotice {
        case_id: case.case_id.clone(),
        expected_revision: revision,
        recipient_ids,
        scope_refs: case.manifest_asset_refs.clone(),
        reason_code: reason.into(),
        trigger_fact_ref: trigger.into(),
        evidence_refs: vec![
            case.manifest_root.clone(),
            case.registration_receipt.clone(),
        ],
        allowed_actions: default_notice_allowed_actions(),
        restricted_actions: default_notice_restricted_actions(),
    })
}
