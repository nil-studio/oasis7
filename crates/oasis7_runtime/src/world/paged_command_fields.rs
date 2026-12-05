//! Concrete non-control installation for a single indexed command. The old
//! World values remain in place until the unique Ready boundary.
use super::super::{ControlPageContext, PagedActionError};
use super::authorization::{Admitted, MapAllocations, PreparedMap, Update};
use crate::world::capability_authorization_command_stage::IndexedCommandParts;
use crate::world::World;
use crate::WorldEvent;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_entity::ModuleVisualEntity;
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_wasm_abi::ModuleCache;
use oasis7_world_state::state::CommandAgentResourceUpdate;
use std::{collections::BTreeMap, mem::size_of};

#[derive(Default)]
pub(in crate::world) struct CommandFieldAllocations {
    module_states: MapAllocations,
    cache: Option<MemoryReservation>,
    visuals: Option<MemoryReservation>,
    schedule: Option<MemoryReservation>,
    resources: Option<MemoryReservation>,
    agent_values: Vec<Option<MemoryReservation>>,
    agent_slots: Option<MemoryReservation>,
}
pub(super) struct ReadyCommandFields {
    module_states: Option<PreparedMap<Vec<u8>>>,
    cache: ModuleCache,
    visuals: BTreeMap<String, ModuleVisualEntity>,
    schedule: BTreeMap<String, crate::WorldTime>,
    resources: BTreeMap<ResourceKind, i64>,
    agents: BTreeMap<String, CommandAgentResourceUpdate>,
    agent_positions: Vec<usize>,
    agent_values: Vec<Option<MemoryReservation>>,
    agent_fees: Vec<MemoryReservation>,
    cache_fee: MemoryReservation,
    visual_fee: MemoryReservation,
    schedule_fee: MemoryReservation,
    resource_fee: MemoryReservation,
    slots_fee: MemoryReservation,
    _temporary: MemoryReservation,
}
fn add(a: usize, b: usize) -> Result<usize, PagedActionError> {
    a.checked_add(b)
        .ok_or(PagedActionError::Invalid("command fields size"))
}
fn mul(a: usize, b: usize) -> Result<usize, PagedActionError> {
    a.checked_mul(b)
        .ok_or(PagedActionError::Invalid("command fields size"))
}
impl ReadyCommandFields {
    pub(super) fn prepare<C: FnMut() -> bool>(
        world: &World,
        previous: &CommandFieldAllocations,
        mut parts: IndexedCommandParts,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(Self, ReservedValue<Vec<WorldEvent>>), PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        if !parts.agent_updates.is_empty()
            || parts.module_tick_routing_sample.is_some()
            || parts.module_states.len() > 1
        {
            return Err(PagedActionError::Invalid("command non-control producer"));
        }
        if !previous.agent_values.is_empty()
            && previous.agent_values.len() != world.state.agents.len()
        {
            return Err(PagedActionError::Invalid("command agent allocation ledger"));
        }
        let module_states = if let Some((key, value)) = parts.module_states.pop_first() {
            ctx.charge_work(1, value.capacity() as u64)?;
            let fee = ctx
                .memory_budget()
                .reserve(value.capacity(), MemoryClass::Ordinary)?;
            let update = Update::new(&key, Admitted::new(value, fee), ctx)?;
            Some(PreparedMap::prepare(
                &world.state.module_states,
                update,
                Vec::new,
                &previous.module_states,
                ctx,
            )?)
        } else {
            None
        };
        // At most the two public ResourceKind variants exist. Fill untouched
        // entries in preparation, preserving negative/explicit-zero balances.
        ctx.charge_work(8, 0)?;
        for (kind, amount) in &world.state.resources {
            parts.resource_updates.entry(*kind).or_insert(*amount);
        }
        let count = world.state.agents.len();
        let changes = parts.agent_resource_updates.len();
        ctx.charge_work(add(mul(count, add(changes, 1)?)?, 1)? as u64, 0)?;
        let slots_fee = ctx.memory_budget().reserve(
            mul(count, size_of::<Option<MemoryReservation>>())?,
            MemoryClass::Ordinary,
        )?;
        let temporary = ctx.memory_budget().reserve(
            add(
                mul(changes, size_of::<usize>())?,
                mul(changes, size_of::<MemoryReservation>())?,
            )?,
            MemoryClass::Ordinary,
        )?;
        let mut values = Vec::with_capacity(count);
        values.resize_with(count, || None);
        let mut positions = Vec::with_capacity(changes);
        let mut fees = Vec::with_capacity(changes);
        if values.capacity() > count || positions.capacity() > changes || fees.capacity() > changes
        {
            return Err(PagedActionError::Invalid("command fields Vec capacity"));
        }
        for (id, update) in &parts.agent_resource_updates {
            let mut selected = None;
            for (position, key) in world.state.agents.keys().enumerate() {
                ctx.charge_work(1, add(id.len(), key.len())? as u64)?;
                if id == key {
                    selected = Some(position);
                    break;
                }
            }
            positions.push(selected.ok_or(PagedActionError::Invalid("command resource payer"))?);
            let bytes = requested_btree_bytes::<ResourceKind, i64>(update.resources.amounts.len())
                .ok_or(PagedActionError::Invalid("command resource nodes"))?;
            fees.push(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?);
            let levels = usize::BITS as usize - count.max(1).leading_zeros() as usize;
            let comparisons = mul(add(levels, 2)?, 12)?;
            ctx.charge_work(
                comparisons as u64,
                mul(mul(comparisons, id.len())?, 2)? as u64,
            )?;
        }
        if let Some(mut event_fee) = parts.event_fee.take() {
            parts
                .fee
                .merge(&mut event_fee)
                .map_err(PagedActionError::Invalid)?;
        }
        let events = parts.fee.retain(parts.events);
        Ok((
            Self {
                module_states,
                cache: parts.module_cache,
                visuals: parts.module_visual_entities,
                schedule: parts.module_tick_schedule,
                resources: parts.resource_updates,
                agents: parts.agent_resource_updates,
                agent_positions: positions,
                agent_values: values,
                agent_fees: fees,
                cache_fee: parts.seed_fees.cache,
                visual_fee: parts.seed_fees.visuals,
                schedule_fee: parts.seed_fees.schedule,
                resource_fee: parts.seed_fees.resources,
                slots_fee,
                _temporary: temporary,
            },
            events,
        ))
    }
    pub(super) fn install(mut self, world: &mut World, previous: &mut CommandFieldAllocations) {
        if let Some(map) = self.module_states.take() {
            map.install(&mut world.state.module_states, &mut previous.module_states);
        }
        // Assignment destroys each old graph before replacing its retained fee.
        world.module_cache = self.cache;
        previous.cache = Some(self.cache_fee);
        world.state.module_visual_entities = self.visuals;
        previous.visuals = Some(self.visual_fee);
        world.module_tick_schedule = self.schedule;
        previous.schedule = Some(self.schedule_fee);
        world.state.resources = self.resources;
        previous.resources = Some(self.resource_fee);
        let old = std::mem::take(&mut previous.agent_values);
        for (slot, fee) in self.agent_values.iter_mut().zip(old) {
            *slot = fee;
        }
        for (((id, update), position), fee) in self
            .agents
            .into_iter()
            .zip(self.agent_positions)
            .zip(self.agent_fees)
        {
            let cell = world
                .state
                .agents
                .get_mut(&id)
                .expect("prepared command payer");
            cell.state.resources = update.resources;
            cell.last_active = update.last_active;
            self.agent_values[position] = Some(fee);
        }
        previous.agent_values = self.agent_values;
        previous.agent_slots = Some(self.slots_fee);
    }
}

/// Legacy JSON state commitment, over borrowed old values plus the actual
/// command deltas. The Cold control roots remain separate from this Hot body.
pub(super) fn command_state_root<C: FnMut() -> bool>(
    world: &World,
    parts: &IndexedCommandParts,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>, PagedActionError> {
    use oasis7_world_state::util::{JsonHashWorkErrorV1, hash_json_with_work_v1};
    use oasis7_world_state::{
        codec::StateRootProjection,
        state::{CommandStateOverlay, WorldStateProjection},
    };
    fn hash<T: serde::Serialize + ?Sized, C: FnMut() -> bool>(
        value: &T,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<String>, PagedActionError> {
        let fee = ctx.memory_budget().reserve(128, MemoryClass::Ordinary)?;
        let value =
            hash_json_with_work_v1(value, &mut |v, b| ctx.charge_work(v, b)).map_err(|error| {
                match error {
                    JsonHashWorkErrorV1::Work(error) => PagedActionError::Page(error),
                    JsonHashWorkErrorV1::Codec(error) => PagedActionError::World(error.into()),
                }
            })?;
        Ok(fee.retain(value))
    }
    let manifest = hash(&world.manifest, ctx)?;
    let policy = hash(&world.policies, ctx)?;
    let projection = WorldStateProjection::borrowed(&world.state)
        .with_command_overlay(CommandStateOverlay {
            module_states: &parts.module_states,
            resources: &parts.resource_updates,
            agents: &parts.agent_updates,
        })
        .with_module_visual_entities_overlay(&parts.module_visual_entities)
        .with_command_agent_resources(&parts.agent_resource_updates);
    hash(
        &StateRootProjection {
            state: &projection,
            manifest_hash: &manifest,
            policy_hash: &policy,
        },
        ctx,
    )
}
