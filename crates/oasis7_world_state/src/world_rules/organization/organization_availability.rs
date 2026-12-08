//! Sparse preparation of the two organization availability commands.
use super::*;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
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

/// Borrowed latest world-rule data. The retained world supplies unchanged
/// actor, ownership and validator facts; the rules view can be more recent
/// than its embedded world-rule state.
#[derive(Clone, Copy)]
pub struct OrganizationAvailabilityRead<'a> {
    world: &'a WorldState,
    rules: Option<&'a WorldRulesStateV1>,
    staged: &'a [&'a OrganizationAvailabilityDelta],
}

impl<'a> OrganizationAvailabilityRead<'a> {
    pub fn from_world(world: &'a WorldState) -> Self {
        Self::from_rules(world, world.world_rules.as_ref())
    }

    pub fn from_rules(world: &'a WorldState, rules: Option<&'a WorldRulesStateV1>) -> Self {
        Self {
            world,
            rules,
            staged: &[],
        }
    }

    /// Read earlier availability changes in application order without
    /// requiring an installed copy of the rules or of the continuity state.
    pub fn with_staged(mut self, staged: &'a [&'a OrganizationAvailabilityDelta]) -> Self {
        self.staged = staged;
        self
    }

    fn receipt(
        self,
        key: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<&'a WorldRuleReceiptV1>, ControlPageError> {
        for delta in self.staged.iter().rev() {
            meter.charge(1, key.len())?;
            if let Some((candidate, receipt)) = &delta.receipt
                && candidate == key
            {
                return Ok(Some(receipt));
            }
        }
        let Some(rules) = self.rules else {
            return Ok(None);
        };
        meter.lookup(rules.requests.len(), key.len())?;
        Ok(rules.requests.get(key))
    }

    fn last_accounted(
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

    fn last_interval(
        self,
        continuity: &'a OrganizationContinuityStateV1,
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
struct Event<'a> {
    action_id: u64,
    actor: &'a str,
    request_id: &'a str,
    world_binding: Option<&'a str>,
    command: &'a WorldRuleCommandV1,
    request: AvailabilityRequest<'a>,
}

impl<'a> Event<'a> {
    fn read(event: &'a DomainEvent) -> Option<Self> {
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
            request: AvailabilityRequest::from_command(inner)?,
        })
    }
}

struct Plan<'a> {
    event: Event<'a>,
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
                self.event.request.organization_id().len(),
                command_bytes,
            ])?
        } else {
            0
        };
        checked_sum(&[
            size_of::<OrganizationAvailabilityDelta>(),
            self.event.request.organization_id().len(),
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
        let organization_id = self.event.request.organization_id();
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

fn checked_sum(bytes: &[usize]) -> Result<usize, ControlPageError> {
    bytes
        .iter()
        .copied()
        .try_fold(0usize, usize::checked_add)
        .ok_or_else(allocation_limit)
}

fn scope_for_actor<'a>(
    rules: Option<&'a WorldRulesStateV1>,
    actor: &str,
    meter: &mut Meter<'_>,
) -> Result<Option<Option<&'a str>>, ControlPageError> {
    let Some(rules) = rules else {
        return Ok(None);
    };
    meter.scan(rules.agent_orders.len())?;
    for order in rules.agent_orders.values() {
        meter.charge(1, actor.len())?;
        if order.target_agent_id == actor {
            return Ok(Some(order.quote.world_binding.as_deref()));
        }
    }
    Ok(None)
}

fn binding_matches(
    read: OrganizationAvailabilityRead<'_>,
    binding: Option<&OrganizationControllerBindingV1>,
    actor: &str,
    meter: &mut Meter<'_>,
) -> Result<bool, ControlPageError> {
    let actual =
        read.world
            .resolved_agent_owner_view_with_rules(read.rules, actor, &mut meter.work)?;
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
    continuity: &OrganizationContinuityStateV1,
    registration: &OrganizationRegistrationV1,
    actor: &str,
    meter: &mut Meter<'_>,
) -> Result<bool, ControlPageError> {
    let state = read.world;
    meter.lookup(registration.controller_bindings.len(), actor.len())?;
    let Some(binding) = registration.controller_bindings.get(actor) else {
        return Ok(true);
    };
    if binding_matches(read, Some(binding), actor, meter)? {
        return Ok(true);
    }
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

fn prepare<'a>(
    read: OrganizationAvailabilityRead<'a>,
    event: Event<'a>,
    now: u64,
    meter: &mut Meter<'_>,
) -> availability_work::Result<Option<Plan<'a>>> {
    let state = read.world;
    meter.charge(2, event.actor.len().saturating_add(event.request_id.len()))?;
    validate_id(event.actor)?;
    validate_id(event.request_id)?;
    meter.lookup(state.agents.len(), event.actor.len())?;
    if !state.agents.contains_key(event.actor) {
        return Err(invalid("actor_not_found").into());
    }
    // Stable request key is the fixed 5-byte prefix and 64 hexadecimal bytes.
    let key_fee = meter.reserve(128)?;
    meter.charge(2, event.actor.len() + event.request_id.len() + 69)?;
    let key = request_key(event.actor, event.request_id);
    if let Some(receipt) = read.receipt(&key, meter)? {
        meter.charge(1, event.actor.len())?;
        if receipt.actor_id != event.actor
            || !matches!(&receipt.command,
                WorldRuleCommandV1::OrganizationContinuity { command }
                    if AvailabilityRequest::from_command(command).is_some())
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
    let scope = scope_for_actor(read.rules, event.actor, meter)?;
    meter.charge(1, event.world_binding.map_or(0, str::len))?;
    if scope.is_some_and(|binding| binding != event.world_binding) {
        return Err(invalid("manufactured_actor_world_binding_mismatch").into());
    }
    if measure_json_with_work_v1(event.command, meter.work)? > 65_536 {
        return Err(invalid("world_rule_command_too_large").into());
    }
    // These two commands carry no governance proposal. The system-only
    // observation exemption is preserved before the blocked actor rejection.
    let system = event.action_id == 0;
    let observation = event.command.is_runtime_observation();
    if !(system && observation) {
        let blocked = &state.gameplay_policy.blocked_agents;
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
    let world_binding = event.world_binding.unwrap_or("");
    meter.charge(1, world_binding.len())?;
    if world_binding.trim().is_empty() {
        return Err(invalid("world_binding_required").into());
    }
    let organization_id = event.request.organization_id();
    let continuity = read.rules.map(|rules| &rules.organization_continuity);
    let (registration, last_accounted, accounted_last, target_last) =
        if let Some(continuity) = continuity {
            meter.lookup(continuity.registrations.len(), organization_id.len())?;
            let registration = continuity.registrations.get(organization_id);
            if let Some(row) = registration {
                meter.charge(1, world_binding.len())?;
                if row.policy_version != ORGANIZATION_CONTINUITY_POLICY_VERSION_V1
                    || row.world_binding != world_binding
                {
                    return Err(invalid("organization_world_binding_or_policy_changed").into());
                }
                if !system && !controller_matches(read, continuity, row, event.actor, meter)? {
                    return Err(invalid("organization_actor_controller_binding_changed").into());
                }
                meter.charge(1, organization_id.len())?;
                let target_last = read.last_interval(continuity, organization_id, meter)?;
                let accounted_last = if row.organization_id == organization_id {
                    target_last
                } else {
                    read.last_interval(continuity, &row.organization_id, meter)?
                };
                (
                    registration,
                    read.last_accounted(organization_id, meter)?,
                    accounted_last,
                    target_last,
                )
            } else {
                (None, None, None, None)
            }
        } else {
            (None, None, None, None)
        };
    let selection = select_availability(
        AvailabilityFacts {
            state,
            rules: read.rules,
            registration,
            last_accounted,
            accounted_last,
            target_last,
        },
        event.request,
        now,
        world_binding,
        meter,
    )?;
    Ok(Some(Plan {
        event,
        key,
        key_fee,
        now,
        selection,
    }))
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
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
            let Some(input) = Event::read(event) else {
                return Ok(Err(
                    diagnostic.retain(invalid("unsupported organization availability event"))
                ));
            };
            let plan = match prepare(read, input, now, &mut meter) {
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
        let mut work = |_, _| Ok(());
        let mut meter = Meter {
            work: &mut work,
            memory: None,
        };
        let plan = match prepare(
            OrganizationAvailabilityRead::from_world(state),
            input,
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
mod tests;
