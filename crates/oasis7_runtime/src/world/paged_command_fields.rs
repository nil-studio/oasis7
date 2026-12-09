//! Concrete non-control installation for a single indexed command. The old
//! World values remain in place until the unique Ready boundary.
use super::super::{ControlPageContext, PagedActionError};
use super::authorization::{Admitted, MapAllocations, PreparedMap, Update, Updates};
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandParts;
use crate::world::effect_event_stage::{StageError, StageOwnedEvents};

use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_entity::ModuleVisualEntity;
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_wasm_abi::ModuleCache;
use oasis7_world_state::state::CommandAgentResourceUpdate;
use std::{collections::BTreeMap, mem::size_of};

#[path = "paged_command_replay_fields.rs"]
mod replay;
#[path = "paged_command_replay_modules.rs"]
mod replay_modules;
#[path = "paged_command_replay_resources.rs"]
mod replay_resources;
#[path = "paged_command_resource_backing.rs"]
mod resource_backing;

#[derive(Default)]
pub(in crate::world) struct CommandFieldAllocations {
    module_states: MapAllocations,
    cache: Option<MemoryReservation>,
    visuals: Option<MemoryReservation>,
    visual_extent: usize,
    schedule: Option<MemoryReservation>,
    resources: Option<MemoryReservation>,
    agent_values: BTreeMap<String, Option<MemoryReservation>>,
    agent_slots: Option<MemoryReservation>,
}
pub(in crate::world) struct ReadyCommandFields {
    module_states: Option<PreparedMap<Vec<u8>>>,
    cache: ModuleCache,
    visuals: BTreeMap<String, ModuleVisualEntity>,
    schedule: BTreeMap<String, crate::WorldTime>,
    resources: BTreeMap<ResourceKind, i64>,
    agents: BTreeMap<String, CommandAgentResourceUpdate>,
    agent_values: BTreeMap<String, Option<MemoryReservation>>,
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
    /// Leave native Tick command fields with their owner while releasing the
    /// complete original batch for candidate-time journal and durability prep.
    // dark: #8600
    #[allow(dead_code)]
    pub(in crate::world) fn detach_tick_events<C: FnMut() -> bool>(
        parts: &mut IndexedCommandParts,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<StageOwnedEvents>, StageError> {
        StageOwnedEvents::detach_indexed(parts, ctx)
    }

    pub(super) fn prepare<C: FnMut() -> bool>(
        world: &World,
        previous: &CommandFieldAllocations,
        mut parts: IndexedCommandParts,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(Self, StageOwnedEvents), PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        if !parts.agent_updates.is_empty() || parts.module_tick_routing_sample.is_some() {
            return Err(PagedActionError::Invalid("command non-control producer"));
        }
        let module_states = if parts.module_states.is_empty() {
            None
        } else if parts.module_states.len() == 1 {
            // Preserve the existing single-update carrier without a new Vec.
            let (key, value) = parts.module_states.pop_first().expect("one module state");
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
            let count = parts.module_states.len();
            let mut updates = Updates::new(count, ctx)?;
            let depth = usize::BITS as usize - count.leading_zeros() as usize;
            ctx.charge_work(mul(add(count, 1)?, mul(12, depth)?)? as u64, 0)?;
            while let Some((key, value)) = parts.module_states.pop_first() {
                ctx.charge_work(1, value.capacity() as u64)?;
                let fee = ctx
                    .memory_budget()
                    .reserve(value.capacity(), MemoryClass::Ordinary)?;
                updates.push(Update::new(&key, Admitted::new(value, fee), ctx)?)?;
            }
            Some(PreparedMap::prepare_many(
                &world.state.module_states,
                updates,
                Vec::new,
                &previous.module_states,
                ctx,
            )?)
        };
        // At most the two public ResourceKind variants exist. Fill untouched
        // entries in preparation, preserving negative/explicit-zero balances.
        ctx.charge_work(8, 0)?;
        for (kind, amount) in &world.state.resources {
            parts.resource_updates.entry(*kind).or_insert(*amount);
        }
        let changes = parts.agent_resource_updates.len();
        let n = add(previous.agent_values.len(), changes)?;
        ctx.charge_work(add(mul(n, 2)?, 1)? as u64, 0)?;
        let mut key_bytes = 0;
        let mut longest = 0;
        for key in previous
            .agent_values
            .keys()
            .chain(parts.agent_resource_updates.keys())
        {
            ctx.charge_work(1, key.len() as u64)?;
            key_bytes = add(key_bytes, key.len())?;
            longest = longest.max(key.len());
        }
        let depth = usize::BITS as usize - n.max(1).leading_zeros() as usize;
        let world_depth =
            usize::BITS as usize - world.state.agents.len().max(1).leading_zeros() as usize;
        // Construction, retained-key installation and changed-payer lookups
        // are all paid before their first std tree operation.
        let comparisons = mul(add(depth, 2)?, mul(add(mul(n, 3)?, changes)?, 12)?)?;
        ctx.charge_work(
            comparisons as u64,
            mul(mul(comparisons, longest)?, 2)? as u64,
        )?;
        let world_comparisons = mul(add(world_depth, 2)?, mul(add(n, changes)?, 12)?)?;
        ctx.charge_work(
            world_comparisons as u64,
            mul(mul(world_comparisons, longest)?, 2)? as u64,
        )?;
        let slots_bytes = add(
            requested_btree_bytes::<String, Option<MemoryReservation>>(n)
                .ok_or(PagedActionError::Invalid("command agent fee nodes"))?,
            key_bytes,
        )?;
        let slots_fee = ctx
            .memory_budget()
            .reserve(slots_bytes, MemoryClass::Ordinary)?;
        ctx.charge_work(add(changes, 1)? as u64, 0)?;
        let patch_keys = parts
            .agent_resource_updates
            .keys()
            .try_fold(0usize, |total, key| add(total, key.len()))?;
        // The patch map outlives the temporary source events. Its inline
        // stock headers, keys and nodes need a separate owner until install;
        // per-payer fees below cover the stock's child trees themselves.
        let patch_nodes = requested_btree_bytes::<String, CommandAgentResourceUpdate>(changes)
            .ok_or(PagedActionError::Invalid("command patch nodes"))?;
        let temporary = ctx.memory_budget().reserve(
            add(
                add(patch_nodes, patch_keys)?,
                mul(changes, size_of::<MemoryReservation>())?,
            )?,
            MemoryClass::Ordinary,
        )?;
        let mut values = BTreeMap::new();
        for key in previous.agent_values.keys() {
            if world.state.agents.contains_key(key) {
                values.insert(key.clone(), None);
            }
        }
        for key in parts.agent_resource_updates.keys() {
            if !world.state.agents.contains_key(key) {
                return Err(PagedActionError::Invalid("command resource payer"));
            }
            if !values.contains_key(key) {
                values.insert(key.clone(), None);
            }
        }
        let mut fees = Vec::with_capacity(changes);
        if fees.capacity() > changes {
            return Err(PagedActionError::Invalid("command fee Vec capacity"));
        }
        for update in parts.agent_resource_updates.values() {
            ctx.charge_work(1, 0)?;
            // Pinned std removal can retain the empty root leaf. The closed
            // Data/Electricity stock fits one leaf even after both debits;
            // logical length zero cannot prove that its backing has died.
            let bytes = requested_btree_bytes::<ResourceKind, i64>(
                update.resources.amounts.len().max(1),
            )
            .ok_or(PagedActionError::Invalid("command resource nodes"))?;
            fees.push(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?);
        }
        if let Some(mut event_fee) = parts.event_fee.take() {
            parts
                .fee
                .merge(&mut event_fee)
                .map_err(PagedActionError::Invalid)?;
        }
        let events = StageOwnedEvents::from_prepared(parts.events, parts.fee);
        Ok((
            Self {
                module_states,
                cache: parts.module_cache,
                visuals: parts.module_visual_entities,
                schedule: parts.module_tick_schedule,
                resources: parts.resource_updates,
                agents: parts.agent_resource_updates,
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
        previous.visual_extent = world.state.module_visual_entities.len();
        previous.visuals = Some(self.visual_fee);
        world.module_tick_schedule = self.schedule;
        previous.schedule = Some(self.schedule_fee);
        world.state.resources = self.resources;
        previous.resources = Some(self.resource_fee);
        for (id, fee) in std::mem::take(&mut previous.agent_values) {
            if let Some(slot) = self.agent_values.get_mut(&id) {
                *slot = fee;
            } else {
                // Preparation observed that this agent was already removed
                // from the immutable base. Its old stock has actually died.
                drop(fee);
            }
        }
        for ((id, update), fee) in self.agents.into_iter().zip(self.agent_fees) {
            let cell = world
                .state
                .agents
                .get_mut(&id)
                .expect("prepared command payer");
            cell.state.resources = update.resources;
            cell.last_active = update.last_active;
            *self
                .agent_values
                .get_mut(&id)
                .expect("prepared payer fee slot") = Some(fee);
        }
        previous.agent_values = self.agent_values;
        previous.agent_slots = Some(self.slots_fee);
    }
}

/// Legacy JSON commitments share the original three hashes. Neither entry
/// point grants the remaining Hot body an owned-memory qualification.
pub(super) fn command_state_root<C: FnMut() -> bool>(
    world: &World,
    parts: &IndexedCommandParts,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>, PagedActionError> {
    use oasis7_world_state::state::{CommandStateOverlay, WorldStateProjection};
    ctx.contribute(|ctx| {
        let validation = World::admit_state_rotation_validation(&world.state, ctx, 2, 1)
            .map_err(super::super::effects::stage_error)?;
        let projection = WorldStateProjection::borrowed(validation.state())
            .with_command_overlay(CommandStateOverlay {
                module_states: &parts.module_states,
                resources: &parts.resource_updates,
                agents: &parts.agent_updates,
            })
            .with_module_visual_entities_overlay(&parts.module_visual_entities)
            .with_command_agent_resources(&parts.agent_resource_updates);
        let result = hash_projection(world, &projection, ctx);
        validation
            .finish(result)
            .map_err(super::super::effects::stage_error)
    })
}
/// The consuming replay candidate uses this exact kernel with its real World;
/// no empty command projection, second World, or bare legacy hash is created.
pub(in crate::world) fn plain_state_root<C: FnMut() -> bool>(
    world: &World,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>, crate::world::effect_event_stage::StageError> {
    use oasis7_world_state::state::WorldStateProjection;
    // Both callers already own the real ctx/TX contribution frame. Return the
    // original paid codec error while that frame is still healthy so the TC
    // caller can preserve the legacy drift wrapping before the frame latches.
    let validation = World::admit_state_rotation_validation(&world.state, ctx, 2, 1)?;
    let projection = WorldStateProjection::borrowed(validation.state());
    let result = hash_projection(world, &projection, ctx);
    validation.finish(result)
}

fn hash_projection<C: FnMut() -> bool>(
    world: &World,
    projection: &oasis7_world_state::state::WorldStateProjection<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>, crate::world::effect_event_stage::StageError> {
    hash_projection_with_configuration(&world.manifest, &world.policies, projection, ctx)
}

pub(in crate::world) fn hash_projection_with_configuration<C: FnMut() -> bool>(
    manifest_source: &crate::Manifest,
    policies: &crate::PolicySet,
    projection: &oasis7_world_state::state::WorldStateProjection<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>, crate::world::effect_event_stage::StageError> {
    use crate::world::effect_event_stage::StageError;
    use oasis7_world_state::codec::StateRootProjection;
    use oasis7_world_state::util::{JsonHashWorkErrorV1, hash_json_with_work_v1};
    // These three concrete serializers are the only inputs. The rotation
    // holder above separately pays their actual retained-history validation.
    fn hash<T: serde::Serialize + ?Sized, C: FnMut() -> bool>(
        value: &T,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<String>, StageError> {
        let fee = ctx.memory_budget().reserve(128, MemoryClass::Ordinary)?;
        // Prepay the source-field scan before serde_json searches for escapes.
        // The original serializer retains the acceptance/error verdict.
        let _walk_complete =
            oasis7_client_api::world_service_correlation::prepay_json_source_scan_v1(
                value,
                &mut |visits, bytes| ctx.charge_work(visits, bytes),
            )?;
        let value =
            hash_json_with_work_v1(value, &mut |v, b| ctx.charge_work(v, b)).map_err(|error| {
                match error {
                    JsonHashWorkErrorV1::Work(error) => StageError::Control(error),
                    JsonHashWorkErrorV1::Codec(error) => StageError::World(error.into()),
                }
            })?;
        Ok(fee.retain(value))
    }
    let manifest = hash(manifest_source, ctx)?;
    let policy = hash(policies, ctx)?;
    hash(
        &StateRootProjection {
            state: projection,
            manifest_hash: &manifest,
            policy_hash: &policy,
        },
        ctx,
    )
}

#[cfg(test)]
#[path = "paged_command_fields_tests.rs"]
mod tests;
