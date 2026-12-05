//! Visual mutations use the shared borrowed AgentAPI parser. No Cold error
//! path invokes the legacy Hot Serde diagnostic adapter.
use super::*;
use oasis7_agent_api::module_visual::{
    ModuleVisualAnchorRef, ModuleVisualMutation, ModuleVisualMutationRef, VisualParseDetail,
    VisualParseError, parse_module_visual_emit_borrowed,
};
use oasis7_proto::memory_budget::requested_btree_bytes;
use std::fmt::{self, Write};
fn add(a: usize, b: usize) -> Result<usize, WorldError> {
    a.checked_add(b).ok_or(WorldError::JournalMismatch)
}
fn lookup(io: &dyn CommandEffectBackend, n: usize, key: &str) -> Result<(), WorldError> {
    let height = usize::BITS as usize - n.max(1).leading_zeros() as usize;
    let probes = (height + 2)
        .checked_mul(12)
        .ok_or(WorldError::JournalMismatch)?;
    io.charge_work_at_depth(
        probes as u64,
        probes
            .checked_mul(key.len())
            .and_then(|v| v.checked_mul(2))
            .ok_or(WorldError::JournalMismatch)? as u64,
        2,
    )
}
struct Count(usize);
impl fmt::Write for Count {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0 = self.0.checked_add(s.len()).ok_or(fmt::Error)?;
        Ok(())
    }
}
struct Text {
    value: String,
    maximum: usize,
}
impl fmt::Write for Text {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self
            .value
            .len()
            .checked_add(s.len())
            .is_none_or(|n| n > self.maximum)
        {
            return Err(fmt::Error);
        }
        self.value.push_str(s);
        Ok(())
    }
}
fn message(
    io: &dyn CommandEffectBackend,
    maximum: usize,
    args: fmt::Arguments<'_>,
    make: fn(String) -> WorldError,
) -> Result<WorldError, WorldError> {
    io.charge_work_at_depth(
        2,
        maximum.checked_mul(2).ok_or(WorldError::JournalMismatch)? as u64,
        2,
    )?;
    let mut count = Count(0);
    count
        .write_fmt(args)
        .map_err(|_| WorldError::JournalMismatch)?;
    if count.0 > maximum {
        return Err(WorldError::JournalMismatch);
    }
    let fee = io.reserve_owned(add(count.0, std::mem::size_of::<WorldError>())?)?;
    let mut text = Text {
        value: String::with_capacity(count.0),
        maximum: count.0,
    };
    text.write_fmt(args)
        .map_err(|_| WorldError::JournalMismatch)?;
    Ok(io.retain_world_error(make(text.value), fee))
}
fn entity_bytes(value: &ModuleVisualEntity) -> Result<usize, WorldError> {
    let ModuleVisualEntity {
        entity_id,
        module_id,
        kind,
        label,
        anchor,
    } = value;
    let mut n = add(entity_id.len(), add(module_id.len(), kind.len())?)?;
    n = add(n, label.as_ref().map_or(0, String::len))?;
    match anchor {
        oasis7_agent_api::world_entity::ModuleVisualAnchor::Agent { agent_id } => {
            n = add(n, agent_id.len())?
        }
        oasis7_agent_api::world_entity::ModuleVisualAnchor::Location { location_id } => {
            n = add(n, location_id.len())?
        }
        oasis7_agent_api::world_entity::ModuleVisualAnchor::Absolute { pos: _ } => {}
    }
    Ok(n)
}
impl TrustedCommandStage<'_> {
    pub(super) fn apply_indexed_visual_event(
        &mut self,
        event: &oasis7_wasm_abi::ModuleEmitEvent,
    ) -> Result<(), WorldError> {
        let CommandControl::Indexed(io) = self.control else {
            return Err(WorldError::JournalMismatch);
        };
        let fee = &mut self
            .indexed_seed_fees
            .as_mut()
            .ok_or(WorldError::JournalMismatch)?
            .visuals;
        apply_paid_visual_event(
            self.base,
            self.base.state.time,
            event,
            io,
            &mut PaidVisualTarget {
                entities: &mut self.module_visual_entities,
                extent: &mut self.indexed_visual_extent,
                fee,
            },
        )
    }
}

/// Admit the actual existing projection before its first consuming replay
/// mutation. Remaining legacy spare capacity retains its old Hot contract;
/// this is requested-layout credit, not a new claim about the whole process.
pub(in crate::world) fn admit_visual_target(
    values: &BTreeMap<String, ModuleVisualEntity>,
    io: &dyn CommandEffectBackend,
) -> Result<oasis7_proto::memory_budget::MemoryReservation, WorldError> {
    // This also performs the backend's one real allocator qualification before
    // iterating any old graph; no caller-supplied heap receipt is accepted.
    let mut fee = io.reserve_owned(0)?;
    io.charge_work_at_depth(1, 0, 2)?;
    let tree = requested_btree_bytes::<String, ModuleVisualEntity>(values.len())
        .ok_or(WorldError::JournalMismatch)?;
    let mut nodes = io.reserve_owned(tree)?;
    fee.merge(&mut nodes)
        .map_err(|_| WorldError::JournalMismatch)?;
    for (key, value) in values {
        io.charge_work_at_depth(8, 0, 5)?;
        let bytes = add(key.len(), entity_bytes(value)?)?;
        io.charge_work_at_depth(1, bytes as u64, 5)?;
        let mut child = io.reserve_owned(bytes)?;
        fee.merge(&mut child)
            .map_err(|_| WorldError::JournalMismatch)?;
    }
    Ok(fee)
}

/// Borrowed mutable storage of the one visual projection. The caller retains
/// this credit until the corresponding graph is actually destroyed.
pub(in crate::world) struct PaidVisualTarget<'a> {
    pub(in crate::world) entities: &'a mut BTreeMap<String, ModuleVisualEntity>,
    pub(in crate::world) extent: &'a mut usize,
    pub(in crate::world) fee: &'a mut oasis7_proto::memory_budget::MemoryReservation,
}
pub(in crate::world) fn apply_paid_visual_event(
    base: &World,
    time: WorldTime,
    event: &oasis7_wasm_abi::ModuleEmitEvent,
    io: &dyn CommandEffectBackend,
    target: &mut PaidVisualTarget<'_>,
) -> Result<(), WorldError> {
    // Only GeoPos's three scalar Number conversions can create a parser
    // diagnostic; 2048 covers three bounded numeric-error String buffers plus the codec Box.
    let _diagnostic = io.reserve_owned(2048)?;
    let mutation = match parse_module_visual_emit_borrowed(event, &mut |v, b, d| {
        io.charge_work_at_depth(v, b, d + 2)
    }) {
        Ok(value) => value,
        Err(VisualParseError::Work(error)) => return Err(error),
        Err(error) => {
            let maximum = match &error {
                VisualParseError::Invalid {
                    detail: VisualParseDetail::Unknown(key),
                    ..
                } => add(key.len(), 256)?,
                VisualParseError::Invalid {
                    detail: VisualParseDetail::ModuleMismatch(a, b),
                    ..
                } => add(add(a.len(), b.len())?, 256)?,
                _ => 2048,
            };
            return Err(message(
                io,
                maximum,
                format_args!("{error}"),
                WorldError::Serde,
            )?);
        }
    };
    let Some(mutation) = mutation else {
        return Ok(());
    };
    match mutation {
        ModuleVisualMutationRef::Upsert(entity) => {
            match &entity.anchor {
                ModuleVisualAnchorRef::Agent(id) => {
                    if id.trim().is_empty() {
                        return Err(message(
                            io,
                            128,
                            format_args!(
                                "invalid anchor.agent_id module visual payload: anchor.agent_id is required"
                            ),
                            WorldError::Serde,
                        )?);
                    }
                    lookup(io, base.state.agents.len(), id)?;
                    if !base.state.agents.contains_key(*id) {
                        return Err(message(io, id.len(), format_args!("{id}"), |agent_id| {
                            WorldError::AgentNotFound { agent_id }
                        })?);
                    }
                }
                ModuleVisualAnchorRef::Location(id) => {
                    if id.trim().is_empty() {
                        return Err(message(
                            io,
                            128,
                            format_args!(
                                "invalid anchor.location_id module visual payload: anchor.location_id is required"
                            ),
                            WorldError::Serde,
                        )?);
                    }
                    let id = id.trim();
                    lookup(io, base.state.location_anchors.len(), id)?;
                    lookup(io, base.state.location_anchors.len(), id)?;
                    io.charge_work_at_depth(4, add(id.len(), 256)? as u64, 3)?;
                    let maximum = add(id.len(), 512)?
                        .checked_mul(2)
                        .ok_or(WorldError::JournalMismatch)?;
                    let fee = io.reserve_owned(add(maximum, std::mem::size_of::<WorldError>())?)?;
                    if let Err(error) = base.state.active_location_anchor_revision(id, time) {
                        return Err(io.retain_world_error(error, fee));
                    }
                }
                ModuleVisualAnchorRef::Absolute(_) => {}
            }
            lookup(io, target.entities.len(), entity.entity_id)?;
            let previous = target.entities.get(entity.entity_id);
            if let Some(old) = previous {
                io.charge_work_at_depth(
                    1,
                    add(old.module_id.len(), event.module_id.len())? as u64,
                    2,
                )?;
                if old.module_id != event.module_id.trim() {
                    return Err(message(
                        io,
                        add(add(entity.entity_id.len(), old.module_id.len())?, 128)?,
                        format_args!(
                            "module visual entity {} is owned by module {}",
                            entity.entity_id, old.module_id
                        ),
                        |reason| WorldError::ResourceBalanceInvalid { reason },
                    )?);
                }
            } else if target.entities.len() >= oasis7_world_state::state::MAX_MODULE_VISUAL_ENTITIES
            {
                return Err(message(
                    io,
                    128,
                    format_args!(
                        "module visual entity maximum of {} reached",
                        oasis7_world_state::state::MAX_MODULE_VISUAL_ENTITIES
                    ),
                    |reason| WorldError::ResourceBalanceInvalid { reason },
                )?);
            }
            let existed = previous.is_some();
            io.charge_work_at_depth(8, 0, 5)?;
            let retired = previous.map(entity_bytes).transpose()?.unwrap_or(0);
            let new_count = add(target.entities.len(), usize::from(!existed))?;
            let growth = if new_count > *target.extent {
                requested_btree_bytes::<String, ModuleVisualEntity>(new_count)
                    .and_then(|n| {
                        n.checked_sub(requested_btree_bytes::<String, ModuleVisualEntity>(
                            *target.extent,
                        )?)
                    })
                    .ok_or(WorldError::JournalMismatch)?
            } else {
                0
            };
            let mut children = add(
                entity.entity_id.len(),
                add(entity.module_id.len(), entity.kind.len())?,
            )?;
            children = add(children, entity.label.map_or(0, str::len))?;
            children = add(
                children,
                match &entity.anchor {
                    ModuleVisualAnchorRef::Agent(id) | ModuleVisualAnchorRef::Location(id) => {
                        id.len()
                    }
                    ModuleVisualAnchorRef::Absolute(_) => 0,
                },
            )?;
            let new_bytes = add(add(children, entity.entity_id.len())?, growth)?;
            io.charge_work_at_depth(8, new_bytes as u64, 5)?;
            let mut fee = io.reserve_owned(new_bytes)?;
            target
                .fee
                .merge(&mut fee)
                .map_err(|_| WorldError::JournalMismatch)?;
            let id = entity.entity_id;
            let ModuleVisualMutation::Upsert(value) =
                ModuleVisualMutationRef::Upsert(entity).into_owned()
            else {
                unreachable!()
            };
            let old = target.entities.insert(id.to_owned(), value);
            drop(old);
            // Equal-key insertion retains the original key and destroys
            // the passed key. Refund only after both old values are gone.
            let refund = add(retired, if existed { id.len() } else { 0 })?;
            let fee = target
                .fee
                .split(refund)
                .map_err(|_| WorldError::JournalMismatch)?;
            drop(fee);
            *target.extent = (*target.extent).max(new_count);
        }
        ModuleVisualMutationRef::Remove(id) => {
            lookup(io, target.entities.len(), id)?;
            let Some(old) = target.entities.get(id) else {
                return Err(message(
                    io,
                    add(id.len(), 128)?,
                    format_args!("module visual entity unknown: {id}"),
                    |reason| WorldError::ResourceBalanceInvalid { reason },
                )?);
            };
            io.charge_work_at_depth(
                1,
                add(old.module_id.len(), event.module_id.len())? as u64,
                2,
            )?;
            if old.module_id != event.module_id.trim() {
                return Err(message(
                    io,
                    add(add(id.len(), old.module_id.len())?, 128)?,
                    format_args!(
                        "module visual entity {id} is owned by module {}",
                        old.module_id
                    ),
                    |reason| WorldError::ResourceBalanceInvalid { reason },
                )?);
            }
            io.charge_work_at_depth(8, 0, 5)?;
            let refund = add(id.len(), entity_bytes(old)?)?;
            drop(target.entities.remove(id));
            let fee = target
                .fee
                .split(refund)
                .map_err(|_| WorldError::JournalMismatch)?;
            drop(fee);
            // Keep the structure high-water charge until the actual map
            // is destroyed, rather than pretending removal shrinks it.
        }
    }
    Ok(())
}
