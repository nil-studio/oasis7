//! Current implemented Tick fields through the original canonical root kernel.
//! No root here qualifies unimplemented action families, publication or Ready.
use super::agents::AgentRows;
use super::factories::FactoryRows;
use super::governance_rows::GovernanceRows;
use super::materials::MaterialRows;
use super::module_read_view::ModuleRows;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, TrustedCommandStage,
};
use crate::world::paged_actions::{PagedActionError, effects::stage_error};
use crate::world::{World, step_staged_clock::TickClockDelta};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::control_page_cbor::ControlPageContext;
use oasis7_world_state::state::{CommandStateOverlay, TickStateOverlay, WorldStateProjection};

fn pay_lookup<C: FnMut() -> bool>(
    count: usize,
    key: &str,
    calls: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
    let visits = height
        .checked_mul(12)
        .and_then(|n| n.checked_mul(calls))
        .ok_or(PagedActionError::Invalid("tick root lookup work"))?;
    let bytes = visits
        .checked_mul(key.len())
        .and_then(|n| n.checked_mul(2))
        .ok_or(PagedActionError::Invalid("tick root lookup work"))?;
    ctx.charge_work(visits as u64, bytes as u64)?;
    Ok(())
}
fn pay_string_map<K, V, C: FnMut() -> bool>(
    base: &std::collections::BTreeMap<String, K>,
    updates: &std::collections::BTreeMap<String, V>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let count = base
        .len()
        .checked_add(updates.len())
        .and_then(|n| n.checked_add(2))
        .ok_or(PagedActionError::Invalid("tick root map work"))?;
    ctx.charge_work(count as u64, 0)?;
    for key in base.keys() {
        pay_lookup(updates.len(), key, 2, ctx)?;
    }
    for key in updates.keys() {
        pay_lookup(base.len(), key, 4, ctx)?;
    }
    Ok(())
}

pub(super) struct TickRootRows<'a, 'base> {
    pub(super) agents: &'a AgentRows<'base>,
    pub(super) materials: &'a MaterialRows<'base>,
    pub(super) factories: &'a FactoryRows<'base>,
    pub(super) modules: &'a ModuleRows<'base>,
    pub(super) governance: &'a GovernanceRows<'base>,
    pub(super) maximum_projection: usize,
}

pub(super) fn prefix_state_root<R, W, C>(
    world: &World,
    stage: &TrustedCommandStage<'_>,
    rows: TickRootRows<'_, '_>,
    clock: TickClockDelta,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
) -> Result<ReservedValue<String>, PagedActionError>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let TickRootRows {
        agents,
        materials,
        factories,
        modules,
        governance,
        maximum_projection,
    } = rows;
    let fields = stage.indexed_state_root_fields(control)?;
    control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            ctx.contribute(|ctx| {
                ctx.qualify_owned_control_allocations()?;
                ctx.charge_work(8, 0)?;
                if !std::ptr::eq(world, fields.base)
                    || !std::ptr::eq(world, agents.projection_base())
                    || !materials.projection_base_matches(&world.state)
                    || !factories.projection_base_matches(&world.state)
                    || !modules.projection_base_matches(world)
                    || !governance.projection_base_matches(world)
                    || fields.now != clock.time()
                {
                    return Err(PagedActionError::Invalid("tick root source fields differ"));
                }
                let agents = agents.projection(fields.agent_resources, ctx)?;
                let material_view = materials.projection(ctx)?;
                let factories = factories.projection(ctx)?;
                let modules = modules.projection(maximum_projection, ctx)?;
                // Each serialization validates the exact outer-key sequence and
                // original borrowed row pointer; pay both passes before hashing.
                ctx.charge_work(2 * (factories.rows.len() as u64 + 1), 0)?;
                for row in &factories.rows {
                    let bytes = row
                        .id
                        .len()
                        .checked_mul(4)
                        .ok_or(PagedActionError::Invalid("tick root factory key work"))?;
                    ctx.charge_work(2, bytes as u64)?;
                }
                // The existing map projections perform membership/get operations in
                // addition to serializing their output. Pay both actual state passes
                // before entering those original serializer implementations.
                pay_string_map(&world.state.module_states, fields.module_states, ctx)?;
                let count = world
                    .state
                    .resources
                    .len()
                    .checked_add(
                        fields
                            .treasury
                            .len()
                            .checked_mul(2)
                            .ok_or(PagedActionError::Invalid("tick root resource work"))?,
                    )
                    .ok_or(PagedActionError::Invalid("tick root resource work"))?;
                let height = (usize::BITS
                    - world
                        .state
                        .resources
                        .len()
                        .max(fields.treasury.len())
                        .max(1)
                        .leading_zeros()) as usize;
                let comparisons = count
                    .checked_mul(height)
                    .and_then(|n| n.checked_mul(24))
                    .ok_or(PagedActionError::Invalid("tick root resource work"))?;
                ctx.charge_work(
                    comparisons as u64,
                    comparisons
                        .checked_mul(
                            2 * std::mem::size_of::<oasis7_agent_api::world_action::ResourceKind>(),
                        )
                        .ok_or(PagedActionError::Invalid("tick root resource work"))?
                        as u64,
                )?;
                ctx.charge_work(64 + 2 * (agents.rows.len() as u64 + 1), 0)?;
                for pair in agents.rows.windows(2) {
                    let bytes = pair[0]
                        .id
                        .len()
                        .checked_add(pair[1].id.len())
                        .and_then(|n| n.checked_mul(2))
                        .ok_or(PagedActionError::Invalid("tick root row ordering"))?;
                    ctx.charge_work(2, bytes as u64)?;
                }
                if material_view.is_some() {
                    let ledgers = world.state.material_ledgers.len();
                    let height = (usize::BITS - ledgers.max(1).leading_zeros()) as usize;
                    let calls = ledgers
                        .checked_mul(4)
                        .and_then(|n| n.checked_add(height * 24))
                        .ok_or(PagedActionError::Invalid("tick root material work"))?;
                    ctx.charge_work(
                        calls as u64 + 2,
                        calls
                            .checked_mul(
                                2 * std::mem::size_of::<
                                    oasis7_agent_api::world_action::MaterialLedgerId,
                                >(),
                            )
                            .ok_or(PagedActionError::Invalid("tick root material work"))?
                            as u64,
                    )?;
                }
                let validation = World::admit_state_rotation_validation(&world.state, ctx, 2, 1)
                    .map_err(stage_error)?;
                let projection = WorldStateProjection::borrowed(validation.state())
                    .with_command_overlay(CommandStateOverlay {
                        time: Some(clock.time()),
                        module_states: fields.module_states,
                        resources: fields.treasury,
                        agents: fields.legacy_agents,
                    })
                    .with_module_visual_entities_overlay(fields.visuals)
                    .with_tick_overlay(TickStateOverlay {
                        time: clock.time(),
                        agents: &agents.rows,
                        materials: material_view,
                        factories: Some(&factories.rows),
                    })
                    .with_tick_module_fields(modules.fields());
                let manifest = governance.manifest(ctx)?;
                let result = super::super::super::fields::hash_projection_with_configuration(
                    manifest,
                    &world.policies,
                    &projection,
                    ctx,
                );
                validation.finish(result).map_err(stage_error)
            })
        })
    })
}

#[cfg(test)]
#[path = "paged_tick_state_root_tests.rs"]
mod tests;
