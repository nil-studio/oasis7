//! Private Stage schedule preparation. Financial admission precedes BTree
//! mutation; this is not the final durable/zero-allocation installation seam.
use super::{CommandControl, CommandEffectBackend, IndexedCommandControl, TrustedCommandStage};
#[cfg(test)]
use crate::World;
use crate::world::module_tick_runtime::{
    MODULE_SCHEDULE_RECORD_MISSING, module_has_tick_subscription_with_work,
    prepare_module_instance_schedule_with, scan_due_module_ticks,
};
use crate::world::paged_actions::PagedActionError;
use crate::world::paged_actions::commands::authorization::tick::module_failure::{
    ModuleBusinessErrorParts, construct_module_business_error,
};
use crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView;
use crate::world::paged_actions::commands::authorization::tick::module_read_view::paid_module_record_key;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_world_state::control_page_cbor::ControlPageContext;
#[cfg(test)]
use std::collections::BTreeMap;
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

fn prepare_schedule_entry<C: FnMut() -> bool>(
    stage: &TrustedCommandStage<'_>,
    key: &str,
    next: Option<u64>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PreparedModuleInstanceSchedule> {
    lookup(stage.module_tick_schedule.len(), key, ctx)?;
    let old = stage.module_tick_schedule.get_key_value(key);
    let mut key_bytes = 0usize;
    let n = stage.module_tick_schedule.len();
    ctx.charge_work(n as u64 * 2 + 1, 0)?;
    for id in stage.module_tick_schedule.keys() {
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
    // Admit future lookup/insert/delete plus old/new key destruction. Source
    // assertion get and eventual insert/remove are distinct private searches.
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
    Ok(PreparedModuleInstanceSchedule {
        key: Some(owned),
        next,
        stage: stage as *const _ as usize,
        event_id: stage.next_event_id,
        event_era: stage.next_event_id_era,
        time: stage.now,
        count: n,
        previous: old.map(|(_, v)| *v),
        replacement,
        _temporary: temporary,
    })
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
        let same = matches!(
            self.control,
            CommandControl::Indexed(actual) if std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend)
        );
        io.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    if !same {
                        return Err(PagedActionError::Invalid(
                            "instance schedule Stage control mismatch",
                        ));
                    }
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
                            let key = paid_module_record_key(module, version, maximum, &mut ctx)?;
                            if let Some(record) = modules.record(key.as_str(), &mut **ctx)? {
                                Ok(&record.manifest)
                            } else {
                                Err(construct_module_business_error(
                                    ModuleBusinessErrorParts::ModuleChangeInvalid {
                                        prefix: MODULE_SCHEDULE_RECORD_MISSING,
                                        value: key.as_str(),
                                    },
                                    &mut ctx,
                                )?
                                .into_fatal())
                            }
                        },
                        &mut work,
                    )?;
                    let ctx = loan.into_inner();
                    let Some((key, next)) = selected else {
                        return Ok(None);
                    };
                    prepare_schedule_entry(self, key, next, maximum, ctx).map(Some)
                })
            })
        })
    }

    /// The original registry ModuleEvent updates its module-id schedule from
    /// the latest record's Tick subscription. This shares the exact same
    /// Stage map reservation/install primitive as lifecycle instance events.
    pub(in crate::world) fn prepare_indexed_module_event_schedule<R, W, C>(
        &self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        modules: ModuleReadView<'_>,
        event: &crate::ModuleEvent,
        maximum: usize,
    ) -> Result<Option<PreparedModuleInstanceSchedule>>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        use crate::ModuleEventKind;

        let same = matches!(
            self.control,
            CommandControl::Indexed(actual) if std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend)
        );
        io.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    if !same {
                        return Err(PagedActionError::Invalid(
                            "instance schedule Stage control mismatch",
                        ));
                    }
                    let fees = self
                        .indexed_seed_fees
                        .as_ref()
                        .ok_or(PagedActionError::Invalid("instance schedule funding"))?;
                    if !fees.schedule.uses_budget(ctx.memory_budget()) {
                        return Err(PagedActionError::Invalid("instance schedule pool"));
                    }
                    let selected = match &event.kind {
                        ModuleEventKind::RegisterModule { .. }
                        | ModuleEventKind::UpgradeModule { .. } => return Ok(None),
                        ModuleEventKind::DeactivateModule { module_id, .. } => {
                            Some((module_id.as_str(), None))
                        }
                        ModuleEventKind::ActivateModule {
                            module_id, version, ..
                        } => {
                            let record_key =
                                paid_module_record_key(module_id, version, maximum, ctx)?;
                            let Some(record) = modules.record(record_key.as_str(), ctx)? else {
                                return Err(construct_module_business_error(
                                    ModuleBusinessErrorParts::ModuleChangeInvalid {
                                        prefix: "module record missing ",
                                        value: record_key.as_str(),
                                    },
                                    ctx,
                                )?
                                .into_fatal());
                            };
                            let mut work = |visits, bytes| {
                                ctx.charge_work(visits, bytes)
                                    .map_err(PagedActionError::from)
                            };
                            let scheduled = module_has_tick_subscription_with_work(
                                &record.manifest,
                                &mut work,
                            )?;
                            Some((module_id.as_str(), scheduled.then_some(self.now)))
                        }
                    };
                    let Some((key, next)) = selected else {
                        return Ok(None);
                    };
                    prepare_schedule_entry(self, key, next, maximum, ctx).map(Some)
                })
            })
        })
    }
}
#[cfg(test)]
#[path = "capability_authorization_module_instance_schedule_tests.rs"]
mod tests;
impl TrustedCommandStage<'_> {
    pub(in crate::world) fn ensure_no_due_ticks(
        &self,
        now: u64,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
    ) -> Result<()> {
        scan_due_module_ticks(
            &self.module_tick_schedule,
            now,
            || {
                ctx.charge_work(1, 8)?;
                Ok(())
            },
            |_| Err(PagedActionError::Invalid("due module Tick schedule")),
        )?;
        Ok(())
    }
}
