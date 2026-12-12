//! Borrowed current indexed state fields; no graph is cloned or detached.
use super::*;
pub(in crate::world) struct IndexedStateRootFields<'a> {
    pub now: u64,
    pub events: &'a [WorldEvent],
    pub base: &'a World,
    pub module_states: &'a BTreeMap<String, Vec<u8>>,
    pub visuals: &'a BTreeMap<String, ModuleVisualEntity>,
    pub treasury: &'a BTreeMap<ResourceKind, i64>,
    pub agent_resources: &'a BTreeMap<String, crate::state::CommandAgentResourceUpdate>,
    pub legacy_agents: &'a BTreeMap<String, crate::agent_cell::AgentCell>,
}

impl TrustedCommandStage<'_> {
    pub(in crate::world) fn indexed_state_root_fields<R, W, C>(
        &self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    ) -> Result<IndexedStateRootFields<'_>, crate::world::paged_actions::PagedActionError>
    where
        R: oasis7_formal_protocol::incremental_state::MerkleNodeReader
            + oasis7_formal_protocol::incremental_value::ValueNodeReader,
        W: oasis7_formal_protocol::incremental_value::ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let same = matches!(
            self.control,
            CommandControl::Indexed(actual) if std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend)
        );
        io.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, std::mem::size_of::<IndexedStateRootFields<'_>>() as u64)?;
                    // Only the Hot runtime-charge branch writes full cells. An indexed
                    // candidate must use its real sparse actor/stock producers instead.
                    if !same || !self.agent_updates.is_empty() {
                        return Err(crate::world::paged_actions::PagedActionError::Invalid(
                            "indexed root Stage or actor owner mismatch",
                        ));
                    }
                    if !self
                        .indexed_allocations
                        .as_ref()
                        .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
                    {
                        return Err(crate::world::paged_actions::PagedActionError::Invalid(
                            "indexed root reservation pool",
                        ));
                    }
                    Ok(IndexedStateRootFields {
                        now: self.now,
                        events: self.events.as_slice(),
                        base: self.base,
                        module_states: &self.module_states,
                        visuals: &self.module_visual_entities,
                        treasury: &self.resource_updates,
                        agent_resources: &self.agent_resource_updates,
                        legacy_agents: &self.agent_updates,
                    })
                })
            })
        })
    }
}
