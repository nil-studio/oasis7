//! Paid copies and private reducer candidates for an agent's body state.
//! This module carries DATA only; it grants no action or event authority.
use super::*;
use crate::agent_state::{
    AgentBodyState, BodyModuleSlot, BodySlotType, InterfaceConsumptionFailure,
};

/// A complete body-state value paired with the reservation that funds it.
/// The value drops before its reservation, including during unwinding.
pub struct OwnedTickBodyState {
    value: Option<AgentBodyState>,
    fee: MemoryReservation,
}

impl OwnedTickBodyState {
    pub fn value(&self) -> &AgentBodyState {
        self.value.as_ref().expect("owned tick body state")
    }

    pub fn uses_budget(&self, budget: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }

    /// Transfer this funded value into an unread, empty prepared slot.
    /// Pool compatibility is checked by merging the real reservation before
    /// moving the value; no fallible operation follows the move.
    pub fn prepare_into_slot(
        mut self,
        slot: &mut Option<AgentBodyState>,
        aggregate: &mut MemoryReservation,
    ) -> Result<()> {
        if slot.is_some() {
            return Err(ControlPageError::Invalid(
                "tick body-state destination is not empty",
            ));
        }
        aggregate
            .merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        *slot = Some(self.value.take().expect("owned tick body state"));
        Ok(())
    }
}

fn body_state_clone_bytes<C: FnMut() -> bool>(
    source: &AgentBodyState,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    add(
        size_of::<AgentBodyState>(),
        children::<false, _, _>(
            source,
            &mut Work {
                ctx,
                fresh_empty_trees: false,
            },
            0,
        )?,
    )
}

fn clone_body_state_inner<C: FnMut() -> bool>(
    source: &AgentBodyState,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickBodyState> {
    ctx.qualify_owned_control_allocations()?;
    let bytes = body_state_clone_bytes(source, ctx)?;
    let fee = reserve(ctx, bytes, maximum)?;
    Ok(OwnedTickBodyState {
        value: Some(source.clone()),
        fee,
    })
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Clone the actual closed AgentBodyState graph after its original
    /// generated Graph traversal and byte reservation have succeeded.
    pub fn clone_tick_body_state_graph(
        &mut self,
        source: &AgentBodyState,
        maximum: usize,
    ) -> Result<OwnedTickBodyState> {
        self.run(|ctx| clone_body_state_inner(source, maximum, ctx))
    }

    /// Prepare the exact body-state fields changed by the original
    /// BodyInterfaceExpanded reducer. The inner result is the original typed
    /// item-consumption business failure borrowing from `event`; outer errors
    /// are paid control/resource failures and are latched by `ctx.run`.
    pub fn prepare_tick_body_interface_expansion<'event>(
        &mut self,
        source: &AgentBodyState,
        event: &'event crate::events::DomainEvent,
        maximum: usize,
    ) -> Result<std::result::Result<OwnedTickBodyState, InterfaceConsumptionFailure<'event>>> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let crate::events::DomainEvent::BodyInterfaceExpanded {
                slot_capacity,
                expansion_level,
                consumed_item_id,
                new_slot_id,
                slot_type,
                ..
            } = event
            else {
                return Err(ControlPageError::Invalid(
                    "tick body-state expansion requires expanded event",
                ));
            };

            let clone_bytes = body_state_clone_bytes(source, ctx)?;
            let mut fee = reserve(ctx, clone_bytes, maximum)?;
            let mut candidate = source.clone();

            // The generated Clone layout is represented by the clone graph
            // charge; this retained walk also captures the actual original
            // Vec capacity that retain will keep while deleting cargo rows.
            let cargo_before = children::<true, _, _>(
                &candidate.cargo_entries,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                1,
            )?;

            let consumed = candidate
                .consume_interface_module_item_with_work(consumed_item_id, |visits, bytes| {
                    ctx.charge_work_at_depth(visits, bytes, 3)
                })?;
            if let Err(failure) = consumed {
                // Keep the failed candidate's physical graph alive through its
                // drop, then return its clone reservation. This is ordinary
                // business failure and must not poison the shared context.
                drop(candidate);
                drop(fee);
                return Ok(Err(failure));
            }

            ctx.charge_work_at_depth(4, (4 * size_of::<u16>()) as u64, 1)?;
            candidate.slot_capacity = *slot_capacity;
            candidate.expansion_level = *expansion_level;

            let cargo_after = children::<true, _, _>(
                &candidate.cargo_entries,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                1,
            )?;
            let released_cargo = cargo_before.checked_sub(cargo_after).ok_or_else(overflow)?;
            refund_after_drop(&mut fee, released_cargo)?;

            let mut slots = candidate.slots.iter();
            let has_slot = loop {
                ctx.charge_work_at_depth(1, 0, 1)?;
                let Some(slot) = slots.next() else {
                    break false;
                };
                ctx.charge_work_at_depth(1, slot.slot_id.len().max(new_slot_id.len()) as u64, 3)?;
                if slot.slot_id == *new_slot_id {
                    break true;
                }
            };

            if !has_slot {
                let old_slots = children::<true, _, _>(
                    &candidate.slots,
                    &mut Work {
                        ctx,
                        fresh_empty_trees: false,
                    },
                    1,
                )?;
                let existing_clone_bytes = children::<false, _, _>(
                    &candidate.slots,
                    &mut Work {
                        ctx,
                        fresh_empty_trees: false,
                    },
                    1,
                )?;
                let new_capacity = candidate.slots.len().checked_add(1).ok_or_else(overflow)?;
                ctx.charge_work_at_depth(1, size_of::<BodySlotType>() as u64, 3)?;
                ctx.charge_work_at_depth(1, size_of::<BodyModuleSlot>() as u64, 2)?;
                let new_slot_bytes = add(
                    add(existing_clone_bytes, size_of::<BodyModuleSlot>())?,
                    text(
                        new_slot_id,
                        &mut Work {
                            ctx,
                            fresh_empty_trees: false,
                        },
                        3,
                    )?,
                )?;
                let peak = add(fee.bytes(), new_slot_bytes)?;
                if peak > maximum {
                    return Err(ValueTreeError::ResourceLimited(
                        "typed owned body-state expansion peak",
                    )
                    .into());
                }
                let mut extra_fee = reserve(ctx, new_slot_bytes, maximum)?;
                fee.merge(&mut extra_fee)
                    .map_err(ControlPageError::Invalid)?;

                // All scans, work, bounds and reservations precede allocation.
                // The old slot vector stays live until its replacement is
                // complete, so the fee covers both during this phase.
                let mut replacement = Vec::with_capacity(new_capacity);
                assert_eq!(replacement.capacity(), new_capacity);
                replacement.extend(candidate.slots.iter().cloned());
                replacement.push(BodyModuleSlot {
                    slot_id: new_slot_id.to_owned(),
                    slot_type: *slot_type,
                    installed_module: None,
                    locked: false,
                });
                let old = std::mem::replace(&mut candidate.slots, replacement);
                drop(old);
                refund_after_drop(&mut fee, old_slots)?;
            }

            Ok(Ok(OwnedTickBodyState {
                value: Some(candidate),
                fee,
            }))
        })
    }

    /// Pay destruction work for an already funded canonical body-state graph.
    /// This does not clone the source or mint a reservation for it.
    pub fn visit_tick_body_state_drop_source(
        &mut self,
        source: &AgentBodyState,
        depth: usize,
    ) -> Result<()> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let _ = children::<true, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                depth,
            )?;
            Ok(())
        })
    }
}

fn refund_after_drop(fee: &mut MemoryReservation, bytes: usize) -> Result<()> {
    if bytes == 0 {
        return Ok(());
    }
    let released = fee.split(bytes).map_err(ControlPageError::Invalid)?;
    drop(released);
    Ok(())
}

#[cfg(test)]
#[path = "body_state_tests.rs"]
mod tests;
