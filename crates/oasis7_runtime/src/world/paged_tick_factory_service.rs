//! Detached maintenance, retirement and pause writes at the ordinary Tick gate.
use super::super::{Admitted, Update};
use super::{
    FrontData, TickFrame,
    agents::{AgentRows, PreparedBuildActor, pay_lookup},
    build_factory::MapGrowth,
    factories::{FactoryRows, PreparedFactoryDurability},
    materials::{MaterialRows, PreparedBuildMaterials},
};
use crate::world::{
    factory_build_admission::paid_build_replay_error,
    factory_service_admission::{Request, ServiceFactory, ServiceRead, decide, service_paid},
    paged_actions::PagedActionError,
};
use crate::{DomainEvent, IndustryStage, MaterialLedgerId};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::state::{FactoryRecycleReceiptV1, FactoryState};
use oasis7_world_state::{
    control_page_cbor::{ControlPageContext, OwnedTickDomainEvent},
    state::industry_transition::{
        factory_has_canonical_stable_line,
        factory_service::{
            FactoryServiceChange, FactoryServiceError, FactoryServiceSource, plan_factory_service,
        },
        industry_stage_for_progress,
    },
};
use std::{collections::BTreeMap, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;

#[derive(Default)]
pub(super) struct ServiceRows {
    rows: BTreeMap<String, Update<ServiceFields>>,
    nodes: Option<MemoryReservation>,
    progress: Option<(IndustryStage, u64)>,
}

#[derive(Default)]
pub(super) struct ServiceFields {
    paused: bool,
    receipt: Option<ReservedValue<FactoryRecycleReceiptV1>>,
}

impl ServiceFields {
    pub(super) fn paused(&self) -> bool {
        self.paused
    }

    pub(super) fn retired(&self) -> bool {
        self.receipt.is_some()
    }
}

impl ServiceRows {
    pub(super) fn get<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&ServiceFields>> {
        if self.rows.is_empty() {
            return Ok(None);
        }
        pay_lookup(self.rows.len(), id, ctx)?;
        let row = self.rows.get(id);
        if row.is_some_and(|row| {
            !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
                || row
                    .value
                    .receipt
                    .as_ref()
                    .is_some_and(|receipt| !receipt.uses_budget(ctx.memory_budget()))
        }) {
            return Err(PagedActionError::Invalid("tick Factory service row pool"));
        }
        Ok(row.map(|row| &row.value))
    }

    fn prepare<C: FnMut() -> bool>(
        &self,
        id: &str,
        change: FactoryServiceChange<'_>,
        event: &DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedFactoryFields> {
        let old = self.get(id, ctx)?;
        let mut fields = ServiceFields {
            paused: old.is_some_and(|old| old.paused),
            receipt: None,
        };
        match change {
            FactoryServiceChange::Pause { .. } => fields.paused = true,
            FactoryServiceChange::Retire { .. } => {
                fields.receipt = Some(ctx.construct_tick_factory_recycle_receipt(event, maximum)?)
            }
            FactoryServiceChange::Maintenance { .. } | FactoryServiceChange::AlreadyRetired => {
                return Err(PagedActionError::Invalid(
                    "tick unexpected Factory service row",
                ));
            }
        }
        let count = self
            .rows
            .len()
            .checked_add(usize::from(old.is_none()))
            .ok_or_else(invalid)?;
        pay_lookup(count, id, ctx)?;
        pay_lookup(count, id, ctx)?;
        let growth = MapGrowth::prepare::<String, Update<ServiceFields>, _>(
            count,
            self.nodes.as_ref(),
            ctx,
        )?;
        let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
        let fields = Update::new(id, Admitted::new(fields, marker), ctx)?;
        Ok(PreparedFactoryFields { fields, growth })
    }
}

struct PreparedFactoryFields {
    fields: Update<ServiceFields>,
    growth: MapGrowth,
}
impl PreparedFactoryFields {
    fn apply(self, rows: &mut ServiceRows) {
        let Self { mut fields, growth } = self;
        growth.apply(&mut rows.nodes);
        drop(rows.rows.remove_entry(&fields.key));
        let key = std::mem::take(&mut fields.key);
        rows.rows.insert(key, fields);
    }
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick Factory service capacity")
}

impl FactoryRows<'_> {
    pub(super) fn service_retired<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        self.qualify(ctx)?;
        if self
            .service
            .get(id, ctx)?
            .is_some_and(ServiceFields::retired)
        {
            return Ok(true);
        }
        pay_lookup(self.base.state.retired_factory_ids.len(), id, ctx)?;
        Ok(self.base.state.retired_factory_ids.contains(id))
    }

    fn service_progress<C: FnMut() -> bool>(
        &self,
        id: &str,
        remove: bool,
        now: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(IndustryStage, u64)>> {
        let state = &self.base.state;
        let mut stable = false;
        let mut completed = 0u64;
        for (key, row) in &state.factories {
            ctx.charge_work(1, id.len() as u64 + size_of::<FactoryState>() as u64)?;
            let changes = self.service.get(key, ctx)?;
            if (remove && key == id) || changes.is_some_and(ServiceFields::retired) {
                continue;
            }
            completed = completed
                .checked_add(row.production.completed_jobs)
                .ok_or_else(invalid)?;
            if !stable && key != id && !changes.is_some_and(|fields| fields.paused) {
                // The native stable predicate compares exactly these recipe IDs.
                let recipe = row
                    .production
                    .last_completed_recipe_id
                    .as_deref()
                    .unwrap_or_default();
                let snapshot = row
                    .production
                    .last_completed_canonical_snapshot
                    .as_ref()
                    .map_or("", |value| value.recipe_id.as_str());
                ctx.charge_work(1, recipe.len() as u64 + snapshot.len() as u64)?;
                stable = factory_has_canonical_stable_line(row);
            }
        }
        let progress = &state.industry_progress;
        let current = self
            .service
            .progress
            .map_or(progress.stage, |(stage, _)| stage);
        let governed =
            state.gameplay_policy.electricity_tax_bps > 0 || state.gameplay_policy.data_tax_bps > 0;
        let next = industry_stage_for_progress(
            stable,
            completed,
            progress.completed_material_transits,
            governed,
        );
        Ok((next != current).then_some((next, now)))
    }
}

struct ServiceView<'a, 'base, 'io, 'ctx, C> {
    actors: &'a AgentRows<'base>,
    factories: &'a FactoryRows<'base>,
    materials: &'a MaterialRows<'base>,
    ctx: &'io mut ControlPageContext<'ctx, C>,
}

impl<'a, C: FnMut() -> bool> ServiceRead<'a> for ServiceView<'a, '_, '_, '_, C> {
    type Fee = MemoryReservation;
    fn charge(&mut self, visits: u64, bytes: usize) -> Result<()> {
        self.ctx.charge_work(visits, bytes as u64)?;
        Ok(())
    }
    fn reserve(&mut self, bytes: usize) -> Result<Self::Fee> {
        Ok(self
            .ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)?)
    }
    fn actor_exists(&mut self, actor: &str) -> Result<bool> {
        self.actors.build_actor_exists(actor, self.ctx)
    }
    fn factory(&mut self, id: &str) -> Result<Option<ServiceFactory<'a>>> {
        let Some(factory) = self.factories.read(id, self.ctx)? else {
            return Ok(None);
        };
        Ok(Some(ServiceFactory {
            row: factory.factory(),
            durability: factory.durability_ppm(),
            status: factory.production_status(),
        }))
    }
    fn active_jobs(&mut self, id: &str) -> Result<usize> {
        let mut count = 0;
        for job in self.factories.base.state.pending_recipe_jobs.values() {
            self.ctx.charge_work(1, id.len() as u64)?;
            count += usize::from(job.factory_id == id);
        }
        Ok(count)
    }
    fn reserved(&mut self, id: &str) -> Result<bool> {
        use crate::world_rules::AgentIndustrialPhaseV1::{Producing, ProductionBlocked, Reserved};
        self.ctx.charge_work(1, 0)?;
        if let Some(rules) = &self.factories.base.state.world_rules {
            for order in rules.agent_orders.values() {
                self.ctx.charge_work(1, id.len() as u64)?;
                if order.factory_id == id
                    && matches!(order.phase, Reserved | Producing | ProductionBlocked)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    fn material(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64> {
        self.materials.raw_balance(ledger, kind, self.ctx)
    }
}

impl<'a, C: FnMut() -> bool> FactoryServiceSource<'a> for ServiceView<'a, '_, '_, '_, C> {
    type Error = PagedActionError;
    type Reservation = MemoryReservation;
    fn charge(&mut self, visits: u64, bytes: usize) -> Result<()> {
        ServiceRead::charge(self, visits, bytes)
    }
    fn reserve(&mut self, bytes: usize) -> Result<Self::Reservation> {
        ServiceRead::reserve(self, bytes)
    }
    fn factory(&mut self, id: &str) -> Result<Option<&'a FactoryState>> {
        Ok(ServiceRead::factory(self, id)?.map(|row| row.row))
    }
    fn retired(&mut self, id: &str) -> Result<bool> {
        self.factories.service_retired(id, self.ctx)
    }
    fn receipt(&mut self, id: &str) -> Result<Option<&'a FactoryRecycleReceiptV1>> {
        if let Some(receipt) = self
            .factories
            .service
            .get(id, self.ctx)?
            .and_then(|fields| fields.receipt.as_deref())
        {
            return Ok(Some(receipt));
        }
        let receipts = &self.factories.base.state.factory_recycle_receipts;
        pay_lookup(receipts.len(), id, self.ctx)?;
        Ok(receipts.get(id))
    }
    fn active_job(&mut self, id: &str) -> Result<bool> {
        self.active_jobs(id).map(|jobs| jobs > 0)
    }
    fn material(&mut self, ledger: &MaterialLedgerId, kind: &str, normalized: bool) -> Result<i64> {
        if normalized {
            self.materials.build_balance(ledger, kind, self.ctx)
        } else {
            self.materials.raw_balance(ledger, kind, self.ctx)
        }
    }
}

struct PreparedService {
    durability: Option<PreparedFactoryDurability>,
    fields: Option<PreparedFactoryFields>,
    actor: Option<PreparedBuildActor>,
    materials: PreparedBuildMaterials,
    progress: Option<(IndustryStage, u64)>,
}

fn prepare_writes<'a, C: FnMut() -> bool>(
    value: &'a DomainEvent,
    now: u64,
    maximum: usize,
    mut read: ServiceView<'a, '_, '_, '_, C>,
) -> Result<Option<PreparedService>> {
    let plan = match plan_factory_service(value, &mut read) {
        Ok(Some(plan)) => plan,
        Ok(None) if matches!(value, DomainEvent::ActionRejected { .. }) => return Ok(None),
        Ok(None) => return Err(invalid()),
        Err(FactoryServiceError::Source(error)) => return Err(error),
        Err(FactoryServiceError::Capacity) => return Err(invalid()),
        Err(FactoryServiceError::Rejected(reason)) => {
            return Err(paid_build_replay_error(reason, maximum, read.ctx)?);
        }
    };
    let materials = read.materials.prepare_ledger_writes(
        plan.ledger.unwrap_or(&MaterialLedgerId::World),
        || plan.material_updates(),
        matches!(plan.change, FactoryServiceChange::Retire { .. }),
        maximum,
        read.ctx,
    )?;
    let actor = match plan.operator {
        Some(id) if read.actors.build_actor_exists(id, read.ctx)? => {
            Some(read.actors.prepare_build_actor(id, None, now, read.ctx)?)
        }
        _ => None,
    };
    let (durability, fields, progress) = match plan.change {
        FactoryServiceChange::Maintenance { id, durability } => (
            Some(
                read.factories
                    .prepare_durability(id, durability, read.ctx)?,
            ),
            None,
            None,
        ),
        FactoryServiceChange::Retire { id } => (
            None,
            Some(
                read.factories
                    .service
                    .prepare(id, plan.change, value, maximum, read.ctx)?,
            ),
            read.factories.service_progress(id, true, now, read.ctx)?,
        ),
        FactoryServiceChange::Pause { id } => {
            let fields = read
                .factories
                .read(id, read.ctx)?
                .is_some()
                .then(|| {
                    read.factories
                        .service
                        .prepare(id, plan.change, value, maximum, read.ctx)
                })
                .transpose()?;
            (
                None,
                fields,
                read.factories.service_progress(id, false, now, read.ctx)?,
            )
        }
        FactoryServiceChange::AlreadyRetired => (None, None, None),
    };
    Ok(Some(PreparedService {
        durability,
        fields,
        actor,
        materials,
        progress,
    }))
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn contribute_factory_service(
        &mut self,
        front: &FrontData,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let now = self.clock.time();
        let prepared = self.contribute(|ctx| {
            ctx.charge_work(1, size_of::<crate::ActionEnvelope>() as u64)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(
                    "tick Factory service original pool",
                ));
            }
            let Some(request) = Request::from_action(front.original.id, &front.original.action)
            else {
                return Ok(None);
            };
            let event = service_paid(request, maximum, ctx, |ctx| {
                decide(
                    request,
                    &mut ServiceView {
                        actors: &self.agents,
                        factories: &self.factories,
                        materials: &self.materials,
                        ctx,
                    },
                )
            })?;
            let writes = prepare_writes(
                event.value(),
                now,
                maximum,
                ServiceView {
                    actors: &self.agents,
                    factories: &self.factories,
                    materials: &self.materials,
                    ctx,
                },
            )?;
            Ok(admit(&event, ctx)?.then_some((event, writes)))
        })?;
        let Some((event, writes)) = prepared else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            if let Some(durability) = writes.durability {
                durability.apply(&mut self.factories);
            }
            if let Some(fields) = writes.fields {
                fields.apply(&mut self.factories.service);
            }
            if let Some(actor) = writes.actor {
                actor.apply(&mut self.agents);
            }
            writes.materials.apply(&mut self.materials);
            if writes.progress.is_some() {
                self.factories.service.progress = writes.progress;
            }
        }
        Ok(Some(event))
    }
}

#[cfg(test)]
#[path = "paged_tick_factory_service_tests.rs"]
mod tests;
