//! Actual registrations and sparse position/activity results on one candidate.
//! Unchanged cells stay borrowed; registration uses the admitted original ctor.
use super::super::read_view::{LatestMapFee, latest};
use super::super::{
    Admitted, ControlPageContext, MapAllocations, PagedActionError, PreparedMap, Update, Updates,
};
use super::build_factory::MapGrowth;
use crate::agent_cell::AgentCell;
use crate::world::World;
use crate::world::movement_plan::{MovementPlan, plan_movement};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_agent_api::world_resource::ResourceStock;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::{OwnedRegisteredAgent, OwnedTickBodyState};
use oasis7_world_state::state::core_policy_transition::PreparedBodyScalarFields;
use oasis7_world_state::state::core_policy_transition::{PreparedAgentMove, prepare_agent_move};
use std::collections::BTreeMap;

#[path = "paged_tick_body_rows.rs"]
mod body_rows;
#[path = "paged_tick_body_state_rows.rs"]
mod body_state_rows;
#[path = "paged_tick_mailbox.rs"]
mod mailbox;
#[path = "paged_tick_registration_map.rs"]
mod registration_map;
use mailbox::{MailboxDelta, MailboxRead, PreparedMailboxAppend};

pub(super) struct AgentRows<'a> {
    base: &'a World,
    registered: BTreeMap<String, Update<OwnedRegisteredAgent>>,
    values: BTreeMap<String, Update<PreparedAgentMove>>,
    mailboxes: BTreeMap<String, Update<MailboxDelta>>,
    bodies: BTreeMap<String, Update<PreparedBodyScalarFields>>,
    body_states: BTreeMap<String, Update<OwnedTickBodyState>>,
    construction: BTreeMap<String, Update<BuildActorFields>>,
    construction_nodes: Option<MemoryReservation>,
    // The actual nodes and keys above must die before their reservations.
    registered_structure: LatestMapFee,
    structure: LatestMapFee,
    mailbox_structure: Option<MemoryReservation>,
    body_structure: LatestMapFee,
    body_state_structure: LatestMapFee,
}

#[cfg(test)]
#[path = "paged_tick_agents_tests.rs"]
mod tests;

pub(super) struct AgentRead<'a> {
    cell: &'a AgentCell,
    movement: Option<&'a PreparedAgentMove>,
    mailbox: MailboxRead<'a>,
    body: Option<&'a PreparedBodyScalarFields>,
    body_state: Option<&'a OwnedTickBodyState>,
    construction: Option<BuildActorFields>,
}

impl<'a> AgentRead<'a> {
    pub(super) fn mailbox(&self) -> &MailboxRead<'_> {
        &self.mailbox
    }
    pub(super) fn position(&self) -> GeoPos {
        self.movement.map_or(self.cell.state.pos, |m| m.pos)
    }

    pub(super) fn last_active(&self) -> u64 {
        if let Some(activity) = self.construction.and_then(|fields| fields.last_active) {
            return activity;
        }
        self.body.map_or_else(
            || {
                self.movement
                    .map_or(self.cell.last_active, |m| m.last_active)
            },
            |body| body.last_active(),
        )
    }

    pub(super) fn body_view(&self) -> &'a oasis7_agent_api::world_action::BodyKernelView {
        self.body
            .and_then(PreparedBodyScalarFields::body_view)
            .unwrap_or(&self.cell.state.body_view)
    }

    pub(super) fn body_state(&self) -> &'a oasis7_world_state::agent_state::AgentBodyState {
        self.body_state
            .map_or(&self.cell.state.body_state, OwnedTickBodyState::value)
    }
}

pub(super) fn pay_lookup<C: FnMut() -> bool>(
    count: usize,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    let comparisons = height
        .checked_mul(12)
        .ok_or(PagedActionError::Invalid("tick agent lookup work"))?;
    let bytes = comparisons
        .checked_mul(key.len())
        .and_then(|n| n.checked_mul(2))
        .ok_or(PagedActionError::Invalid("tick agent lookup bytes"))?;
    ctx.charge_work(comparisons as u64, bytes as u64)?;
    Ok(())
}

impl<'a> AgentRows<'a> {
    pub(super) fn new(base: &'a World) -> Self {
        Self {
            base,
            registered: BTreeMap::new(),
            values: BTreeMap::new(),
            mailboxes: BTreeMap::new(),
            bodies: BTreeMap::new(),
            body_states: BTreeMap::new(),
            construction: BTreeMap::new(),
            construction_nodes: None,
            registered_structure: LatestMapFee::default(),
            structure: LatestMapFee::default(),
            mailbox_structure: None,
            body_structure: LatestMapFee::default(),
            body_state_structure: LatestMapFee::default(),
        }
    }

    fn cell<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&AgentCell>, PagedActionError> {
        pay_lookup(self.registered.len(), id, ctx)?;
        if let Some(registered) = self.registered.get(id) {
            return Ok(Some(registered.value.cell()));
        }
        pay_lookup(self.base.state.agents.len(), id, ctx)?;
        Ok(self.base.state.agents.get(id))
    }

    /// Lend only accepted Actor registrations from this Tick. The raw file
    /// stays in the actual Actor slot throughout the consumer's short read.
    pub(super) fn visit_organization_actors<'loan, C: FnMut() -> bool>(
        &'loan self,
        ctx: &mut ControlPageContext<'_, C>,
        mut visit: impl FnMut(&'loan str, &'loan AgentCell) -> Result<(), PagedActionError>,
    ) -> Result<(), PagedActionError> {
        self.visit_registered_actors(ctx, |key, row, _| visit(key, row))
    }

    pub(super) fn visit_registered_actors<'loan, C: FnMut() -> bool>(
        &'loan self,
        ctx: &mut ControlPageContext<'_, C>,
        mut visit: impl FnMut(
            &'loan str,
            &'loan AgentCell,
            &mut ControlPageContext<'_, C>,
        ) -> Result<(), PagedActionError>,
    ) -> Result<(), PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        for (key, row) in &self.registered {
            ctx.charge_work(1, key.len() as u64)?;
            if !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("tick organization Actor source"));
            }
            visit(key, row.value.cell(), ctx)?;
        }
        Ok(())
    }

    pub(super) fn read<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<AgentRead<'_>>, PagedActionError> {
        let Some(cell) = self.cell(id, ctx)? else {
            return Ok(None);
        };
        pay_lookup(self.values.len(), id, ctx)?;
        pay_lookup(self.mailboxes.len(), id, ctx)?;
        pay_lookup(self.bodies.len(), id, ctx)?;
        let body = self.bodies.get(id);
        if let Some(body) = body
            && (!body.fee.uses_budget(ctx.memory_budget())
                || !body._key_fee.uses_budget(ctx.memory_budget()))
        {
            return Err(PagedActionError::Invalid("tick body source pool"));
        }
        pay_lookup(self.body_states.len(), id, ctx)?;
        let body_state = self.body_states.get(id);
        if let Some(update) = body_state
            && (!update.fee.uses_budget(ctx.memory_budget())
                || !update._key_fee.uses_budget(ctx.memory_budget())
                || !update.value.uses_budget(ctx.memory_budget()))
        {
            return Err(PagedActionError::Invalid("tick body state source pool"));
        }
        Ok(Some(AgentRead {
            cell,
            movement: self.values.get(id).map(|update| &update.value),
            mailbox: MailboxRead::new(&cell.mailbox, self.mailboxes.get(id).map(|v| &v.value)),
            body: body.map(|v| &v.value),
            body_state: body_state.map(|v| &v.value),
            construction: self.build_fields(id, ctx)?,
        }))
    }

    /// Borrow the actual current cell's stock without cloning its other
    /// fields. The module target overlays accepted resource patches after
    /// this existence/registration view; registration invalidates older ones.
    pub(super) fn resources<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&ResourceStock>, PagedActionError> {
        ctx.contribute(|ctx| Ok(self.cell(id, ctx)?.map(|cell| &cell.state.resources)))
    }

    /// Apply registration DATA after the original event producer has validated
    /// its contract. This does not select or authorize a RegisterAgent action.
    pub(super) fn contribute_registration<C: FnMut() -> bool>(
        &mut self,
        id: &str,
        pos: GeoPos,
        now: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            let cell = ctx.construct_registered_agent(id, pos, now, maximum)?;
            // The opaque cell already holds all children and its root fee.
            // The latest map separately admits its nodes and physical key.
            let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            let update = Update::new(id, Admitted::new(cell, marker), ctx)?;
            pay_lookup(self.registered.len(), id, ctx)?;
            if let Some(old) = self.registered.get(id) {
                ctx.visit_tick_agent_cell_drop_source(old.value.cell(), 0)?;
            }
            pay_lookup(self.mailboxes.len(), id, ctx)?;
            if let Some(old) = self.mailboxes.get(id) {
                old.value.pay_drop(ctx)?;
            }
            pay_lookup(self.body_states.len(), id, ctx)?;
            if let Some(old) = self.body_states.get(id) {
                if !old.fee.uses_budget(ctx.memory_budget())
                    || !old._key_fee.uses_budget(ctx.memory_budget())
                    || !old.value.uses_budget(ctx.memory_budget())
                {
                    return Err(PagedActionError::Invalid("tick previous body state pool"));
                }
                ctx.visit_tick_body_state_drop_source(old.value.value(), 0)?;
            }
            pay_lookup(self.construction.len(), id, ctx)?;
            latest(
                &mut self.registered,
                &mut self.registered_structure,
                update,
                ctx,
            )?;
            // Re-registration replaces the original whole cell, so an older
            // movement result must not override its new position/activity.
            pay_lookup(self.values.len(), id, ctx)?;
            drop(self.values.remove_entry(id));
            pay_lookup(self.mailboxes.len(), id, ctx)?;
            drop(self.mailboxes.remove_entry(id));
            // Registration replaces the whole original cell generation.
            pay_lookup(self.bodies.len(), id, ctx)?;
            drop(self.bodies.remove_entry(id));
            pay_lookup(self.body_states.len(), id, ctx)?;
            drop(self.body_states.remove_entry(id));
            drop(self.construction.remove_entry(id));
            Ok(())
        })
    }

    /// Admit a single original recipient's mailbox append without changing
    /// its live buffer. The caller retains the event's original routing order.
    pub(super) fn prepare_mailbox_data<C: FnMut() -> bool>(
        &self,
        id: &str,
        event: &crate::DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<PreparedAgentMailbox>, PagedActionError> {
        ctx.contribute(|ctx| {
            if self.cell(id, ctx)?.is_none() {
                return Ok(None);
            }
            pay_lookup(self.mailboxes.len(), id, ctx)?;
            let old = self.mailboxes.get(id);
            if old.is_some_and(|old| {
                !old.fee.uses_budget(ctx.memory_budget())
                    || !old._key_fee.uses_budget(ctx.memory_budget())
            }) {
                return Err(PagedActionError::Invalid(
                    "tick existing mailbox owner pool",
                ));
            }
            let fresh = old
                .is_none()
                .then(|| MailboxDelta::new(maximum, ctx))
                .transpose()?;
            let target = old
                .map(|old| &old.value)
                .or(fresh.as_ref())
                .expect("existing or fresh mailbox");
            let append = target.prepare_append(event, maximum, ctx)?;
            let count = self
                .mailboxes
                .len()
                .checked_add(usize::from(old.is_none()))
                .ok_or(PagedActionError::Invalid("tick mailbox map count"))?;
            pay_lookup(count, id, ctx)?;
            let growth = MapGrowth::prepare::<String, Update<MailboxDelta>, _>(
                count,
                self.mailbox_structure.as_ref(),
                ctx,
            )?;
            let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            let update = Update::new(id, Admitted::new(append, marker), ctx)?;
            Ok(Some(PreparedAgentMailbox {
                update,
                fresh,
                growth,
            }))
        })
    }

    pub(super) fn append_mailbox_data<C: FnMut() -> bool>(
        &mut self,
        id: &str,
        event: &crate::DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool, PagedActionError> {
        let Some(prepared) = self.prepare_mailbox_data(id, event, maximum, ctx)? else {
            return Ok(false);
        };
        prepared.apply(self);
        Ok(true)
    }

    /// Route every original recipient, in original order, using the shared
    /// WorldState kernel. Absent cells remain original no-op recipients.
    pub(super) fn route_mailbox_data<C: FnMut() -> bool>(
        &mut self,
        event: &crate::DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            // The two original routing callbacks share only short, stack-local
            // context loans; neither calls back while holding the other's loan.
            let context = std::cell::RefCell::new(ctx);
            oasis7_world_state::state::try_visit_domain_event_mailbox_recipients(
                event,
                |id| {
                    let mut ctx = context.borrow_mut();
                    ctx.charge_work(1, 0)?;
                    self.append_mailbox_data(id, event, maximum, &mut ctx)?;
                    Ok::<_, PagedActionError>(())
                },
                |left, right| {
                    let bytes =
                        left.len()
                            .checked_add(right.len())
                            .ok_or(PagedActionError::Invalid(
                                "tick mailbox recipient comparison work",
                            ))?;
                    let bytes = u64::try_from(bytes).map_err(|_| {
                        PagedActionError::Invalid("tick mailbox recipient comparison work")
                    })?;
                    context.borrow_mut().charge_work(1, bytes)?;
                    Ok::<_, PagedActionError>(())
                },
            )?;
            Ok(())
        })
    }

    /// Existing registration-only DATA consumer. Its original singleton source
    /// is retained; general publication must use explicit recipient routing.
    pub(super) fn try_registered_mailbox_append<C: FnMut() -> bool>(
        &mut self,
        event: &crate::DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool, PagedActionError> {
        ctx.contribute(|ctx| {
            let Some(id) = event.agent_id() else {
                return Ok(false);
            };
            pay_lookup(self.registered.len(), id, ctx)?;
            if !self.registered.contains_key(id) {
                return Ok(false);
            }
            self.append_mailbox_data(id, event, maximum, ctx)
        })
    }

    pub(super) fn plan_movement<C: FnMut() -> bool>(
        &self,
        id: &str,
        to: GeoPos,
        forbidden_locations: &[String],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<MovementPlan, PagedActionError> {
        let current = self.read(id, ctx)?.map(|agent| agent.position());
        if current.is_none() {
            ctx.charge_work(1, 0)?;
            return Ok(plan_movement(current, to, forbidden_locations));
        }
        // The shared planner uses a fixed 62-byte decimal label. Each string
        // comparison inspects at most twice that many bytes. Admit its real
        // scan before calling it; no owned location String is constructed.
        let bytes = forbidden_locations
            .len()
            .checked_mul(124)
            .and_then(|n| n.checked_add(62))
            .ok_or(PagedActionError::Invalid("tick movement policy work"))?;
        let steps = forbidden_locations
            .len()
            .checked_add(4)
            .ok_or(PagedActionError::Invalid("tick movement policy work"))?;
        ctx.charge_work(steps as u64, bytes as u64)?;
        Ok(plan_movement(current, to, forbidden_locations))
    }

    /// Apply an already-produced original domain result. This method neither
    /// selects a FIFO item nor validates a Move action or its Rule decision.
    pub(super) fn contribute_move<C: FnMut() -> bool>(
        &mut self,
        id: &str,
        to: GeoPos,
        now: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let Some(movement) = prepare_agent_move(self.cell(id, ctx)?, to, now) else {
                return Ok(());
            };
            // The Copy result has no dynamic children. Its inline storage is
            // accounted by the exact latest-map nodes, not a second AgentCell.
            let value_fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            let update = Update::new(id, Admitted::new(movement, value_fee), ctx)?;
            latest(&mut self.values, &mut self.structure, update, ctx)?;
            // The same actual later Move advances activity while preserving
            // the earlier body view. Keep the aggregate body's install time
            // current as well as the movement field result.
            pay_lookup(self.bodies.len(), id, ctx)?;
            ctx.charge_work(1, std::mem::size_of::<u64>() as u64)?;
            if let Some(body) = self.bodies.get_mut(id) {
                body.value.set_last_active(now);
            }
            Ok(())
        })
    }
}

pub(super) struct BorrowedTickAgents<'a> {
    pub(super) rows: Vec<oasis7_world_state::state::TickAgentFields<'a>>,
    _fee: oasis7_proto::memory_budget::MemoryReservation,
}
impl AgentRows<'_> {
    pub(super) fn projection_base(&self) -> &World {
        self.base
    }
    pub(super) fn projection<'view, C: FnMut() -> bool>(
        &'view self,
        resources: &'view BTreeMap<String, oasis7_world_state::state::CommandAgentResourceUpdate>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<BorrowedTickAgents<'view>, PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let count = self
                .base
                .state
                .agents
                .len()
                .checked_add(self.registered.len())
                .ok_or(PagedActionError::Invalid("tick agent projection count"))?;
            let bytes = count
                .checked_mul(std::mem::size_of::<
                    oasis7_world_state::state::TickAgentFields<'_>,
                >())
                .ok_or(PagedActionError::Invalid("tick agent projection size"))?;
            ctx.charge_work(count as u64 + 2, bytes as u64)?;
            let total = bytes
                .checked_add(std::mem::size_of::<BorrowedTickAgents<'_>>())
                .ok_or(PagedActionError::Invalid("tick agent projection holder"))?;
            ctx.charge_work(1, std::mem::size_of::<BorrowedTickAgents<'_>>() as u64)?;
            let fee = ctx.memory_budget().reserve(total, MemoryClass::Ordinary)?;
            let mut rows = Vec::with_capacity(count);
            if rows.capacity() != count {
                return Err(PagedActionError::Invalid("tick agent projection capacity"));
            }
            let mut base = self.base.state.agents.keys().peekable();
            let mut registered = self.registered.keys().peekable();
            loop {
                ctx.charge_work(4, 0)?;
                let id = match (base.peek().copied(), registered.peek().copied()) {
                    (None, None) => break,
                    (Some(id), None) => {
                        base.next();
                        id
                    }
                    (None, Some(id)) => {
                        registered.next();
                        id
                    }
                    (Some(left), Some(right)) => {
                        let bytes = left.len().checked_add(right.len()).ok_or(
                            PagedActionError::Invalid("tick agent projection comparison"),
                        )?;
                        ctx.charge_work(1, bytes as u64)?;
                        match left.cmp(right) {
                            std::cmp::Ordering::Less => {
                                base.next();
                                left
                            }
                            std::cmp::Ordering::Equal => {
                                base.next();
                                registered.next();
                                left
                            }
                            std::cmp::Ordering::Greater => {
                                registered.next();
                                right
                            }
                        }
                    }
                };
                pay_lookup(self.registered.len(), id, ctx)?;
                if let Some(update) = self.registered.get(id)
                    && (!update.fee.uses_budget(ctx.memory_budget())
                        || !update._key_fee.uses_budget(ctx.memory_budget()))
                {
                    return Err(PagedActionError::Invalid(
                        "tick projection registration pool",
                    ));
                }
                pay_lookup(self.values.len(), id, ctx)?;
                if let Some(update) = self.values.get(id)
                    && (!update.fee.uses_budget(ctx.memory_budget())
                        || !update._key_fee.uses_budget(ctx.memory_budget()))
                {
                    return Err(PagedActionError::Invalid("tick projection movement pool"));
                }
                let read = self.read(id, ctx)?.ok_or(PagedActionError::Invalid(
                    "tick agent projection missing cell",
                ))?;
                pay_lookup(resources.len(), id, ctx)?;
                let stock = resources.get(id);
                let mut resource_edits = oasis7_world_state::state::TickAgentResourceEdits::default();
                if let (None, Some(fields)) = (stock, read.construction) {
                    ctx.charge_work(64, 4 * std::mem::size_of::<(ResourceKind, i64)>() as u64)?;
                    resource_edits.electricity = fields.electricity;
                    resource_edits.data = fields.data;
                }
                let (mailbox, appended) = read.mailbox.projection_parts(ctx)?;
                ctx.charge_work(
                    1,
                    std::mem::size_of::<oasis7_world_state::state::TickAgentFields<'_>>() as u64,
                )?;
                rows.push(oasis7_world_state::state::TickAgentFields {
                    id,
                    cell: read.cell,
                    pos: read.position(),
                    last_active: stock.map_or(read.last_active(), |stock| stock.last_active),
                    resources: stock.map_or(&read.cell.state.resources, |stock| &stock.resources),
                    resource_edits,
                    body_view: read.body_view(),
                    body_state: read.body_state(),
                    mailbox,
                    appended,
                });
            }
            Ok(BorrowedTickAgents { rows, _fee: fee })
        })
    }
}

pub(super) struct PreparedAgentMailbox {
    update: Update<PreparedMailboxAppend>,
    fresh: Option<MailboxDelta>,
    growth: MapGrowth,
}

impl PreparedAgentMailbox {
    pub(super) fn apply(self, rows: &mut AgentRows<'_>) {
        self.growth.apply(&mut rows.mailbox_structure);
        let Update {
            key,
            value: prepared,
            fee,
            _key_fee,
        } = self.update;
        if let Some(mut value) = self.fresh {
            prepared.apply(&mut value);
            rows.mailboxes.insert(
                key,
                Update {
                    key: String::new(),
                    value,
                    fee,
                    _key_fee,
                },
            );
        } else {
            let target = rows
                .mailboxes
                .get_mut(&key)
                .expect("previously read mailbox");
            prepared.apply(&mut target.value);
        }
    }
}

#[derive(Clone, Copy)]
struct BuildActorFields {
    electricity: Option<i64>,
    data: Option<i64>,
    last_active: Option<u64>,
}

pub(super) struct PreparedBuildActor {
    update: Update<BuildActorFields>,
    growth: MapGrowth,
}

impl PreparedBuildActor {
    pub(super) fn apply(self, rows: &mut AgentRows<'_>) {
        let Self { mut update, growth } = self;
        growth.apply(&mut rows.construction_nodes);
        drop(rows.construction.remove_entry(&update.key));
        let key = std::mem::take(&mut update.key);
        rows.construction.insert(key, update);
    }
}

impl AgentRows<'_> {
    fn build_fields<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<BuildActorFields>, PagedActionError> {
        pay_lookup(self.construction.len(), id, ctx)?;
        let row = self.construction.get(id);
        if row.is_some_and(|row| {
            !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
        }) {
            return Err(PagedActionError::Invalid("tick build Actor source pool"));
        }
        Ok(row.map(|row| row.value))
    }

    pub(super) fn build_actor_exists<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool, PagedActionError> {
        Ok(self.cell(id, ctx)?.is_some())
    }

    pub(super) fn build_actor_electricity<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<i64, PagedActionError> {
        Ok(self.latest_actor_stock(id, ResourceKind::Electricity, ctx)?.unwrap_or_default())
    }

    pub(super) fn latest_actor_stock<C: FnMut() -> bool>(
        &self,
        id: &str,
        kind: ResourceKind,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<i64>, PagedActionError> {
        let Some(stock) = self.resources(id, ctx)? else {
            return Ok(None);
        };
        if let Some(value) = self.build_fields(id, ctx)?.and_then(|fields| match kind {
            ResourceKind::Electricity => fields.electricity,
            ResourceKind::Data => fields.data,
        }) {
            return Ok(Some(value));
        }
        ctx.charge_work(4, 2 * std::mem::size_of::<(ResourceKind, i64)>() as u64)?;
        Ok(Some(stock.get(kind)))
    }

    pub(super) fn prepare_build_actor<C: FnMut() -> bool>(
        &self,
        builder: &str,
        electricity: Option<i64>,
        last_active: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedBuildActor, PagedActionError> {
        self.prepare_actor_stock(
            builder,
            electricity.map(|value| (ResourceKind::Electricity, value)),
            Some(last_active),
            ctx,
        )
    }

    pub(super) fn prepare_actor_stock<C: FnMut() -> bool>(
        &self,
        actor: &str,
        resource: Option<(ResourceKind, i64)>,
        activity: Option<u64>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedBuildActor, PagedActionError> {
        let previous = self.build_fields(actor, ctx)?;
        let mut fields = BuildActorFields {
            electricity: previous.and_then(|fields| fields.electricity),
            data: previous.and_then(|fields| fields.data),
            last_active: activity.or_else(|| previous.and_then(|fields| fields.last_active)),
        };
        match resource {
            Some((ResourceKind::Electricity, value)) => fields.electricity = Some(value),
            Some((ResourceKind::Data, value)) => fields.data = Some(value),
            None => {}
        }
        // Both final remove and insert are paid before the acceptance gate.
        pay_lookup(self.construction.len() + 1, actor, ctx)?;
        pay_lookup(self.construction.len() + 1, actor, ctx)?;
        let count = self
            .construction
            .len()
            .checked_add(usize::from(previous.is_none()))
            .ok_or(PagedActionError::Invalid("tick build Actor capacity"))?;
        let growth = MapGrowth::prepare::<String, Update<BuildActorFields>, _>(
            count,
            self.construction_nodes.as_ref(),
            ctx,
        )?;
        let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
        let update = Update::new(actor, Admitted::new(fields, marker), ctx)?;
        Ok(PreparedBuildActor { update, growth })
    }
}
