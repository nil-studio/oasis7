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

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Fund an owned pending construction job from the already planned facts.
    /// The caller separately admits the destination map and acceptance gate.
    pub fn construct_tick_factory_build_job(
        &mut self,
        input: crate::state::industry_transition::factory_build_start::FactoryBuildStart<'_>,
        maximum: usize,
    ) -> Result<oasis7_proto::memory_budget::ReservedValue<crate::state::FactoryBuildJobState>>
    {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let parts = DomainEventParts::FactoryBuildStarted {
                job_id: input.job_id,
                builder_agent_id: input.builder,
                site_id: input.site_id,
                spec: input.spec,
                consume_ledger: input.consume_ledger,
                ready_at: input.ready_at,
                contract_version: input.contract_version,
                site_authority_revision: input.site_authority_revision,
                site_location_id: input.site_location_id,
                location_anchor_revision: input.location_anchor_revision,
                construction_power_obligation: input.obligation,
            };
            // The same dynamic fields occur in the event and pending job. The
            // job's contract discriminator is inline in both representations.
            let dynamic = parts.allocation(
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let bytes = add(size_of::<crate::state::FactoryBuildJobState>(), dynamic)?;
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(fee.retain(input.build_job()))
        })
    }
}
