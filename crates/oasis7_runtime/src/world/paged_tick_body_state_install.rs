//! Private dynamic BodyState transport; all fallible work precedes installation.
use super::*;

type Result<T> = std::result::Result<T, PagedActionError>;
fn arithmetic() -> PagedActionError {
    PagedActionError::Invalid("tick body state install arithmetic")
}
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(arithmetic)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(arithmetic)
}
fn amount(n: usize) -> Result<u64> {
    u64::try_from(n).map_err(|_| arithmetic())
}

#[derive(Default)]
pub(super) struct BodyStateAllocations {
    entries: Vec<(String, Option<MemoryReservation>)>,
    // Only metadata, never a synthetic fee for an old Hot graph.
    _structure: Option<MemoryReservation>,
}
struct BodySlot {
    value: Option<AgentBodyState>,
    fee: MemoryReservation,
}
pub(super) struct PreparedBodyStates {
    rows: Vec<(usize, BodySlot)>,
    next: BodyStateAllocations,
    // One old metadata slot per sorted union row, and registration resets.
    old_positions: Vec<Option<usize>>,
    resets: Vec<bool>,
    _rows_fee: MemoryReservation,
    _positions_fee: MemoryReservation,
    _resets_fee: MemoryReservation,
    _holder: MemoryReservation,
}

// Three actual sorted sources, no copied inventory and no second tree.
fn merged_keys<C: FnMut() -> bool>(
    source: &AgentRows<'_>,
    previous: &BodyStateAllocations,
    ctx: &mut ControlPageContext<'_, C>,
    mut accept: impl FnMut(&str, &mut ControlPageContext<'_, C>) -> Result<()>,
) -> Result<()> {
    let mut old = previous.entries.iter().peekable();
    let mut changed = source.body_states.keys().peekable();
    let mut registered = source.registered.keys().peekable();
    loop {
        ctx.charge_work(4, 0)?;
        let candidates = [
            old.peek().copied().map(|v| v.0.as_str()),
            changed.peek().copied().map(|v| v.as_str()),
            registered.peek().copied().map(|v| v.as_str()),
        ];
        let mut key: Option<&str> = None;
        // Three array nexts plus terminal, and each Option inner iterator's
        // yield/terminal. This is independent of source peek/advance work.
        ctx.charge_work(12, 0)?;
        for candidate in candidates.into_iter().flatten() {
            ctx.charge_work(1, 0)?;
            if let Some(current) = key {
                ctx.charge_work(1, amount(add(current.len(), candidate.len())?)?)?;
                if candidate < current {
                    key = Some(candidate);
                }
            } else {
                key = Some(candidate);
            }
        }
        let Some(key) = key else {
            break;
        };
        accept(key, ctx)?;
        // A second actual array iterator, including its terminal next.
        ctx.charge_work(4, 0)?;
        for (index, candidate) in candidates.into_iter().enumerate() {
            ctx.charge_work(1, 0)?;
            if let Some(candidate) = candidate {
                ctx.charge_work(1, amount(add(candidate.len(), key.len())?)?)?;
                if candidate == key {
                    match index {
                        0 => {
                            old.next();
                        }
                        1 => {
                            changed.next();
                        }
                        _ => {
                            registered.next();
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

// Both physical key allocations are retired by the consuming update loop.
fn pay_update_key_drop<C: FnMut() -> bool>(
    id: &String,
    update_key: &String,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    // Metadata access and future destruction are independent of lookup/copy.
    ctx.charge_work(2, amount(mul(2, size_of::<String>())?)?)?;
    let bytes = add(id.capacity(), update_key.capacity())?;
    ctx.charge_work(2, amount(bytes)?)?;
    Ok(())
}

impl PreparedBodyStates {
    pub(super) fn prepare<C: FnMut() -> bool>(
        source: &mut AgentRows<'_>,
        previous: &BodyStateAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<Self>> {
        ctx.contribute(|ctx| Self::prepare_inner(source, previous, ctx))
    }
    fn prepare_inner<C: FnMut() -> bool>(
        source: &mut AgentRows<'_>,
        previous: &BodyStateAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<Self>> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        if source.body_states.is_empty() && source.registered.is_empty() {
            return Ok(None);
        }
        if previous
            ._structure
            .as_ref()
            .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(PagedActionError::Invalid("tick body state ledger pool"));
        }
        let mut count = 0;
        let mut keys = 0;
        let mut longest = 0;
        merged_keys(source, previous, ctx, |key, _| {
            count = add(count, 1)?;
            keys = add(keys, key.len())?;
            longest = longest.max(key.len());
            Ok(())
        })?;
        let structure_bytes = add(
            mul(count, size_of::<(String, Option<MemoryReservation>)>())?,
            keys,
        )?;
        let rows_bytes = mul(source.body_states.len(), size_of::<(usize, BodySlot)>())?;
        let positions_bytes = mul(count, size_of::<Option<usize>>())?;
        let resets_bytes = mul(count, size_of::<bool>())?;
        ctx.charge_work(
            amount(add(count, source.body_states.len())?)?,
            amount(add(
                add(structure_bytes, rows_bytes)?,
                add(positions_bytes, resets_bytes)?,
            )?)?,
        )?;
        let holder = ctx
            .memory_budget()
            .reserve(size_of::<Self>(), MemoryClass::Ordinary)?;
        let structure = ctx
            .memory_budget()
            .reserve(structure_bytes, MemoryClass::Ordinary)?;
        let rows_fee = ctx
            .memory_budget()
            .reserve(rows_bytes, MemoryClass::Ordinary)?;
        let positions_fee = ctx
            .memory_budget()
            .reserve(positions_bytes, MemoryClass::Ordinary)?;
        let resets_fee = ctx
            .memory_budget()
            .reserve(resets_bytes, MemoryClass::Ordinary)?;
        let mut entries = Vec::with_capacity(count);
        let mut old_positions = Vec::with_capacity(count);
        let mut resets = Vec::with_capacity(count);
        let mut rows = Vec::with_capacity(source.body_states.len());
        if entries.capacity() != count
            || old_positions.capacity() != count
            || resets.capacity() != count
            || rows.capacity() != source.body_states.len()
        {
            return Err(PagedActionError::Invalid("tick body state Vec capacity"));
        }
        merged_keys(source, previous, ctx, |key, ctx| {
            super::super::pay_lookup(previous.entries.len(), key, ctx)?;
            let position = previous
                .entries
                .binary_search_by(|(id, _)| id.as_str().cmp(key))
                .ok();
            if let Some(position) = position
                && previous.entries[position]
                    .1
                    .as_ref()
                    .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
            {
                return Err(PagedActionError::Invalid("tick body state graph pool"));
            }
            super::super::pay_lookup(source.registered.len(), key, ctx)?;
            let reset = source.registered.contains_key(key);
            ctx.charge_work(1, amount(key.len())?)?;
            entries.push((key.to_owned(), None));
            old_positions.push(position);
            resets.push(reset);
            Ok(())
        })?;
        let maximum_count = add(source.base.state.agents.len(), source.registered.len())?;
        ctx.charge_work(amount(add(mul(source.body_states.len(), 2)?, 2)?)?, 0)?;
        for (id, update) in &source.body_states {
            pay_update_key_drop(id, &update.key, ctx)?;
            if !update.fee.uses_budget(ctx.memory_budget())
                || !update._key_fee.uses_budget(ctx.memory_budget())
                || !update.value.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("tick body state update pool"));
            }
            if source.read(id, ctx)?.is_none() {
                return Err(PagedActionError::Invalid("tick body state target"));
            }
            // This is the graph that will actually be replaced after registration.
            super::super::pay_lookup(source.registered.len(), id, ctx)?;
            let original = if let Some(cell) = source.registered.get(id) {
                &cell.value.cell().state.body_state
            } else {
                super::super::pay_lookup(source.base.state.agents.len(), id, ctx)?;
                &source
                    .base
                    .state
                    .agents
                    .get(id)
                    .expect("validated body target")
                    .state
                    .body_state
            };
            ctx.visit_tick_body_state_drop_source(original, 0)?;
            super::super::pay_lookup(maximum_count, id, ctx)?;
            super::super::pay_lookup(entries.len(), id, ctx)?;
            ctx.charge_work(2, size_of::<AgentBodyState>() as u64)?;
        }
        // Admit metadata transport/destruction and every install next/inline move.
        let future = add(
            add(previous.entries.len(), count)?,
            source.body_states.len(),
        )?;
        let future_bytes = add(
            mul(future, size_of::<(String, Option<MemoryReservation>)>())?,
            mul(previous.entries.len(), longest)?,
        )?;
        ctx.charge_work(amount(add(mul(future, 4)?, 3)?)?, amount(future_bytes)?)?;
        for (id, mut update) in std::mem::take(&mut source.body_states) {
            update.key = id;
            // The position lookup above was admitted independently of read.
            let position = entries
                .binary_search_by(|(key, _)| key.cmp(&update.key))
                .expect("prepared body metadata");
            let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            let mut slot = BodySlot {
                value: None,
                fee: marker,
            };
            update
                .value
                .prepare_into_slot(&mut slot.value, &mut slot.fee)?;
            rows.push((position, slot));
        }
        drop(std::mem::take(&mut source.body_state_structure));
        Ok(Some(Self {
            rows,
            next: BodyStateAllocations {
                entries,
                _structure: Some(structure),
            },
            old_positions,
            resets,
            _rows_fee: rows_fee,
            _positions_fee: positions_fee,
            _resets_fee: resets_fee,
            _holder: holder,
        }))
    }

    pub(super) fn install(self, world: &mut World, previous: &mut BodyStateAllocations) {
        let Self {
            _holder,
            _rows_fee,
            _positions_fee,
            _resets_fee,
            old_positions,
            resets,
            mut next,
            rows,
        } = self;
        let mut old = std::mem::take(&mut previous.entries)
            .into_iter()
            .enumerate();
        for ((_, destination), (position, reset)) in next
            .entries
            .iter_mut()
            .zip(old_positions.into_iter().zip(resets))
        {
            if let Some(position) = position {
                let (actual, (key, fee)) = old.next().expect("prepared old body funding");
                assert_eq!(actual, position);
                drop(key);
                if reset {
                    drop(fee);
                } else {
                    *destination = fee;
                }
            }
        }
        assert!(old.next().is_none());
        drop(old);
        for (position, slot) in rows {
            let (id, funding) = &mut next.entries[position];
            let cell = world
                .state
                .agents
                .get_mut(id)
                .expect("prepared dynamic body target");
            // Keep the complete slot (value before fee) alive through the
            // invariant check, including an unwind before taking the value.
            let mut slot = slot;
            let value = slot.value.take().expect("prepared dynamic body state");
            let old_state = std::mem::replace(&mut cell.state.body_state, value);
            drop(old_state);
            drop(funding.take());
            *funding = Some(slot.fee);
        }
        // Every old metadata key/buffer dies before its structure reservation.
        let old_metadata = std::mem::replace(previous, next);
        drop(old_metadata);
    }
}

#[cfg(test)]
#[path = "paged_tick_body_state_install_tests.rs"]
mod tests;
