//! Detached maintenance, retirement and pause writes at the ordinary Tick gate.
use super::super::{Admitted, Update};
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::{AgentRows, PreparedBuildActor, pay_lookup},
    build_factory::MapGrowth,
    factories::{FactoryRows, PreparedFactoryDurability},
    materials::{MaterialRows, PreparedBuildMaterials},
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::{
    factory_build_admission::paid_build_replay_error,
    factory_service_admission::{Request, ServiceFactory, ServiceRead, decide, service_paid},
    paged_actions::PagedActionError,
};
use crate::{ActionEnvelope, CausedBy, DomainEvent, IndustryStage, MaterialLedgerId, RejectReason};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::state::{
    FactoryRecycleReceiptV1, FactoryState,
    factory_durability_projection::{TickProductionBlock, TickProductionFollowup},
};
use oasis7_world_state::{
    control_page_cbor::{ControlPageContext, OwnedTickDomainEvent, TickEventMeta},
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

pub(super) struct PublishedFactoryService<'front> {
    result: PublishedActionResult,
    origin: RuleActionOrigin<'front>,
}

impl<'front> PublishedFactoryService<'front> {
    pub(super) fn into_parts(self) -> (PublishedActionResult, RuleActionOrigin<'front>) {
        (self.result, self.origin)
    }
}

pub(super) struct FactoryServiceRejection<'a> {
    front: &'a FrontData,
    reason: &'a RejectReason,
}

impl FactoryServiceRejection<'_> {
    pub(super) fn reason_for(&self, front: &FrontData) -> Option<&RejectReason> {
        std::ptr::eq(self.front, front).then_some(self.reason)
    }
}

#[derive(Default)]
pub(super) struct ServiceRows {
    rows: BTreeMap<String, Update<ServiceFields>>,
    nodes: Option<MemoryReservation>,
    progress: Option<(IndustryStage, u64)>,
}

#[derive(Default)]
pub(super) struct ServiceFields {
    paused: bool,
    block: Option<ReservedValue<Block>>,
    resumed_at: Option<u64>,
    receipt: Option<ReservedValue<FactoryRecycleReceiptV1>>,
}

struct Block {
    at: u64,
    kind: String,
    detail: String,
}

impl ServiceFields {
    pub(super) fn followup(&self) -> TickProductionFollowup<'_> {
        TickProductionFollowup {
            blocked: self.block.as_ref().map(|block| TickProductionBlock {
                at: block.at,
                kind: &block.kind,
                detail: &block.detail,
            }),
            resumed_at: self.resumed_at,
        }
    }

    fn clears_history(&self) -> bool {
        self.paused || self.block.is_some()
    }

    pub(super) fn paused(&self) -> bool {
        self.paused
    }

    pub(super) fn recycle_receipt(&self) -> Option<&FactoryRecycleReceiptV1> {
        self.receipt.as_deref()
    }

    pub(super) fn retired(&self) -> bool {
        self.receipt.is_some()
    }
}

impl ServiceRows {
    pub(super) fn clear_before_terminal(&mut self, id: &str) {
        self.rows.remove(id);
    }
    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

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
                    .block
                    .as_ref()
                    .is_some_and(|block| !block.uses_budget(ctx.memory_budget()))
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
            ..Default::default()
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
        self.prepare_row(id, fields, old.is_none(), ctx)
    }

    fn prepare_row<C: FnMut() -> bool>(
        &self,
        id: &str,
        fields: ServiceFields,
        insert: bool,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedFactoryFields> {
        let count = self
            .rows
            .len()
            .checked_add(usize::from(insert))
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

pub(super) struct PreparedFactoryFields {
    fields: Update<ServiceFields>,
    growth: MapGrowth,
}
impl PreparedFactoryFields {
    pub(super) fn apply(self, rows: &mut ServiceRows) {
        let Self { mut fields, growth } = self;
        growth.apply(&mut rows.nodes);
        // Pause and resume hide the text, but retain the last block time.
        // Transfer the paid row without allocating or cloning its strings.
        if let Some((_, mut prior)) = rows.rows.remove_entry(&fields.key)
            && fields.value.block.is_none()
            && !fields.value.retired()
        {
            fields.value.block = prior.value.block.take();
        }
        let key = std::mem::take(&mut fields.key);
        rows.rows.insert(key, fields);
    }
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick Factory service capacity")
}

impl FactoryRows<'_> {
    /// Only the ordinary scheduler can supply these nonterminal events.
    /// Terminal failure dispositions use the separate job settlement path.
    // dark: #8600
    pub(super) fn prepare_production_fields<C: FnMut() -> bool>(
        &self,
        event: &DomainEvent,
        now: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedFactoryFields> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(
            3,
            (size_of::<DomainEvent>() + size_of::<ServiceFields>()) as u64,
        )?;
        let (id, fields) = match event {
            DomainEvent::FactoryProductionBlocked {
                factory_id,
                blocker_kind,
                blocker_detail,
                ..
            } => {
                let bytes = blocker_kind
                    .len()
                    .checked_add(blocker_detail.len())
                    .ok_or_else(invalid)?;
                if bytes > maximum
                    || matches!(
                        blocker_kind.as_str(),
                        "product_validation" | "industrial_termination"
                    )
                    || self
                        .read(factory_id, ctx)?
                        .is_none_or(|row| row.active_jobs() != 0)
                {
                    return Err(invalid());
                }
                ctx.charge_work(2, bytes as u64)?;
                let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                let block = fee.retain(Block {
                    at: now,
                    kind: blocker_kind.clone(),
                    detail: blocker_detail.clone(),
                });
                (
                    factory_id,
                    ServiceFields {
                        block: Some(block),
                        ..Default::default()
                    },
                )
            }
            DomainEvent::FactoryProductionResumed {
                factory_id, job_id, ..
            } => {
                let row = self.read(factory_id, ctx)?.ok_or_else(invalid)?;
                if row
                    .recipe_production()
                    .is_none_or(|start| start.job_id != *job_id)
                {
                    return Err(invalid());
                }
                (
                    factory_id,
                    ServiceFields {
                        paused: self
                            .service
                            .get(factory_id, ctx)?
                            .is_some_and(ServiceFields::paused),
                        resumed_at: Some(now),
                        ..Default::default()
                    },
                )
            }
            _ => return Err(invalid()),
        };
        let insert = self.service.get(id, ctx)?.is_none();
        self.service.prepare_row(id, fields, insert, ctx)
    }

    pub(super) fn apply_industry_stage(&mut self, progress: Option<(IndustryStage, u64)>) {
        if let Some(progress) = progress {
            self.service.progress = Some(progress);
        }
    }

    pub(super) fn industry_stage_update(&self) -> Option<(IndustryStage, u64)> {
        self.service.progress
    }

    pub(super) fn industry_stage(&self) -> IndustryStage {
        self.industry_stage_update()
            .map_or(self.base.state.industry_progress.stage, |(stage, _)| stage)
    }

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

    pub(super) fn prepare_industry_progress<C: FnMut() -> bool>(
        &self,
        changed_factory: Option<(&str, bool)>,
        governed: bool,
        now: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(IndustryStage, u64)>> {
        self.prepare_progress_after_transits(changed_factory, governed, now, 0, ctx)
    }
    pub(super) fn prepare_progress_after_transits<C: FnMut() -> bool>(
        &self,
        changed_factory: Option<(&str, bool)>,
        governed: bool,
        now: u64,
        extra: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(IndustryStage, u64)>> {
        let state = &self.base.state;
        let mut stable = false;
        let mut completed = 0u64;
        for (key, row) in &state.factories {
            ctx.charge_work(
                1,
                changed_factory.map_or(0, |(id, _)| id.len()) as u64
                    + size_of::<FactoryState>() as u64,
            )?;
            let changes = self.service.get(key, ctx)?;
            let selected = changed_factory.is_some_and(|(id, _)| key == id);
            if (selected && changed_factory.is_some_and(|(_, remove)| remove))
                || changes.is_some_and(ServiceFields::retired)
            {
                continue;
            }
            let row = self.recipes.terminal_factory(key, ctx)?.unwrap_or(row);
            completed = completed
                .checked_add(row.production.completed_jobs)
                .ok_or_else(invalid)?;
            if !stable && !selected && !changes.is_some_and(ServiceFields::clears_history) {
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
        let current = self.industry_stage();
        let next = industry_stage_for_progress(
            stable,
            completed,
            progress.completed_material_transits.saturating_add(extra),
            governed,
        );
        Ok((next != current).then_some((next, now)))
    }
}

struct ServiceView<'a, 'base, 'io, 'ctx, C> {
    actors: &'a AgentRows<'base>,
    factories: &'a FactoryRows<'base>,
    organization: &'a super::organization::OrganizationRows<'base>,
    materials: &'a MaterialRows<'base>,
    governed: bool,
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
    fn has_unbuilt_pioneer_lease(&mut self, actor: &str) -> Result<bool> {
        self.organization
            .actor_has_unbuilt_pioneer_lease(actor, self.factories, self.ctx)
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
        self.factories
            .recipes
            .pending_count(&self.factories.base.state, id, self.ctx)
    }

    fn reserved(&mut self, id: &str) -> Result<bool> {
        Ok(self.organization.reserved_slots(id, self.ctx)? > 0)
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
            read.factories.prepare_industry_progress(
                Some((id, true)),
                read.governed,
                now,
                read.ctx,
            )?,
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
                read.factories.prepare_industry_progress(
                    Some((id, false)),
                    read.governed,
                    now,
                    read.ctx,
                )?,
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
    #[cfg(test)]
    pub(super) fn contribute_factory_service(
        &mut self,
        front: &FrontData,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(
                    "tick Factory service original pool",
                ));
            }
            Ok(())
        })?;
        let Some((event, writes)) =
            self.prepare_factory_service(&front.original, maximum, admit)?
        else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            self.install_factory_service(writes);
        }
        Ok(Some(event))
    }

    fn prepare_factory_service(
        &self,
        envelope: &ActionEnvelope,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<(OwnedTickDomainEvent, Option<PreparedService>)>> {
        let now = self.clock.time();
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, size_of::<crate::ActionEnvelope>() as u64)?;
            let Some(request) = Request::from_action(envelope.id, &envelope.action) else {
                return Ok(None);
            };
            let policy = self.latest_gameplay_policy(ctx)?;
            let governed = policy.electricity_tax_bps > 0 || policy.data_tax_bps > 0;
            let event = service_paid(request, maximum, ctx, |ctx| {
                decide(
                    request,
                    &mut ServiceView {
                        actors: &self.agents,
                        factories: &self.factories,
                        organization: &self.organization,
                        materials: &self.materials,
                        governed,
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
                    organization: &self.organization,
                    materials: &self.materials,
                    governed,
                    ctx,
                },
            )?;
            Ok(admit(&event, ctx)?.then_some((event, writes)))
        })
    }

    fn install_factory_service(&mut self, writes: PreparedService) {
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
        self.factories.apply_industry_stage(writes.progress);
    }

    // dark: #8600
    pub(super) fn publish_factory_service<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<PublishedFactoryService<'front>>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let Some((event, writes)) =
            self.prepare_factory_service(selected, maximum, |_, _| Ok(true))?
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
            .expect("admitted Factory service Stage")
            .private_event_count();
        let Some(writes) = writes else {
            let DomainEvent::ActionRejected { action_id, reason } = event.value() else {
                return self.contribute(|_| Err(invalid()));
            };
            if *action_id != front.original.id {
                return self.contribute(|_| Err(invalid()));
            }
            let refusal = FactoryServiceRejection { front, reason };
            let outcome = self.prepare_factory_rejected(front, &refusal, maximum)?;
            drop(event);
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            return Ok(Some(PublishedFactoryService {
                result: PublishedActionResult { id, index },
                origin: settled.into_origin(),
            }));
        };
        let control = self.control;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted Factory service Stage");
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.wrap_tick_domain_event(meta, event, maximum)
                    .map_err(PagedActionError::from)
            })
        })?;
        let agents = &mut self.agents;
        let id = stage.append_indexed_factory_service_using(
            control,
            front.original.id,
            event,
            |body| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            },
        )?;
        self.install_factory_service(writes);
        Ok(Some(PublishedFactoryService {
            result: PublishedActionResult { id, index },
            origin: settled.into_origin(),
        }))
    }
}

#[cfg(test)]
#[path = "paged_tick_factory_service_tests.rs"]
pub(super) mod tests;
