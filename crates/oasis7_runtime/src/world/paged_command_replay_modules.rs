//! Paid schedule and resource backing for the original module dispatcher.
//! Registry, instance, material and non-resource Cell graphs retain their
//! existing Hot contract. No event in this family writes ModuleCache/LRU.
use super::resource_backing::{ReadyResourceSlots, iteration, lookup, tree};
use super::*;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::effect_event_stage::StageError;
use crate::{DomainEvent, WorldEventBody};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_wasm_abi::ModuleEventKind;

struct Lifecycle<'a> {
    payer: &'a str,
    kind: ResourceKind,
    amount: i64,
    instance: &'a str,
    module: &'a str,
    from_version: &'a str,
}
fn lifecycle(body: &WorldEventBody) -> Option<Lifecycle<'_>> {
    match body {
        WorldEventBody::Domain(DomainEvent::ModuleInstalled {
            installer_agent_id,
            fee_kind,
            fee_amount,
            instance_id,
            module_id,
            module_version,
            ..
        }) => Some(Lifecycle {
            payer: installer_agent_id,
            kind: *fee_kind,
            amount: *fee_amount,
            instance: instance_id,
            module: module_id,
            from_version: module_version,
        }),
        WorldEventBody::Domain(DomainEvent::ModuleUpgraded {
            upgrader_agent_id,
            fee_kind,
            fee_amount,
            instance_id,
            module_id,
            from_module_version,
            ..
        }) => Some(Lifecycle {
            payer: upgrader_agent_id,
            kind: *fee_kind,
            amount: *fee_amount,
            instance: instance_id,
            module: module_id,
            from_version: from_module_version,
        }),
        WorldEventBody::Domain(DomainEvent::ModuleRollbackApplied {
            operator_agent_id,
            fee_kind,
            fee_amount,
            instance_id,
            module_id,
            from_module_version,
            ..
        }) => Some(Lifecycle {
            payer: operator_agent_id,
            kind: *fee_kind,
            amount: *fee_amount,
            instance: instance_id,
            module: module_id,
            from_version: from_module_version,
        }),
        _ => None,
    }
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
        // These borrowed operands bound allocations, not the authorization or
        // outcome. The original dispatcher below retains every check/order.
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
        let lifecycle = lifecycle(body);
        if operands.is_none() && lifecycle.is_none() {
            // The original register/upgrade registry path has no schedule or
            // resource writer. Its remaining owned graphs retain Hot scope.
            return world
                .apply_event_body_at(body, now, None)
                .map_err(PagedActionError::World);
        }
        let mut diagnostic = 256;
        if let Some((key, record)) = operands {
            diagnostic = add(diagnostic, key.len())?;
            if let Some((id, version)) = record {
                diagnostic = add(diagnostic, add(add(id.len(), version.len())?, 1)?)?;
            }
        }
        if let Some(life) = &lifecycle {
            for value in [life.payer, life.instance, life.module, life.from_version] {
                diagnostic = add(diagnostic, value.len())?;
            }
            lookup(ctx, world.state.module_instances.len(), life.instance)?;
            if let Some(old) = world.state.module_instances.get(life.instance) {
                for value in [&old.owner_agent_id, &old.module_id, &old.module_version] {
                    diagnostic = add(diagnostic, value.len())?;
                }
            }
        }
        // Covers original fmt growth (old/new overlap), the temporary record
        // key, and an escaping diagnostic. No serde/Debug surrogate graph.
        ctx.charge_work(128, mul(diagnostic, 8)? as u64)?;
        let error_fee = ctx.memory_budget().reserve(
            add(size_of::<crate::WorldError>(), add(mul(diagnostic, 4)?, 8)?)?,
            MemoryClass::Ordinary,
        )?;
        let schedule_fee = if let Some((key, record)) = operands {
            if let Some(fee) = &self.schedule
                && !fee.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("replayed schedule ledger pool"));
            }
            if let Some((id, version)) = record {
                let record_len = add(add(id.len(), version.len())?, 1)?;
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
            // Pay the final capacity-only scan before calling the original
            // kernel; trimming its already reserved upper bound cannot fail
            // through cancellation/work or perform a new heap allocation.
            iteration(ctx, extent)?;
            Some(ctx.memory_budget().reserve(
                add(tree::<String, u64>(extent.max(1))?, children)?,
                MemoryClass::Ordinary,
            )?)
        } else {
            None
        };
        let resource = if let Some(life) = &lifecycle {
            if life.amount >= 0 {
                lookup(ctx, world.state.agents.len(), life.payer)?;
                if let Some(cell) = world.state.agents.get(life.payer) {
                    // The original lifecycle kernel clones the Cell under its
                    // old Hot contract. Its resource subgraph is a separately
                    // accounted new Stock, bounded by the actual base stock.
                    ctx.charge_work(128, 0)?;
                    lookup(ctx, world.state.agents.len(), life.payer)?;
                    let stock = ctx.memory_budget().reserve(
                        tree::<ResourceKind, i64>(cell.state.resources.amounts.len())?,
                        MemoryClass::Ordinary,
                    )?;
                    let updates = ctx.memory_budget().reserve(
                        tree::<ResourceKind, i64>(usize::from(life.amount > 0))?,
                        MemoryClass::Ordinary,
                    )?;
                    let treasury =
                        if life.amount > 0 {
                            let count = add(
                                world.state.resources.len(),
                                usize::from(!world.state.resources.contains_key(&life.kind)),
                            )?;
                            Some(ctx.memory_budget().reserve(
                                tree::<ResourceKind, i64>(count)?,
                                MemoryClass::Ordinary,
                            )?)
                        } else {
                            None
                        };
                    Some((
                        ReadyResourceSlots::prepare(world, self, life.payer, ctx)?,
                        stock,
                        treasury,
                        updates,
                    ))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        let had_schedule_root = !world.module_tick_schedule.is_empty();
        let previous_schedule = schedule_fee.and_then(|fee| self.schedule.replace(fee));
        let resource_guard = resource.map(|(slots, stock, treasury, updates)| {
            (slots.install(self, stock, treasury), updates)
        });
        let result = world.apply_event_body_at(body, now, None);
        if result.is_ok() && operands.is_some() {
            let mut children = 0;
            for key in world.module_tick_schedule.keys() {
                children = add(children, key.capacity())?;
            }
            let count = world.module_tick_schedule.len();
            let nodes = if had_schedule_root || count > 0 {
                count.max(1)
            } else {
                0
            };
            let bytes = add(tree::<String, u64>(nodes)?, children)?;
            let exact = self
                .schedule
                .as_mut()
                .expect("prepared schedule fee")
                .split(bytes)
                .map_err(PagedActionError::Invalid)?;
            // The field keeps its complete graph credit through split/replace;
            // only unused upper-bound credit is then returned.
            drop(self.schedule.replace(exact));
        }
        drop(previous_schedule);
        drop(resource_guard);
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

#[cfg(all(test, feature = "test_tier_full"))]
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
    fn install(fee: i64) -> WorldEventBody {
        WorldEventBody::Domain(DomainEvent::ModuleInstalled {
            installer_agent_id: "agent-7".into(),
            instance_id: "paid-instance".into(),
            module_id: "paid-module".into(),
            module_version: "1".into(),
            wasm_hash: "old".into(),
            install_target: oasis7_agent_api::world_action::ModuleInstallTarget::SelfAgent,
            active: false,
            proposal_id: 1,
            manifest_hash: "legacy".into(),
            fee_kind: ResourceKind::Data,
            fee_amount: fee,
        })
    }
    fn upgrade(fee: i64) -> WorldEventBody {
        WorldEventBody::Domain(DomainEvent::ModuleUpgraded {
            upgrader_agent_id: "agent-7".into(),
            instance_id: "paid-instance".into(),
            module_id: "paid-module".into(),
            from_module_version: "1".into(),
            to_module_version: "2".into(),
            wasm_hash: "new".into(),
            install_target: oasis7_agent_api::world_action::ModuleInstallTarget::SelfAgent,
            active: false,
            proposal_id: 2,
            manifest_hash: "legacy".into(),
            fee_kind: ResourceKind::Data,
            fee_amount: fee,
        })
    }
    #[test]
    fn replay_module_lifecycle_resources_match_original_across_all_three_writers() {
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
        let mut candidate = fixture();
        candidate
            .set_agent_resource_balance("agent-7", ResourceKind::Data, 30)
            .unwrap();
        candidate.state.resources.remove(&ResourceKind::Data);
        let mut hot = candidate.clone();
        let mut fields = CommandFieldAllocations::default();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
        let rollback = WorldEventBody::Domain(DomainEvent::ModuleRollbackApplied {
            operator_agent_id: "agent-7".into(),
            instance_id: "paid-instance".into(),
            module_id: "paid-module".into(),
            from_module_version: "2".into(),
            to_module_version: "1".into(),
            wasm_hash: "old".into(),
            from_wasm_hash: Some("new".into()),
            from_release_request_id: None,
            install_target: oasis7_agent_api::world_action::ModuleInstallTarget::SelfAgent,
            active: false,
            proposal_id: 3,
            manifest_hash: "legacy".into(),
            fee_kind: ResourceKind::Data,
            fee_amount: 0,
        });
        let events = [install(3), upgrade(4), rollback];
        let mut treasury_fee = None;
        for (tick, body) in events.iter().enumerate() {
            hot.apply_event_body_at(body, tick as u64, None).unwrap();
            ctx.contribute(|ctx| fields.apply_module(&mut candidate, tick as u64, body, ctx))
                .unwrap();
            assert_eq!(candidate.snapshot(), hot.snapshot());
            assert_eq!(candidate.module_tick_schedule, hot.module_tick_schedule);
            assert_eq!(fields.agent_values.len(), 1);
            assert!(fields.agent_values["agent-7"].as_ref().unwrap().bytes() > 0);
            if tick == 1 {
                treasury_fee = Some(fields.resources.as_ref().unwrap().bytes());
            }
            if tick == 2 {
                assert_eq!(
                    Some(fields.resources.as_ref().unwrap().bytes()),
                    treasury_fee
                );
            }
        }
        assert_eq!(
            candidate
                .agent_resource_balance("agent-7", ResourceKind::Data)
                .unwrap(),
            23
        );
        assert_eq!(candidate.state.resources[&ResourceKind::Data], 7);
        drop(ctx);
        drop(candidate);
        assert!(memory.used() > 0);
        drop(fields);
        assert_eq!(memory.used(), 0);
    }
    #[test]
    fn replay_module_lifecycle_failed_original_keeps_error_and_existing_graph_fees() {
        for mut body in [install(-1), upgrade(3), install(3)] {
            if let WorldEventBody::Domain(DomainEvent::ModuleInstalled {
                installer_agent_id,
                fee_amount,
                ..
            }) = &mut body
                && *fee_amount > 0
            {
                *installer_agent_id = "missing".repeat(16000);
            }
            let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
            let mut candidate = fixture();
            let mut hot = candidate.clone();
            let expected = hot.apply_event_body_at(&body, 7, None).unwrap_err();
            let before = candidate.snapshot();
            let mut fields = CommandFieldAllocations::default();
            let mut quota = ValueIoBudget {
                nodes_remaining: 0,
                read_bytes_remaining: 0,
                write_bytes_remaining: 0,
            };
            let mut ctx =
                ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
            let error = ctx
                .contribute(|ctx| fields.apply_module(&mut candidate, 7, &body, ctx))
                .unwrap_err();
            assert!(format!("{error:?}").contains(&format!("{expected:?}")));
            assert!(ctx.is_poisoned());
            assert_eq!(candidate.snapshot(), before);
            drop(ctx);
            drop(candidate);
            drop(fields);
            assert!(memory.used() > 0);
            drop(error);
            assert_eq!(memory.used(), 0);
        }
    }
    #[test]
    fn replay_module_lifecycle_one_byte_refuses_before_original_kernel() {
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
        let mut candidate = fixture();
        let before = candidate.snapshot();
        let mut fields = CommandFieldAllocations::default();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
        let room = memory
            .reserve((8 << 20) - memory.used() - 1, MemoryClass::Ordinary)
            .unwrap();
        let error = ctx
            .contribute(|ctx| fields.apply_module(&mut candidate, 1, &install(3), ctx))
            .unwrap_err();
        assert!(matches!(
            error,
            PagedActionError::Execution(
                oasis7_formal_protocol::incremental_execution::ExecutionError::Memory(_)
            )
        ));
        assert!(ctx.is_poisoned());
        assert_eq!(candidate.snapshot(), before);
        assert!(fields.agent_values.is_empty());
        drop(error);
        drop(room);
        drop(ctx);
        drop(candidate);
        drop(fields);
        assert_eq!(memory.used(), 0);
    }
    #[test]
    fn replay_module_lifecycle_post_kernel_panic_retains_graph_credit_until_drop() {
        use std::cell::Cell;
        // First measure the actual final check of this concrete operation;
        // the replayed kernel itself has no cancellation callback to fake.
        let polls = Cell::new(0usize);
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
        let mut candidate = fixture();
        let mut fields = CommandFieldAllocations::default();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || {
            polls.set(polls.get() + 1);
            false
        })
        .unwrap();
        let before = polls.get();
        ctx.contribute(|ctx| fields.apply_module(&mut candidate, 1, &install(3), ctx))
            .unwrap();
        let operation_polls = polls.get() - before;
        drop(ctx);
        drop(candidate);
        drop(fields);
        assert_eq!(memory.used(), 0);

        let mut candidate = fixture();
        let mut hot = candidate.clone();
        hot.apply_event_body_at(&install(3), 1, None).unwrap();
        let mut fields = CommandFieldAllocations::default();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let polls = Cell::new(0usize);
        let panic_at = Cell::new(usize::MAX);
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || {
            let n = polls.get() + 1;
            polls.set(n);
            assert_ne!(n, panic_at.get(), "last real context check");
            false
        })
        .unwrap();
        let baseline = memory.used();
        panic_at.set(polls.get() + operation_polls);
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ctx.contribute(|ctx| fields.apply_module(&mut candidate, 1, &install(3), ctx))
        }));
        assert!(panic.is_err());
        assert!(ctx.is_poisoned());
        assert_eq!(
            candidate.snapshot(),
            hot.snapshot(),
            "the panic is after the original kernel, not a preflight shortcut"
        );
        assert!(fields.agent_values["agent-7"].as_ref().unwrap().bytes() > 0);
        assert!(memory.used() > baseline);
        drop(candidate);
        assert!(memory.used() > baseline);
        drop(fields);
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    #[test]
    fn replay_module_lifecycle_removes_only_the_already_removed_payers_fee_slot() {
        let mut candidate = fixture();
        candidate.submit_action(crate::Action::RegisterAgent {
            agent_id: "agent-8".into(),
            pos: crate::tests::pos(0, 0),
        });
        candidate.step().unwrap();
        candidate
            .set_agent_resource_balance("agent-8", ResourceKind::Data, i64::MAX)
            .unwrap();
        candidate
            .set_agent_resource_balance("agent-8", ResourceKind::Electricity, i64::MAX)
            .unwrap();
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
        let mut fields = CommandFieldAllocations::default();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
        ctx.contribute(|ctx| fields.apply_module(&mut candidate, 1, &install(3), ctx))
            .unwrap();
        let baseline = memory.used();
        candidate.state.agents.remove("agent-7");
        let mut next = install(3);
        if let WorldEventBody::Domain(DomainEvent::ModuleInstalled {
            installer_agent_id,
            instance_id,
            ..
        }) = &mut next
        {
            *installer_agent_id = "agent-8".into();
            *instance_id = "second-instance".into();
        }
        let mut hot = candidate.clone();
        hot.apply_event_body_at(&next, 2, None).unwrap();
        ctx.contribute(|ctx| fields.apply_module(&mut candidate, 2, &next, ctx))
            .unwrap();
        assert_eq!(candidate.snapshot(), hot.snapshot());
        assert_eq!(fields.agent_values.len(), 1);
        assert!(!fields.agent_values.contains_key("agent-7"));
        assert!(fields.agent_values["agent-8"].is_some());
        assert_eq!(
            memory.used(),
            baseline,
            "same-size stock and slot replace the removed payer rather than accumulating its graph fee"
        );
        drop(ctx);
        drop(candidate);
        drop(fields);
        assert_eq!(memory.used(), 0);
    }
}
