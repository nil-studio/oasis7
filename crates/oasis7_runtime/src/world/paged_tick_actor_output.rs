//! Bind the same ordered actor projection used by the state digest to
//! pre-funded slots. No previous cell, mailbox event or body is cloned.
use super::super::recipe_rows::RecipeRows;
use super::*;
use crate::agent_cell::AgentActivityV1;
use crate::world::paged_actions::commands::fields::CommandFieldAllocations;
use oasis7_agent_api::world_action::BodyKernelView;
use oasis7_proto::memory_budget::requested_btree_bytes;
use oasis7_world_state::{agent_state::AgentBodyState, state::CommandAgentResourceUpdate};
use std::{collections::VecDeque, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;
type Fee = Option<MemoryReservation>;
fn invalid() -> PagedActionError {
    PagedActionError::Invalid("Tick actor field ownership")
}
fn reserve(
    n: usize,
    max: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<MemoryReservation> {
    if n > max {
        return Err(invalid());
    }
    ctx.charge_work(1, n as u64)?;
    Ok(ctx.memory_budget().reserve(n, MemoryClass::Ordinary)?)
}
#[derive(Default)]
struct Funding {
    body: Fee,
    activity: Fee,
    stock: Fee,
    mailbox: Fee,
    children: Fee,
}
#[derive(Default)]
pub(in crate::world::paged_actions) struct ActorBank {
    registrations: MapAllocations,
    // Same immutable order as the parent's Agent map. Re-registration
    // replaces a generation and may not inherit its field reservations.
    slots: Vec<Funding>,
    backing: Fee,
}
struct Edit {
    previous: bool,
    registered: bool,
    stock_in_command: bool,
    position: GeoPos,
    last_active: u64,
    view: BodyKernelView,
    body: Option<AgentBodyState>,
    activity: Option<AgentActivityV1>,
    stock: Option<ResourceStock>,
    appended: usize,
    prefix: usize,
    children: usize,
    mailbox: Option<VecDeque<crate::DomainEvent>>,
    fees: Funding,
}
pub(in super::super) struct ActorOutput {
    registrations: Option<PreparedMap<AgentCell>>,
    edits: Vec<Edit>,
    slots: Vec<Funding>,
    backing: MemoryReservation,
    _temporary: MemoryReservation,
}

fn activity_size(activity: &AgentActivityV1) -> Result<usize> {
    let AgentActivityV1 {
        status: _,
        updated_at: _,
        operation_kind,
        operation_id: _,
        target_id,
        reason_code,
        reason_summary,
    } = activity;
    [operation_kind, target_id, reason_code, reason_summary]
        .into_iter()
        .flatten()
        .try_fold(0usize, |n, s| n.checked_add(s.len()).ok_or_else(invalid))
}
impl AgentRows<'_> {
    pub(in super::super) fn prepare_output(
        self,
        bank: &ActorBank,
        stocks: &mut BTreeMap<String, CommandAgentResourceUpdate>,
        recipes: Option<&RecipeRows>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<ActorOutput> {
        ctx.contribute(|ctx| {
            if bank.backing.as_ref().is_some_and(|fee| {
                !fee.uses_budget(ctx.memory_budget())
                    || bank.slots.len() != self.base.state.agents.len()
            }) {
                return Err(invalid());
            }
            let projection = self.projection(stocks, recipes, ctx)?;
            let count = projection.rows.len();
            let backing = reserve(
                count
                    .checked_mul(size_of::<Funding>())
                    .ok_or_else(invalid)?,
                maximum,
                ctx,
            )?;
            let temporary = reserve(
                count.checked_mul(size_of::<Edit>()).ok_or_else(invalid)?,
                maximum,
                ctx,
            )?;
            let mut slots = Vec::new();
            slots.try_reserve_exact(count).map_err(|_| invalid())?;
            let mut edits = Vec::new();
            edits.try_reserve_exact(count).map_err(|_| invalid())?;
            if edits.capacity() != count || slots.capacity() != count {
                return Err(invalid());
            }
            let mut old = bank.slots.iter();
            for row in &projection.rows {
                ctx.charge_work(12, 256)?;
                pay_lookup(self.base.state.agents.len(), row.id, ctx)?;
                let previous = self.base.state.agents.contains_key(row.id);
                pay_lookup(self.registered.len(), row.id, ctx)?;
                let registered = self.registered.contains_key(row.id);
                let mut children = 0;
                if previous && bank.backing.is_some() {
                    let funds = old.next().ok_or_else(invalid)?;
                    for fee in [
                        &funds.activity,
                        &funds.body,
                        &funds.stock,
                        &funds.mailbox,
                        &funds.children,
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if !fee.uses_budget(ctx.memory_budget()) {
                            return Err(invalid());
                        }
                    }
                    if !registered {
                        children = funds.children.as_ref().map_or(0, MemoryReservation::bytes);
                    }
                }
                let mut fees = Funding::default();
                let mut body = None;
                if !std::ptr::eq(row.body_state, &row.cell.state.body_state) {
                    ctx.visit_tick_body_state_drop_source(&row.cell.state.body_state, 0)?;
                    let mut fee = reserve(0, maximum, ctx)?;
                    ctx.clone_tick_body_state_graph(row.body_state, maximum)?
                        .prepare_into_slot(&mut body, &mut fee)?;
                    fees.body = Some(fee);
                }
                let activity = if let Some(activity) = row.activity
                    && !row
                        .cell
                        .activity
                        .as_ref()
                        .is_some_and(|old| std::ptr::eq(old, activity))
                {
                    fees.activity = Some(reserve(activity_size(activity)?, maximum, ctx)?);
                    Some(activity.clone())
                } else {
                    None
                };
                let stock_in_command = !std::ptr::eq(row.resources, &row.cell.state.resources);
                let changes = row.resource_edits;
                // Command fee keys are a subset of old and current actors.
                pay_lookup(
                    self.base.state.agents.len().saturating_add(count),
                    row.id,
                    ctx,
                )?;
                let stock = if (registered && stock_in_command)
                    || changes.data.is_some()
                    || changes.electricity.is_some()
                {
                    ctx.charge_work(96, 4096)?;
                    let bytes =
                        requested_btree_bytes::<ResourceKind, i64>(2).ok_or_else(invalid)?;
                    fees.stock = Some(reserve(bytes, maximum, ctx)?);
                    let mut value = ResourceStock::default();
                    for (kind, edit) in [
                        (ResourceKind::Electricity, changes.electricity),
                        (ResourceKind::Data, changes.data),
                    ] {
                        let next = match edit {
                            Some(amount) => (amount != 0).then_some(amount),
                            None => row.resources.amounts.get(&kind).copied(),
                        };
                        if let Some(n) = next {
                            value.amounts.insert(kind, n);
                        }
                    }
                    Some(value)
                } else {
                    None
                };
                edits.push(Edit {
                    previous,
                    registered,
                    stock_in_command,
                    position: row.pos,
                    last_active: row.last_active,
                    view: row.body_view.clone(),
                    activity,
                    body,
                    stock,
                    prefix: row.mailbox.len(),
                    appended: row
                        .appended
                        .0
                        .len()
                        .checked_add(row.appended.1.len())
                        .ok_or_else(invalid)?,
                    children,
                    mailbox: None,
                    fees,
                });
            }
            if old.next().is_some() {
                return Err(invalid());
            }
            drop(projection);
            // New cells are absent from the retained command payer map. Their exact
            // projected stock travels with the registration instead.
            for key in self.registered.keys() {
                pay_lookup(stocks.len(), key, ctx)?;
                stocks.remove(key);
            }
            let ready = self.prepare_registration_map(&bank.registrations, ctx)?;
            let mut deltas = ready._fields.mailboxes.into_values();
            for edit in &mut edits {
                ctx.charge_work(2, 0)?;
                if edit.appended == 0 {
                    continue;
                }
                let delta = deltas.next().ok_or_else(invalid)?;
                if delta.value.len() != edit.appended {
                    return Err(invalid());
                }
                let (events, buffer, children) =
                    delta
                        .value
                        .prepare_handoff(edit.prefix, edit.children, maximum, ctx)?;
                edit.mailbox = Some(events);
                edit.fees.mailbox = Some(buffer);
                edit.fees.children = Some(children);
            }
            if deltas.next().is_some() {
                return Err(invalid());
            }
            Ok(ActorOutput {
                registrations: ready.registrations,
                edits,
                slots,
                backing,
                _temporary: temporary,
            })
        })
    }
}
impl ActorOutput {
    // dark: #8600
    pub(in super::super) fn install(
        mut self,
        world: &mut World,
        bank: &mut ActorBank,
        commands: &mut CommandFieldAllocations,
    ) {
        if let Some(map) = self.registrations {
            map.install(&mut world.state.agents, &mut bank.registrations);
        }
        let mut prior = std::mem::take(&mut bank.slots).into_iter();
        for ((id, cell), mut edit) in world.state.agents.iter_mut().zip(self.edits) {
            let mut old = if edit.previous {
                prior.next().unwrap_or_default()
            } else {
                Funding::default()
            };
            if edit.registered {
                old = Funding::default();
            }
            cell.state.pos = edit.position;
            cell.last_active = edit.last_active;
            cell.state.body_view = edit.view;
            if let Some(body) = edit.body {
                cell.state.body_state = body;
            } else {
                edit.fees.body = old.body;
            }
            if let Some(activity) = edit.activity {
                cell.activity = Some(activity);
            } else {
                edit.fees.activity = old.activity;
            }
            let replaced = edit.registered || edit.stock.is_some();
            if let Some(stock) = edit.stock {
                cell.state.resources = stock;
            } else if !edit.stock_in_command {
                edit.fees.stock = old.stock;
            }
            if replaced {
                // Command fields install first. Release the fee only once
                // registration or the final stock has destroyed that tree.
                commands.agent_values.remove(id);
            }
            if let Some(mut mailbox) = edit.mailbox {
                while let Some(event) = cell.mailbox.pop_back() {
                    mailbox.push_front(event);
                }
                cell.mailbox = mailbox;
            } else {
                edit.fees.mailbox = old.mailbox;
                edit.fees.children = old.children;
            }
            self.slots.push(edit.fees);
        }
        drop(prior);
        bank.slots = self.slots;
        bank.backing = Some(self.backing);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::paged_actions::tests::{no_stop, quota, work};
    use oasis7_proto::memory_budget::MemoryBudget;
    const MAX: usize = 8 << 20;
    #[test]
    fn stable_actor_fields_and_owned_mailbox_survive_new_and_replaced_cells() {
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let mut bank = ActorBank::default();
        let mut commands = CommandFieldAllocations::default();
        let mut world = World::new();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, no_stop).unwrap();
        let pos = GeoPos::new(1, 2, 3);
        let to = GeoPos::new(2, 3, 4);
        let registered = crate::DomainEvent::AgentRegistered {
            agent_id: "z".into(),
            pos,
            registration_contract_version: 0,
        };
        for tick in 1..=3 {
            if tick > 1 {
                commands
                    .agent_values
                    .insert("z".into(), Some(reserve(512, MAX, &mut ctx).unwrap()));
            }
            let mut rows = AgentRows::new(&world);
            if tick != 2 {
                rows.contribute_registration("z", pos, tick, MAX, &mut ctx)
                    .unwrap();
            }
            if tick == 2 {
                rows.prepare_actor_stock("z", Some((ResourceKind::Data, 7)), Some(tick), &mut ctx)
                    .unwrap()
                    .apply(&mut rows);
                rows.manufactured("a", pos, tick, MAX, &mut ctx).unwrap();
            }
            rows.route_mailbox_data(&registered, MAX, &mut ctx).unwrap();
            rows.contribute_move("z", to, tick, &mut ctx).unwrap();
            let plan = rows
                .prepare_output(&bank, &mut BTreeMap::new(), None, MAX, &mut ctx)
                .unwrap();
            let used = memory.used();
            plan.install(&mut world, &mut bank, &mut commands);
            assert!(commands.agent_values.is_empty());
            if tick > 1 {
                assert!(memory.used() + 512 <= used);
            }
            assert!(memory.used() <= used);
            let cell = &world.state.agents["z"];
            assert_eq!(cell.state.pos, to);
            assert_eq!(cell.last_active, tick);
            assert_eq!(cell.mailbox.len(), if tick == 2 { 2 } else { 1 });
            assert!(cell.mailbox.iter().all(|event| event == &registered));
            if tick >= 2 {
                let made = &world.state.agents["a"];
                assert!(made.mailbox.is_empty());
                assert!(made.state.resources.amounts.is_empty());
            }
        }
        drop(world);
        drop(bank);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
