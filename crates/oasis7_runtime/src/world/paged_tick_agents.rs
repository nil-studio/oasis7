//! Actual registrations and sparse position/activity results on one candidate.
//! Unchanged cells stay borrowed; registration uses the admitted original ctor.
use super::super::read_view::{LatestMapFee, latest};
use super::super::{Admitted, ControlPageContext, PagedActionError, Update};
use crate::agent_cell::AgentCell;
use crate::world::World;
use crate::world::movement_plan::{MovementPlan, plan_movement};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_agent_api::world_resource::ResourceStock;
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_world_state::control_page_cbor::OwnedRegisteredAgent;
use oasis7_world_state::state::core_policy_transition::{PreparedAgentMove, prepare_agent_move};
use std::collections::BTreeMap;

#[path = "paged_tick_actor_install.rs"]
mod install;
pub(super) use install::{AgentFieldAllocations, PreparedAgentFields};

pub(super) struct AgentRows<'a> {
    base: &'a World,
    registered: BTreeMap<String, Update<OwnedRegisteredAgent>>,
    values: BTreeMap<String, Update<PreparedAgentMove>>,
    // The actual nodes and keys above must die before their reservations.
    registered_structure: LatestMapFee,
    structure: LatestMapFee,
}

#[cfg(test)]
#[path = "paged_tick_agents_tests.rs"]
mod tests;

pub(super) struct AgentRead<'a> {
    cell: &'a AgentCell,
    movement: Option<&'a PreparedAgentMove>,
}

impl AgentRead<'_> {
    pub(super) fn position(&self) -> GeoPos {
        self.movement.map_or(self.cell.state.pos, |m| m.pos)
    }

    pub(super) fn last_active(&self) -> u64 {
        self.movement
            .map_or(self.cell.last_active, |m| m.last_active)
    }
}

fn pay_lookup<C: FnMut() -> bool>(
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
            registered_structure: LatestMapFee::default(),
            structure: LatestMapFee::default(),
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

    pub(super) fn read<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<AgentRead<'_>>, PagedActionError> {
        let Some(cell) = self.cell(id, ctx)? else {
            return Ok(None);
        };
        pay_lookup(self.values.len(), id, ctx)?;
        Ok(Some(AgentRead {
            cell,
            movement: self.values.get(id).map(|update| &update.value),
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
            Ok(())
        })
    }

    /// DATA routing for an actual new-cell candidate. False only means that
    /// the event is not handled by this registration map; unchanged-base
    /// mailbox routing must be handled separately by the complete tick.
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
            let Some(cell) = self.registered.get_mut(id) else {
                return Ok(false);
            };
            let event = ctx.clone_tick_domain_event_graph(event, maximum)?;
            cell.value.append_mailbox(ctx, event, maximum)?;
            Ok(true)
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
            latest(&mut self.values, &mut self.structure, update, ctx)
        })
    }
}
