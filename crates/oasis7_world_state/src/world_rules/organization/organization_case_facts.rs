//! Ordered borrowed case, activity and authority facts.
use super::*;
use crate::world_rules::availability_work::allocation_limit;
use activity_close::{activity_watermark, catalogue_size};
use availability::{binding_matches, member_matches};
use oasis7_proto::memory_budget::requested_btree_bytes;

type Result<T> = availability_work::Result<T>;

#[derive(Clone, Copy)]
pub(super) struct CaseFacts<'a> {
    pub(super) read: OrganizationAvailabilityRead<'a>,
    pub(super) continuity: Option<&'a OrganizationContinuityStateV1>,
    pub(super) manifest_rules: Option<&'a WorldRulesStateV1>,
}

#[derive(Clone, Copy)]
pub(in super::super) struct CaseView<'a> {
    pub(in super::super) row: &'a OrganizationContinuityCaseV1,
    pub(in super::super) phase: OrganizationContinuityPhaseV1,
    pub(in super::super) revision: u64,
    pub(super) disposition_stage: OrganizationDispositionStageV1,
    pub(super) notified_at_clock: Option<u64>,
    pub(super) notified_at_world_tick: Option<u64>,
    pub(super) recipients: &'a BTreeSet<String>,
    pub(super) candidate_window_starts_at_clock: Option<u64>,
    pub(super) protection_ends_at_clock: Option<u64>,
    pub(super) handoff_candidate_id: Option<&'a str>,
    pub(super) handoff_scope_refs: &'a BTreeSet<String>,
    pub(super) after_handoff: &'a [OrganizationActivityStage<'a>],
    pub(super) handoff_expires_at_clock: Option<u64>,
    pub(super) after_open: &'a [OrganizationActivityStage<'a>],
}

impl<'a> CaseView<'a> {
    pub(super) fn from_row(row: &'a OrganizationContinuityCaseV1) -> Self {
        Self {
            row,
            phase: row.phase,
            revision: row.revision,
            disposition_stage: row.disposition_stage,
            notified_at_clock: row.notified_at_clock,
            notified_at_world_tick: row.notified_at_world_tick,
            recipients: &row.recipients,
            candidate_window_starts_at_clock: row.candidate_window_starts_at_clock,
            protection_ends_at_clock: row.protection_ends_at_clock,
            handoff_candidate_id: row.handoff_candidate_id.as_deref(),
            handoff_scope_refs: &row.handoff_scope_refs,
            after_handoff: &[],
            handoff_expires_at_clock: row.handoff_expires_at_clock,
            after_open: &[],
        }
    }

    pub(in super::super) fn has_stage_receipt(
        self,
        key: &str,
        prefix: &str,
        suffix: &str,
        meter: &mut Meter<'_>,
    ) -> Result<bool> {
        let len = checked_sum(&[prefix.len(), suffix.len()])?;
        for receipt in &self.row.stage_receipts {
            meter.charge(1, len)?;
            if receipt.strip_prefix(prefix) == Some(suffix) {
                return Ok(true);
            }
        }
        for stage in self.after_open {
            meter.charge(1, key.len())?;
            let (a, b) = match stage {
                OrganizationActivityStage::Case(delta) if delta.case_key == key => {
                    match &delta.change {
                        OrganizationCaseChange::Open(_) => {
                            unreachable!("case view starts after its latest open")
                        }
                        OrganizationCaseChange::Notice(change) => {
                            (Some(change.stage_receipt.as_str()), None)
                        }
                        OrganizationCaseChange::Advance(change) => (
                            Some(change.stage_receipt.as_str()),
                            change.resumed_activity_receipt.as_deref(),
                        ),
                        OrganizationCaseChange::Successor(change) => {
                            (Some(change.stage_receipt.as_str()), None)
                        }
                        OrganizationCaseChange::Handoff(change) => {
                            (Some(change.stage_receipt.as_str()), None)
                        }
                        OrganizationCaseChange::Remedy(change) => {
                            (Some(change.stage_receipt.as_str()), None)
                        }
                        OrganizationCaseChange::Resolution(change) => {
                            (Some(change.stage_receipt.as_str()), None)
                        }
                        OrganizationCaseChange::Disposition(change) => {
                            (Some(change.stage_receipt.as_str()), None)
                        }
                        OrganizationCaseChange::Custody(change) => {
                            (Some(change.stage_receipt.as_str()), None)
                        }
                    }
                }
                OrganizationActivityStage::Close(delta)
                    if delta.organization_id == self.row.organization_id =>
                {
                    meter.lookup(delta.cancellations.len(), key.len())?;
                    let found = delta
                        .cancellations
                        .binary_search_by(|x| x.case_key.as_str().cmp(key))
                        .ok();
                    (
                        found
                            .and_then(|index| delta.cancellations[index].append_receipt.as_deref()),
                        None,
                    )
                }
                _ => continue,
            };
            meter.charge(2, len.saturating_mul(2))?;
            if [a, b]
                .into_iter()
                .flatten()
                .any(|receipt| receipt.strip_prefix(prefix) == Some(suffix))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl<'a> CaseFacts<'a> {
    pub(super) fn get_case(self, key: &str, meter: &mut Meter<'_>) -> Result<Option<CaseView<'a>>> {
        get_case(self.read, self.continuity, key, meter)
    }

    pub(super) fn manifest(
        self,
        registration_key: &str,
        registration: &'a OrganizationRegistrationV1,
        meter: &mut Meter<'_>,
    ) -> Result<deposit::ManifestView<'a>> {
        let (current, _fee) = availability_manifest_root(
            self.read,
            self.manifest_rules,
            &registration.organization_id,
            meter,
        )?;
        let manifest = self.read.manifest(registration_key, registration, meter)?;
        meter.charge(1, manifest.root.len())?;
        if current != manifest.root {
            return Err(invalid("organization_manifest_drift").into());
        }
        Ok(manifest)
    }

    pub(super) fn has_evidence(
        self,
        registration: &OrganizationRegistrationV1,
        organization_id: &str,
        now: u64,
        meter: &mut Meter<'_>,
    ) -> Result<bool> {
        let watermark = activity_watermark(self.read, registration, organization_id, meter)?;
        Ok(watermark.observation_started.is_some()
            && watermark.pause.is_none()
            && watermark.complete_through >= now
            && catalogue_size(self.read, registration, organization_id, meter)? > 0)
    }

    /// Sum the original clock over certified rows. Unknown extensions carry
    /// zero clock, so they do not change this view.
    pub(super) fn clock(
        self,
        registration: &OrganizationRegistrationV1,
        organization_id: &str,
        tick: u64,
        meter: &mut Meter<'_>,
    ) -> Result<(u64, bool)> {
        let mut total = 0;
        let mut contains = false;
        let mut account = |interval: &OrganizationAvailabilityIntervalV1,
                           meter: &mut Meter<'_>|
         -> Result<()> {
            meter.charge(
                1,
                registration
                    .world_binding
                    .len()
                    .saturating_add(registration.registration_receipt.len()),
            )?;
            if let Some(contribution) = interval_clock_contribution(registration, interval, tick) {
                total += contribution;
            }
            contains |= certified_for_registration(registration, interval)
                && interval.from_world_tick <= tick
                && interval.through_world_tick >= tick;
            Ok(())
        };
        if let Some(continuity) = self.continuity {
            meter.lookup(continuity.availability.len(), organization_id.len())?;
            if let Some(intervals) = continuity.availability.get(organization_id) {
                for interval in intervals {
                    account(interval, meter)?;
                }
            }
        }
        for delta in self.read.staged_availability() {
            meter.charge(1, organization_id.len())?;
            if delta.organization_id == organization_id
                && let OrganizationAvailabilityIntervalChange::Append(interval) =
                    &delta.change.interval
            {
                account(interval, meter)?;
            }
        }
        Ok((total, contains))
    }

    pub(super) fn activity(
        self,
        registration: &'a OrganizationRegistrationV1,
        organization_id: &str,
        after_notice: Option<u64>,
        meter: &mut Meter<'_>,
    ) -> Result<Option<&'a OrganizationActivityReceiptV1>> {
        let complete =
            activity_watermark(self.read, registration, organization_id, meter)?.complete_through;
        let mut latest: Option<&OrganizationActivityReceiptV1> = None;
        let mut consider =
            |row: &'a OrganizationActivityReceiptV1, meter: &mut Meter<'_>| -> Result<()> {
                meter.charge(1, row.source_ref.len())?;
                if row.world_tick > complete {
                    return Ok(());
                }
                if let Some(notice) = after_notice {
                    let (clock, covered) =
                        self.clock(registration, organization_id, row.world_tick, meter)?;
                    if !covered || clock <= notice {
                        return Ok(());
                    }
                }
                if latest.is_none_or(|prior| {
                    (row.world_tick, &row.source_ref) >= (prior.world_tick, &prior.source_ref)
                }) {
                    latest = Some(row);
                }
                Ok(())
            };
        if let Some(continuity) = self.continuity {
            meter.lookup(continuity.activity_receipts.len(), organization_id.len())?;
            if let Some(receipts) = continuity.activity_receipts.get(organization_id) {
                meter.scan(receipts.len())?;
                for (key, row) in receipts {
                    consider(
                        staged_receipt(self.read, organization_id, key, meter)?.unwrap_or(row),
                        meter,
                    )?;
                }
            }
        }
        for stage in self.read.activity {
            meter.charge(1, organization_id.len())?;
            if let OrganizationActivityStage::Settlement {
                organization_id: org,
                receipt: Some((key, _)),
                ..
            } = stage
                && *org == organization_id
                && let Some(row) = staged_receipt(self.read, organization_id, key, meter)?
            {
                consider(row, meter)?;
            }
        }
        Ok(latest)
    }

    pub(super) fn controller(
        self,
        registration: &OrganizationRegistrationV1,
        actor: &str,
        meter: &mut Meter<'_>,
    ) -> Result<bool> {
        meter.lookup(registration.controller_bindings.len(), actor.len())?;
        Ok(binding_matches(
            self.read,
            registration.controller_bindings.get(actor),
            actor,
            meter,
        )?)
    }

    pub(super) fn holder(
        self,
        organization_id: &str,
        actor: &str,
        meter: &mut Meter<'_>,
    ) -> Result<bool> {
        let Some(row) = self.read.registration(organization_id, meter)? else {
            return Ok(false);
        };
        meter.charge(1, actor.len())?;
        if actor != row.founder_id {
            return Ok(member_matches(
                self.read,
                self.continuity,
                row,
                actor,
                meter,
            )?);
        }
        if !self.controller(row, actor, meter)? {
            return Ok(false);
        }
        meter.lookup(self.read.world.alliances.len(), organization_id.len())?;
        let Some(alliance) = self.read.world.alliances.get(organization_id) else {
            return Ok(false);
        };
        meter.charge(
            alliance.members.len(),
            alliance.members.len().saturating_mul(actor.len()),
        )?;
        Ok(alliance.members.iter().any(|member| member == actor))
    }

    pub(super) fn recipients_match(
        self,
        organization_id: &str,
        expected: &BTreeSet<String>,
        meter: &mut Meter<'_>,
    ) -> Result<bool> {
        let alliance = self.recipient_alliance(organization_id, meter)?;
        // The supplied set bounds the retained dedup index. Each expected
        // recipient must be backed by a live member or an eligible asset.
        let _fee = meter.reserve(
            requested_btree_bytes::<&str, ()>(expected.len()).ok_or_else(allocation_limit)?,
        )?;
        let mut seen = BTreeSet::new();
        let matched =
            self.visit_recipients_from(alliance, organization_id, meter, |id, meter| {
                meter.lookup(expected.len(), id.len())?;
                if !expected.contains(id) {
                    return Ok(false);
                }
                meter.lookup(seen.len(), id.len())?;
                seen.insert(id);
                Ok(true)
            })?;
        Ok(matched && seen.len() == expected.len())
    }

    pub(super) fn visit_recipients(
        self,
        organization_id: &str,
        meter: &mut Meter<'_>,
        recipient: impl FnMut(&'a str, &mut Meter<'_>) -> Result<bool>,
    ) -> Result<bool> {
        let alliance = self.recipient_alliance(organization_id, meter)?;
        self.visit_recipients_from(alliance, organization_id, meter, recipient)
    }

    fn recipient_alliance(
        self,
        organization_id: &str,
        meter: &mut Meter<'_>,
    ) -> Result<&'a crate::AllianceState> {
        meter.lookup(self.read.world.alliances.len(), organization_id.len())?;
        Ok(self
            .read
            .world
            .alliances
            .get(organization_id)
            .ok_or_else(|| invalid("organization_missing"))?)
    }

    fn visit_recipients_from(
        self,
        alliance: &'a crate::AllianceState,
        organization_id: &str,
        meter: &mut Meter<'_>,
        mut recipient: impl FnMut(&'a str, &mut Meter<'_>) -> Result<bool>,
    ) -> Result<bool> {
        for member in &alliance.members {
            if !recipient(member, meter)? {
                return Ok(false);
            }
        }
        let relevant = |row: &OrganizationManifestAssetV1| {
            row.organization_id == organization_id && row.held_in_trust && !row.disposed
        };
        if let Some(continuity) = self.continuity {
            meter.scan(continuity.assets.len())?;
            for (key, base) in &continuity.assets {
                let row = staged_asset(self.read, key, meter)?.unwrap_or(base);
                meter.charge(1, organization_id.len())?;
                if relevant(row) && !recipient(&row.contributor_id, meter)? {
                    return Ok(false);
                }
            }
        }
        for prior in self.read.staged_registrations(meter)? {
            if let OrganizationRegistrationChange::Enable { assets, .. } = &prior.change {
                for (key, _) in assets {
                    meter.charge(1, key.len())?;
                    let row = staged_asset(self.read, key, meter)?.expect("staged enable asset");
                    meter.charge(1, organization_id.len())?;
                    if relevant(row) && !recipient(&row.contributor_id, meter)? {
                        return Ok(false);
                    }
                }
            }
        }
        for stage in self.read.activity {
            meter.charge(1, organization_id.len())?;
            if let Some(key) = staged_new_asset_key(stage) {
                let row = staged_asset(self.read, key, meter)?.expect("staged asset");
                if relevant(row) && !recipient(&row.contributor_id, meter)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

pub(super) fn staged_receipt<'a>(
    read: OrganizationAvailabilityRead<'a>,
    organization_id: &str,
    key: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<&'a OrganizationActivityReceiptV1>> {
    for stage in read.activity.iter().rev() {
        meter.charge(1, organization_id.len().saturating_add(key.len()))?;
        if let OrganizationActivityStage::Settlement {
            organization_id: org,
            receipt: Some((candidate, row)),
            ..
        } = stage
            && *org == organization_id
            && *candidate == key
        {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

fn registration_asset<'a>(
    delta: &'a OrganizationRegistrationDelta,
    key: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<&'a OrganizationManifestAssetV1>> {
    if let OrganizationRegistrationChange::Enable { assets, .. } = &delta.change {
        for (candidate, row) in assets.iter().rev() {
            meter.charge(1, key.len())?;
            if candidate == key {
                return Ok(Some(row));
            }
        }
    }
    Ok(None)
}

pub(super) fn staged_new_asset_key<'a>(stage: &OrganizationActivityStage<'a>) -> Option<&'a str> {
    match stage {
        OrganizationActivityStage::Asset { key, .. } => Some(key),
        OrganizationActivityStage::Deposit(delta) => Some(&delta.asset_key),
        _ => None,
    }
}

pub(in super::super) fn staged_asset<'a>(
    read: OrganizationAvailabilityRead<'a>,
    key: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<&'a OrganizationManifestAssetV1>> {
    for stage in read.activity.iter().rev() {
        meter.charge(1, key.len())?;
        match stage {
            OrganizationActivityStage::Asset {
                key: candidate,
                row,
            } if *candidate == key => return Ok(Some(row)),
            OrganizationActivityStage::Deposit(delta) if delta.asset_key == key => {
                return Ok(Some(&delta.asset));
            }
            OrganizationActivityStage::Case(delta) => {
                if let OrganizationCaseChange::Custody(change) = &delta.change
                    && change.asset_key == key
                {
                    return Ok(Some(&change.asset));
                }
            }
            OrganizationActivityStage::Registration(delta) => {
                if let Some(row) = registration_asset(delta, key, meter)? {
                    return Ok(Some(row));
                }
            }
            _ => {}
        }
    }
    for delta in read.registration_prefix().iter().rev() {
        meter.charge(1, key.len())?;
        if let Some(row) = registration_asset(delta, key, meter)? {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

fn get_case<'a>(
    read: OrganizationAvailabilityRead<'a>,
    continuity: Option<&'a OrganizationContinuityStateV1>,
    key: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<CaseView<'a>>> {
    let mut open = None;
    let mut after_open = read.activity;
    for (position, stage) in read.activity.iter().enumerate().rev() {
        meter.charge(1, key.len())?;
        if let OrganizationActivityStage::Case(delta) = stage
            && delta.case_key == key
            && let OrganizationCaseChange::Open(row) = &delta.change
        {
            open = Some(row.as_ref());
            after_open = &read.activity[position + 1..];
            break;
        }
    }
    let row = if let Some(row) = open {
        row
    } else {
        let Some(continuity) = continuity else {
            return Ok(None);
        };
        meter.lookup(continuity.cases.len(), key.len())?;
        let Some(row) = continuity.cases.get(key) else {
            return Ok(None);
        };
        row
    };
    let mut view = CaseView::from_row(row);
    view.after_open = after_open;
    view.after_handoff = after_open;
    for (position, stage) in after_open.iter().enumerate() {
        meter.charge(1, key.len())?;
        match stage {
            OrganizationActivityStage::Case(delta) if delta.case_key == key => {
                match &delta.change {
                    OrganizationCaseChange::Open(_) => unreachable!("latest open already selected"),
                    OrganizationCaseChange::Notice(change) => {
                        view.phase = OrganizationContinuityPhaseV1::Notice;
                        view.revision = change.revision;
                        view.notified_at_clock = Some(change.notified_at_clock);
                        view.notified_at_world_tick = Some(change.notified_at_world_tick);
                        view.recipients = &change.recipients;
                    }
                    OrganizationCaseChange::Advance(change) => {
                        view.phase = change.phase;
                        view.revision = change.revision;
                        if change.protection_started_at_clock.is_some() {
                            view.candidate_window_starts_at_clock =
                                change.candidate_window_starts_at_clock;
                            view.protection_ends_at_clock = change.protection_ends_at_clock;
                        }
                    }
                    OrganizationCaseChange::Successor(change) => view.revision = change.revision,
                    OrganizationCaseChange::Handoff(change) => {
                        view.revision = change.revision;
                        view.phase = OrganizationContinuityPhaseV1::Protected;
                        view.handoff_candidate_id = Some(&change.candidate_id);
                        view.handoff_scope_refs = &change.scope_refs;
                        view.after_handoff = &after_open[position + 1..];
                        view.handoff_expires_at_clock = Some(change.expires_at_clock);
                    }
                    OrganizationCaseChange::Remedy(change) => view.revision = change.revision,
                    OrganizationCaseChange::Resolution(change) => {
                        view.revision = change.revision;
                        if let Some(reclaim) = &change.reclaim {
                            view.phase = reclaim.phase;
                            if reclaim.clears_handoff {
                                view.handoff_candidate_id = None;
                                view.handoff_expires_at_clock = None;
                            }
                        }
                    }
                    OrganizationCaseChange::Disposition(change) => {
                        view.revision = change.revision;
                        view.disposition_stage = change.stage;
                        if change.started_at_clock.is_some() {
                            view.phase = OrganizationContinuityPhaseV1::Disposition;
                        }
                    }
                    OrganizationCaseChange::Custody(change) => view.revision = change.revision,
                }
            }
            OrganizationActivityStage::Close(delta) => {
                meter.lookup(delta.cancellations.len(), key.len())?;
                if let Ok(index) = delta
                    .cancellations
                    .binary_search_by(|item| item.case_key.as_str().cmp(key))
                {
                    view.phase = OrganizationContinuityPhaseV1::Cancelled;
                    view.revision = delta.cancellations[index].revision;
                }
            }
            _ => {}
        }
    }
    Ok(Some(view))
}

/// Returns true if a visitor asked to stop.
pub(in super::super) fn for_each_case<'a>(
    read: OrganizationAvailabilityRead<'a>,
    continuity: Option<&'a OrganizationContinuityStateV1>,
    meter: &mut Meter<'_>,
    mut visit: impl FnMut(&'a str, CaseView<'a>, &mut Meter<'_>) -> Result<bool>,
) -> Result<bool> {
    if let Some(continuity) = continuity {
        meter.scan(continuity.cases.len())?;
        for key in continuity.cases.keys() {
            let row = get_case(read, Some(continuity), key, meter)?.expect("persisted case");
            if visit(key, row, meter)? {
                return Ok(true);
            }
        }
    }
    for (position, stage) in read.activity.iter().enumerate() {
        meter.charge(1, 0)?;
        if let OrganizationActivityStage::Case(delta) = stage
            && matches!(delta.change, OrganizationCaseChange::Open(_))
        {
            if let Some(base) = continuity {
                meter.lookup(base.cases.len(), delta.case_key.len())?;
                if base.cases.contains_key(&delta.case_key) {
                    continue;
                }
            }
            let current = get_case(read, continuity, &delta.case_key, meter)?.expect("staged case");
            if current.after_open.len() == read.activity.len() - position - 1
                && visit(&delta.case_key, current, meter)?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(in super::super) fn has_open_case(
    read: OrganizationAvailabilityRead<'_>,
    continuity: Option<&OrganizationContinuityStateV1>,
    organization_id: &str,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    for_each_case(read, continuity, meter, |_, case, meter| {
        meter.charge(1, organization_id.len())?;
        Ok(case.row.organization_id == organization_id
            && !matches!(
                case.phase,
                OrganizationContinuityPhaseV1::Cancelled | OrganizationContinuityPhaseV1::Resolved
            ))
    })
}
