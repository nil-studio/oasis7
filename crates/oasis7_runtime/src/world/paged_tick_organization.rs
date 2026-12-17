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
// Supply recovery admits runtime observations only for action zero. Like
// PreparedWorldRule, keep those transitions in the event stream but out of
// the request ledger. Other system commands still need their receipts.
fn retains_supply_receipt(row: &SupplyRecovery) -> bool {
    !row.receipt.1.command.is_runtime_observation()
}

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

    fn prepare_next(
        &self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<Option<EntryGrowth<'a>>> {
        if self.entries.len() < self.entries.capacity() {
            return Ok(None);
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
        let entries = Vec::with_capacity(capacity);
        if entries.capacity() != capacity {
            return Err(invalid());
        }
        Ok(Some(EntryGrowth { entries, fee }))
    }

    fn reserve_next(
        &mut self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        if let Some(growth) = self.prepare_next(maximum, ctx)? {
            growth.apply(self);
        }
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

    pub(super) fn input_position(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn project_debits<'r>(
        &'r self,
        recipes: &'r super::recipe_rows::RecipeRows,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<ReservedValue<oasis7_world_state::state::TickRuleDebits<'r>>> {
        use oasis7_proto::memory_budget::requested_btree_bytes;
        use oasis7_world_state::state::TickRuleDebits;
        let power = &recipes.power.values;
        self.qualify(ctx)?;
        let count = self.entries.len();
        let nodes = requested_btree_bytes::<&str, &OrganizationDepositDelta>(count)
            .and_then(|n| n.checked_mul(3))
            .ok_or_else(invalid)?;
        let history = requested_btree_bytes::<&str, Vec<&OrganizationAvailabilityDelta>>(count)
            .and_then(|n| {
                n.checked_add(count.checked_mul(4 * size_of::<&OrganizationAvailabilityDelta>())?)
            })
            .ok_or_else(invalid)?;
        let indexes = case_projection::indexes(count)?;
        let nodes = nodes
            .checked_add(history)
            .and_then(|n| n.checked_add(indexes))
            .ok_or_else(invalid)?;
        if nodes > maximum {
            return Err(invalid());
        }
        ctx.charge_work(count as u64 + 1, nodes as u64)?;
        let mut fee = ctx.memory_budget().reserve(nodes, MemoryClass::Ordinary)?;
        let empty = oasis7_world_state::world_rules::WorldRulesStateV1::default();
        let base = self.base.state.world_rules.as_ref().unwrap_or(&empty);
        let mut rows = TickRuleDebits {
            recovery: Default::default(),
            enabled: Default::default(),
            members: Default::default(),
            contracts: Default::default(),
            cases: Default::default(),
            governance: Default::default(),
            assets: Default::default(),
            consumed: Default::default(),
            intervals: Default::default(),
            power,
            receipts: Default::default(),
            deposits: Default::default(),
            manifests: Default::default(),
        };
        for entry in &self.entries {
            let Entry::Effect(effect, _) = entry else {
                return Err(invalid());
            };
            if let OrganizationEffect::Recovery(delta) = &effect.delta {
                case_projection::recover(&mut rows, delta, &mut fee, maximum, ctx)?;
                continue;
            }
            if let OrganizationEffect::Registration(delta) = &effect.delta {
                case_projection::registration(&mut rows, delta, &mut fee, maximum, ctx)?;
                continue;
            }
            if matches!(effect.delta, OrganizationEffect::Case(_)) {
                case_projection::project(
                    &mut rows,
                    effect,
                    self.base.state.world_rules.as_ref(),
                    &mut fee,
                    maximum,
                    ctx,
                )?;
                continue;
            }
            if let OrganizationEffect::Availability(delta) = &effect.delta {
                let org = delta.organization_id.as_str();
                pay_lookup(count, org, ctx)?;
                let series = rows.intervals.entry(org).or_default();
                series.push(delta);
                if series.capacity() > series.len().saturating_mul(4) {
                    return Err(invalid());
                }
                let (key, receipt) = delta.receipt.as_ref().ok_or_else(invalid)?;
                pay_lookup(count, key, ctx)?;
                if rows.receipts.insert(key, receipt).is_some() {
                    return Err(invalid());
                }
                continue;
            }
            let OrganizationEffect::Deposit(delta) = &effect.delta else {
                return Err(PagedActionError::Invalid(
                    "unprojected Tick organization candidate",
                ));
            };
            let (key, receipt) = &delta.receipt;
            let org = delta.deposit.organization_id.as_str();
            for id in [key.as_str(), org, delta.asset_key.as_str()] {
                pay_lookup(count, id, ctx)?;
            }
            pay_lookup(count, &delta.asset_key, ctx)?;
            if rows.assets.insert(&delta.asset_key, &delta.asset).is_some()
                || rows.receipts.insert(key.as_str(), receipt).is_some()
                || rows
                    .deposits
                    .insert(
                        delta.asset_key.as_str(),
                        std::borrow::Cow::Borrowed(&delta.deposit),
                    )
                    .is_some()
            {
                return Err(invalid());
            }
            rows.manifests.insert(org, delta.as_ref());
        }
        recipes
            .settlements
            .project(&mut rows.recovery, &mut fee, maximum, ctx)?;
        // Source prescan and canonical hash each merge ordered maps. A
        // comparison consumes a retained or staged key in either pass.
        if !rows.is_empty() {
            if !rows.recovery.orders.is_empty() {
                let world = &self.base.state;
                for count in [
                    world.pending_recipe_jobs.len(),
                    world.settled_recipe_job_ids.len(),
                    world.industry_settlement_orders.len(),
                    world.factory_production_failure_dispositions.len(),
                    self.entries.len(),
                ] {
                    ctx.charge_work(
                        (count as u64).saturating_mul(256),
                        (count as u64).saturating_mul(2048),
                    )?;
                }
            }
            case_projection::pay_recovery(&rows, base, ctx)?;
            case_projection::pay_histories(&rows, base, ctx)?;
            let continuity = &base.organization_continuity;
            for key in base
                .requests
                .keys()
                .chain(base.organization_estate.keys())
                .chain(continuity.assets.keys())
                .chain(continuity.cases.keys())
                .chain(continuity.consumed_effects.keys())
                .chain(base.governance_effects.keys())
                .chain(continuity.registrations.keys())
                .chain(continuity.availability.keys())
                .map(String::as_str)
                .chain(rows.receipts.keys().copied())
                .chain(rows.assets.keys().copied())
                .chain(rows.cases.keys().copied())
                .chain(rows.consumed.keys().copied())
                .chain(rows.governance.keys().copied())
                .chain(rows.deposits.keys().copied())
                .chain(rows.manifests.keys().copied())
                .chain(rows.intervals.keys().copied())
                .chain(rows.enabled.keys().copied())
                .chain(rows.contracts.keys().copied())
                .chain(rows.members.keys().copied())
                .chain(
                    rows.recovery
                        .emergency
                        .unwrap_or(&base.emergency_supply)
                        .restricted_power
                        .keys()
                        .map(String::as_str),
                )
                .chain(power.keys().map(String::as_str))
            {
                ctx.charge_work(16, 16 * key.len() as u64)?;
            }
        }
        if !rows.recovery.claims.is_empty() {
            for key in self
                .base
                .state
                .agent_location_authorities
                .keys()
                .chain(self.base.state.factory_site_authorities.keys())
            {
                ctx.charge_work(16, 16 * key.len() as u64)?;
            }
        }
        Ok(fee.retain(rows))
    }

    fn views<'r>(
        &'r self,
        actors: Option<&'r AgentRows<'_>>,
        loans: &'r [OrganizationInputLoan<'r>],
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationViews<'r>> {
        self.views_with_tail(actors, loans, None, 0, maximum, ctx)
    }

    fn views_with_tail<'r>(
        &'r self,
        actors: Option<&'r AgentRows<'_>>,
        loans: &'r [OrganizationInputLoan<'r>],
        prior: Option<&PriorObservations<'r>>,
        activity_tail: usize,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationViews<'r>> {
        self.qualify(ctx)?;
        let mut counts = [
            0,
            activity_tail
                .checked_add(prior.map_or(0, |p| p.stage_count))
                .ok_or_else(invalid)?,
            0,
            0,
        ];
        if let Some(actors) = actors {
            actors.visit_organization_actors(ctx, |_, _| {
                counts[1] = counts[1].checked_add(1).ok_or_else(invalid)?;
                Ok(())
            })?;
        }
        let mut previous_position = 0;
        for loan in loans {
            ctx.charge_work(1, 0)?;
            if loan.position < previous_position
                || loan.position > self.entries.len()
                || !loan.evidence.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            previous_position = loan.position;
            direct_deposit::count_evidence(&loan.evidence, &mut counts)?;
        }
        for entry in &self.entries {
            ctx.charge_work(1, 0)?;
            match entry {
                Entry::Effect(effect, _) => {
                    let slot = usize::from(!matches!(
                        &effect.delta,
                        OrganizationEffect::Availability(_)
                    ));
                    if matches!(&effect.delta,OrganizationEffect::Recovery(row) if row.order.is_some())
                    {
                        counts[1] = counts[1].checked_add(1).ok_or_else(invalid)?;
                    }
                    counts[slot] = counts[slot].checked_add(1).ok_or_else(invalid)?;
                    counts[3] = counts[3]
                        .checked_add(usize::from(effect.delta.receipt().is_some()))
                        .ok_or_else(invalid)?;
                }
                Entry::Evidence(evidence) => direct_deposit::count_evidence(evidence, &mut counts)?,
            }
        }
        let charged = [
            bytes::<&SupplyRecovery>(self.entries.len())?,
            bytes::<&OrganizationAvailabilityDelta>(counts[0])?,
            bytes::<OrganizationActivityStage<'_>>(counts[1])?,
            bytes::<(&str, &GovernanceProposalState)>(counts[2])?,
            bytes::<(&str, &WorldRuleReceiptV1)>(counts[3])?,
        ]
        .into_iter()
        .try_fold(0usize, |sum, bytes| {
            sum.checked_add(bytes).ok_or_else(invalid)
        })?;
        ctx.charge_work(
            self.entries.len().saturating_add(loans.len()) as u64 + 1,
            charged as u64,
        )?;
        let fee = reserve(charged, maximum, ctx)?;
        let mut views = OrganizationViews {
            recovery: Vec::with_capacity(self.entries.len()),
            availability: Vec::with_capacity(counts[0]),
            activity: Vec::with_capacity(counts[1]),
            governance: Vec::with_capacity(counts[2]),
            receipts: Vec::with_capacity(counts[3]),
            _fee: fee,
        };
        if [
            views.availability.capacity(),
            views.activity.capacity(),
            views.governance.capacity(),
            views.receipts.capacity(),
        ] != counts
            || views.recovery.capacity() != self.entries.len()
        {
            return Err(invalid());
        }
        let mut observations = prior
            .into_iter()
            .flat_map(PriorObservations::positioned)
            .peekable();
        let mut loans = loans.iter().peekable();
        for position in 0..=self.entries.len() {
            ctx.charge_work(1, 0)?;
            while observations.peek().is_some_and(|(at, _)| *at == position) {
                let (_, row) = observations.next().ok_or_else(invalid)?;
                ctx.charge_work(1, 0)?;
                views.append_contract_observations(row.change().stages(), ctx)?;
            }
            while loans.peek().is_some_and(|loan| loan.position == position) {
                ctx.charge_work(1, 0)?;
                views.push_evidence(
                    &loans
                        .next()
                        .expect("available earlier organization loan")
                        .evidence,
                );
            }
            match self.entries.get(position) {
                Some(Entry::Evidence(evidence)) => {
                    if !evidence.uses_budget(ctx.memory_budget()) {
                        return Err(invalid());
                    }
                    views.push_evidence(evidence);
                }
                Some(Entry::Effect(effect, _)) => {
                    if !effect.fee.uses_budget(ctx.memory_budget()) {
                        return Err(invalid());
                    }
                    views.receipts.extend(effect.delta.receipt());
                    match &effect.delta {
                        OrganizationEffect::Recovery(row) => {
                            views.recovery.push(row);
                            if let Some(o) = &row.order {
                                views
                                    .activity
                                    .push(OrganizationActivityStage::IndustrialOrder {
                                        key: &o.key,
                                        row: &o.row,
                                    });
                            }
                            if let Some((key, row)) = effect.delta.receipt() {
                                views
                                    .activity
                                    .push(OrganizationActivityStage::RuleReceipt { key, row });
                            }
                        }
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
                        OrganizationEffect::Deposit(row) => views.activity.push(row.stage()),
                    }
                }
                None => break,
            }
        }
        if let Some(actors) = actors {
            actors.visit_organization_actors(ctx, |key, row| {
                views.activity.push(OrganizationActivityStage::Actor {
                    key,
                    row: Some(row),
                });
                Ok(())
            })?;
        }
        if observations.next().is_some() {
            return Err(invalid());
        }
        Ok(views)
    }

    pub(super) fn war_risk_frozen<C: FnMut() -> bool>(
        &self,
        alliances: [&str; 2],
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        let views = self.views(None, &[], maximum, ctx)?;
        let read = OrganizationAvailabilityRead::from_world(&self.base.state)
            .with_staged(&views.availability)
            .with_staged_activity(&views.activity);
        for id in alliances {
            if ctx.paid_organization_risk_frozen(read, id)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn prepare(
        &self,
        event: &DomainEvent,
        now: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationPreparation> {
        self.prepare_with_sources(event, now, None, &[], maximum, ctx)
    }

    pub(super) fn prepare_with_actor_rows(
        &self,
        event: &DomainEvent,
        now: u64,
        actors: Option<&AgentRows<'_>>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationPreparation> {
        self.prepare_with_sources(event, now, actors, &[], maximum, ctx)
    }

    pub(super) fn prepare_with_sources(
        &self,
        event: &DomainEvent,
        now: u64,
        actors: Option<&AgentRows<'_>>,
        loans: &[OrganizationInputLoan<'_>],
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<OrganizationPreparation> {
        self.prepare_with_material_sources(event, now, actors, loans, None, maximum, ctx)
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_with_material_sources(
        &self,
        event: &DomainEvent,
        now: u64,
        actors: Option<&AgentRows<'_>>,
        loans: &[OrganizationInputLoan<'_>],
        material_edits: Option<&TickMaterialLedgerEdits>,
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
            let views = self.views(actors, loans, maximum, ctx)?;
            let read = OrganizationAvailabilityRead::from_world(&self.base.state)
                .with_staged(&views.availability)
                .with_staged_activity(&views.activity)
                .with_staged_governance(&views.governance);
            let read = material_edits.map_or(read, |edits| read.with_latest_material_edits(edits));
            if let Some(rejection) = self.check_authority(event, read, &views.receipts, ctx)? {
                return Ok(OrganizationPreparation::Rejected(rejection));
            }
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
                    let target = if material_edits.is_none() {
                        MailboxTarget::read(
                            event,
                            &self.base.state,
                            &views.activity,
                            actors,
                            maximum,
                            ctx,
                        )?
                    } else {
                        None
                    };
                    let body = ctx.clone_tick_domain_event_graph(event, maximum)?;
                    let storage = reserve(size_of::<PreparedOrganization>(), maximum, ctx)?;
                    Ok(OrganizationPreparation::Changed(Box::new(
                        PreparedOrganization {
                            delta,
                            body: Some(body),
                            target,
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
            let mut structural = prepared.delta.install_backing(
                &self.base.state,
                &self.entries,
                false,
                maximum,
                ctx,
            )?;
            let mut strings = prepared.delta.install_strings(maximum, ctx)?;
            let body = prepared.body.take().expect("prepared organization event");
            let mut mailbox = Publication::prepare(
                body,
                prepared.target.take(),
                self.entries.len(),
                maximum,
                ctx,
            )?;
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
                    shared_custody: false,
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
