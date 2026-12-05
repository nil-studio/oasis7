//! Paid schedule backing for the original module-event dispatcher.
//! Registry, artifact and subscription-cache updates retain their existing Hot
//! contract. No original event in this family writes the ModuleCache/LRU.
use super::*;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::effect_event_stage::StageError;
use crate::{DomainEvent, WorldEventBody};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_wasm_abi::ModuleEventKind;

fn lookup<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    n: usize,
    key: &str,
) -> Result<(), PagedActionError> {
    let levels = usize::BITS as usize - n.max(1).leading_zeros() as usize;
    let probes = mul(add(levels, 1)?, 12)?;
    ctx.charge_work(probes as u64, mul(mul(probes, key.len())?, 2)? as u64)?;
    Ok(())
}
fn iteration<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    n: usize,
) -> Result<(), PagedActionError> {
    let levels = usize::BITS as usize - n.max(1).leading_zeros() as usize;
    ctx.charge_work(add(add(mul(n, 2)?, mul(levels, 2)?)?, 1)? as u64, 0)?;
    Ok(())
}
impl CommandFieldAllocations {
    pub(in crate::world) fn apply_replayed_module<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &mut self,
        world: &mut World,
        now: u64,
        body: &WorldEventBody,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    ) -> Result<(), PagedActionError> {
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| ctx.contribute(|ctx| self.apply_module(world, now, body, ctx)))
        })
    }
    fn apply_module<C: FnMut() -> bool>(
        &mut self,
        world: &mut World,
        now: u64,
        body: &WorldEventBody,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        // Borrow only the actual original operands. This chooses the resource
        // bound, not the result: all validation and mutation remain in the
        // original dispatcher below, in their original order.
        let operands = match body {
            WorldEventBody::Domain(DomainEvent::ModuleTickScheduleUpdated {
                instance_id, ..
            }) => Some((instance_id.as_str(), None)),
            WorldEventBody::Domain(DomainEvent::ModuleInstalled {
                instance_id,
                module_id,
                module_version,
                active,
                ..
            }) => {
                ctx.charge_work(1, instance_id.len() as u64)?;
                Some((
                    if instance_id.trim().is_empty() {
                        module_id.as_str()
                    } else {
                        instance_id.as_str()
                    },
                    active.then_some((module_id.as_str(), module_version.as_str())),
                ))
            }
            WorldEventBody::Domain(DomainEvent::ModuleUpgraded {
                instance_id,
                module_id,
                to_module_version,
                active,
                ..
            }) => Some((
                instance_id.as_str(),
                active.then_some((module_id.as_str(), to_module_version.as_str())),
            )),
            WorldEventBody::Domain(DomainEvent::ModuleRollbackApplied { .. }) => None,
            WorldEventBody::ModuleEvent(event) => match &event.kind {
                ModuleEventKind::ActivateModule {
                    module_id, version, ..
                } => Some((
                    module_id.as_str(),
                    Some((module_id.as_str(), version.as_str())),
                )),
                ModuleEventKind::DeactivateModule { module_id, .. } => {
                    Some((module_id.as_str(), None))
                }
                ModuleEventKind::RegisterModule { .. } | ModuleEventKind::UpgradeModule { .. } => {
                    None
                }
            },
            _ => return Err(PagedActionError::Invalid("replayed module writer event")),
        };
        let Some((key, record)) = operands else {
            return world
                .apply_event_body_at(body, now, None)
                .map_err(PagedActionError::World);
        };
        if let Some(fee) = &self.schedule
            && !fee.uses_budget(ctx.memory_budget())
        {
            return Err(PagedActionError::Invalid("replayed schedule ledger pool"));
        }
        // Keep the actual error, including an arbitrarily long registry key,
        // alive with its own credit after the candidate/context are destroyed.
        let record_len = record.map_or(0, |(id, version)| {
            id.len().saturating_add(version.len()).saturating_add(1)
        });
        let diagnostic = add(add(key.len(), record_len)?, 256)?;
        ctx.charge_work(8, mul(diagnostic, 8)? as u64)?;
        let error_fee = ctx
            .memory_budget()
            .reserve(add(mul(diagnostic, 4)?, 8)?, MemoryClass::Ordinary)?;
        if let Some((id, version)) = record {
            // Both the preflight lookup and the original kernel's lookup are
            // charged separately; the temporary String dies before its fee.
            let scratch = ctx
                .memory_budget()
                .reserve(add(mul(record_len, 4)?, 8)?, MemoryClass::Ordinary)?;
            ctx.charge_work(2, mul(record_len, 4)? as u64)?;
            let record_key = crate::ModuleRegistry::record_key(id, version);
            lookup(ctx, world.module_registry.records.len(), &record_key)?;
            if let Some(record) = world.module_registry.records.get(&record_key) {
                iteration(ctx, record.manifest.subscriptions.len())?;
                ctx.charge_work(record.manifest.subscriptions.len() as u64, 0)?;
            }
            lookup(ctx, world.module_registry.records.len(), &record_key)?;
            drop(record_key);
            drop(scratch);
        }
        iteration(ctx, world.module_tick_schedule.len())?;
        let mut children = 0;
        for old in world.module_tick_schedule.keys() {
            children = add(children, old.capacity())?;
        }
        lookup(ctx, world.module_tick_schedule.len(), key)?;
        let new_key = !world.module_tick_schedule.contains_key(key);
        let extent = add(world.module_tick_schedule.len(), usize::from(new_key))?;
        if new_key {
            children = add(children, key.len())?;
        }
        ctx.charge_work(2, mul(key.len(), 2)? as u64)?;
        lookup(ctx, extent, key)?;
        let fee = ctx.memory_budget().reserve(
            add(
                requested_btree_bytes::<String, u64>(extent.max(1))
                    .ok_or(PagedActionError::Invalid("replayed schedule size"))?,
                children,
            )?,
            MemoryClass::Ordinary,
        )?;
        // The original kernel mutates the unique private replay candidate.
        // Retain its new backing credit in that candidate even on Err/panic;
        // the outer consuming recovery destroys the whole candidate on failure.
        let previous = self.schedule.replace(fee);
        let result = world.apply_event_body_at(body, now, None);
        drop(previous);
        match result {
            Ok(()) => Ok(()),
            Err(error) => Err(StageError::PaidWorld {
                error,
                _fee: error_fee,
            }
            .into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_formal_protocol::incremental_value::ValueIoBudget;
    use oasis7_wasm_abi::{CanonicalCborWorkV1, ModuleEvent};
    fn work() -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 10_000_000,
            bytes_remaining: 1 << 30,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        }
    }
    fn fixture() -> World {
        crate::tests::capability_command_raw_publication_transaction_regressions::indexed_command_fixture(4,4).0
    }
    #[test]
    fn replay_module_schedule_writer_matches_original_and_retains_paid_backing() {
        let mut candidate = fixture();
        let mut hot = candidate.clone();
        let record = candidate.module_registry.records.values().next().unwrap();
        let module = record.manifest.module_id.clone();
        let version = record.manifest.version.clone();
        let events = [
            WorldEventBody::Domain(DomainEvent::ModuleTickScheduleUpdated {
                instance_id: "other".repeat(1000),
                next_tick: Some(90),
            }),
            WorldEventBody::ModuleEvent(ModuleEvent {
                proposal_id: 1,
                kind: ModuleEventKind::ActivateModule {
                    module_id: module.clone(),
                    version,
                    activated_by: "legacy".into(),
                },
            }),
            WorldEventBody::ModuleEvent(ModuleEvent {
                proposal_id: 2,
                kind: ModuleEventKind::DeactivateModule {
                    module_id: module,
                    reason: "legacy".into(),
                    deactivated_by: "legacy".into(),
                },
            }),
            WorldEventBody::Domain(DomainEvent::ModuleTickScheduleUpdated {
                instance_id: "other".repeat(1000),
                next_tick: None,
            }),
        ];
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
        let mut fields = CommandFieldAllocations::default();
        for (i, event) in events.iter().enumerate() {
            hot.apply_event_body_at(event, i as u64, None).unwrap();
            ctx.contribute(|ctx| fields.apply_module(&mut candidate, i as u64, event, ctx))
                .unwrap();
            assert_eq!(candidate.snapshot(), hot.snapshot());
            assert_eq!(candidate.module_tick_schedule, hot.module_tick_schedule);
            assert_eq!(candidate.module_cache, hot.module_cache);
        }
        drop(ctx);
        drop(candidate);
        assert!(memory.used() > 0);
        drop(fields);
        assert_eq!(memory.used(), 0);
    }
    #[test]
    fn replay_module_schedule_errors_keep_credit_and_low_work_never_installs() {
        for short in [false, true] {
            let mut candidate = fixture();
            let before = candidate.snapshot();
            let schedule = candidate.module_tick_schedule.clone();
            let body = WorldEventBody::ModuleEvent(ModuleEvent {
                proposal_id: 1,
                kind: ModuleEventKind::ActivateModule {
                    module_id: "missing".repeat(1000),
                    version: "v".repeat(2000),
                    activated_by: "legacy".into(),
                },
            });
            let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
            let mut quota = ValueIoBudget {
                nodes_remaining: 0,
                read_bytes_remaining: 0,
                write_bytes_remaining: 0,
            };
            let mut budget = work();
            if short {
                budget.visits_remaining = 0;
            }
            let mut ctx =
                ControlPageContext::new(&memory, &mut quota, budget, 1_000_000, || false).unwrap();
            let mut fields = CommandFieldAllocations::default();
            let error = ctx
                .contribute(|ctx| fields.apply_module(&mut candidate, 8, &body, ctx))
                .unwrap_err();
            assert!(ctx.is_poisoned());
            assert_eq!(candidate.module_tick_schedule, schedule);
            if short {
                assert_eq!(candidate.snapshot(), before);
            } // Original activation inserts its active registry entry before rejecting the missing record.
            drop(ctx);
            drop(candidate);
            drop(fields);
            if !short {
                assert!(memory.used() > 0);
            }
            drop(error);
            assert_eq!(memory.used(), 0);
        }
    }
}
