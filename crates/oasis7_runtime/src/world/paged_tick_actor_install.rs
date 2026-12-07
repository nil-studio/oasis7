//! Private prepared installation for actual ordinary-tick Agent field deltas.
//!
//! Registration is the only path that rebuilds the native Agent map's key
//! skeleton. The skeleton remains private and unreadable until its Ready install
//! moves every old cell or paid registration cell into the prepared slots.
use super::mailbox::{MailboxAllocations, PreparedMailboxes};
use super::{AgentRows, LatestMapFee};
use crate::{agent_cell::AgentCell, world::World};
use oasis7_agent_api::{
    world_action::{BodyKernelView, GeoPos},
    world_entity::RobotBodySpec,
    world_resource::ResourceStock,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::state::core_policy_transition::{
    PreparedBodyScalarFields, apply_body_scalar_fields,
};
use oasis7_world_state::{
    agent_state::{AgentBodyState, AgentState},
    control_page_cbor::ControlPageContext,
    state::core_policy_transition::PreparedAgentMove,
};
use std::{collections::BTreeMap, mem::size_of};

use super::super::super::{
    Admitted, MapAllocations, PagedActionError, PreparedMap, Update, Updates,
};

#[path = "paged_tick_body_state_install.rs"]
mod body_states;
use body_states::{BodyStateAllocations, PreparedBodyStates};

/// Persistent charge ledger for the native canonical `WorldState.agents` map.
/// The Paged owner must drop its World before this ledger.
#[derive(Default)]
pub(in crate::world) struct AgentFieldAllocations {
    map: MapAllocations,
    mailbox: MailboxAllocations,
    body_states: BodyStateAllocations,
}

/// Complete private actor-field work product for one future final Ready.
/// Neither the skeleton nor its placeholder cells may be read or serialized.
pub(in crate::world) struct PreparedAgentFields {
    registrations: Option<PreparedMap<AgentCell>>,
    mailboxes: Option<PreparedMailboxes>,
    body_states: Option<PreparedBodyStates>,
    moves: BTreeMap<String, Update<PreparedAgentMove>>,
    bodies: BTreeMap<String, Update<PreparedBodyScalarFields>>,
    // Update values, keys and their BTree nodes must die before this fee.
    movement_structure: LatestMapFee,
    body_structure: LatestMapFee,
    _holder: MemoryReservation,
}

/// Heapless placeholder used only inside the private prepared map skeleton and
/// paid update carriers. Its empty values are replaced before any map escapes.
/// Every field is spelled out so a schema addition fails compilation here.
fn unread_agent_slot() -> AgentCell {
    AgentCell {
        state: AgentState {
            agent_id: String::new(),
            pos: GeoPos {
                x_cm: 0,
                y_cm: 0,
                z_cm: 0,
            },
            body: RobotBodySpec {
                kind: String::new(),
                height_cm: 0,
            },
            resources: ResourceStock {
                amounts: BTreeMap::new(),
            },
            body_view: BodyKernelView {
                mass_kg: 0,
                radius_cm: 0,
                thrust_limit: 0,
                cross_section_cm2: 0,
            },
            body_state: AgentBodyState {
                frame_kind: String::new(),
                slot_capacity: 0,
                slots: Vec::new(),
                expansion_level: 0,
                cargo_entries: Vec::new(),
            },
        },
        mailbox: std::collections::VecDeque::new(),
        last_active: 0,
        activity: None,
        intent: None,
    }
}

impl PreparedAgentFields {
    /// Freeze the latest registrations and Copy moves before the final P/Ready.
    /// No registration means no canonical Agent map reconstruction.
    pub(in crate::world) fn prepare<C: FnMut() -> bool>(
        rows: AgentRows<'_>,
        previous: &AgentFieldAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.contribute(|ctx| Self::prepare_inner(rows, previous, ctx))
    }

    fn prepare_inner<C: FnMut() -> bool>(
        mut rows: AgentRows<'_>,
        previous: &AgentFieldAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        let maximum_agent_count = rows
            .base
            .state
            .agents
            .len()
            .checked_add(rows.registered.len())
            .ok_or(PagedActionError::Invalid("tick actor install count"))?;
        ctx.charge_work((rows.values.len() as u64 + 1).saturating_mul(2), 0)?;
        for id in rows.values.keys() {
            super::pay_lookup(maximum_agent_count, id, ctx)?;
        }
        // Pay both this validation scan and the future install iterator,
        // including their terminal next. Final installation has no context.
        ctx.charge_work((rows.bodies.len() as u64 + 1).saturating_mul(2), 0)?;
        for (id, update) in &rows.bodies {
            if !update.fee.uses_budget(ctx.memory_budget())
                || !update._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("tick body install pool"));
            }
            if rows.read(id, ctx)?.is_none() {
                return Err(PagedActionError::Invalid("tick body install target"));
            }
            // The actual future canonical map lookup, not the borrowed latest
            // source lookup performed by read above.
            super::pay_lookup(maximum_agent_count, id, ctx)?;
            ctx.charge_work(6, size_of::<PreparedBodyScalarFields>() as u64)?;
        }
        let holder = ctx
            .memory_budget()
            .reserve(size_of::<Self>(), MemoryClass::Ordinary)?;

        // Validate the actual logical first event while the registered source
        // map and its sparse DATA rows are both still readable.
        ctx.charge_work(rows.registered.len() as u64 + 1, 0)?;
        for id in rows.registered.keys() {
            super::pay_lookup(rows.base.state.agents.len(), id, ctx)?;
            if let Some(old) = rows.base.state.agents.get(id) {
                ctx.visit_tick_agent_cell_drop_source(old, 0)?;
            }
            let read = rows.read(id, ctx)?.expect("registered source");
            let valid = if let Some(crate::DomainEvent::AgentRegistered { agent_id, .. }) =
                read.mailbox().get(0, ctx)?
            {
                let bytes =
                    agent_id
                        .len()
                        .checked_add(id.len())
                        .ok_or(PagedActionError::Invalid(
                            "tick registration mailbox comparison work",
                        ))?;
                ctx.charge_work(
                    1,
                    u64::try_from(bytes).map_err(|_| {
                        PagedActionError::Invalid("tick registration mailbox comparison work")
                    })?,
                )?;
                agent_id == id
            } else {
                false
            };
            if !valid {
                return Err(PagedActionError::Invalid(
                    "tick registration mailbox missing actual registration event",
                ));
            }
        }
        let mailboxes = PreparedMailboxes::prepare(&mut rows, &previous.mailbox, ctx)?;
        let body_states = PreparedBodyStates::prepare(&mut rows, &previous.body_states, ctx)?;

        let registrations = if rows.registered.is_empty() {
            None
        } else {
            let count = rows.registered.len();
            let mut updates = Updates::<AgentCell>::new(count, ctx)?;
            ctx.charge_work(count as u64 + 1, 0)?;
            // The source latest map keeps its own node fee while entries are
            // consumed. Its values are opaque paid cells, never cloned.
            for (id, mut registered) in std::mem::take(&mut rows.registered) {
                // Rejoin the physical map key with its existing fee before
                // any fallible operation. Update drops key/value before fees
                // on both ordinary return and unwind.
                registered.key = id;
                let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
                let mut update = Update::new(
                    &registered.key,
                    Admitted::new(unread_agent_slot(), marker),
                    ctx,
                )?;
                registered
                    .value
                    .prepare_into_slot(&mut update.value, &mut update.fee)?;
                updates.push(update)?;
            }
            // All actual source entries are gone; only now return their node
            // fee. This also runs on error after the consumed map drops.
            drop(std::mem::take(&mut rows.registered_structure));
            Some(PreparedMap::prepare_many(
                &rows.base.state.agents,
                updates,
                unread_agent_slot,
                &previous.map,
                ctx,
            )?)
        };

        Ok(Self {
            registrations,
            mailboxes,
            body_states,
            moves: std::mem::take(&mut rows.values),
            bodies: std::mem::take(&mut rows.bodies),
            movement_structure: std::mem::take(&mut rows.structure),
            body_structure: std::mem::take(&mut rows.body_structure),
            _holder: holder,
        })
    }

    /// Install into the canonical World after the complete E has qualified.
    /// This path performs only map lookups, moves and Copy-field assignments.
    pub(in crate::world) fn install(self, world: &mut World, previous: &mut AgentFieldAllocations) {
        let Self {
            registrations,
            mailboxes,
            body_states,
            moves,
            bodies,
            movement_structure,
            body_structure,
            _holder,
        } = self;
        if let Some(registrations) = registrations {
            registrations.install(&mut world.state.agents, &mut previous.map);
        }
        for (id, mut update) in moves {
            update.key = id;
            let cell = world
                .state
                .agents
                .get_mut(&update.key)
                .expect("prepared Agent move target");
            cell.state.pos = update.value.pos;
            cell.last_active = update.value.last_active;
        }
        for (id, mut update) in bodies {
            update.key = id;
            let cell = world
                .state
                .agents
                .get_mut(&update.key)
                .expect("prepared Agent body target");
            apply_body_scalar_fields(
                &mut cell.state.body_view,
                &mut cell.last_active,
                update.value,
            );
        }
        if let Some(body_states) = body_states {
            body_states.install(world, &mut previous.body_states);
        }
        if let Some(mailboxes) = mailboxes {
            mailboxes.install(world, &mut previous.mailbox);
        }
        // `moves` and every key/value have been consumed before their nodes fee.
        drop(movement_structure);
        drop(body_structure);
        drop(_holder);
    }
}

#[cfg(test)]
#[path = "paged_tick_actor_install_tests.rs"]
mod tests;

#[cfg(test)]
pub(in crate::world) use tests::count_native_install_allocations;
