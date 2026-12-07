//! Dynamic BodyState candidates on the same Agent generation as scalar rows.
//! Event eligibility and event construction remain with the original producer.
use super::*;
use oasis7_world_state::state::core_policy_transition::BodyScalarChange;

impl AgentRows<'_> {
    pub(in crate::world) fn contribute_body_state<C: FnMut() -> bool>(
        &mut self,
        id: &str,
        state: OwnedTickBodyState,
        now: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            if !state.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("tick body state candidate pool"));
            }
            // Use the one scalar activity timeline. This also performs the
            // original required-target lookup, preserves an earlier view and
            // retains a funded AgentNotFound if the target is missing.
            self.contribute_body_scalars(id, BodyScalarChange::Touch, now, ctx)?;
            pay_lookup(self.body_states.len(), id, ctx)?;
            if let Some(old) = self.body_states.get(id) {
                if !old.fee.uses_budget(ctx.memory_budget())
                    || !old._key_fee.uses_budget(ctx.memory_budget())
                    || !old.value.uses_budget(ctx.memory_budget())
                {
                    return Err(PagedActionError::Invalid("tick previous body state pool"));
                }
                // This is the actual replaced candidate graph. Neither the
                // new source clone walk nor eventual canonical drop pays it.
                ctx.visit_tick_body_state_drop_source(old.value.value(), 0)?;
            }
            let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            let update = Update::new(id, Admitted::new(state, marker), ctx)?;
            latest(
                &mut self.body_states,
                &mut self.body_state_structure,
                update,
                ctx,
            )
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_body_state_rows_tests.rs"]
mod tests;
