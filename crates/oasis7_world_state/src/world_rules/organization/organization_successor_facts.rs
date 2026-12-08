//! Borrowed delivery, budget, candidate and remedy facts for handoff.
use super::*;
use crate::world::industrial_control::ResolvedAgentOwnerView;
use crate::world_rules::availability_work::allocation_limit;
use crate::world_rules::{AgentIndustrialOrderV1, AgentIndustrialPhaseV1};
use activity_close::activity_watermark;
use availability::member_matches;
use oasis7_proto::memory_budget::requested_btree_bytes;

type Result<T> = availability_work::Result<T>;

fn successor<'a>(
    stage: &'a OrganizationActivityStage<'a>,
    case_key: &str,
) -> Option<&'a OrganizationSuccessorChange> {
    if let OrganizationActivityStage::Case(delta) = stage
        && delta.case_key == case_key
        && let OrganizationCaseChange::Successor(change) = &delta.change
    {
        Some(change)
    } else {
        None
    }
}

impl<'a> CaseView<'a> {
    pub(super) fn candidate(
        self,
        case_key: &str,
        candidate: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<&'a OrganizationSuccessorCandidateV1>> {
        for stage in self.after_open.iter().rev() {
            meter.charge(1, case_key.len().saturating_add(candidate.len()))?;
            if let Some(change) = successor(stage, case_key)
                && change.candidate_key == candidate
            {
                return Ok(Some(&change.candidate));
            }
        }
        meter.lookup(self.row.candidates.len(), candidate.len())?;
        Ok(self.row.candidates.get(candidate))
    }

    pub(super) fn candidate_appointed(
        self,
        case_key: &str,
        actor: &str,
        candidate: &OrganizationSuccessorCandidateV1,
        meter: &mut Meter<'_>,
    ) -> Result<bool> {
        for stage in self.after_open.iter().rev() {
            meter.charge(1, case_key.len().saturating_add(actor.len()))?;
            let OrganizationActivityStage::Case(delta) = stage else {
                continue;
            };
            if delta.case_key != case_key {
                continue;
            }
            match &delta.change {
                OrganizationCaseChange::Handoff(change) if change.candidate_id == actor => {
                    return Ok(true);
                }
                OrganizationCaseChange::Handoff(change)
                    if change.previous_candidate_id.as_deref() == Some(actor) =>
                {
                    return Ok(false);
                }
                OrganizationCaseChange::Successor(change) if change.candidate_key == actor => {
                    return Ok(change.candidate.appointed);
                }
                OrganizationCaseChange::Resolution(change)
                    if change
                        .reclaim
                        .as_ref()
                        .and_then(|reclaim| reclaim.unappoint.as_deref())
                        == Some(actor) =>
                {
                    return Ok(false);
                }
                _ => {}
            }
        }
        Ok(candidate.appointed)
    }

    pub(super) fn for_each_candidate_key(
        self,
        case_key: &str,
        meter: &mut Meter<'_>,
        mut visit: impl FnMut(&str, &'a OrganizationSuccessorCandidateV1, &mut Meter<'_>) -> Result<()>,
    ) -> Result<()> {
        meter.scan(self.row.candidates.len())?;
        for key in self.row.candidates.keys() {
            visit(
                key,
                self.candidate(case_key, key, meter)?
                    .expect("stored candidate"),
                meter,
            )?;
        }
        for (position, stage) in self.after_open.iter().enumerate() {
            meter.charge(1, case_key.len())?;
            let Some(change) = successor(stage, case_key) else {
                continue;
            };
            let key = &change.candidate_key;
            meter.lookup(self.row.candidates.len(), key.len())?;
            if self.row.candidates.contains_key(key) {
                continue;
            }
            let mut superseded = false;
            for later in &self.after_open[position + 1..] {
                meter.charge(1, case_key.len().saturating_add(key.len()))?;
                if successor(later, case_key).is_some_and(|later| later.candidate_key == *key) {
                    superseded = true;
                    break;
                }
            }
            if !superseded {
                visit(key, &change.candidate, meter)?;
            }
        }
        Ok(())
    }
}

fn staged_order<'a>(
    read: OrganizationAvailabilityRead<'a>,
    key: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<(usize, &'a AgentIndustrialOrderV1)>> {
    for (position, stage) in read.activity.iter().enumerate().rev() {
        meter.charge(1, key.len())?;
        if let OrganizationActivityStage::IndustrialOrder {
            key: candidate,
            row,
        } = stage
            && *candidate == key
        {
            return Ok(Some((position, row)));
        }
    }
    Ok(None)
}

pub(super) fn qualified_deliveries<'a>(
    facts: CaseFacts<'_>,
    registration: &OrganizationRegistrationV1,
    organization_id: &str,
    candidate: &str,
    clock: u64,
    ids: impl ExactSizeIterator<Item = &'a str>,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    let count = ids.len();
    if count < 2 {
        return Ok(false);
    }
    let _fee =
        meter.reserve(requested_btree_bytes::<&str, ()>(count).ok_or_else(allocation_limit)?)?;
    let mut unmatched = BTreeSet::new();
    for id in ids {
        meter.lookup(unmatched.len(), id.len())?;
        if !unmatched.insert(id) {
            return Ok(false);
        }
    }
    let complete =
        activity_watermark(facts.read, registration, organization_id, meter)?.complete_through;
    let mut consider = |row: &AgentIndustrialOrderV1, meter: &mut Meter<'_>| -> Result<bool> {
        meter.charge(
            1,
            candidate
                .len()
                .saturating_add(registration.world_binding.len()),
        )?;
        let Some(delivered) = row.delivered_at else {
            return Ok(false);
        };
        if delivered > complete
            || row.owner_id != candidate
            || row.phase != AgentIndustrialPhaseV1::Delivered
            || row.quote.world_binding.as_deref() != Some(registration.world_binding.as_str())
        {
            return Ok(false);
        }
        meter.lookup(unmatched.len(), row.order_id.len())?;
        if unmatched.contains(row.order_id.as_str()) {
            let (delivered_clock, covered) =
                facts.clock(registration, organization_id, delivered, meter)?;
            if covered
                && delivered_clock <= clock
                && clock.saturating_sub(delivered_clock)
                    <= 120 * ORGANIZATION_CONTINUITY_PERIOD_TICKS_V1
            {
                meter.lookup(unmatched.len(), row.order_id.len())?;
                unmatched.remove(row.order_id.as_str());
            }
        }
        Ok(unmatched.is_empty())
    };
    let base = facts.manifest_rules.map(|rules| &rules.agent_orders);
    if let Some(base) = base {
        meter.scan(base.len())?;
        for (key, stored) in base {
            let row = staged_order(facts.read, key, meter)?.map_or(stored, |(_, row)| row);
            if consider(row, meter)? {
                return Ok(true);
            }
        }
    }
    for (position, stage) in facts.read.activity.iter().enumerate() {
        meter.charge(1, 0)?;
        if let OrganizationActivityStage::IndustrialOrder { key, row } = stage {
            if let Some(base) = base {
                meter.lookup(base.len(), key.len())?;
                if base.contains_key(*key) {
                    continue;
                }
            }
            if staged_order(facts.read, key, meter)?.is_some_and(|(latest, _)| latest == position)
                && consider(row, meter)?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(super) fn current_owner<'a>(
    facts: CaseFacts<'a>,
    candidate: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<ResolvedAgentOwnerView<'a>>> {
    Ok(facts.read.owner(facts.manifest_rules, candidate, meter)?)
}

pub(super) fn member_since(
    facts: CaseFacts<'_>,
    organization_id: &str,
    candidate: &str,
    at: u64,
    meter: &mut Meter<'_>,
) -> Result<Option<u64>> {
    let mut latest = None;
    let mut account = |&(joined, left, _): &(u64, Option<u64>, String)| {
        if joined <= at && left.is_none_or(|left| at < left) {
            latest = latest.max(Some(joined));
        }
    };
    if let Some(state) = facts.continuity {
        meter.lookup(state.membership_history.len(), organization_id.len())?;
        if let Some(org) = state.membership_history.get(organization_id) {
            meter.lookup(org.len(), candidate.len())?;
            if let Some(history) = org.get(candidate) {
                for entry in history {
                    meter.charge(1, 0)?;
                    account(entry);
                }
            }
        }
    }
    for stage in facts.read.staged_registrations(meter)? {
        meter.charge(1, organization_id.len())?;
        if stage.organization_id == organization_id
            && let OrganizationRegistrationChange::Enable { members, .. } = &stage.change
        {
            for member in members {
                meter.charge(1, candidate.len())?;
                if member.member_id == candidate {
                    account(&member.interval);
                }
            }
        }
    }
    Ok(latest)
}

pub(super) fn in_alliance(
    facts: CaseFacts<'_>,
    organization_id: &str,
    candidate: &str,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    meter.lookup(facts.read.world.alliances.len(), organization_id.len())?;
    let Some(alliance) = facts.read.world.alliances.get(organization_id) else {
        return Ok(false);
    };
    for member in &alliance.members {
        meter.charge(1, candidate.len())?;
        if member == candidate {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn member_qualified(
    facts: CaseFacts<'_>,
    registration: &OrganizationRegistrationV1,
    case: CaseView<'_>,
    candidate: &str,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    if !member_matches(facts.read, facts.continuity, registration, candidate, meter)?
        || !in_alliance(facts, &case.row.organization_id, candidate, meter)?
    {
        return Ok(false);
    }
    let Some(notice_tick) = case.notified_at_world_tick else {
        return Ok(false);
    };
    let Some(joined) = member_since(
        facts,
        &case.row.organization_id,
        candidate,
        notice_tick,
        meter,
    )?
    else {
        return Ok(false);
    };
    let notice_clock = case.notified_at_clock.unwrap_or(0);
    let (joined_clock, _) = facts.clock(registration, &case.row.organization_id, joined, meter)?;
    Ok(joined_clock <= notice_clock
        && notice_clock.saturating_sub(joined_clock) >= ORGANIZATION_CANDIDATE_TICKS_V1)
}

pub(in super::super) fn staged_amount(
    read: OrganizationAvailabilityRead<'_>,
    id: &MaterialLedgerId,
    candidate: &str,
    kind: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<(usize, i64)>> {
    for (position, stage) in read.activity.iter().enumerate().rev() {
        meter.charge(1, candidate.len())?;
        match stage {
            OrganizationActivityStage::Material { ledger, balances } if *ledger == id => {
                meter.lookup(balances.len(), kind.len())?;
                if let Some(&amount) = balances.get(kind) {
                    return Ok(Some((position, amount)));
                }
            }
            OrganizationActivityStage::Deposit(delta) if &delta.debit.ledger == id => {
                meter.charge(1, kind.len())?;
                if delta.debit.material == kind {
                    return Ok(Some((position, delta.debit.balance)));
                }
            }
            OrganizationActivityStage::Case(delta) => {
                if let OrganizationCaseChange::Custody(change) = &delta.change
                    && &change.credit.ledger == id
                {
                    meter.charge(1, kind.len())?;
                    if change.credit.material == kind {
                        return Ok(Some((position, change.credit.balance)));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(None)
}

/// Distinguish a missing ledger from a present empty budget.
pub(super) fn positive_budget(
    facts: CaseFacts<'_>,
    candidate: &str,
    meter: &mut Meter<'_>,
    mut visit: impl FnMut(&str, i64, &mut Meter<'_>) -> Result<()>,
) -> Result<Option<usize>> {
    let _fee = meter.reserve(candidate.len())?;
    meter.charge(1, candidate.len())?;
    let id = MaterialLedgerId::agent(candidate);
    let ledgers = &facts.read.world.material_ledgers;
    meter.lookup(ledgers.len(), candidate.len())?;
    let base = ledgers.get(&id);
    let mut present = base.is_some();
    let mut count = 0;
    if let Some(base) = base {
        meter.scan(base.len())?;
        for (kind, &stored) in base {
            let current = staged_amount(facts.read, &id, candidate, kind, meter)?
                .map_or(stored, |(_, amount)| amount);
            if current > 0 {
                visit(kind, current, meter)?;
                count += 1;
            }
        }
    }
    for (position, stage) in facts.read.activity.iter().enumerate() {
        meter.charge(1, candidate.len())?;
        let mut consider = |kind: &str, amount: i64, meter: &mut Meter<'_>| -> Result<()> {
            if amount <= 0 {
                return Ok(());
            }
            if let Some(base) = base {
                meter.lookup(base.len(), kind.len())?;
                if base.contains_key(kind) {
                    return Ok(());
                }
            }
            if staged_amount(facts.read, &id, candidate, kind, meter)?
                .is_some_and(|(latest, _)| latest == position)
            {
                visit(kind, amount, meter)?;
                count += 1;
            }
            Ok(())
        };
        match stage {
            OrganizationActivityStage::Material { ledger, balances } if *ledger == &id => {
                present = true;
                meter.scan(balances.len())?;
                for (kind, &amount) in *balances {
                    consider(kind, amount, meter)?;
                }
            }
            OrganizationActivityStage::Deposit(delta) if delta.debit.ledger == id => {
                present = true;
                consider(&delta.debit.material, delta.debit.balance, meter)?;
            }
            OrganizationActivityStage::Case(delta) => {
                if let OrganizationCaseChange::Custody(change) = &delta.change
                    && change.credit.ledger == id
                {
                    present = true;
                    consider(&change.credit.material, change.credit.balance, meter)?;
                }
            }
            _ => {}
        }
    }
    Ok(present.then_some(count))
}

pub(super) fn budget_matches(
    facts: CaseFacts<'_>,
    candidate: &str,
    expected: &BTreeMap<String, i64>,
    meter: &mut Meter<'_>,
) -> Result<Option<bool>> {
    let mut matches = true;
    let count = positive_budget(facts, candidate, meter, |kind, amount, meter| {
        meter.lookup(expected.len(), kind.len())?;
        matches &= expected.get(kind) == Some(&amount);
        Ok(())
    })?;
    Ok(count.map(|count| matches && count == expected.len()))
}

pub(super) fn intersects(
    left: &BTreeSet<String>,
    right: &BTreeSet<String>,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    for item in left {
        meter.lookup(right.len(), item.len())?;
        if right.contains(item) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn case_scope(
    case: &OrganizationContinuityCaseV1,
    refs: &BTreeSet<String>,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    for item in refs {
        meter.charge(1, case.case_id.len().saturating_add("case:".len()))?;
        if item.strip_prefix("case:") == Some(case.case_id.as_str()) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn quarantined(
    case_key: &str,
    case: CaseView<'_>,
    scope: &BTreeSet<String>,
    organization_scope: bool,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    case.for_each_quarantine(case_key, meter, |item, meter| {
        meter.charge(1, case.row.case_id.len().saturating_add("case:".len()))?;
        meter.lookup(scope.len(), item.len())?;
        Ok(scope.contains(item)
            || (item.strip_prefix("case:") == Some(case.row.case_id.as_str())
                && (!organization_scope
                    || intersects(&case.row.manifest_asset_refs, scope, meter)?)))
    })
}

pub(super) fn pending_remedy(
    case_key: &str,
    case: CaseView<'_>,
    scope: &BTreeSet<String>,
    organization_scope: bool,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    case.for_each_remedy(case_key, meter, |remedy, meter| {
        meter.charge(1, 0)?;
        if remedy.outcome.is_some() {
            return Ok(false);
        }
        let refs = &remedy.row.scope_refs;
        if !organization_scope && case_scope(case.row, refs, meter)? {
            return Ok(true);
        }
        Ok(intersects(refs, scope, meter)?
            || (organization_scope
                && case_scope(case.row, refs, meter)?
                && intersects(&case.row.manifest_asset_refs, scope, meter)?))
    })
}

pub(super) fn organization_scope_blocked(
    facts: CaseFacts<'_>,
    organization_id: &str,
    scope: &BTreeSet<String>,
    check: impl Fn(&str, CaseView<'_>, &BTreeSet<String>, bool, &mut Meter<'_>) -> Result<bool>,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    for_each_case(facts.read, facts.continuity, meter, |key, case, meter| {
        meter.charge(1, organization_id.len())?;
        Ok(case.row.organization_id == organization_id && check(key, case, scope, true, meter)?)
    })
}

pub(super) fn conflicted(
    case_key: &str,
    case: CaseView<'_>,
    candidate: &str,
    scope: &BTreeSet<String>,
    meter: &mut Meter<'_>,
) -> Result<bool> {
    case.for_each_remedy(case_key, meter, |remedy, meter| {
        meter.charge(1, candidate.len())?;
        Ok(remedy.outcome.is_none()
            && remedy.row.requester_id == candidate
            && intersects(&remedy.row.scope_refs, scope, meter)?)
    })
}
