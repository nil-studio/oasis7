//! Concrete owned seeds for the indexed command stage. This admits the new
//! copies, not the external sandbox output or the old Hot World allocation.
use super::command_control::CommandEffectBackend;
use super::*;
use oasis7_proto::memory_budget::{MemoryReservation, requested_btree_bytes};
use std::mem::size_of;

type Result<T> = std::result::Result<T, WorldError>;
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or(WorldError::JournalMismatch)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or(WorldError::JournalMismatch)
}
fn tree<K, V>(n: usize) -> Result<usize> {
    requested_btree_bytes::<K, V>(n).ok_or(WorldError::JournalMismatch)
}
fn text(io: &dyn CommandEffectBackend, value: &str, depth: usize) -> Result<usize> {
    io.charge_work_at_depth(1, value.len() as u64, depth)?;
    Ok(value.len())
}
fn visual(io: &dyn CommandEffectBackend, value: &ModuleVisualEntity) -> Result<usize> {
    use oasis7_agent_api::world_entity::ModuleVisualAnchor;
    let ModuleVisualEntity {
        entity_id,
        module_id,
        kind,
        label,
        anchor,
    } = value;
    let mut bytes = 0;
    for value in [entity_id, module_id, kind] {
        bytes = add(bytes, text(io, value, 2)?)?;
    }
    if let Some(value) = label {
        bytes = add(bytes, text(io, value, 2)?)?;
    }
    match anchor {
        ModuleVisualAnchor::Agent { agent_id } => bytes = add(bytes, text(io, agent_id, 3)?)?,
        ModuleVisualAnchor::Location { location_id } => {
            bytes = add(bytes, text(io, location_id, 3)?)?
        }
        ModuleVisualAnchor::Absolute { pos: _ } => io.charge_work_at_depth(4, 0, 3)?,
    }
    Ok(bytes)
}

// Values precede the fee, including on a failed constructor/unwind. Stage
// transfers the fee before its infallible field moves, then keeps it last.
pub(super) struct CommandSeed {
    pub cache: oasis7_wasm_abi::ModuleCache,
    pub visuals: BTreeMap<String, ModuleVisualEntity>,
    pub schedule: BTreeMap<String, WorldTime>,
    pub fee: MemoryReservation,
}
impl CommandSeed {
    pub(super) fn new(base: &World, io: &dyn CommandEffectBackend) -> Result<Self> {
        let n = base.module_cache.len();
        for count in [
            n,
            base.state.module_visual_entities.len(),
            base.module_tick_schedule.len(),
        ] {
            let visits = mul(count, 2)?
                .checked_add(1)
                .ok_or(WorldError::JournalMismatch)?;
            io.charge_work_at_depth(
                u64::try_from(visits).map_err(|_| WorldError::JournalMismatch)?,
                0,
                1,
            )?;
        }
        // The actual cache owns three BTree maps. The iterator does not clone
        // an Arc or touch recency; cloning below preserves all three maps and
        // the next-recency counter rather than reconstructing their contents.
        let mut bytes = size_of::<Self>();
        bytes = add(bytes, tree::<String, ModuleArtifact>(n)?)?;
        bytes = add(bytes, tree::<String, u128>(n)?)?;
        bytes = add(bytes, tree::<u128, String>(n)?)?;
        for (key, artifact) in base.module_cache.iter() {
            bytes = add(bytes, mul(text(io, key, 2)?, 3)?)?;
            bytes = add(bytes, text(io, &artifact.wasm_hash, 2)?)?;
            // The cloned cache retains the artifact Arc through installation.
            // Charge its byte allocation as well as the two Arc counters;
            // do not assume that a shared Hot reference pays a new owner.
            bytes = add(bytes, add(artifact.bytes.len(), 2 * size_of::<usize>())?)?;
            io.charge_work_at_depth(1, artifact.bytes.len() as u64, 2)?;
        }
        bytes = add(
            bytes,
            tree::<String, ModuleVisualEntity>(base.state.module_visual_entities.len())?,
        )?;
        for (key, value) in &base.state.module_visual_entities {
            bytes = add(bytes, add(text(io, key, 1)?, visual(io, value)?)?)?;
        }
        bytes = add(
            bytes,
            tree::<String, WorldTime>(base.module_tick_schedule.len())?,
        )?;
        for key in base.module_tick_schedule.keys() {
            bytes = add(bytes, text(io, key, 1)?)?;
        }
        let fee = io.reserve_owned(bytes)?;
        Ok(Self {
            cache: base.module_cache.clone(),
            visuals: base.state.module_visual_entities.clone(),
            schedule: base.module_tick_schedule.clone(),
            fee,
        })
    }
}

/// Prepared command values only. No borrowed World, independent journal
/// candidate, control projection, authorization grant, or seal is embedded.
pub(in crate::world) struct IndexedCommandParts {
    pub module_cache: oasis7_wasm_abi::ModuleCache,
    pub module_states: BTreeMap<String, Vec<u8>>,
    pub module_visual_entities: BTreeMap<String, ModuleVisualEntity>,
    pub agent_updates: BTreeMap<String, super::super::super::agent_cell::AgentCell>,
    pub resource_updates: BTreeMap<ResourceKind, i64>,
    pub module_tick_schedule: BTreeMap<String, WorldTime>,
    pub module_tick_routing_sample: Option<PreparedModuleTickRoutingSample>,
    pub next_intent_id: u64,
    pub next_intent_id_era: u64,
    pub events: Vec<WorldEvent>,
    pub fee: MemoryReservation,
}
impl<'a> TrustedCommandStage<'a> {
    pub(in crate::world) fn new_indexed(
        base: &'a World,
        backend: &'a dyn CommandEffectBackend,
    ) -> Result<Self> {
        let CommandSeed {
            cache,
            visuals,
            schedule,
            fee,
        } = CommandSeed::new(base, backend)?;
        Ok(Self {
            base,
            base_head: None,
            module_cache: cache,
            module_cache_additions: Vec::new(),
            module_states: BTreeMap::new(),
            module_visual_entities: visuals,
            agent_updates: BTreeMap::new(),
            resource_updates: BTreeMap::new(),
            control: CommandControl::indexed(backend),
            next_event_id: base.next_event_id,
            next_event_id_era: base.next_event_id_era,
            next_intent_id: base.next_intent_id,
            next_intent_id_era: base.next_intent_id_era,
            events: Vec::new(),
            module_tick_schedule: schedule,
            module_tick_routing_sample: None,
            indexed_allocations: Some(fee),
        })
    }
    pub(in crate::world) fn into_indexed_parts(self) -> Result<IndexedCommandParts> {
        if self.base_head.is_some() {
            return Err(WorldError::JournalMismatch);
        }
        Ok(IndexedCommandParts {
            module_cache: self.module_cache,
            module_states: self.module_states,
            module_visual_entities: self.module_visual_entities,
            agent_updates: self.agent_updates,
            resource_updates: self.resource_updates,
            module_tick_schedule: self.module_tick_schedule,
            module_tick_routing_sample: self.module_tick_routing_sample,
            next_intent_id: self.next_intent_id,
            next_intent_id_era: self.next_intent_id_era,
            events: self.events,
            fee: self
                .indexed_allocations
                .ok_or(WorldError::JournalMismatch)?,
        })
    }
}
