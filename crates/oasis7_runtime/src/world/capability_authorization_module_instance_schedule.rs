//! Private Stage schedule preparation. Financial admission precedes BTree
//! mutation; this is not the final durable/zero-allocation installation seam.
use super::*;
use crate::world::module_tick_runtime::{
    MODULE_SCHEDULE_RECORD_MISSING, prepare_module_instance_schedule_with,
};
use crate::world::paged_actions::PagedActionError;
use crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{cell::RefCell, mem::size_of};
type Result<T> = std::result::Result<T, PagedActionError>;
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b)
        .ok_or(PagedActionError::Invalid("instance schedule size"))
}
fn tree(n: usize) -> Result<usize> {
    requested_btree_bytes::<String, u64>(n)
        .ok_or(PagedActionError::Invalid("instance schedule tree"))
}
fn lookup<C: FnMut() -> bool>(
    n: usize,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let visits = (usize::BITS - n.max(1).leading_zeros()) as usize * 12 + 12;
    ctx.charge_work(
        visits as u64,
        visits
            .checked_mul(key.len())
            .and_then(|n| n.checked_mul(2))
            .ok_or(PagedActionError::Invalid("instance schedule lookup"))? as u64,
    )?;
    Ok(())
}
pub(in crate::world) struct PreparedModuleInstanceSchedule {
    key: Option<String>,
    next: Option<u64>,
    stage: usize,
    event_id: u64,
    event_era: u64,
    time: u64,
    count: usize,
    previous: Option<u64>,
    replacement: MemoryReservation,
    _temporary: MemoryReservation,
}
impl PreparedModuleInstanceSchedule {
    pub(in crate::world) fn apply(mut self, stage: &mut TrustedCommandStage<'_>) {
        // Whole owner survives invariant checks; errors cannot retire key fee
        // before its backing. Only the same append's precheck/apply may use it.
        assert_eq!(self.stage, stage as *const _ as usize);
        assert_eq!(
            (self.event_id, self.event_era, self.time),
            (stage.next_event_id, stage.next_event_id_era, stage.now)
        );
        assert_eq!(self.count, stage.module_tick_schedule.len());
        let key = self.key.as_ref().expect("prepared schedule key");
        assert_eq!(self.previous, stage.module_tick_schedule.get(key).copied());
        let key = self.key.take().expect("prepared schedule key");
        let old = std::mem::replace(
            &mut stage
                .indexed_seed_fees
                .as_mut()
                .expect("prepared schedule fee")
                .schedule,
            self.replacement,
        );
        match self.next {
            Some(time) => {
                stage.module_tick_schedule.insert(key, time);
            }
            None => {
                stage.module_tick_schedule.remove(&key);
                drop(key);
            }
        }
        drop(old);
    }
}
impl TrustedCommandStage<'_> {
    #[cfg(test)]
    pub(in crate::world) fn indexed_module_tick_schedule_for_test(&self) -> &BTreeMap<String, u64> {
        &self.module_tick_schedule
    }

    /// Call at the original schedule phase, after fee/instance/material/freeze.
    pub(in crate::world) fn prepare_indexed_module_instance_schedule<R, W, C>(
        &self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        modules: ModuleReadView<'_>,
        event: &crate::DomainEvent,
        maximum: usize,
    ) -> Result<Option<PreparedModuleInstanceSchedule>>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.check_indexed_control(io)?;
        io.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    let fees = self
                        .indexed_seed_fees
                        .as_ref()
                        .ok_or(PagedActionError::Invalid("instance schedule funding"))?;
                    if !fees.schedule.uses_budget(ctx.memory_budget()) {
                        return Err(PagedActionError::Invalid("instance schedule pool"));
                    }
                    let loan = RefCell::new(ctx);
                    let mut work = |v, b| {
                        loan.borrow_mut()
                            .charge_work(v, b)
                            .map_err(PagedActionError::from)
                    };
                    let selected = prepare_module_instance_schedule_with(
                        event,
                        self.now,
                        |module, version, _| {
                            let mut ctx = loan.borrow_mut();
                            let length = add(add(module.len(), 1)?, version.len())?;
                            let peak = length
                                .max(8)
                                .checked_mul(3)
                                .ok_or(PagedActionError::Invalid("schedule record key"))?;
                            ctx.charge_work(8, peak as u64)?;
                            let _key_fee = ctx
                                .memory_budget()
                                .reserve(add(size_of::<String>(), peak)?, MemoryClass::Ordinary)?;
                            let key = crate::ModuleRegistry::record_key(module, version);
                            if let Some(record) = modules.record(&key, &mut **ctx)? {
                                Ok(&record.manifest)
                            } else {
                                Err(construct_module_business_error(
                                    ModuleBusinessErrorParts::ModuleChangeInvalid {
                                        prefix: MODULE_SCHEDULE_RECORD_MISSING,
                                        value: &key,
                                    },
                                    &mut ctx,
                                )?
                                .into_fatal())
                            }
                        },
                        &mut work,
                    )?;
                    drop(work);
                    let ctx = loan.into_inner();
                    let Some((key, next)) = selected else {
                        return Ok(None);
                    };
                    lookup(self.module_tick_schedule.len(), key, ctx)?;
                    let old = self.module_tick_schedule.get_key_value(key);
                    let mut key_bytes = 0usize;
                    let n = self.module_tick_schedule.len();
                    ctx.charge_work(n as u64 * 2 + 1, 0)?;
                    for id in self.module_tick_schedule.keys() {
                        ctx.charge_work(1, size_of::<String>() as u64)?;
                        key_bytes = add(key_bytes, id.capacity())?;
                    }
                    let count = if old.is_some() {
                        n
                    } else if next.is_some() {
                        add(n, 1)?
                    } else {
                        n
                    };
                    let count = if old.is_some() && next.is_none() {
                        count - 1
                    } else {
                        count
                    };
                    if let Some((id, _)) = old {
                        if next.is_none() {
                            key_bytes = key_bytes
                                .checked_sub(id.capacity())
                                .ok_or(PagedActionError::Invalid("schedule old key"))?;
                        }
                        ctx.charge_work(1, id.capacity() as u64)?;
                    } else if next.is_some() {
                        key_bytes = add(key_bytes, key.len())?;
                    }
                    // Admit future lookup/insert/delete plus old/new key destruction.
                    // Source assertion get and the eventual insert/remove
                    // perform separate future searches in this private map.
                    lookup(add(n, 1)?, key, ctx)?;
                    lookup(add(n, 1)?, key, ctx)?;
                    ctx.charge_work(
                        4,
                        add(
                            add(size_of::<PreparedModuleInstanceSchedule>(), key.len())?,
                            tree(add(n, 1)?)?,
                        )? as u64,
                    )?;
                    let retained = add(tree(count.max(1))?, key_bytes)?;
                    let temporary = add(size_of::<PreparedModuleInstanceSchedule>(), key.len())?;
                    if add(retained, temporary)? > maximum {
                        return Err(PagedActionError::Invalid("instance schedule maximum"));
                    }
                    let replacement = ctx
                        .memory_budget()
                        .reserve(retained, MemoryClass::Ordinary)?;
                    let temporary = ctx
                        .memory_budget()
                        .reserve(temporary, MemoryClass::Ordinary)?;
                    let owned = key.to_owned();
                    Ok(Some(PreparedModuleInstanceSchedule {
                        key: Some(owned),
                        next,
                        stage: self as *const _ as usize,
                        event_id: self.next_event_id,
                        event_era: self.next_event_id_era,
                        time: self.now,
                        count: n,
                        previous: old.map(|(_, v)| *v),
                        replacement,
                        _temporary: temporary,
                    }))
                })
            })
        })
    }
}
#[cfg(test)]
#[path = "capability_authorization_module_instance_schedule_tests.rs"]
mod tests;
