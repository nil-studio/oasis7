//! Paid organization replay within the private ordinary Tick.
use super::{ControlPageContext, PagedActionError, agents::pay_lookup};
use crate::world::World;
use crate::{DomainEvent, GovernanceProposalState, WorldError, WorldState};
use oasis7_agent_api::world_action::{
    OrganizationContinuityCommandV1 as Command, WorldRuleCommandV1,
};
use oasis7_formal_protocol::incremental_execution::{ExecutionError, ExecutionFence};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::{
    control_page_cbor::{ControlPageError, OwnedTickDomainEvent},
    world_rules::{
        OrganizationActivityCloseDelta, OrganizationActivityStage, OrganizationAvailabilityDelta,
        OrganizationAvailabilityError, OrganizationAvailabilityRead, OrganizationCaseDelta,
        OrganizationRegistrationDelta, WorldRuleReceiptV1,
    },
};
use std::{mem::size_of, sync::Arc};

#[path = "paged_tick_organization_authority.rs"]
mod authority;
#[path = "paged_tick_organization_install.rs"]
mod install;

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

enum OrganizationEffect {
    Registration(OrganizationRegistrationDelta),
    Availability(OrganizationAvailabilityDelta),
    Close(OrganizationActivityCloseDelta),
    Case(OrganizationCaseDelta),
}

enum Entry<'a> {
    Evidence(&'a ReservedValue<OrganizationEvidence<'a>>),
    Effect(Box<InstallEffect>, MemoryReservation),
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

impl<'a> OrganizationRows<'a> {
    pub(super) fn new(
        base: &'a World,
        fence: ExecutionFence,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Self> {
        ctx.qualify_owned_control_allocations()?;
        let pool = ctx.memory_budget().clone();
        let backing = pool.reserve(0, MemoryClass::Ordinary)?;
        let identity_fee = pool.reserve(
            size_of::<MemoryReservation>() + size_of::<[usize; 2]>(),
            MemoryClass::Ordinary,
        )?;
        Ok(Self {
            base,
            fence,
            entries: Vec::new(),
            backing,
            pool,
            identity: Arc::new(identity_fee),
        })
    }

    fn qualify(&self, ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        if !self.pool.same_pool(ctx.memory_budget())
            || !self.backing.uses_budget(ctx.memory_budget())
            || !self.identity.uses_budget(ctx.memory_budget())
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn reserve_next(
        &mut self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        if self.entries.len() < self.entries.capacity() {
            return Ok(());
        }
        let count = self.entries.len().checked_add(1).ok_or_else(invalid)?;
        let capacity = count.checked_next_power_of_two().ok_or_else(invalid)?;
        let new_bytes = bytes::<Entry<'_>>(capacity)?;
        let move_bytes = bytes::<Entry<'_>>(self.entries.len())?;
        ctx.charge_work(
            count as u64,
            new_bytes.checked_add(move_bytes).ok_or_else(invalid)? as u64,
        )?;
        let fee = reserve(new_bytes, maximum, ctx)?;
        let mut next = Vec::with_capacity(capacity);
        if next.capacity() != capacity {
            return Err(invalid());
        }
        next.append(&mut self.entries);
        drop(std::mem::replace(&mut self.entries, next));
        self.backing = fee;
        Ok(())
    }

    /// Admit only an earlier effect accepted by its own private Tick writer.
    pub(super) fn contribute_evidence(
        &mut self,
        evidence: &'a ReservedValue<OrganizationEvidence<'a>>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            if !evidence.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            self.reserve_next(maximum, ctx)
        })?;
        self.entries.push(Entry::Evidence(evidence));
        Ok(())
    }

    fn views(
        &self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationViews<'_>> {
        self.qualify(ctx)?;
        let mut counts = [0usize; 3];
        for entry in &self.entries {
            ctx.charge_work(1, 0)?;
            let kind = match entry {
                Entry::Effect(effect, _)
                    if matches!(&effect.delta, OrganizationEffect::Availability(_)) =>
                {
                    0
                }
                Entry::Evidence(evidence)
                    if matches!(&***evidence, OrganizationEvidence::Proposal { .. }) =>
                {
                    2
                }
                _ => 1,
            };
            counts[kind] = counts[kind].checked_add(1).ok_or_else(invalid)?;
        }
        let charged = bytes::<&OrganizationAvailabilityDelta>(counts[0])?
            .checked_add(bytes::<OrganizationActivityStage<'_>>(counts[1])?)
            .and_then(|total| {
                total.checked_add(bytes::<(&str, &GovernanceProposalState)>(counts[2]).ok()?)
            })
            .ok_or_else(invalid)?;
        ctx.charge_work(self.entries.len() as u64 + 1, charged as u64)?;
        let fee = reserve(charged, maximum, ctx)?;
        let mut views = OrganizationViews {
            availability: Vec::with_capacity(counts[0]),
            activity: Vec::with_capacity(counts[1]),
            governance: Vec::with_capacity(counts[2]),
            _fee: fee,
        };
        if [
            views.availability.capacity(),
            views.activity.capacity(),
            views.governance.capacity(),
        ] != counts
        {
            return Err(invalid());
        }
        for entry in &self.entries {
            ctx.charge_work(1, 0)?;
            match entry {
                Entry::Evidence(evidence) => {
                    if !evidence.uses_budget(ctx.memory_budget()) {
                        return Err(invalid());
                    }
                    match &***evidence {
                        OrganizationEvidence::Activity(stage) => views.activity.push(*stage),
                        OrganizationEvidence::Proposal { key, row } => {
                            views.governance.push((key, row))
                        }
                    }
                }
                Entry::Effect(effect, _storage) => {
                    if !effect.fee.uses_budget(ctx.memory_budget()) {
                        return Err(invalid());
                    }
                    match &effect.delta {
                        OrganizationEffect::Registration(row) => views
                            .activity
                            .push(OrganizationActivityStage::Registration(row)),
                        OrganizationEffect::Availability(row) => views.availability.push(row),
                        OrganizationEffect::Close(row) => {
                            views.activity.push(OrganizationActivityStage::Close(row))
                        }
                        OrganizationEffect::Case(row) => {
                            views.activity.push(OrganizationActivityStage::Case(row))
                        }
                    }
                }
            }
        }
        Ok(views)
    }

    pub(super) fn prepare(
        &self,
        event: &DomainEvent,
        now: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationPreparation> {
        ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            let DomainEvent::WorldRuleCommitted {
                command: WorldRuleCommandV1::OrganizationContinuity { command },
                ..
            } = event
            else {
                return Err(invalid());
            };
            let views = self.views(maximum, ctx)?;
            if let Some(rejection) = self.check_authority(event, ctx)? {
                return Ok(OrganizationPreparation::Rejected(rejection));
            }
            let read = OrganizationAvailabilityRead::from_world(&self.base.state)
                .with_staged(&views.availability)
                .with_staged_activity(&views.activity)
                .with_staged_governance(&views.governance);
            let mut fee = reserve(0, maximum, ctx)?;
            let delta = match command {
                Command::Enable { .. } | Command::RegisterActivityContract { .. } => ctx
                    .prepare_organization_registration(read, event, now, maximum)
                    .and_then(|change| {
                        change
                            .map(|value| {
                                value
                                    .transfer_into(&mut fee)
                                    .map(OrganizationEffect::Registration)
                            })
                            .transpose()
                            .map_err(OrganizationAvailabilityError::Control)
                    }),
                Command::RecordAvailability { .. }
                | Command::FinalizeAvailabilityUnknown { .. } => ctx
                    .prepare_organization_availability(read, event, now, maximum)
                    .and_then(|change| {
                        change
                            .map(|value| {
                                value
                                    .transfer_into(&mut fee)
                                    .map(OrganizationEffect::Availability)
                            })
                            .transpose()
                            .map_err(OrganizationAvailabilityError::Control)
                    }),
                Command::CloseActivityTick { .. } => ctx
                    .prepare_organization_activity_close(read, event, now, maximum)
                    .and_then(|change| {
                        change
                            .map(|value| {
                                value.transfer_into(&mut fee).map(OrganizationEffect::Close)
                            })
                            .transpose()
                            .map_err(OrganizationAvailabilityError::Control)
                    }),
                Command::OpenDormancyCase { .. }
                | Command::OpenVoluntaryCase { .. }
                | Command::AdvancePhase { .. }
                | Command::PublishNotice { .. }
                | Command::SubmitSuccessor { .. }
                | Command::CommitHandoff { .. }
                | Command::SubmitRemedy { .. }
                | Command::ResolveRemedy { .. }
                | Command::AdvanceDisposition { .. }
                | Command::SettleEstateAsset { .. } => ctx
                    .prepare_organization_case(read, event, now, maximum)
                    .and_then(|change| {
                        change
                            .map(|value| {
                                value.transfer_into(&mut fee).map(OrganizationEffect::Case)
                            })
                            .transpose()
                            .map_err(OrganizationAvailabilityError::Control)
                    }),
            };
            match delta {
                Ok(Some(delta)) => {
                    let body = ctx.clone_tick_domain_event_graph(event, maximum)?;
                    let storage = reserve(size_of::<PreparedOrganization>(), maximum, ctx)?;
                    Ok(OrganizationPreparation::Changed(Box::new(
                        PreparedOrganization {
                            delta,
                            body: Some(body),
                            fee,
                            source: self.identity.clone(),
                            prefix: self.entries.len(),
                            _storage: storage,
                        },
                    )))
                }
                Ok(None) => Ok(OrganizationPreparation::Replay),
                Err(OrganizationAvailabilityError::Rejected(error)) => {
                    Ok(OrganizationPreparation::Rejected(error))
                }
                Err(OrganizationAvailabilityError::Control(error)) => Err(error.into()),
            }
        })
    }

    /// Called by the owner after event admission. The accepted state effect is
    /// pushed only after all checks and backing growth succeed.
    pub(super) fn accept(
        &mut self,
        mut prepared: PreparedOrganization,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        let entry = ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            if !Arc::ptr_eq(&prepared.source, &self.identity)
                || prepared.prefix != self.entries.len()
                || !prepared.fee.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            let mut structural =
                prepared
                    .delta
                    .install_backing(&self.base.state, &self.entries, maximum, ctx)?;
            let mut strings = prepared.delta.install_strings(maximum, ctx)?;
            let body = prepared.body.take().expect("prepared organization event");
            let mut mailbox =
                Publication::prepare(body, &self.base.state, self.entries.len(), maximum, ctx)?;
            let storage = reserve(size_of::<InstallEffect>(), maximum, ctx)?;
            self.reserve_next(maximum, ctx)?;
            prepared
                .fee
                .merge(&mut structural)
                .expect("prepared tree fee");
            prepared
                .fee
                .merge(&mut strings._fee)
                .expect("prepared install keys fee");
            if let Some(mut graph) = mailbox.event_fees.pop() {
                prepared
                    .fee
                    .merge(&mut graph)
                    .expect("prepared mailbox event fee");
            }
            prepared
                .fee
                .merge(&mut mailbox._event_backing)
                .expect("prepared mailbox slots fee");
            prepared
                .fee
                .merge(&mut mailbox._fee_backing)
                .expect("prepared mailbox ledger fee");
            Ok::<_, PagedActionError>(Entry::Effect(
                Box::new(InstallEffect {
                    delta: prepared.delta,
                    strings,
                    mailbox,
                    fee: prepared.fee,
                }),
                storage,
            ))
        })?;
        // The context has completed its final cancellation check. Backing is
        // already present, so this move cannot expose a partial prefix.
        self.entries.push(entry);
        Ok(())
    }

    /// Borrowed evidence ends before the candidate crosses the root gate.
    pub(super) fn seal(
        self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationInstall> {
        ctx.contribute(|ctx| {
            self.qualify(ctx)?;
            let mut count = 0usize;
            for row in &self.entries {
                ctx.charge_work(1, 0)?;
                count = count
                    .checked_add(usize::from(matches!(row, Entry::Effect(..))))
                    .ok_or_else(invalid)?;
            }
            let backing_size = bytes::<InstallEffect>(count)?;
            ctx.charge_work(count as u64, backing_size as u64)?;
            let backing = reserve(backing_size, maximum, ctx)?;
            let mut writes = Vec::with_capacity(count);
            if writes.capacity() != count {
                return Err(invalid());
            }
            for row in self.entries {
                if let Entry::Effect(effect, _storage) = row {
                    writes.push(*effect);
                }
            }
            Ok(OrganizationInstall {
                base: std::ptr::from_ref(&self.base.state) as usize,
                time: self.base.state.time,
                fence: self.fence,
                writes,
                pool: self.pool,
                _backing: backing,
            })
        })
    }
}

struct InstallEffect {
    delta: OrganizationEffect,
    strings: install::InstallStrings,
    mailbox: Publication,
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
        // Every retained charge was created in this pool by the candidate.
        // Their sum is bounded by the pool and the source fees have no escrow owner.
        for row in &mut self.writes {
            published
                .merge(&mut row.fee)
                .expect("same-pool prepaid organization state");
        }
        for row in self.writes {
            row.delta.write(&mut world.state, row.strings);
            row.mailbox.write(&mut world.state);
        }
        Ok(())
    }
}

struct OrganizationViews<'a> {
    availability: Vec<&'a OrganizationAvailabilityDelta>,
    activity: Vec<OrganizationActivityStage<'a>>,
    governance: Vec<(&'a str, &'a GovernanceProposalState)>,
    _fee: MemoryReservation,
}

pub(super) struct PreparedOrganization {
    delta: OrganizationEffect,
    body: Option<OwnedTickDomainEvent>,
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
        let row = match &self.delta {
            OrganizationEffect::Availability(delta) => delta.activity.as_ref(),
            OrganizationEffect::Registration(delta) => delta.activity.as_ref(),
            OrganizationEffect::Case(delta) => delta.activity.as_ref(),
            OrganizationEffect::Close(_) => None,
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
    recipient: Option<String>,
    _event_backing: MemoryReservation,
    _fee_backing: MemoryReservation,
}

impl Publication {
    fn prepare(
        event: OwnedTickDomainEvent,
        base: &WorldState,
        prior: usize,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Self> {
        let source = event.value();
        // Native WorldRule events have at most one visitor. Match the actual
        // event routing (system observations intentionally have no target).
        let mut recipient = None;
        {
            let callbacks = std::cell::RefCell::new(&mut *ctx);
            oasis7_world_state::state::try_visit_domain_event_mailbox_recipients(
                source,
                |id| {
                    let mut ctx = callbacks.borrow_mut();
                    pay_lookup(base.agents.len(), id, &mut ctx)?;
                    if let Some((key, _)) = base.agents.get_key_value(id) {
                        if recipient.is_some() {
                            return Err(invalid());
                        }
                        recipient = Some(key.as_str());
                    }
                    Ok(())
                },
                |left, right| {
                    callbacks
                        .borrow_mut()
                        .charge_work(1, left.len().saturating_add(right.len()) as u64)?;
                    Ok(())
                },
            )?;
        }
        let key_bytes = recipient.map_or(0, str::len);
        let mut key_fee = reserve(key_bytes, maximum, ctx)?;
        ctx.charge_work(1, key_bytes as u64)?;
        let mut owned = Self {
            events: std::collections::VecDeque::new(),
            event_fees: Vec::new(),
            recipient: recipient.map(str::to_owned),
            _event_backing: reserve(0, maximum, ctx)?,
            _fee_backing: reserve(0, maximum, ctx)?,
        };
        if let Some(recipient) = recipient {
            let old = base.agents[recipient].mailbox.len();
            let capacity = old
                .checked_add(prior)
                .and_then(|n| n.checked_add(1))
                .ok_or_else(invalid)?;
            let destination = bytes::<DomainEvent>(capacity)?;
            // The new immutable event and all earlier mailbox graphs retain
            // separate original fees. Moving the old deque only needs slots.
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
        }
        owned
            ._fee_backing
            .merge(&mut key_fee)
            .map_err(|_| invalid())?;
        Ok(owned)
    }

    fn write(mut self, world: &mut WorldState) {
        if let Some(recipient) = self.recipient {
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
mod tests;
