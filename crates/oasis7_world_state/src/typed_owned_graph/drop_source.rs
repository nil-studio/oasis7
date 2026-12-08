//! Concrete native graph destruction work; never a memory/source authority.
use super::*;
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn visit_tick_agent_cell_drop_source(
        &mut self,
        source: &crate::agent_cell::AgentCell,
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
    pub fn visit_tick_domain_event_drop_source(
        &mut self,
        source: &crate::events::DomainEvent,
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

#[cfg(test)]
#[path = "drop_source_tests.rs"]
mod tests;
