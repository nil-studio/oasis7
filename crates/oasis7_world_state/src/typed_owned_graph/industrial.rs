//! Closed source traversal for industrial quote hashing.
//!
//! `AgentIndustrialOrderV1` is an explicit typed-owned-graph source root in
//! action_seed_codegen. This visitor walks the original quote fields and all
//! nested source types before the separate JSON hash serializer reads them.
//! It creates no graph and grants no hash or industrial eligibility.
use super::*;

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Meter all original quote source nodes before its borrowed digest view is
    /// passed to JSON serialization. The source owner remains with the caller.
    pub fn visit_tick_industrial_quote_hash_source(
        &mut self,
        source: &crate::world_rules::AgentManufacturingQuoteV1,
        depth: usize,
    ) -> Result<()> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let _ = children::<false, _, _>(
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
