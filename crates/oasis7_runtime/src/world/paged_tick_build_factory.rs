//! Funded, detached native factory construction in the ordinary Tick.
use super::agents::{AgentRows, PreparedBuildActor};
use super::factories::FactoryRows;
use super::materials::{MaterialRows, PreparedBuildMaterials};
use super::{FrontData, PublishedActionResult, TickFrame};
use crate::world::factory_build_admission::{
    BuildRequest, PaidBuildAdmissionRead, paid_build_replay_error, prepare_paid_build_admission,
};
use crate::world::paged_actions::PagedActionError;
use crate::{Action, ActionId, CausedBy, DomainEvent, RejectReason, WorldState};
use oasis7_agent_api::world_action::MaterialLedgerId;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, OwnedTickDomainEvent, OwnedTickEnvelope, TickEventMeta,
};
use oasis7_world_state::state::FactoryBuildJobState;
use oasis7_world_state::state::industry_transition::factory_build_start::{
    FactoryBuildStart, FactoryBuildStartError, FactoryBuildStartSource, plan_factory_build_start,
};
use std::collections::BTreeMap;
use std::mem::size_of;

type Result<T> = std::result::Result<T, PagedActionError>;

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

#[derive(Default)]
pub(super) struct PendingBuildRows {
    jobs: BTreeMap<ActionId, ReservedValue<FactoryBuildJobState>>,
    nodes: Option<MemoryReservation>,
}

impl PendingBuildRows {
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

struct PreparedPendingBuild {
    job: ReservedValue<FactoryBuildJobState>,
    growth: MapGrowth,
}

impl PreparedPendingBuild {
    fn apply(self, pending: &mut PendingBuildRows) {
        self.growth.apply(&mut pending.nodes);
        pending.jobs.insert(self.job.job_id, self.job);
    }
}

/// A module candidate may supply a paid replacement for the builder's power.
/// It belongs to the same disposable child as the construction itself.
pub(super) struct BuildEnvironment<'a> {
    pub(super) builder: &'a str,
    pub(super) electricity: i64,
}

struct BuildRead<'a, 'base> {
    agents: &'a AgentRows<'base>,
    factories: &'a FactoryRows<'base>,
    materials: &'a MaterialRows<'base>,
    pending: &'a PendingBuildRows,
    environment: Option<&'a ReservedValue<BuildEnvironment<'a>>>,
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
        for job in self.pending.jobs.values() {
            ctx.charge_work(
                1,
                factory_id.len() as u64 + size_of::<ReservedValue<FactoryBuildJobState>>() as u64,
            )?;
            if !job.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("tick pending build owner pool"));
            }
            if job.spec.factory_id == factory_id {
                return Ok(true);
            }
        }
        for job in base.values() {
            ctx.charge_work(
                1,
                factory_id.len() as u64 + size_of::<&FactoryBuildJobState>() as u64,
            )?;
            if job.spec.factory_id == factory_id {
                return Ok(true);
            }
        }
        Ok(false)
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
        self.agents.build_actor_electricity(builder, ctx)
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
        Ok(self.state.pending_factory_builds.contains_key(&id)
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
}

struct PreparedBuildWrites {
    pending: PreparedPendingBuild,
    actor: PreparedBuildActor,
    materials: PreparedBuildMaterials,
}

fn prepare_writes<C: FnMut() -> bool>(
    input: FactoryBuildStart<'_>,
    now: u64,
    state: &WorldState,
    latest: &BuildRead<'_, '_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PreparedBuildWrites> {
    let plan = match plan_factory_build_start(
        state,
        input,
        now,
        &mut BuildReplayRead { latest, state, ctx },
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
    let actor = latest.agents.prepare_build_actor(
        input.builder,
        plan.electricity,
        plan.last_active,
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
        let Some((body, writes)) =
            self.prepare_factory_build(front, None, environment.as_ref(), maximum, admit)?
        else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            self.install_factory_build(writes);
        }
        Ok(Some(body))
    }

    fn prepare_factory_build(
        &self,
        front: &FrontData,
        selected: Option<&OwnedTickEnvelope>,
        environment: Option<&ReservedValue<BuildEnvironment<'_>>>,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<(OwnedTickDomainEvent, Option<PreparedBuildWrites>)>> {
        let state = &self.agents.projection_base().state;
        let now = self.clock.time();
        let latest = BuildRead {
            agents: &self.agents,
            factories: &self.factories,
            materials: &self.materials,
            pending: &self.pending_builds,
            environment,
        };
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, size_of::<crate::ActionEnvelope>() as u64)?;
                    if !front.original.uses_budget(ctx.memory_budget())
                        || selected.is_some_and(|selected| {
                            !selected.uses_budget(ctx.memory_budget())
                                || selected.envelope().id != front.original.id
                        })
                    {
                        return Err(PagedActionError::Invalid("tick build original pool"));
                    }
                    let envelope = selected.map_or(&*front.original, OwnedTickEnvelope::envelope);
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
                    let event =
                        prepare_paid_build_admission(state, now, request, &latest, maximum, ctx)?;
                    let writes = match FactoryBuildStart::from_event(event.value()) {
                        Some(input) => {
                            Some(prepare_writes(input, now, state, &latest, maximum, ctx)?)
                        }
                        None if matches!(event.value(), DomainEvent::ActionRejected { .. }) => None,
                        None => return Err(PagedActionError::Invalid("tick factory build body")),
                    };
                    Ok(admit(&event, ctx)?.then_some((event, writes)))
                })
            })
        })
    }

    fn install_factory_build(&mut self, writes: PreparedBuildWrites) {
        writes.pending.apply(&mut self.pending_builds);
        writes.actor.apply(&mut self.agents);
        writes.materials.apply(&mut self.materials);
    }

    pub(super) fn publish_factory_build(
        &mut self,
        front: &FrontData,
        selected: Option<&OwnedTickEnvelope>,
        environment: Option<&ReservedValue<BuildEnvironment<'_>>>,
        maximum: usize,
    ) -> Result<Option<PublishedActionResult>> {
        let Some((body, writes)) =
            self.prepare_factory_build(front, selected, environment, maximum, |_, _| Ok(true))?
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
        let Some(writes) = writes else {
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
            return Ok(Some(PublishedActionResult { id, index }));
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
            |body| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            },
        )?;
        self.install_factory_build(writes);
        Ok(Some(PublishedActionResult { id, index }))
    }
}

#[cfg(test)]
#[path = "paged_tick_build_factory_tests.rs"]
pub(super) mod tests;
