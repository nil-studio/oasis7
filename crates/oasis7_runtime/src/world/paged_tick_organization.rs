//! Paid organization replay within the private ordinary Tick.
use super::economic_contracts::PriorObservations;
use super::{
    ControlPageContext, PagedActionError,
    agents::{AgentRows, pay_lookup},
};
use crate::world::World;
use crate::{DomainEvent, GovernanceProposalState, WorldError, WorldState};
use oasis7_agent_api::world_action::{
    OrganizationContinuityCommandV1 as Command, WorldRuleCommandV1,
};
use oasis7_formal_protocol::incremental_execution::{ExecutionError, ExecutionFence};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::{
    control_page_cbor::{ControlPageError, OwnedTickDomainEvent},
    state::TickMaterialLedgerEdits,
    world_rules::{
        OrganizationActivityCloseDelta, OrganizationActivityStage, OrganizationAvailabilityDelta,
        OrganizationAvailabilityError, OrganizationAvailabilityRead, OrganizationCaseDelta,
        OrganizationDepositDelta, OrganizationRegistrationDelta, WorldRuleReceiptV1,
    },
};
use std::{mem::size_of, sync::Arc};

#[path = "paged_tick_organization_authority.rs"]
mod authority;
// dark: #8600
#[path = "paged_tick_organization_activity_close.rs"]
pub(super) mod activity_close;
// dark: #8600
#[path = "paged_tick_direct_estate_deposit.rs"]
mod direct_deposit;
pub(super) use direct_deposit::order_command;
// dark: #8600
#[path = "paged_tick_case_projection.rs"]
mod case_projection;
#[path = "paged_tick_organization_custody.rs"]
mod custody;
#[path = "paged_tick_organization_install.rs"]
mod install;

#[path = "paged_tick_organization_rows.rs"]
mod rows;
use rows::OrganizationPrepareSources;
type Result<T> = std::result::Result<T, PagedActionError>;

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick organization candidate backing or source")
}

fn bytes<T>(count: usize) -> Result<usize> {
    size_of::<T>().checked_mul(count).ok_or_else(invalid)
}

fn reserve(
    size: usize,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<MemoryReservation> {
    if size > maximum {
        return Err(invalid());
    }
    Ok(ctx.memory_budget().reserve(size, MemoryClass::Ordinary)?)
}

/// The actual evidence owner stays in the current Tick. Keys are the outer
/// keys of its accepted delta. The trajectory also retains paid organization
/// results in the order in which each source becomes visible.
pub(super) enum OrganizationEvidence<'a> {
    Activity(OrganizationActivityStage<'a>),
    Proposal {
        key: &'a str,
        row: &'a GovernanceProposalState,
    },
}

/// A short loan from an earlier accepted producer at its observed position
/// in the organization prefix. The producer keeps ownership of the raw row.
pub(super) struct OrganizationInputLoan<'a> {
    position: usize,
    evidence: ReservedValue<OrganizationEvidence<'a>>,
}

impl<'a> OrganizationInputLoan<'a> {
    #[cfg(test)]
    pub(super) fn stage(&self) -> OrganizationActivityStage<'a> {
        let OrganizationEvidence::Activity(stage) = &*self.evidence else {
            unreachable!("organization activity loan");
        };
        *stage
    }

    pub(super) fn activity(
        position: usize,
        source: OrganizationActivityStage<'a>,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Self> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, size_of::<OrganizationEvidence<'_>>() as u64)?;
        let fee = ctx
            .memory_budget()
            .reserve(size_of::<OrganizationEvidence<'_>>(), MemoryClass::Ordinary)?;
        Ok(Self {
            position,
            evidence: fee.retain(OrganizationEvidence::Activity(source)),
        })
    }
}

use oasis7_world_state::world_rules::SupplyRecovery;
enum OrganizationEffect {
    Recovery(Box<SupplyRecovery>),
    Registration(OrganizationRegistrationDelta),
    Availability(OrganizationAvailabilityDelta),
    Close(OrganizationActivityCloseDelta),
    Case(OrganizationCaseDelta),
    Deposit(Box<OrganizationDepositDelta>),
}

enum Entry<'a> {
    Evidence(&'a ReservedValue<OrganizationEvidence<'a>>),
    Effect(Box<InstallEffect>, MemoryReservation),
}

struct EntryGrowth<'a> {
    entries: Vec<Entry<'a>>,
    fee: MemoryReservation,
}

impl<'a> EntryGrowth<'a> {
    fn apply(mut self, rows: &mut OrganizationRows<'a>) {
        self.entries.append(&mut rows.entries);
        drop(std::mem::replace(&mut rows.entries, self.entries));
        rows.backing = self.fee;
    }
}

/// A sparse candidate over one retained base. Pending receipt data and the
/// outer authority keys remain available to subsequent replay in execution order.
pub(super) struct OrganizationRows<'a> {
    base: &'a World,
    fence: ExecutionFence,
    entries: Vec<Entry<'a>>,
    backing: MemoryReservation,
    pool: MemoryBudget,
    identity: Arc<MemoryReservation>,
}


struct InstallEffect {
    delta: OrganizationEffect,
    strings: install::InstallStrings,
    mailbox: Publication,
    shared_custody: bool,
    fee: MemoryReservation,
}

pub(super) struct OrganizationInstall {
    base: usize,
    time: u64,
    fence: ExecutionFence,
    writes: Vec<InstallEffect>,
    pool: MemoryBudget,
    _backing: MemoryReservation,
}

impl OrganizationInstall {
    /// The root writer supplies the live fence and retained allocation ledger.
    /// All failure checks and fee transfers finish before the first state write.
    pub(super) fn install(
        mut self,
        world: &mut World,
        actual: ExecutionFence,
        published: &mut MemoryReservation,
    ) -> Result<()> {
        if actual != self.fence
            || world.state.time != self.time
            || std::ptr::from_ref(&world.state) as usize != self.base
        {
            return Err(ExecutionError::ParentConflict.into());
        }
        if !published.uses_budget(&self.pool) {
            return Err(invalid());
        }
        // Earlier Actor writers materialize their accepted generation before
        // the organization queue can install into it.
        for row in &self.writes {
            if !row.mailbox.matches_actor(&world.state)
                || row
                    .delta
                    .activity()
                    .is_some_and(|(actor, _)| !world.state.agents.contains_key(actor))
            {
                return Err(ExecutionError::ParentConflict.into());
            }
        }
        // Every retained charge was created in this pool by the candidate.
        // Their sum is bounded by the pool and the source fees have no escrow owner.
        for row in &mut self.writes {
            published
                .merge(&mut row.fee)
                .expect("same-pool prepaid organization state");
        }
        for row in self.writes {
            row.delta
                .write(&mut world.state, row.strings, row.shared_custody);
            row.mailbox.write(&mut world.state);
        }
        Ok(())
    }
}

pub(super) struct OrganizationViews<'a> {
    recovery: Vec<&'a SupplyRecovery>,
    availability: Vec<&'a OrganizationAvailabilityDelta>,
    activity: Vec<OrganizationActivityStage<'a>>,
    governance: Vec<(&'a str, &'a GovernanceProposalState)>,
    receipts: Vec<(&'a str, &'a WorldRuleReceiptV1)>,
    _fee: MemoryReservation,
}

impl<'a> OrganizationViews<'a> {
    pub(super) fn append_contract_observations(
        &mut self,
        stages: impl ExactSizeIterator<Item = OrganizationActivityStage<'a>>,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        let remaining = self.activity.capacity().saturating_sub(self.activity.len());
        if stages.len() > remaining {
            return Err(invalid());
        }
        ctx.charge_work(
            stages.len() as u64,
            bytes::<OrganizationActivityStage<'_>>(stages.len())? as u64,
        )?;
        self.activity.extend(stages);
        Ok(())
    }

    pub(super) fn contract_read(&self, base: &'a WorldState) -> OrganizationAvailabilityRead<'_> {
        OrganizationAvailabilityRead::from_world(base)
            .with_staged(&self.availability)
            .with_staged_activity(&self.activity)
            .with_staged_governance(&self.governance)
    }

    fn push_evidence(&mut self, evidence: &OrganizationEvidence<'a>) {
        match evidence {
            OrganizationEvidence::Activity(stage) => {
                if let OrganizationActivityStage::RuleReceipt { key, row } = stage {
                    self.receipts.push((key, row));
                }
                self.activity.push(*stage);
            }
            OrganizationEvidence::Proposal { key, row } => self.governance.push((key, row)),
        }
    }
}

pub(super) struct PreparedOrganization {
    delta: OrganizationEffect,
    body: Option<OwnedTickDomainEvent>,
    target: Option<MailboxTarget>,
    fee: MemoryReservation,
    source: Arc<MemoryReservation>,
    prefix: usize,
    _storage: MemoryReservation,
}

impl PreparedOrganization {
    pub(super) fn event(&self) -> &DomainEvent {
        self.body
            .as_ref()
            .expect("prepared organization event")
            .value()
    }

    pub(super) fn activity(&self) -> Option<(&str, u64)> {
        self.delta.activity()
    }
}

impl OrganizationEffect {
    fn activity(&self) -> Option<(&str, u64)> {
        let row = match self {
            Self::Availability(delta) => delta.activity.as_ref(),
            Self::Registration(delta) => delta.activity.as_ref(),
            Self::Recovery(delta) => delta.activity.as_ref(),
            Self::Case(delta) => delta.activity.as_ref(),
            Self::Close(_) | Self::Deposit(_) => None,
        };
        row.map(|(id, at)| (id.as_str(), *at))
    }
}

pub(super) enum OrganizationPreparation {
    Changed(Box<PreparedOrganization>),
    Replay,
    Rejected(ReservedValue<WorldError>),
}

struct Publication {
    events: std::collections::VecDeque<DomainEvent>,
    event_fees: Vec<MemoryReservation>,
    recipient: Option<(String, usize)>,
    _event_backing: MemoryReservation,
    _fee_backing: MemoryReservation,
}

struct MailboxTarget {
    key: String,
    source_len: usize,
    fee: MemoryReservation,
}

impl MailboxTarget {
    fn read(
        event: &DomainEvent,
        base: &WorldState,
        activity: &[OrganizationActivityStage<'_>],
        actors: Option<&AgentRows<'_>>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<Self>> {
        let mut target = None;
        let context = std::cell::RefCell::new(ctx);
        oasis7_world_state::state::try_visit_domain_event_mailbox_recipients(
            event,
            |id| {
                let mut ctx = context.borrow_mut();
                let mut staged = None;
                for input in activity.iter().rev() {
                    ctx.charge_work(1, id.len() as u64)?;
                    if let OrganizationActivityStage::Actor { key, row } = input
                        && *key == id
                    {
                        staged = Some(row.map(|row| (*key, row.mailbox.len())));
                        break;
                    }
                }
                let row = if let Some(staged) = staged {
                    staged
                } else {
                    pay_lookup(base.agents.len(), id, &mut ctx)?;
                    base.agents
                        .get_key_value(id)
                        .map(|(key, row)| (key.as_str(), row.mailbox.len()))
                };
                if let Some((key, mut source_len)) = row {
                    if let Some(actors) = actors
                        && let Some(current) = actors.read(key, &mut ctx)?
                    {
                        source_len = current.mailbox().len(&mut ctx)?;
                    }
                    if target.is_some() {
                        return Err(invalid());
                    }
                    ctx.charge_work(1, key.len() as u64)?;
                    let fee = reserve(key.len(), maximum, &mut ctx)?;
                    target = Some(Self {
                        key: key.into(),
                        source_len,
                        fee,
                    });
                }
                Ok(())
            },
            |left, right| {
                context
                    .borrow_mut()
                    .charge_work(1, left.len().saturating_add(right.len()) as u64)?;
                Ok(())
            },
        )?;
        Ok(target)
    }
}

impl Publication {
    fn prepare(
        event: OwnedTickDomainEvent,
        target: Option<MailboxTarget>,
        prior: usize,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Self> {
        let mut owned = Self::empty(maximum, ctx)?;
        if let Some(MailboxTarget {
            key,
            source_len,
            mut fee,
        }) = target
        {
            let capacity = source_len
                .checked_add(prior)
                .and_then(|n| n.checked_add(1))
                .ok_or_else(invalid)?;
            let destination = bytes::<DomainEvent>(capacity)?;
            ctx.charge_work(capacity as u64, destination as u64)?;
            owned._event_backing = reserve(destination, maximum, ctx)?;
            owned._fee_backing = reserve(size_of::<MemoryReservation>(), maximum, ctx)?;
            owned.events = std::collections::VecDeque::with_capacity(capacity);
            owned.event_fees = Vec::with_capacity(1);
            if owned.events.capacity() != capacity || owned.event_fees.capacity() != 1 {
                return Err(invalid());
            }
            event.append_into_preallocated(
                &mut owned.events,
                &mut owned.event_fees,
                &owned._event_backing,
                &owned._fee_backing,
                ctx,
            )?;
            owned._fee_backing.merge(&mut fee).map_err(|_| invalid())?;
            owned.recipient = Some((key, source_len));
        }
        Ok(owned)
    }

    fn empty(
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Self> {
        Ok(Self {
            events: std::collections::VecDeque::new(),
            event_fees: Vec::new(),
            recipient: None,
            _event_backing: reserve(0, maximum, ctx)?,
            _fee_backing: reserve(0, maximum, ctx)?,
        })
    }

    fn matches_actor(&self, world: &WorldState) -> bool {
        self.recipient.as_ref().is_none_or(|(key, len)| {
            world
                .agents
                .get(key)
                .is_some_and(|actor| actor.mailbox.len() == *len)
        })
    }

    fn write(mut self, world: &mut WorldState) {
        if let Some((recipient, _)) = self.recipient {
            let mailbox = &mut world
                .agents
                .get_mut(&recipient)
                .expect("prepared native mailbox recipient")
                .mailbox;
            let event = self
                .events
                .pop_back()
                .expect("prepared native mailbox event");
            self.events.append(mailbox);
            self.events.push_back(event);
            *mailbox = self.events;
        }
    }
}

#[cfg(test)]
#[path = "paged_tick_organization_tests.rs"]
pub(super) mod tests;
