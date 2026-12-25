//! Funded, detached native factory construction in the ordinary Tick.
use super::agents::{AgentRows, IndustryPower, PreparedIndustryActor, StagedIndustryStock};
use super::factories::FactoryRows;
use super::materials::{MaterialRows, PreparedBuildMaterials};
use super::rule_settlement::{RuleActionOrigin, SettledRuleAction};
use super::{FrontData, PublishedActionResult, TickFrame};
use crate::world::factory_build_admission::{
    BuildRequest, PaidBuildAdmissionRead, paid_build_replay_error, prepare_paid_build_admission,
};
use crate::world::paged_actions::PagedActionError;
use crate::{Action, ActionEnvelope, ActionId, CausedBy, DomainEvent, RejectReason, WorldState};
use oasis7_agent_api::world_action::MaterialLedgerId;
use oasis7_formal_protocol::{
    incremental_execution::PreparedGuard,
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, OwnedTickDomainEvent, TickEventMeta,
};
use oasis7_world_state::state::FactoryBuildJobState;
use oasis7_world_state::state::industry_transition::factory_build_start::{
    FactoryBuildStart, FactoryBuildStartError, FactoryBuildStartSource,
    plan_factory_build_start_with_profiles,
};
use std::collections::{BTreeMap, BTreeSet};
use std::mem::size_of;

type Result<T> = std::result::Result<T, PagedActionError>;

// dark: #8600
#[path = "paged_tick_factory_build_completion.rs"]
mod completion;
// dark: #8600
#[path = "paged_tick_factory_build_due.rs"]
mod due;
pub(in crate::world) use completion::NativeFactoryBuiltEvent;

pub(super) struct FactoryBuildRejection<'a> {
    front: &'a FrontData,
    reason: &'a RejectReason,
}

impl FactoryBuildRejection<'_> {
    pub(super) fn reason_for(&self, front: &FrontData) -> Option<&RejectReason> {
        std::ptr::eq(self.front, front).then_some(self.reason)
    }
}

/// A reservation delta admitted before any tree changes. The parent retains
/// the existing fee until the new key and value have replaced the old entry.
pub(super) struct MapGrowth(Option<MemoryReservation>);

impl MapGrowth {
    pub(super) fn prepare<K, V, C: FnMut() -> bool>(
        count: usize,
        retained: Option<&MemoryReservation>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self> {
        ctx.qualify_owned_control_allocations()?;
        if retained.is_some_and(|fee| !fee.uses_budget(ctx.memory_budget())) {
            return Err(PagedActionError::Invalid("tick build tree source pool"));
        }
        let bytes = requested_btree_bytes::<K, V>(count)
            .ok_or(PagedActionError::Invalid("tick build tree capacity"))?;
        let previous = retained.map_or(0, MemoryReservation::bytes);
        let added = bytes.saturating_sub(previous);
        let fee = (added > 0)
            .then(|| ctx.memory_budget().reserve(added, MemoryClass::Ordinary))
            .transpose()?;
        Ok(Self(fee))
    }

    pub(super) fn apply(self, retained: &mut Option<MemoryReservation>) {
        if let Some(mut added) = self.0 {
            if let Some(retained) = retained {
                retained
                    .merge(&mut added)
                    .expect("same pool and previously admitted tree bound");
            } else {
                *retained = Some(added);
            }
        }
    }
}

type PendingBuildJobs = BTreeMap<ActionId, ReservedValue<FactoryBuildJobState>>;

pub(super) struct PendingBuildProjection<'a> {
    pub(super) started: &'a PendingBuildJobs,
    pub(super) settled: &'a BTreeSet<ActionId>,
}

pub(super) struct PendingBuildRows<'base> {
    base: &'base WorldState,
    jobs: PendingBuildJobs,
    settled: BTreeSet<ActionId>,
    settled_nodes: Option<MemoryReservation>,
    nodes: Option<MemoryReservation>,
}

impl<'base> PendingBuildRows<'base> {
    pub(super) fn new(base: &'base WorldState) -> Self {
        Self {
            base,
            jobs: BTreeMap::new(),
            settled: BTreeSet::new(),
            settled_nodes: None,
            nodes: None,
        }
    }

    fn completed<C: FnMut() -> bool>(
        &self,
        id: ActionId,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        pay_job_lookup(self.settled.len(), ctx)?;
        if self
            .settled_nodes
            .as_ref()
            .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(PagedActionError::Invalid("tick settled build owner pool"));
        }
        Ok(self.settled.contains(&id))
    }

    pub(in super::super) fn has_pending_factory<C: FnMut() -> bool>(
        &self,
        factory_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        for (&key, job) in &self.jobs {
            ctx.charge_work(1, factory_id.len() as u64)?;
            if !self.completed(key, ctx)? && job.spec.factory_id == factory_id {
                return Ok(true);
            }
        }
        for (&key, job) in &self.base.pending_factory_builds {
            ctx.charge_work(1, factory_id.len() as u64)?;
            if !self.completed(key, ctx)? && job.spec.factory_id == factory_id {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn prepare_settlement<C: FnMut() -> bool>(
        &self,
        id: ActionId,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedBuildSettlement> {
        if self.completed(id, ctx)? {
            return Err(PagedActionError::Invalid(
                "tick build completion already applied",
            ));
        }
        let count = self
            .settled
            .len()
            .checked_add(1)
            .ok_or(PagedActionError::Invalid("tick settled build capacity"))?;
        pay_job_lookup(count, ctx)?;
        let growth =
            MapGrowth::prepare::<ActionId, (), _>(count, self.settled_nodes.as_ref(), ctx)?;
        Ok(PreparedBuildSettlement { id, growth })
    }

    pub(super) fn project<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PendingBuildProjection<'_>> {
        const INVALID: PagedActionError =
            PagedActionError::Invalid("tick pending build projection source");
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        if !std::ptr::eq(self.base, base) {
            return Err(INVALID);
        }
        for (count, nodes) in [
            (self.jobs.len(), self.nodes.as_ref()),
            (self.settled.len(), self.settled_nodes.as_ref()),
        ] {
            if count != 0 && !nodes.is_some_and(|fee| fee.uses_budget(ctx.memory_budget())) {
                return Err(INVALID);
            }
        }
        let retained = &base.pending_factory_builds;
        let count = if self.jobs.is_empty() && self.settled.is_empty() {
            0
        } else {
            retained
                .len()
                .checked_add(self.jobs.len())
                .and_then(|count| count.checked_add(self.settled.len()))
                .and_then(|count| {
                    count.checked_add(if self.settled.is_empty() {
                        0
                    } else {
                        base.settled_factory_build_ids.len()
                    })
                })
                .ok_or(INVALID)?
        };
        // Both canonical passes merge numeric keys and advance the tombstone cursor.
        let visits = u64::try_from(count)
            .ok()
            .and_then(|count| count.checked_mul(12))
            .ok_or(INVALID)?;
        let bytes = visits
            .checked_mul(2 * size_of::<ActionId>() as u64)
            .ok_or(INVALID)?;
        ctx.charge_work(visits, bytes)?;
        for (&id, row) in &self.jobs {
            pay_job_lookup(retained.len(), ctx)?;
            if !row.uses_budget(ctx.memory_budget())
                || row.job_id != id
                || retained.contains_key(&id)
            {
                return Err(INVALID);
            }
        }
        for id in &self.settled {
            pay_job_lookup(base.settled_factory_build_ids.len(), ctx)?;
            pay_job_lookup(retained.len(), ctx)?;
            pay_job_lookup(self.jobs.len(), ctx)?;
            if base.settled_factory_build_ids.contains(id)
                || (!retained.contains_key(id) && !self.jobs.contains_key(id))
            {
                return Err(INVALID);
            }
        }
        Ok(PendingBuildProjection {
            started: &self.jobs,
            settled: &self.settled,
        })
    }

    fn get<C: FnMut() -> bool>(
        &self,
        id: ActionId,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&FactoryBuildJobState>> {
        pay_job_lookup(self.jobs.len(), ctx)?;
        let job = self.jobs.get(&id);
        if job.is_some_and(|job| !job.uses_budget(ctx.memory_budget())) {
            return Err(PagedActionError::Invalid("tick pending build owner pool"));
        }
        Ok(job.map(|job| &**job))
    }

    fn prepare<C: FnMut() -> bool>(
        &self,
        input: FactoryBuildStart<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedPendingBuild> {
        if self.get(input.job_id, ctx)?.is_some() {
            return Err(PagedActionError::Invalid("tick pending build replaced"));
        }
        let count = self
            .jobs
            .len()
            .checked_add(1)
            .ok_or(PagedActionError::Invalid("tick build job capacity"))?;
        pay_job_lookup(count, ctx)?;
        let growth = MapGrowth::prepare::<ActionId, ReservedValue<FactoryBuildJobState>, _>(
            count,
            self.nodes.as_ref(),
            ctx,
        )?;
        let job = ctx.construct_tick_factory_build_job(input, maximum)?;
        Ok(PreparedPendingBuild { job, growth })
    }
}

fn pay_job_lookup<C: FnMut() -> bool>(
    count: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as u64;
    let probes = height * 12;
    ctx.charge_work(probes, probes * size_of::<ActionId>() as u64)?;
    Ok(())
}

struct PreparedBuildSettlement {
    id: ActionId,
    growth: MapGrowth,
}

impl PreparedBuildSettlement {
    fn apply(self, pending: &mut PendingBuildRows<'_>) {
        self.growth.apply(&mut pending.settled_nodes);
        // Keep the original paid storage until the candidate drops; this
        // numeric tombstone hides exactly the native completed outer key.
        pending.settled.insert(self.id);
    }
}

struct PreparedPendingBuild {
    job: ReservedValue<FactoryBuildJobState>,
    growth: MapGrowth,
}

impl PreparedPendingBuild {
    fn apply(self, pending: &mut PendingBuildRows<'_>) {
        self.growth.apply(&mut pending.nodes);
        pending.jobs.insert(self.job.job_id, self.job);
    }
}

/// The lower reducer fixture can exercise a proposed power replacement.
pub(super) struct BuildEnvironment<'a> {
    builder: &'a str,
    electricity: i64,
}

struct BuildRead<'a, 'base> {
    industry: &'a oasis7_world_state::state::TickIndustryEdits,
    agents: &'a AgentRows<'base>,
    factories: &'a FactoryRows<'base>,
    organization: &'a super::organization::OrganizationRows<'base>,
    materials: &'a MaterialRows<'base>,
    pending: &'a PendingBuildRows<'base>,
    environment: Option<&'a ReservedValue<BuildEnvironment<'a>>>,
    stock: Option<StagedIndustryStock<'a, 'base>>,
}

impl<C: FnMut() -> bool> PaidBuildAdmissionRead<C> for BuildRead<'_, '_> {
    fn builder_exists(&self, builder: &str, ctx: &mut ControlPageContext<'_, C>) -> Result<bool> {
        self.agents.build_actor_exists(builder, ctx)
    }
    fn factory_retired(
        &self,
        factory_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        self.factories.service_retired(factory_id, ctx)
    }
    fn factory_occupied(
        &self,
        factory_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        if self.factories.read(factory_id, ctx)?.is_some() {
            return Ok(true);
        }
        let base = &self.agents.projection_base().state.pending_factory_builds;
        ctx.charge_work(1, 0)?;
        for (&key, job) in &self.pending.jobs {
            ctx.charge_work(
                1,
                factory_id.len() as u64 + size_of::<ReservedValue<FactoryBuildJobState>>() as u64,
            )?;
            if !job.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("tick pending build owner pool"));
            }
            if !self.pending.completed(key, ctx)? && job.spec.factory_id == factory_id {
                return Ok(true);
            }
        }
        for (&key, job) in base {
            ctx.charge_work(
                1,
                factory_id.len() as u64 + size_of::<&FactoryBuildJobState>() as u64,
            )?;
            if !self.pending.completed(key, ctx)? && job.spec.factory_id == factory_id {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn factory_tenure_confirmed(
        &self,
        _: &WorldState,
        factory_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        Ok(self.factories.read(factory_id, ctx)?.is_some()
            || self.factories.service_retired(factory_id, ctx)?)
    }
    fn active_pioneer_claim<'s>(
        &'s self,
        _: &'s WorldState,
        builder: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&'s oasis7_agent_api::world_action::OrdinaryStarterClaimV1>> {
        Ok(self
            .organization
            .actor_active_pioneer_claim(builder, ctx)?
            .map(|(_, claim)| claim))
    }
    fn staged_site_authority<'s>(
        &'s self,
        site_id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&'s crate::FactorySiteAuthorityV1>> {
        self.organization.staged_site_authority(site_id, ctx)
    }
    fn staged_location_authority<'s>(
        &'s self,
        builder: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&'s crate::AgentLocationAuthorityV1>> {
        self.organization.staged_location_authority(builder, ctx)
    }
    fn electricity(&self, builder: &str, ctx: &mut ControlPageContext<'_, C>) -> Result<i64> {
        if let Some(environment) = self.environment {
            ctx.charge_work(
                1,
                builder.len() as u64 + size_of::<BuildEnvironment<'_>>() as u64,
            )?;
            if !environment.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("tick factory environment pool"));
            }
            if environment.builder == builder {
                return Ok(environment.electricity);
            }
        }
        self.agents.industry_electricity(self.stock, builder, ctx)
    }
    fn material_balance(
        &self,
        ledger: &MaterialLedgerId,
        kind: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64> {
        self.materials.build_balance(ledger, kind, ctx)
    }
}

struct BuildReplayRead<'a, 'rows, 'base, 'ctx, C> {
    latest: &'a BuildRead<'rows, 'base>,
    state: &'base WorldState,
    ctx: &'a mut ControlPageContext<'ctx, C>,
}

impl<C: FnMut() -> bool> FactoryBuildStartSource for BuildReplayRead<'_, '_, '_, '_, C> {
    type Error = PagedActionError;
    type Reservation = MemoryReservation;

    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<()> {
        self.ctx.charge_work(visits, bytes)?;
        Ok(())
    }
    fn reserve(&mut self, bytes: usize) -> Result<MemoryReservation> {
        Ok(self
            .ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)?)
    }
    fn job_exists(&mut self, id: ActionId) -> Result<bool> {
        if self.latest.pending.get(id, self.ctx)?.is_some() {
            return Ok(true);
        }
        pay_job_lookup(self.state.pending_factory_builds.len(), self.ctx)?;
        pay_job_lookup(self.state.settled_factory_build_ids.len(), self.ctx)?;
        Ok(self.latest.pending.completed(id, self.ctx)?
            || self.state.pending_factory_builds.contains_key(&id)
            || self.state.settled_factory_build_ids.contains(&id))
    }
    fn builder_exists(&mut self, id: &str) -> Result<bool> {
        self.latest.builder_exists(id, self.ctx)
    }
    fn retired_factory(&mut self, id: &str) -> Result<bool> {
        self.latest.factories.service_retired(id, self.ctx)
    }
    fn active_or_pending_factory(&mut self, id: &str) -> Result<bool> {
        self.latest.factory_occupied(id, self.ctx)
    }
    fn material_balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64> {
        self.latest.material_balance(ledger, kind, self.ctx)
    }
    fn electricity(&mut self, id: &str) -> Result<i64> {
        self.latest.electricity(id, self.ctx)
    }
    fn site_authority<'s>(
        &mut self,
        authority: &'s WorldState,
        site_id: &str,
    ) -> Result<Option<std::borrow::Cow<'s, crate::FactorySiteAuthorityV1>>> {
        if let Some(staged) = self
            .latest
            .organization
            .staged_site_authority(site_id, self.ctx)?
        {
            let _fee = self.ctx.memory_budget().reserve(
                size_of::<crate::FactorySiteAuthorityV1>(),
                MemoryClass::Ordinary,
            )?;
            return Ok(Some(std::borrow::Cow::Owned(staged.clone())));
        }
        let visits = (usize::BITS
            - authority
                .factory_site_authorities
                .len()
                .max(1)
                .leading_zeros()) as u64
            * 24;
        self.charge_work(
            visits,
            visits.saturating_mul((site_id.len() as u64).saturating_add(1)),
        )?;
        Ok(authority
            .factory_site_authorities
            .get(site_id)
            .map(std::borrow::Cow::Borrowed))
    }
    fn location_authority<'s>(
        &mut self,
        authority: &'s WorldState,
        builder: &str,
    ) -> Result<Option<std::borrow::Cow<'s, crate::AgentLocationAuthorityV1>>> {
        if let Some(staged) = self
            .latest
            .organization
            .staged_location_authority(builder, self.ctx)?
        {
            let _fee = self.ctx.memory_budget().reserve(
                size_of::<crate::AgentLocationAuthorityV1>(),
                MemoryClass::Ordinary,
            )?;
            return Ok(Some(std::borrow::Cow::Owned(staged.clone())));
        }
        let visits = (usize::BITS
            - authority
                .agent_location_authorities
                .len()
                .max(1)
                .leading_zeros()) as u64
            * 24;
        self.charge_work(
            visits,
            visits.saturating_mul((builder.len() as u64).saturating_add(1)),
        )?;
        Ok(authority
            .agent_location_authorities
            .get(builder)
            .map(std::borrow::Cow::Borrowed))
    }
}

struct PreparedBuildWrites {
    pending: PreparedPendingBuild,
    actor: PreparedIndustryActor,
    materials: PreparedBuildMaterials,
}

fn prepare_writes<C: FnMut() -> bool>(
    event: &DomainEvent,
    now: u64,
    state: &WorldState,
    latest: &BuildRead<'_, '_>,
    guard: PreparedGuard,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PreparedBuildWrites> {
    let input = FactoryBuildStart::from_event(event)
        .ok_or(PagedActionError::Invalid("tick factory build body"))?;
    let plan = match plan_factory_build_start_with_profiles(
        state,
        input,
        now,
        &mut BuildReplayRead { latest, state, ctx },
        Some(latest.industry),
    ) {
        Ok(plan) => plan,
        Err(FactoryBuildStartError::Source(error)) => return Err(error),
        Err(FactoryBuildStartError::Capacity) => {
            return Err(PagedActionError::Invalid(
                "tick factory build replay capacity",
            ));
        }
        Err(FactoryBuildStartError::Rejected(reason)) => {
            return Err(paid_build_replay_error(reason, maximum, ctx)?);
        }
    };
    let materials = latest.materials.prepare_ledger_writes(
        input.consume_ledger,
        || plan.material_updates(),
        false,
        maximum,
        ctx,
    )?;
    let pending = latest.pending.prepare(plan.job, maximum, ctx)?;
    let actor = latest.agents.prepare_industry_actor(
        latest.stock,
        guard,
        IndustryPower {
            payer: input.builder,
            after: plan.electricity,
            now: plan.last_active,
            event,
        },
        maximum,
        ctx,
    )?;
    Ok(PreparedBuildWrites {
        pending,
        actor,
        materials,
    })
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    #[cfg(test)]
    pub(super) fn contribute_build_factory(
        &mut self,
        front: &FrontData,
        environment: Option<ReservedValue<BuildEnvironment<'_>>>,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("tick build original pool"));
            }
            Ok(())
        })?;
        let Some((body, writes)) = self.prepare_factory_build(
            &front.original,
            environment.as_ref(),
            None,
            maximum,
            admit,
        )?
        else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            self.install_factory_build(writes);
        }
        Ok(Some(body))
    }

    /// Both checks use current pending jobs and materials. Only the second
    /// checks consumption, and it sees the module payer's trial electricity.
    pub(super) fn check_industrial_build(
        &self,
        envelope: &ActionEnvelope,
        trial_power: Option<i64>,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let (builder, site, spec, validate) = match &envelope.action {
            Action::BuildFactoryWithModule {
                builder_agent_id,
                site_id,
                spec,
                ..
            } => (builder_agent_id, site_id, spec, false),
            Action::BuildFactory {
                builder_agent_id,
                site_id,
                spec,
            } => (builder_agent_id, site_id, spec, true),
            _ => return Err(PagedActionError::Invalid("industrial build action")),
        };
        let stage = self
            .commands
            .stage
            .as_ref()
            .ok_or(PagedActionError::Invalid("industrial build stage"))?;
        let stock = StagedIndustryStock {
            stage,
            rows: stage
                .indexed_state_root_fields(self.control)?
                .agent_resources,
        };
        self.contribute(|ctx| {
            let environment = trial_power
                .map(|electricity| {
                    ctx.memory_budget()
                        .reserve(size_of::<BuildEnvironment<'_>>(), MemoryClass::Ordinary)
                        .map(|fee| {
                            fee.retain(BuildEnvironment {
                                builder,
                                electricity,
                            })
                        })
                })
                .transpose()?;
            let latest = BuildRead {
                industry: &self.transit.industry,
                agents: &self.agents,
                factories: &self.factories,
                organization: &self.organization,
                materials: &self.materials,
                pending: &self.pending_builds,
                environment: environment.as_ref(),
                stock: Some(stock),
            };
            let request = BuildRequest {
                action_id: envelope.id,
                builder,
                site,
                spec,
            };
            let event = crate::world::factory_build_admission::prepare_paid_build_preview(
                &self.base.state,
                self.clock.time(),
                request,
                &latest,
                latest.industry,
                maximum,
                ctx,
                validate,
            )?;
            Ok(matches!(event.value(), DomainEvent::ActionRejected { .. }).then_some(event))
        })
    }

    fn prepare_factory_build(
        &self,
        envelope: &ActionEnvelope,
        environment: Option<&ReservedValue<BuildEnvironment<'_>>>,
        stock: Option<StagedIndustryStock<'_, '_>>,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<(OwnedTickDomainEvent, Option<PreparedBuildWrites>)>> {
        let state = &self.agents.projection_base().state;
        let now = self.clock.time();
        let latest = BuildRead {
            industry: &self.transit.industry,
            agents: &self.agents,
            factories: &self.factories,
            organization: &self.organization,
            materials: &self.materials,
            pending: &self.pending_builds,
            environment,
            stock,
        };
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, size_of::<crate::ActionEnvelope>() as u64)?;
                    let Action::BuildFactory {
                        builder_agent_id,
                        site_id,
                        spec,
                    } = &envelope.action
                    else {
                        return Ok(None);
                    };
                    let request = BuildRequest {
                        action_id: envelope.id,
                        builder: builder_agent_id,
                        site: site_id,
                        spec,
                    };
                    let event = prepare_paid_build_admission(
                        state,
                        now,
                        request,
                        &latest,
                        latest.industry,
                        maximum,
                        ctx,
                    )?;
                    let writes = if matches!(event.value(), DomainEvent::ActionRejected { .. }) {
                        None
                    } else {
                        Some(prepare_writes(
                            event.value(),
                            now,
                            state,
                            &latest,
                            tx.guard(),
                            maximum,
                            ctx,
                        )?)
                    };
                    Ok(admit(&event, ctx)?.then_some((event, writes)))
                })
            })
        })
    }

    fn install_factory_build(&mut self, writes: PreparedBuildWrites) {
        writes.pending.apply(&mut self.pending_builds);
        writes.actor.activity.apply(&mut self.agents);
        writes.materials.apply(&mut self.materials);
    }

    // dark: #8600
    pub(super) fn publish_factory_build<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("admitted Factory build Stage");
        let stock = StagedIndustryStock {
            stage,
            rows: stage
                .indexed_state_root_fields(self.control)?
                .agent_resources,
        };
        let Some((body, writes)) =
            self.prepare_factory_build(selected, None, Some(stock), maximum, |_, _| Ok(true))?
        else {
            return Ok(None);
        };
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let index = self
            .commands
            .stage
            .as_ref()
            .expect("admitted Factory build Stage")
            .private_event_count();
        let Some(mut writes) = writes else {
            let DomainEvent::ActionRejected { action_id, reason } = body.value() else {
                return self
                    .contribute(|_| Err(PagedActionError::Invalid("Factory build refusal")));
            };
            if *action_id != front.original.id {
                return self.contribute(|_| {
                    Err(PagedActionError::Invalid(
                        "Factory build refusal original front",
                    ))
                });
            }
            let refusal = FactoryBuildRejection { front, reason };
            let outcome = self.prepare_factory_build_rejected(front, &refusal, maximum)?;
            drop(body);
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            return Ok(Some((
                PublishedActionResult { id, index },
                settled.into_origin(),
            )));
        };
        let control = self.control;
        let agents = &mut self.agents;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted Factory build Stage");
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.wrap_tick_domain_event(meta, body, maximum)
                    .map_err(PagedActionError::from)
            })
        })?;
        let id = stage.append_indexed_factory_build_using(
            control,
            front.original.id,
            event,
            writes.actor.stock.take(),
            |body| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            },
        )?;
        self.install_factory_build(writes);
        Ok(Some((
            PublishedActionResult { id, index },
            settled.into_origin(),
        )))
    }
}

#[cfg(test)]
#[path = "paged_tick_build_factory_tests.rs"]
pub(super) mod tests;
