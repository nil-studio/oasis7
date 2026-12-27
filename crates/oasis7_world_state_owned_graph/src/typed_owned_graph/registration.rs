//! The sole registration producer calls the original constructors after the
//! generated AST plan has admitted all their allocations. Map keys, mailbox
//! growth and actor authorization belong to the actual tick consumer.
use super::*;

/// A newly constructed cell and its same-pool fee. Shared access conveys no
/// action authority and cannot detach the cell from its retained reservation.
pub struct OwnedRegisteredAgent {
    manufactured: bool,
    value: crate::agent_cell::AgentCell,
    _fee: MemoryReservation,
    mailbox_fee: MemoryReservation,
}
impl OwnedRegisteredAgent {
    /// Manufactured cells originate from delivery, without AgentRegistered DATA.
    /// Later mailbox events and balance changes cannot alter this provenance.
    pub fn is_manufactured(&self) -> bool {
        self.manufactured
    }

    pub fn cell(&self) -> &crate::agent_cell::AgentCell {
        &self.value
    }
    /// Append funded DATA only. A replacement queue is fully admitted while
    /// the old buffer remains live; its charge returns only after that buffer
    /// drops. This does not authorize mailbox history or an actor transition.
    pub fn append_mailbox<'ctx, Ctx: crate::control_page_cbor::OwnedGraphControlContext<'ctx>>(
        &mut self,
        ctx: &mut Ctx,
        mut event: OwnedTickDomainEvent,
        maximum: usize,
    ) -> Result<()> {
        ctx.owned_graph_ctx().run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if !self._fee.uses_budget(ctx.memory_budget())
                || !event.fee.uses_budget(ctx.memory_budget())
            {
                return Err(ControlPageError::Invalid(
                    "mailbox reservation pools differ",
                ));
            }
            ctx.charge_work_at_depth(1, 0, 0)?;
            if self.value.mailbox.len() == self.value.mailbox.capacity() {
                let capacity = add(self.value.mailbox.len(), 1)?
                    .checked_next_power_of_two()
                    .ok_or_else(overflow)?;
                ctx.charge_work_at_depth(self.value.mailbox.len() as u64, 0, 0)?;
                let bytes = mul(capacity, size_of::<crate::events::DomainEvent>())?;
                let new_fee = reserve(ctx, bytes, maximum)?;
                // DomainEvent is non-ZST; pinned VecDeque::with_capacity uses
                // precisely the requested element capacity (no amortized reserve).
                let mut replacement = std::collections::VecDeque::with_capacity(capacity);
                replacement.append(&mut self.value.mailbox);
                let old = std::mem::replace(&mut self.value.mailbox, replacement);
                drop(old);
                let old_fee = std::mem::replace(&mut self.mailbox_fee, new_fee);
                drop(old_fee);
            }
            self._fee
                .merge(&mut event.fee)
                .map_err(ControlPageError::Invalid)?;
            self.value
                .mailbox
                .push_back(event.value.take().expect("owned tick domain event"));
            Ok(())
        })
    }
    /// P-before-install transfer into a prepared, unread slot. The destination
    /// aggregate must already fund its skeleton. Merge validates the real pool
    /// before moving the cell; no fallible operation follows the move.
    pub fn prepare_into_slot(
        mut self,
        slot: &mut crate::agent_cell::AgentCell,
        aggregate: &mut MemoryReservation,
    ) -> Result<()> {
        self._fee
            .merge(&mut self.mailbox_fee)
            .map_err(ControlPageError::Invalid)?;
        aggregate
            .merge(&mut self._fee)
            .map_err(ControlPageError::Invalid)?;
        *slot = self.value;
        Ok(())
    }
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn construct_manufactured_agent(
        &mut self,
        id: &str,
        pos: oasis7_agent_api::world_action::GeoPos,
        now: crate::types::WorldTime,
        maximum: usize,
    ) -> Result<OwnedRegisteredAgent> {
        let mut cell = self.construct_registered_agent(id, pos, now, maximum)?;
        self.charge_work(1, 0)?;
        cell.value.state.resources = Default::default();
        cell.manufactured = true;
        Ok(cell)
    }
    /// The caller supplies the already validated registration DATA and actual
    /// allocator clock. This factory does not check registration eligibility.
    pub fn construct_registered_agent(
        &mut self,
        agent_id: &str,
        pos: oasis7_agent_api::world_action::GeoPos,
        now: crate::types::WorldTime,
        maximum: usize,
    ) -> Result<OwnedRegisteredAgent> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            generated::registration::charge(ctx, agent_id)?;
            let bytes = generated::registration::allocation(agent_id)?;
            let mut fee = reserve(ctx, bytes, maximum)?;
            let mailbox_fee = fee.split(0).map_err(ControlPageError::Invalid)?;
            let mut value = crate::agent_cell::AgentCell::new(
                crate::agent_state::AgentState::new(agent_id, pos),
                now,
            );
            value.activity = Some(crate::agent_cell::AgentActivityV1::idle(now));
            Ok(OwnedRegisteredAgent {
                manufactured: false,
                value,
                _fee: fee,
                mailbox_fee,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn work() -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 100_000,
            bytes_remaining: 1 << 20,
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 1 << 16,
        }
    }
    fn quota() -> ValueIoBudget {
        ValueIoBudget {
            nodes_remaining: 100_000,
            read_bytes_remaining: 1 << 20,
            write_bytes_remaining: 1 << 20,
        }
    }
    fn pos() -> oasis7_agent_api::world_action::GeoPos {
        oasis7_agent_api::world_action::GeoPos {
            x_cm: 10,
            y_cm: -20,
            z_cm: 30,
        }
    }
    fn oracle() -> crate::agent_cell::AgentCell {
        let mut cell = crate::agent_cell::AgentCell::new(
            crate::agent_state::AgentState::new("new-agent", pos()),
            17,
        );
        cell.activity = Some(crate::agent_cell::AgentActivityV1::idle(17));
        cell
    }
    fn physical_bytes(cell: &crate::agent_cell::AgentCell) -> usize {
        assert!(cell.mailbox.is_empty());
        assert_eq!(cell.mailbox.capacity(), 0);
        assert!(cell.state.resources.amounts.is_empty());
        assert!(cell.state.body_state.cargo_entries.is_empty());
        size_of::<crate::agent_cell::AgentCell>()
            + cell.state.agent_id.capacity()
            + cell.state.body.kind.capacity()
            + cell.state.body_state.frame_kind.capacity()
            + cell.state.body_state.slots.capacity()
                * size_of::<crate::agent_state::BodyModuleSlot>()
            + cell
                .state
                .body_state
                .slots
                .iter()
                .map(|slot| {
                    slot.slot_id.capacity()
                        + slot.installed_module.as_ref().map_or(0, String::capacity)
                })
                .sum::<usize>()
    }
    #[test]
    fn registration_before_construction_budget_zero_n_minus_one_exact_n_and_context_drop() {
        let expected = oracle();
        let n = physical_bytes(&expected);
        for allowance in [0, n - 1, n] {
            let memory = MemoryBudget::new(1024 + allowance, 0).unwrap();
            let result = {
                let mut io = quota();
                let mut ctx =
                    ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
                let result = ctx.construct_registered_agent("new-agent", pos(), 17, n);
                if allowance < n {
                    assert!(result.is_err());
                    assert!(ctx.is_poisoned());
                    assert_eq!(memory.used(), 1024);
                } else {
                    assert_eq!(result.as_ref().unwrap().cell(), &expected);
                    assert_eq!(memory.used(), 1024 + n);
                }
                result
            };
            if allowance == n {
                let owned = result.unwrap();
                assert_eq!(owned.cell(), &expected);
                assert_eq!(memory.used(), n);
                drop(owned);
            }
            assert_eq!(memory.used(), 0);
        }
    }
    #[test]
    fn registration_maximum_work_and_cancel_fail_without_destination_fee() {
        let n = physical_bytes(&oracle());
        for mode in [0, 1, 2] {
            let memory = MemoryBudget::new(1 << 20, 0).unwrap();
            let mut io = quota();
            let mut work = work();
            if mode == 1 {
                work.visits_remaining = 0;
            }
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work, 100_000, move || mode == 2)
                    .unwrap();
            let before = memory.used();
            assert!(
                ctx.construct_registered_agent(
                    "new-agent",
                    pos(),
                    17,
                    if mode == 0 { n - 1 } else { n }
                )
                .is_err()
            );
            assert_eq!(memory.used(), before);
            assert!(ctx.is_poisoned());
        }
    }
    #[test]
    fn registration_unwind_releases_owned_default_graph_with_its_fee() {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let before = memory.used();
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _owned = ctx
                    .construct_registered_agent("new-agent", pos(), 17, 1 << 19)
                    .unwrap();
                assert!(memory.used() > before);
                panic!("drop funded registration");
            }))
            .is_err()
        );
        assert_eq!(memory.used(), before);
    }
}

#[cfg(test)]
mod mailbox_tests;
