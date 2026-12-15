//! Native Agent key preparation before seal. The unread map is never canonical here.
use super::*;
use oasis7_agent_api::world_action::BodyKernelView;
use oasis7_agent_api::world_entity::RobotBodySpec;
use oasis7_world_state::agent_state::{AgentBodyState, AgentState};

fn unread_agent_slot() -> AgentCell {
    AgentCell {
        state: AgentState {
            agent_id: String::new(),
            pos: GeoPos::new(0, 0, 0),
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
        mailbox: Default::default(),
        last_active: 0,
        activity: None,
        intent: None,
    }
}

pub(in super::super) struct PreparedActorRows<'a> {
    pub(super) registrations: Option<PreparedMap<AgentCell>>,
    pub(super) fields: AgentRows<'a>,
}

impl<'a> AgentRows<'a> {
    /// Consume paid registration cells after the latest logical mailbox has
    /// been read. Final seal must still handle the separate sparse field deltas.
    pub(in super::super) fn prepare_registration_map<C: FnMut() -> bool>(
        mut self,
        previous: &MapAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedActorRows<'a>, PagedActionError> {
        let registrations = self.build_registration_map(previous, ctx)?;
        // No latest-read API can observe the candidate after its registered
        // cells are moved to the skeleton. Retain all remaining funded rows.
        Ok(PreparedActorRows {
            registrations,
            fields: self,
        })
    }

    fn build_registration_map<C: FnMut() -> bool>(
        &mut self,
        previous: &MapAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<PreparedMap<AgentCell>>, PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let count = self.registered.len();
            if count == 0 {
                return Ok(None);
            }
            ctx.charge_work(count as u64 + 1, 0)?;
            for (id, row) in &self.registered {
                pay_lookup(self.base.state.agents.len(), id, ctx)?;
                if let Some(old) = self.base.state.agents.get(id) {
                    ctx.visit_tick_agent_cell_drop_source(old, 0)?;
                }
                let read = self.read(id, ctx)?.expect("registered source");
                if row.value.is_manufactured() {
                    continue;
                }
                let Some(crate::DomainEvent::AgentRegistered { agent_id, .. }) =
                    read.mailbox().get(0, ctx)?
                else {
                    return Err(PagedActionError::Invalid("registration mailbox source"));
                };
                let bytes = agent_id
                    .len()
                    .checked_add(id.len())
                    .ok_or(PagedActionError::Invalid("registration mailbox comparison"))?;
                ctx.charge_work(1, bytes as u64)?;
                if agent_id != id {
                    return Err(PagedActionError::Invalid("registration mailbox identity"));
                }
            }

            let mut updates = Updates::new(count, ctx)?;
            ctx.charge_work(count as u64 + 1, 0)?;
            for (key, registered) in std::mem::take(&mut self.registered) {
                let mut update = Update {
                    key,
                    value: unread_agent_slot(),
                    fee: registered.fee,
                    _key_fee: registered._key_fee,
                };
                registered
                    .value
                    .prepare_into_slot(&mut update.value, &mut update.fee)?;
                updates.push(update)?;
            }
            drop(std::mem::take(&mut self.registered_structure));
            PreparedMap::prepare_many(
                &self.base.state.agents,
                updates,
                unread_agent_slot,
                previous,
                ctx,
            )
            .map(Some)
        })
    }
}
