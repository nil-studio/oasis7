//! Paid copies and private reducer candidates for an agent's body state.
//! This module carries DATA only; it grants no action or event authority.
use super::*;
use crate::agent_state::AgentBodyState;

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

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Clone the actual closed AgentBodyState graph after its original
    /// generated Graph traversal and byte reservation have succeeded.
    pub fn clone_tick_body_state_graph(
        &mut self,
        source: &AgentBodyState,
        maximum: usize,
    ) -> Result<OwnedTickBodyState> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let dynamic = children::<false, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(ctx, add(size_of::<AgentBodyState>(), dynamic)?, maximum)?;
            Ok(OwnedTickBodyState {
                value: Some(source.clone()),
                fee,
            })
        })
    }
}

#[cfg(test)]
#[path = "body_state_tests.rs"]
mod tests;
