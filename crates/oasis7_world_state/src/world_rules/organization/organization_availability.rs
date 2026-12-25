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
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "organization_latest_input_tests.rs"]
mod latest_input_tests;

#[path = "organization_availability_commit.rs"]
mod commit;
#[path = "organization_availability_read.rs"]
mod read;
pub(super) use commit::{
    CommitKey, RuleCommitInput, binding_matches, check_organization_binding, member_matches,
    prepare_commit, prepare_rule_commit,
};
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
    pub(super) recovery: &'a [&'a SupplyRecovery],
    proposals: &'a [(&'a str, &'a crate::GovernanceProposalState)],
    pub(super) settlement_alliances: &'a [(&'a str, Option<&'a crate::AllianceState>)],
    pub(super) blocked: &'a [String],
    material_edits: Option<&'a TickMaterialLedgerEdits>,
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
