//! Sparse preparation of the two organization availability commands.
use super::*;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use crate::state::TickMaterialLedgerEdits;
use crate::util::measure_json_with_work_v1;
use crate::world_rules::availability_work::{self, Failure, Meter, allocation_limit};
use crate::world_rules::{WorldRuleReceiptV1, request_key, validate_id};
use crate::{AgentCell, DomainEvent};
use commands::availability_commands::{
    AvailabilityFacts, AvailabilityRequest, AvailabilitySelection, IntervalSelection,
    LastAvailability, select_availability,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use std::mem::size_of;

#[path = "organization_latest_inputs.rs"]
mod latest_inputs;
pub use latest_inputs::OrganizationActorFiles;
pub(super) use latest_inputs::for_each_effective;
#[cfg(test)]
#[path = "organization_latest_input_tests.rs"]
mod latest_input_tests;

/// Borrowed latest world-rule data. The retained world supplies unchanged
/// actor, ownership and validator facts; the rules view can be more recent
/// than its embedded world-rule state.
#[derive(Clone, Copy)]
pub struct OrganizationAvailabilityRead<'a> {
    pub(super) world: &'a WorldState,
    pub(super) rules: Option<&'a WorldRulesStateV1>,
    staged: &'a [&'a OrganizationAvailabilityDelta],
    registrations: &'a [&'a OrganizationRegistrationDelta],
    pub(super) activity: &'a [OrganizationActivityStage<'a>],
    proposals: &'a [(&'a str, &'a crate::GovernanceProposalState)],
    pub(super) settlement_alliances: &'a [(&'a str, Option<&'a crate::AllianceState>)],
    pub(super) blocked: &'a [String],
    material_edits: Option<&'a TickMaterialLedgerEdits>,
}

impl<'a> OrganizationAvailabilityRead<'a> {
    pub(super) fn latest_alliance(
        self,
        organization_id: &str,
        meter: &mut Meter<'_>,
    ) -> availability_work::Result<Option<&'a crate::AllianceState>> {
        let edits = self.settlement_alliances;
        let mut current = None;
        if !edits.is_empty() {
            meter.scan(edits.len())?;
            let mut previous = None;
            for &(key, row) in edits {
                meter.charge(2, key.len().saturating_mul(2))?;
                if previous.is_some_and(|prior: &str| prior >= key) {
                    return Err(allocation_limit().into());
                }
                previous = Some(key);
                if key == organization_id {
                    current = Some(row);
                }
            }
        }
        let alliance = match current {
            Some(row) => row,
            None => {
                meter.lookup(self.world.alliances.len(), organization_id.len())?;
                self.world.alliances.get(organization_id)
            }
        };
        Ok(alliance)
    }

    pub fn with_blocked_agents(mut self, current: &'a [String]) -> Self {
        self.blocked = current;
        self
    }
    pub fn from_world(world: &'a WorldState) -> Self {
        Self::from_rules(world, world.world_rules.as_ref())
    }

    pub fn from_rules(world: &'a WorldState, rules: Option<&'a WorldRulesStateV1>) -> Self {
        Self {
            world,
            rules,
            staged: &[],
            registrations: &[],
            activity: &[],
            proposals: &[],
            blocked: &world.gameplay_policy.blocked_agents,
            material_edits: None,
            settlement_alliances: &[],
        }
    }

    /// Borrow strictly sorted edits for settlement counterparty checks.
    /// A removed alliance must not fall back to its retained membership.
    // dark: #8600
    pub fn with_settlement_alliances(
        mut self,
        edits: &'a [(&'a str, Option<&'a crate::AllianceState>)],
    ) -> Self {
        self.settlement_alliances = edits;
        self
    }

    /// Read earlier availability changes in application order without
    /// requiring an installed copy of the rules or of the continuity state.
    pub fn with_staged(mut self, staged: &'a [&'a OrganizationAvailabilityDelta]) -> Self {
        self.staged = staged;
        self
    }

    /// Include registration results accepted by the same candidate.
    pub fn with_staged_registrations(
        mut self,
        registrations: &'a [&'a OrganizationRegistrationDelta],
    ) -> Self {
        self.registrations = registrations;
        self
    }

    /// Borrow accepted organization and economic changes in application order.
    /// Rows supplied by `with_staged_registrations` precede this sequence.
    // dark: #8600
    pub fn with_staged_activity(mut self, activity: &'a [OrganizationActivityStage<'a>]) -> Self {
        self.activity = activity;
        self
    }

    pub(super) fn staged_registrations(
        self,
        meter: &mut Meter<'_>,
    ) -> Result<
        impl DoubleEndedIterator<Item = &'a OrganizationRegistrationDelta> + use<'a>,
        ControlPageError,
    > {
        if !self.activity.is_empty() {
            meter.scan(self.activity.len())?;
        }
        Ok(self
            .registrations
            .iter()
            .copied()
            .chain(self.activity.iter().filter_map(|stage| match stage {
                OrganizationActivityStage::Registration(delta) => Some(*delta),
                _ => None,
            })))
    }

    pub(super) fn staged_availability(self) -> &'a [&'a OrganizationAvailabilityDelta] {
        self.staged
    }

    pub(super) fn registration_prefix(self) -> &'a [&'a OrganizationRegistrationDelta] {
        self.registrations
    }

    /// Read the common Tick bank's actual accepted edits. A removal is
    /// authoritative zero for arithmetic; absent edits leave ordered facts
    /// and retained raw balances available to the existing reducer.
    // dark: #8600
    pub fn with_latest_material_edits(mut self, edits: &'a TickMaterialLedgerEdits) -> Self {
        self.material_edits = Some(edits);
        self
    }

    pub(super) fn raw_material_balance(
        self,
        ledger: &MaterialLedgerId,
        owner: &str,
        material: &str,
        hot_ledgers: Option<&BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>>,
        meter: &mut Meter<'_>,
    ) -> availability_work::Result<i64> {
        if let Some(rows) = self.material_edits {
            meter.lookup(
                rows.len(),
                size_of::<MaterialLedgerId>().saturating_add(owner.len()),
            )?;
            if let Some(row) = rows.get(ledger) {
                meter.lookup(row.len(), material.len())?;
                if let Some(edit) = row.get(material) {
                    return Ok(edit.value().unwrap_or_default());
                }
            }
        }
        if let Some((_, value)) = cases::staged_amount(self, ledger, owner, material, meter)? {
            return Ok(value);
        }
        let mut values = None;
        if let Some(rows) = hot_ledgers {
            meter.lookup(rows.len(), owner.len())?;
            values = rows.get(ledger);
        }
        if values.is_none() {
            let retained = &self.world.material_ledgers;
            meter.lookup(retained.len(), owner.len())?;
            values = retained.get(ledger);
        }
        if let Some(values) = values {
            meter.lookup(values.len(), material.len())?;
            Ok(values.get(material).copied().unwrap_or_default())
        } else {
            Ok(0)
        }
    }

    /// Borrow earlier authoritative governance rows in application order.
    pub fn with_staged_governance(
        mut self,
        rows: &'a [(&'a str, &'a crate::GovernanceProposalState)],
    ) -> Self {
        self.proposals = rows;
        self
    }

    pub(super) fn governance_proposal(
        self,
        key: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<&'a crate::GovernanceProposalState>, ControlPageError> {
        for &(candidate, proposal) in self.proposals.iter().rev() {
            meter.charge(1, key.len())?;
            if candidate == key {
                return Ok(Some(proposal));
            }
        }
        meter.lookup(self.world.governance_proposals.len(), key.len())?;
        Ok(self.world.governance_proposals.get(key))
    }

    pub(super) fn registration(
        self,
        organization_id: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<&'a OrganizationRegistrationV1>, ControlPageError> {
        self.registration_with_base(
            self.rules.map(|rules| &rules.organization_continuity),
            organization_id,
            meter,
        )
    }

    pub(super) fn registration_with_base(
        self,
        continuity: Option<&'a OrganizationContinuityStateV1>,
        organization_id: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<&'a OrganizationRegistrationV1>, ControlPageError> {
        for delta in self.staged_registrations(meter)?.rev() {
            meter.charge(1, organization_id.len())?;
            if let OrganizationRegistrationChange::Enable { registration, .. } = &delta.change
                && delta.organization_id == organization_id
            {
                return Ok(Some(registration));
            }
        }
        let Some(continuity) = continuity else {
            return Ok(None);
        };
        let registrations = &continuity.registrations;
        meter.lookup(registrations.len(), organization_id.len())?;
        Ok(registrations.get(organization_id))
    }

    fn staged_receipts(
        self,
    ) -> impl DoubleEndedIterator<Item = (&'a str, &'a WorldRuleReceiptV1)> + use<'a> {
        self.staged
            .iter()
            .filter_map(|delta| delta.receipt.as_ref().map(|(key, row)| (key.as_str(), row)))
            .chain(
                self.registrations
                    .iter()
                    .map(|delta| (delta.receipt.0.as_str(), &delta.receipt.1)),
            )
            .chain(self.activity.iter().filter_map(|stage| match stage {
                OrganizationActivityStage::Registration(delta) => {
                    Some((delta.receipt.0.as_str(), &delta.receipt.1))
                }
                OrganizationActivityStage::Case(delta) => {
                    Some((delta.receipt.0.as_str(), &delta.receipt.1))
                }
                OrganizationActivityStage::RuleReceipt { key, row } => Some((*key, *row)),
                OrganizationActivityStage::Deposit(row) => {
                    Some((row.receipt.0.as_str(), &row.receipt.1))
                }
                _ => None,
            }))
    }

    fn latest_staged_receipt(
        self,
        key: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<(usize, &'a WorldRuleReceiptV1)>, ControlPageError> {
        meter.scan(
            self.staged
                .len()
                .saturating_add(self.registrations.len())
                .saturating_add(self.activity.len()),
        )?;
        let mut latest = None;
        for (position, (candidate, row)) in self.staged_receipts().enumerate() {
            meter.charge(1, key.len())?;
            if candidate == key {
                latest = Some((position, row));
            }
        }
        Ok(latest)
    }

    fn receipt(
        self,
        key: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<&'a WorldRuleReceiptV1>, ControlPageError> {
        if let Some((_, row)) = self.latest_staged_receipt(key, meter)? {
            return Ok(Some(row));
        }
        let Some(rules) = self.rules else {
            return Ok(None);
        };
        meter.lookup(rules.requests.len(), key.len())?;
        Ok(rules.requests.get(key))
    }

    pub(super) fn for_each_receipt(
        self,
        rules: Option<&'a WorldRulesStateV1>,
        meter: &mut Meter<'_>,
        mut visit: impl FnMut(
            &'a str,
            &'a WorldRuleReceiptV1,
            &mut Meter<'_>,
        ) -> availability_work::Result<bool>,
    ) -> availability_work::Result<()> {
        if let Some(rules) = rules {
            meter.scan(rules.requests.len())?;
            for (key, row) in &rules.requests {
                let current = self
                    .latest_staged_receipt(key, meter)?
                    .map_or(row, |(_, value)| value);
                if visit(key, current, meter)? {
                    return Ok(());
                }
            }
        }
        meter.scan(
            self.staged
                .len()
                .saturating_add(self.registrations.len())
                .saturating_add(self.activity.len()),
        )?;
        for (index, (key, row)) in self.staged_receipts().enumerate() {
            meter.charge(1, key.len())?;
            if let Some(rules) = rules {
                meter.lookup(rules.requests.len(), key.len())?;
                if rules.requests.contains_key(key) {
                    continue;
                }
            }
            if self
                .latest_staged_receipt(key, meter)?
                .is_some_and(|(latest, _)| index == latest)
                && visit(key, row, meter)?
            {
                break;
            }
        }
        Ok(())
    }

    pub(super) fn last_accounted(
        self,
        organization_id: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<u64>, ControlPageError> {
        for delta in self.staged.iter().rev() {
            meter.charge(1, organization_id.len())?;
            if delta.organization_id == organization_id {
                return Ok(Some(delta.change.last_accounted_world_tick));
            }
        }
        Ok(None)
    }

    pub(super) fn last_interval(
        self,
        continuity: Option<&'a OrganizationContinuityStateV1>,
        organization_id: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<LastAvailability<'a>>, ControlPageError> {
        let mut extension = None;
        for delta in self.staged.iter().rev() {
            meter.charge(1, organization_id.len())?;
            if delta.organization_id != organization_id {
                continue;
            }
            match &delta.change.interval {
                OrganizationAvailabilityIntervalChange::Append(row) => {
                    return Ok(Some(LastAvailability::new(row, extension)));
                }
                OrganizationAvailabilityIntervalChange::ExtendLast { through_world_tick } => {
                    extension.get_or_insert(*through_world_tick);
                }
            }
        }
        let Some(continuity) = continuity else {
            return Ok(None);
        };
        meter.lookup(continuity.availability.len(), organization_id.len())?;
        Ok(continuity
            .availability
            .get(organization_id)
            .and_then(|rows| rows.last())
            .map(|row| LastAvailability::new(row, extension)))
    }
}

#[derive(Debug)]
pub enum OrganizationAvailabilityIntervalChange {
    Append(OrganizationAvailabilityIntervalV1),
    ExtendLast { through_world_tick: u64 },
}

#[derive(Debug)]
pub struct OrganizationAvailabilityChange {
    pub last_accounted_world_tick: u64,
    pub availability_paused_reason: Option<String>,
    pub interval: OrganizationAvailabilityIntervalChange,
}

/// Owns only the changed scalars, appended interval or extension, and receipt.
/// A runtime candidate must supply the physical map/Vec backing for insertion.
#[derive(Debug)]
pub struct OrganizationAvailabilityDelta {
    pub organization_id: String,
    pub change: OrganizationAvailabilityChange,
    pub activity: Option<(String, u64)>,
    pub receipt: Option<(String, WorldRuleReceiptV1)>,
}

#[derive(Debug)]
pub struct OwnedOrganizationAvailabilityDelta {
    change: OrganizationAvailabilityDelta,
    fee: MemoryReservation,
}

impl OwnedOrganizationAvailabilityDelta {
    pub fn change(&self) -> &OrganizationAvailabilityDelta {
        &self.change
    }

    pub fn reserved_owned_bytes(&self) -> usize {
        self.fee.bytes()
    }

    /// Move the original owned fields only into a same-pool candidate.
    pub fn transfer_into(
        mut self,
        fee: &mut MemoryReservation,
    ) -> std::result::Result<OrganizationAvailabilityDelta, ControlPageError> {
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        Ok(self.change)
    }
}

#[derive(Debug)]
pub enum OrganizationAvailabilityError {
    Rejected(ReservedValue<WorldError>),
    Control(ControlPageError),
}

pub(in crate::world_rules) fn apply_availability_change(
    continuity: &mut OrganizationContinuityStateV1,
    organization_id: &str,
    change: OrganizationAvailabilityChange,
) {
    let OrganizationAvailabilityChange {
        last_accounted_world_tick,
        availability_paused_reason,
        interval,
    } = change;
    match interval {
        OrganizationAvailabilityIntervalChange::Append(interval) => continuity
            .availability
            .entry(organization_id.to_owned())
            .or_default()
            .push(interval),
        OrganizationAvailabilityIntervalChange::ExtendLast { through_world_tick } => {
            continuity
                .availability
                .get_mut(organization_id)
                .and_then(|intervals| intervals.last_mut())
                .expect("validated prior availability interval")
                .through_world_tick = through_world_tick;
        }
    }
    let registration = continuity
        .registrations
        .get_mut(organization_id)
        .expect("validated organization registration");
    registration.last_accounted_world_tick = last_accounted_world_tick;
    registration.availability_paused_reason = availability_paused_reason;
}

#[derive(Clone, Copy)]
pub(super) struct Event<'a> {
    pub(super) action_id: u64,
    pub(super) actor: &'a str,
    pub(super) request_id: &'a str,
    pub(super) world_binding: Option<&'a str>,
    pub(super) command: &'a WorldRuleCommandV1,
    pub(super) inner: &'a Command,
}

impl<'a> Event<'a> {
    pub(super) fn read(event: &'a DomainEvent) -> Option<Self> {
        let DomainEvent::WorldRuleCommitted {
            action_id,
            actor_id,
            request_id,
            world_binding,
            command,
            ..
        } = event
        else {
            return None;
        };
        let WorldRuleCommandV1::OrganizationContinuity { command: inner } = command else {
            return None;
        };
        Some(Self {
            action_id: *action_id,
            actor: actor_id,
            request_id,
            world_binding: world_binding.as_deref(),
            command,
            inner,
        })
    }
}

struct Plan<'a> {
    event: Event<'a>,
    organization_id: &'a str,
    key: String,
    key_fee: Option<MemoryReservation>,
    now: u64,
    selection: AvailabilitySelection<'a>,
}

impl Plan<'_> {
    fn records_receipt(&self) -> bool {
        !self.event.command.is_runtime_observation()
    }

    fn dynamic_bytes(&self, command_bytes: usize) -> Result<usize, ControlPageError> {
        let interval_bytes = match &self.selection.interval {
            IntervalSelection::Extend => 0,
            IntervalSelection::Append {
                binding,
                registration_receipt,
                certificate_hash,
                ..
            } => checked_sum(&[
                binding.len(),
                registration_receipt.len(),
                certificate_hash.capacity(),
            ])?,
        };
        let receipt_bytes = if self.records_receipt() {
            checked_sum(&[
                self.key.capacity(),
                self.event.actor.len(),
                self.event.request_id.len(),
                self.organization_id.len(),
                command_bytes,
            ])?
        } else {
            0
        };
        checked_sum(&[
            size_of::<OrganizationAvailabilityDelta>(),
            self.organization_id.len(),
            self.selection.pause.map_or(0, str::len),
            interval_bytes,
            receipt_bytes,
            if self.event.action_id > 0 {
                self.event.actor.len()
            } else {
                0
            },
        ])
    }

    fn materialize(self) -> OrganizationAvailabilityDelta {
        let organization_id = self.organization_id;
        let records_receipt = self.records_receipt();
        let receipt = records_receipt.then(|| {
            (
                self.key,
                WorldRuleReceiptV1 {
                    request_id: self.event.request_id.to_owned(),
                    actor_id: self.event.actor.to_owned(),
                    command: self.event.command.clone(),
                    committed_at: self.now,
                    result_id: organization_id.to_owned(),
                },
            )
        });
        let change = OrganizationAvailabilityDelta {
            organization_id: organization_id.to_owned(),
            change: self.selection.materialize(),
            activity: (self.event.action_id > 0).then(|| (self.event.actor.to_owned(), self.now)),
            receipt,
        };
        drop(self.key_fee);
        change
    }
}

pub(super) fn checked_sum(bytes: &[usize]) -> Result<usize, ControlPageError> {
    bytes
        .iter()
        .copied()
        .try_fold(0usize, usize::checked_add)
        .ok_or_else(allocation_limit)
}

pub(super) fn binding_matches(
    read: OrganizationAvailabilityRead<'_>,
    binding: Option<&OrganizationControllerBindingV1>,
    actor: &str,
    meter: &mut Meter<'_>,
) -> Result<bool, ControlPageError> {
    let actual = read.owner(read.rules, actor, meter)?;
    if let Some((binding, actual)) = binding.zip(actual) {
        meter.charge(
            1,
            binding
                .root_agent_id
                .len()
                .saturating_add(binding.player_id.len())
                .saturating_add(binding.source_id.len()),
        )?;
        return Ok(!binding.root_agent_id.is_empty()
            && !binding.player_id.is_empty()
            && !binding.source_id.is_empty()
            && binding.generation > 0
            && actual.primary_agent_id == binding.root_agent_id
            && actual.player_id == binding.player_id
            && actual.source_id_matches(&binding.source_id)
            && actual.generation == binding.generation);
    }
    Ok(false)
}

fn controller_matches(
    read: OrganizationAvailabilityRead<'_>,
    continuity: Option<&OrganizationContinuityStateV1>,
    registration: &OrganizationRegistrationV1,
    actor: &str,
    meter: &mut Meter<'_>,
) -> Result<bool, ControlPageError> {
    meter.lookup(registration.controller_bindings.len(), actor.len())?;
    let Some(binding) = registration.controller_bindings.get(actor) else {
        return Ok(true);
    };
    if binding_matches(read, Some(binding), actor, meter)? {
        return Ok(true);
    }
    member_matches(read, continuity, registration, actor, meter)
}

pub(super) fn member_matches(
    read: OrganizationAvailabilityRead<'_>,
    continuity: Option<&OrganizationContinuityStateV1>,
    registration: &OrganizationRegistrationV1,
    actor: &str,
    meter: &mut Meter<'_>,
) -> Result<bool, ControlPageError> {
    let state = read.world;
    meter.charge(1, actor.len())?;
    if actor == registration.founder_id {
        return Ok(false);
    }
    meter.lookup(state.alliances.len(), registration.organization_id.len())?;
    let Some(alliance) = state.alliances.get(&registration.organization_id) else {
        return Ok(false);
    };
    meter.charge(
        alliance.members.len(),
        alliance.members.len().saturating_mul(actor.len()),
    )?;
    if !alliance.members.iter().any(|member| member == actor) {
        return Ok(false);
    }
    let mut active_staged_member = false;
    for delta in read.staged_registrations(meter)?.rev() {
        meter.charge(1, registration.organization_id.len())?;
        if delta.organization_id == registration.organization_id
            && let OrganizationRegistrationChange::Enable { members, .. } = &delta.change
        {
            for member in members {
                meter.charge(1, actor.len())?;
                if member.member_id == actor {
                    active_staged_member = true;
                    break;
                }
            }
            break;
        }
    }
    if !active_staged_member {
        let Some(continuity) = continuity else {
            return Ok(false);
        };
        meter.lookup(
            continuity.membership_history.len(),
            registration.organization_id.len(),
        )?;
        let Some(members) = continuity
            .membership_history
            .get(&registration.organization_id)
        else {
            return Ok(false);
        };
        meter.lookup(members.len(), actor.len())?;
        if !members
            .get(actor)
            .and_then(|rows| rows.last())
            .is_some_and(|(_, left, _)| left.is_none())
        {
            return Ok(false);
        }
    }
    meter.lookup(
        registration.membership_controller_bindings.len(),
        actor.len(),
    )?;
    binding_matches(
        read,
        registration.membership_controller_bindings.get(actor),
        actor,
        meter,
    )
}

pub(super) struct CommitKey {
    pub(super) key: String,
    pub(super) fee: Option<MemoryReservation>,
}

#[derive(Clone, Copy)]
pub(super) struct RuleCommitInput<'a> {
    pub(super) action_id: u64,
    pub(super) actor: &'a str,
    pub(super) request_id: &'a str,
    pub(super) command: &'a WorldRuleCommandV1,
    pub(super) world_binding: Option<&'a str>,
}

impl<'a> RuleCommitInput<'a> {
    pub(super) fn read(event: &'a DomainEvent) -> Option<Self> {
        let DomainEvent::WorldRuleCommitted {
            action_id,
            actor_id,
            request_id,
            command,
            world_binding,
            ..
        } = event
        else {
            return None;
        };
        Some(Self {
            action_id: *action_id,
            actor: actor_id,
            request_id,
            command,
            world_binding: world_binding.as_deref(),
        })
    }
}

pub(super) fn prepare_commit(
    read: OrganizationAvailabilityRead<'_>,
    event: Event<'_>,
    meter: &mut Meter<'_>,
) -> availability_work::Result<Option<CommitKey>> {
    prepare_rule_commit(
        read,
        RuleCommitInput {
            action_id: event.action_id,
            actor: event.actor,
            request_id: event.request_id,
            command: event.command,
            world_binding: event.world_binding,
        },
        meter,
    )
}

pub(super) fn prepare_rule_commit(
    read: OrganizationAvailabilityRead<'_>,
    event: RuleCommitInput<'_>,
    meter: &mut Meter<'_>,
) -> availability_work::Result<Option<CommitKey>> {
    meter.charge(2, event.actor.len().saturating_add(event.request_id.len()))?;
    validate_id(event.actor)?;
    validate_id(event.request_id)?;
    if !read.actor_present(event.actor, meter)? {
        return Err(invalid("actor_not_found").into());
    }
    // Stable request key is the fixed 5-byte prefix and 64 hexadecimal bytes.
    let key_fee = meter.reserve(128)?;
    meter.charge(2, event.actor.len() + event.request_id.len() + 69)?;
    let key = request_key(event.actor, event.request_id);
    if let Some(receipt) = read.receipt(&key, meter)? {
        meter.charge(1, event.actor.len())?;
        if receipt.actor_id != event.actor
            || std::mem::discriminant(&receipt.command) != std::mem::discriminant(event.command)
            || matches!((&receipt.command, event.command),
                (WorldRuleCommandV1::OrganizationContinuity { command: prior },
                 WorldRuleCommandV1::OrganizationContinuity { command: current })
                    if std::mem::discriminant(prior) != std::mem::discriminant(current))
        {
            return Err(invalid("request_content_conflict").into());
        }
        // Meter the actual typed comparison inputs before derived Eq.
        measure_json_with_work_v1(event.command, meter.work)?;
        measure_json_with_work_v1(&receipt.command, meter.work)?;
        if receipt.command != *event.command {
            return Err(invalid("request_content_conflict").into());
        }
        return Ok(None);
    }
    let scope = read.scope_for_actor(event.actor, meter)?;
    meter.charge(1, event.world_binding.map_or(0, str::len))?;
    if scope.is_some_and(|binding| binding != event.world_binding) {
        return Err(invalid("manufactured_actor_world_binding_mismatch").into());
    }
    if measure_json_with_work_v1(event.command, meter.work)? > 65_536 {
        return Err(invalid("world_rule_command_too_large").into());
    }
    if crate::world_rules::retired_organization_command(event.command) {
        return Err(invalid("organization_continuity_upgrade_required").into());
    }
    if let Some(proposal) = event.command.governance_proposal() {
        if let Some(rules) = read.rules {
            meter.lookup(rules.governance_effects.len(), proposal.len())?;
            if rules.governance_effects.contains_key(proposal) {
                return Err(invalid("governance_proposal_already_consumed").into());
            }
        }
        for delta in read.staged_registrations(meter)?.rev() {
            meter.charge(1, proposal.len())?;
            if delta
                .governance_effect
                .as_ref()
                .is_some_and(|(id, _)| id == proposal)
            {
                return Err(invalid("governance_proposal_already_consumed").into());
            }
        }
        for stage in read.activity.iter().rev() {
            meter.charge(1, proposal.len())?;
            let consumed = match stage {
                OrganizationActivityStage::Case(delta) => delta
                    .governance_effect
                    .as_ref()
                    .is_some_and(|(id, _)| id == proposal),
                OrganizationActivityStage::RuleReceipt { row, .. } => {
                    row.command.governance_proposal() == Some(proposal)
                }
                _ => false,
            };
            if consumed {
                return Err(invalid("governance_proposal_already_consumed").into());
            }
        }
    }
    let system = event.action_id == 0;
    let observation = event.command.is_runtime_observation();
    let case_lifecycle = matches!(
        event.command,
        WorldRuleCommandV1::OrganizationContinuity {
            command: Command::OpenDormancyCase { .. }
                | Command::PublishNotice { .. }
                | Command::AdvancePhase { .. }
        }
    );
    if !(system && (observation || case_lifecycle)
        || matches!(
            event.command,
            WorldRuleCommandV1::CloseSupply { .. } | WorldRuleCommandV1::SettleSupply { .. }
        ))
    {
        let blocked = read.blocked;
        meter.charge(
            blocked.len(),
            blocked.len().saturating_mul(event.actor.len()),
        )?;
        if blocked.iter().any(|id| id == event.actor) {
            return Err(invalid("actor_blocked").into());
        }
    }
    if observation && !system {
        return Err(invalid("runtime_observation_is_system_only").into());
    }
    crate::world_rules::supply::check_terminal_supply(read.rules, event.command, meter)?;
    Ok(Some(CommitKey { key, fee: key_fee }))
}

pub(super) fn check_organization_binding(
    read: OrganizationAvailabilityRead<'_>,
    event: Event<'_>,
    organization_id: Option<&str>,
    meter: &mut Meter<'_>,
) -> availability_work::Result<()> {
    let world_binding = event.world_binding.unwrap_or("");
    meter.charge(1, world_binding.len())?;
    if world_binding.trim().is_empty() {
        return Err(invalid("world_binding_required").into());
    }
    if let Some(organization_id) = organization_id
        && let Some(row) = read.registration(organization_id, meter)?
    {
        meter.charge(1, world_binding.len())?;
        if row.policy_version != ORGANIZATION_CONTINUITY_POLICY_VERSION_V1
            || row.world_binding != world_binding
        {
            return Err(invalid("organization_world_binding_or_policy_changed").into());
        }
        let continuity = read.rules.map(|rules| &rules.organization_continuity);
        if event.action_id != 0 && !controller_matches(read, continuity, row, event.actor, meter)? {
            return Err(invalid("organization_actor_controller_binding_changed").into());
        }
    }
    Ok(())
}

fn prepare<'a>(
    read: OrganizationAvailabilityRead<'a>,
    event: Event<'a>,
    request: AvailabilityRequest<'a>,
    now: u64,
    meter: &mut Meter<'_>,
) -> availability_work::Result<Option<Plan<'a>>> {
    let Some(CommitKey { key, fee: key_fee }) = prepare_commit(read, event, meter)? else {
        return Ok(None);
    };
    let organization_id = request.organization_id();
    check_organization_binding(read, event, Some(organization_id), meter)?;
    let continuity = read.rules.map(|rules| &rules.organization_continuity);
    let registration = read.registration(organization_id, meter)?;
    let (last_accounted, accounted_last, target_last) = if let Some(row) = registration {
        meter.charge(1, organization_id.len())?;
        let target_last = read.last_interval(continuity, organization_id, meter)?;
        let accounted_last = if row.organization_id == organization_id {
            target_last
        } else {
            read.last_interval(continuity, &row.organization_id, meter)?
        };
        (
            read.last_accounted(organization_id, meter)?,
            accounted_last,
            target_last,
        )
    } else {
        (None, None, None)
    };
    let selection = select_availability(
        AvailabilityFacts {
            read,
            rules: read.rules,
            registration,
            last_accounted,
            accounted_last,
            target_last,
        },
        request,
        now,
        event.world_binding.unwrap_or(""),
        meter,
    )?;
    Ok(Some(Plan {
        event,
        organization_id,
        key,
        key_fee,
        now,
        selection,
    }))
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// An exact receipt precedes the upgrade/system-only gate, including
    /// receipts retained from before the organization cutover.
    pub fn verify_terminal_rule_replay(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        event: &DomainEvent,
    ) -> Result<(), OrganizationAvailabilityError> {
        match self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let input = RuleCommitInput::read(event)
                .filter(|input| {
                    input.action_id != 0 && crate::world_rules::terminal_world_rule(input.command)
                })
                .ok_or(ControlPageError::Invalid("terminal rule original"))?;
            let memory = ctx.memory_budget().clone();
            let diagnostic = memory.reserve(1024, MemoryClass::Ordinary)?;
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: Some(&memory),
            };
            match prepare_rule_commit(read, input, &mut meter) {
                Ok(None) => Ok(Ok(())),
                Ok(Some(_)) => Err(ControlPageError::Invalid("terminal rule produced write")),
                Err(Failure::Rule(error)) => Ok(Err(diagnostic.retain(error))),
                Err(Failure::Control(error)) => Err(error),
            }
        }) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(OrganizationAvailabilityError::Rejected(error)),
            Err(error) => Err(OrganizationAvailabilityError::Control(error)),
        }
    }

    /// Prepare exactly one availability command from the latest borrowed
    /// state. An identical stored receipt returns no delta. Business rejection
    /// preserves the original error and funding; a control failure poisons
    /// this continuing context as for other paid preparations.
    pub fn prepare_organization_availability(
        &mut self,
        read: OrganizationAvailabilityRead<'_>,
        event: &DomainEvent,
        now: u64,
        maximum_owned_bytes: usize,
    ) -> Result<Option<OwnedOrganizationAvailabilityDelta>, OrganizationAvailabilityError> {
        // The closed reducer returns static original rejection reasons and
        // the pinned serde_json diagnostic. Hold both root and text throughout.
        const DIAGNOSTIC_BYTES: usize = 1024;
        match self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let memory = ctx.memory_budget().clone();
            let diagnostic = memory.reserve(DIAGNOSTIC_BYTES, MemoryClass::Ordinary)?;
            let mut work = |visits, bytes| ctx.charge_work(visits, bytes);
            let mut meter = Meter {
                work: &mut work,
                memory: Some(&memory),
            };
            let Some((input, request)) = Event::read(event).and_then(|input| {
                AvailabilityRequest::from_command(input.inner).map(|request| (input, request))
            }) else {
                return Ok(Err(
                    diagnostic.retain(invalid("unsupported organization availability event"))
                ));
            };
            let plan = match prepare(read, input, request, now, &mut meter) {
                Ok(plan) => plan,
                Err(Failure::Rule(error)) => return Ok(Err(diagnostic.retain(error))),
                Err(Failure::Control(error)) => return Err(error),
            };
            let Some(plan) = plan else {
                return Ok(Ok(None));
            };
            let command_bytes = if plan.records_receipt() {
                ctx.world_rule_command_clone_bytes(plan.event.command)?
            } else {
                0
            };
            let bytes = plan.dynamic_bytes(command_bytes)?;
            if bytes > maximum_owned_bytes {
                return Err(allocation_limit());
            }
            ctx.charge_work(1, bytes as u64)?;
            let fee = memory.reserve(bytes, MemoryClass::Ordinary)?;
            let change = plan.materialize();
            drop(diagnostic);
            Ok(Ok(Some(OwnedOrganizationAvailabilityDelta { change, fee })))
        }) {
            Ok(Ok(change)) => Ok(change),
            Ok(Err(error)) => Err(OrganizationAvailabilityError::Rejected(error)),
            Err(error) => Err(OrganizationAvailabilityError::Control(error)),
        }
    }
}

impl PreparedWorldRule {
    pub(in crate::world_rules) fn prepare_hot_availability(
        state: &WorldState,
        event: &DomainEvent,
        now: u64,
    ) -> Option<Result<Self, WorldError>> {
        let input = Event::read(event)?;
        let request = AvailabilityRequest::from_command(input.inner)?;
        let mut work = |_, _| Ok(());
        let mut meter = Meter {
            work: &mut work,
            memory: None,
        };
        let plan = match prepare(
            OrganizationAvailabilityRead::from_world(state),
            input,
            request,
            now,
            &mut meter,
        ) {
            Ok(plan) => plan,
            Err(Failure::Rule(error)) => return Some(Err(error)),
            Err(Failure::Control(_)) => unreachable!("unmetered availability preparation"),
        };
        let mut next = Self {
            event: event.clone(),
            rules: state.world_rules.clone().unwrap_or_default(),
            ledgers: BTreeMap::new(),
            agents: BTreeMap::from([(
                input.actor.to_owned(),
                AgentCell::clone(&state.agents[input.actor]),
            )]),
            locations: BTreeMap::new(),
            sites: BTreeMap::new(),
            token_accounts: BTreeMap::new(),
            removed_alliance: None,
            industry: None,
            claim: None,
        };
        if let Some(plan) = plan {
            let delta = plan.materialize();
            apply_availability_change(
                &mut next.rules.organization_continuity,
                &delta.organization_id,
                delta.change,
            );
            if let Some((actor, last_active)) = delta.activity {
                next.agents
                    .get_mut(&actor)
                    .expect("validated actor")
                    .last_active = last_active;
            }
            if let Some((key, receipt)) = delta.receipt {
                next.rules.requests.insert(key, receipt);
            }
        }
        Some(Ok(next))
    }
}

#[cfg(test)]
#[path = "organization_availability_tests.rs"]
pub(super) mod tests;

impl OrganizationAvailabilityRead<'_> {
    pub(super) fn copy_order_ledger(
        self,
        ledger: &MaterialLedgerId,
        state: &mut WorldState,
        meter: &mut Meter<'_>,
        scratch: &mut registration::Funding,
    ) -> availability_work::Result<()> {
        let bytes = measure_json_with_work_v1(ledger, meter.work)?;
        meter.lookup(self.world.material_ledgers.len(), bytes)?;
        if let Some(row) = self.world.material_ledgers.get(ledger) {
            let n = measure_json_with_work_v1(row, meter.work)?;
            let nodes =
                oasis7_proto::memory_budget::requested_btree_bytes::<String, i64>(row.len())
                    .ok_or_else(allocation_limit)?;
            scratch.add(meter, checked_sum(&[n, bytes, nodes])?)?;
            state.material_ledgers.insert(ledger.clone(), row.clone());
        }
        if let Some(edits) = self.material_edits {
            meter.lookup(edits.len(), bytes)?;
            if let Some(row) = edits.get(ledger) {
                let nodes =
                    oasis7_proto::memory_budget::requested_btree_bytes::<String, i64>(row.len())
                        .ok_or_else(allocation_limit)?;
                scratch.add(meter, checked_sum(&[bytes, nodes])?)?;
                let target = state.material_ledgers.entry(ledger.clone()).or_default();
                for (k, v) in row {
                    meter.lookup(target.len(), k.len())?;
                    if let Some(amount) = v.value() {
                        scratch.add(meter, k.len())?;
                        target.insert(k.clone(), amount);
                    } else {
                        target.remove(k);
                    }
                }
            }
        }
        Ok(())
    }
}
