//! Paid transit continuation checks with a real sealed worker.
use super::*;

#[path = "paid_transit_replay.rs"]
mod replay;

#[test]
fn paged_paid_tail_stages_only_complete_outputs_at_the_private_read_point() {
    if replay::cold_reader() {
        return;
    }
    check_paged_paid_tail(Tail::Complete);
}

#[test]
fn paged_paid_tail_rolls_back_when_one_call_is_missing() {
    check_paged_paid_tail(Tail::ShortCall);
}

#[test]
fn paged_paid_tail_rolls_back_when_one_original_event_is_missing() {
    check_paged_paid_tail(Tail::ShortEvent);
}

#[test]
fn paged_paid_tail_refuses_forged_sink_after_event_charge() {
    check_paged_paid_tail(Tail::WrongSink);
}

#[test]
fn paged_paid_tail_refuses_in_range_last_loss_before_first_append() {
    check_paged_paid_tail(Tail::WrongLoss);
}

#[test]
fn paged_paid_tail_refuses_a_terminal_for_another_read_point() {
    check_paged_paid_tail(Tail::WrongPoint);
}

#[test]
fn paged_paid_tail_discards_complete_candidate_on_final_cancel() {
    check_paged_paid_tail(Tail::CancelAfterStage);
}

#[derive(Clone, Copy, PartialEq)]
enum Tail {
    Complete,
    ShortCall,
    ShortEvent,
    WrongSink,
    WrongLoss,
    WrongPoint,
    CancelAfterStage,
}

// Each case owns its worker and private frame. Keep both batches in one
// execution so the failure cases must discard the verified first receipt.
fn check_paged_paid_tail(tail: Tail) {
    use crate::world::{
        paged_actions::commands::authorization::tick::{
            factory_depreciation::FactoryDepreciationRoute,
            rule_plan::tests::{raw_worker, with_installed_worker},
        },
        paid_rule_budget_scope::{
            plan_host::IndexedControlFloorBacking, runtime_adapter::PaidRuleFailureKind,
        },
        rule_plan_stage_dispatch::StageLogicalLedger,
        rules::transit_loss_rule_adapter::tests::paid_worker::{
            FailurePoint, FrozenBatchCase, paid_batches,
        },
    };
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_wasm_orchestrator::{LogicalBudgetPort, LogicalUsage, SinkPort};
    use oasis7_world_state::control_page_cbor::{
        ControlBudgetFloor, ControlPageError, indexed_action_count,
    };
    use std::sync::atomic::{AtomicBool, Ordering};

    let failure_at = |code, point| Some((PaidRuleFailureKind::Logical(code), point));
    let (consumed, events, failure) = match tail {
        Tail::Complete => (1, 1, None),
        Tail::ShortCall => (2, 1, failure_at(PortError::Limit, FailurePoint::Dispatch)),
        Tail::ShortEvent => (1, 2, failure_at(PortError::Limit, FailurePoint::Events)),
        Tail::WrongSink | Tail::WrongPoint => {
            (1, 1, failure_at(PortError::Refused, FailurePoint::Finish))
        }
        Tail::WrongLoss => (
            1,
            1,
            failure_at(PortError::InvalidData, FailurePoint::Finish),
        ),
        Tail::CancelAfterStage => (1, 1, failure_at(PortError::Cancelled, FailurePoint::Finish)),
    };
    let fail = failure.is_some();

    struct Terminal<F>(F);
    impl<F> SinkPort for Terminal<F>
    where
        F: FnMut(&ExecutionBinding, &RuleDescriptorRefV1, &FrozenRows) -> Result<(), PortError>,
    {
        fn stage(
            &mut self,
            binding: &ExecutionBinding,
            sink: &RuleDescriptorRefV1,
            rows: &FrozenRows,
        ) -> Result<(), PortError> {
            (self.0)(binding, sink, rows)
        }
    }

    let mut saved = None;
    with_installed_worker(|memory, file| {
        let stop = AtomicBool::new(false);
        let mut worker = raw_worker(file, &stop);
        worker.limits.max_output_bytes = 65_536;
        let mut world = world_with_due_jobs();
        let base = (tail == Tail::Complete).then(|| replay::checkpoint(&world));
        let action = world.submit_action(crate::Action::RegisterAgent {
            agent_id: "post-fifo".into(),
            pos: GeoPos::new(0, 0, 0),
        });
        let pending = world.pending_actions.clone();
        let native = world.prepare_due_material_transits_at(10);
        let (owner, pages) = bootstrap_paged_owner(world, memory);
        let before = owner.roots().clone();
        let world = &owner.state().world;
        let height = world.journal.events.len();
        let metadata = owner.metadata();
        {
            let mut sink = pages.clone();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut q, work(), 2_000_000, no_stop).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(before.clone()),
                [9; 32],
                &pages,
                memory,
                limits(),
            )
            .unwrap();
            let control =
                IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, MAX_OWNED)
                    .unwrap();
            let mut frame = TickFrame::begin(&owner, &control).unwrap();
            let mut port = MultiStagePagedRulePort::new(world, MAX_OWNED);
            let before_fifo = frame
                .compute_rule_candidate_read_point(&port, MAX_OWNED)
                .unwrap();

            // Model prior logical use before crossing the real native FIFO.
            // No governed pre-FIFO group is active in this fixture.
            let mut ledger = StageLogicalLedger::new(LogicalUsage {
                calls: 3,
                original_events: 4,
                fuel: 1 << 40,
                input_bytes: 1 << 20,
                request_bytes: 2 << 20,
                output_bytes: 2 * 65_536,
                live_bytes: 256,
                ..Default::default()
            });
            let usage = LogicalUsage {
                calls: consumed,
                original_events: events,
                ..Default::default()
            };
            let ticket = ledger.reserve(usage).unwrap();
            ledger.settle(ticket, usage).unwrap();
            let prefix = ledger.accounting();

            let mut backing = IndexedControlFloorBacking::new(
                &control,
                &ControlBudgetFloor {
                    visits: 1_000,
                    work_bytes: 16_384,
                    ordinary_bytes: 65_536,
                    nodes: 16,
                    read_bytes: 16_384,
                    write_bytes: 16_384,
                    operations: 16,
                },
            );
            let _held = backing.lock_ordinary_floor().unwrap();
            let phase = frame
                .depreciate_before_fifo(
                    FactoryDepreciationRoute::WithModules(&mut worker),
                    MAX_OWNED,
                )
                .unwrap_or_else(|_| panic!("native prologue"));
            let mut frame = phase
                .drain_native_fifo(&mut worker, MAX_OWNED)
                .unwrap_or_else(|_| panic!("native FIFO"))
                .frame;
            control.with_io(|tx, source, _, ctx| {
                assert_eq!(indexed_action_count(tx, source, ctx).unwrap(), 0);
            });
            {
                let stage = frame.commands.stage.as_ref().unwrap();
                assert_eq!(stage.private_event_count(), 1);
                let event = stage
                    .clone_private_tick_event(&control, 0, MAX_OWNED)
                    .unwrap();
                assert_eq!(
                    event.value().caused_by,
                    Some(crate::CausedBy::Action(action))
                );
                assert!(matches!(
                    &event.value().body,
                    crate::WorldEventBody::Domain(crate::DomainEvent::AgentRegistered { .. })
                ));
            }
            backing.verify_floor_intact().unwrap();
            let time = frame.clock.time();
            let mut router = super::super::super::clone_raw_worker(&worker);
            let (binding, frozen, mut terminal) = frame
                .freeze_paid_arrivals(&mut port, sample_binding(), &mut router, MAX_OWNED, 3)
                .unwrap();
            assert_ne!(binding.candidate_read_point, before_fifo);
            let case = FrozenBatchCase {
                binding,
                time,
                journal_height: height as u64,
                rows: &frozen,
                batch_size: 2,
                call_rate: 2,
            };
            let mut terminal_calls = 0;
            let (actual, candidate) = paid_batches(
                &worker,
                &mut backing,
                case,
                |staging, running| {
                    staging.stage_all(
                        &mut Terminal(
                            |b: &ExecutionBinding, d: &RuleDescriptorRefV1, r: &FrozenRows| {
                                terminal_calls += 1;
                                assert_eq!(*b, binding);
                                match tail {
                                    Tail::WrongSink => {
                                        let mut forged = d.clone();
                                        forged.hash[0] ^= 1;
                                        terminal.stage(b, &forged, r)
                                    }
                                    Tail::WrongPoint => {
                                        let mut other = *b;
                                        other.candidate_read_point[0] ^= 1;
                                        terminal.stage(&other, d, r)
                                    }
                                    Tail::WrongLoss => {
                                        let mut losses = r.column(0).unwrap().to_vec();
                                        assert_eq!(losses.len(), 3);
                                        losses[2] ^= 1;
                                        let wrong = FrozenRows::try_new(3, vec![losses], 3, 1)?;
                                        terminal.stage(b, d, &wrong)
                                    }
                                    _ => terminal.stage(b, d, r),
                                }
                            },
                        ),
                        running,
                    )?;
                    if tail == Tail::CancelAfterStage {
                        stop.store(true, Ordering::Release);
                    }
                    Ok(())
                },
                Some(ledger),
                failure,
            );
            drop(terminal);
            assert_eq!(port.factory_wear.freeze_calls, 0);
            let point = binding.candidate_read_point;
            assert_eq!(port.transit_loss.seen_read_points, [point]);
            assert_eq!(stop.load(Ordering::Acquire), tail == Tail::CancelAfterStage);
            assert_eq!(
                terminal_calls,
                if matches!(tail, Tail::ShortCall | Tail::ShortEvent) {
                    0
                } else {
                    1
                }
            );
            control.with_io(|tx, _, _, ctx| {
                assert_eq!(ctx.is_poisoned(), fail);
                assert_eq!(
                    tx.contribute(|_| Ok::<_, ControlPageError>(())).is_err(),
                    fail
                );
            });
            // The cancelled frame really did stage every arrival. Neither
            // its journal nor its credits can be installed after revocation.
            let appended = matches!(tail, Tail::Complete | Tail::CancelAfterStage);
            let stage = frame.commands.stage.as_ref().unwrap();
            let suffix = &stage.indexed_lifecycle_fields_for_test().2[1..];
            let industry = &frame.transit.industry;
            if appended {
                assert!(suffix.iter().map(|e| &e.body).eq(native.bodies.iter()));
                assert_eq!(frame.arrival_sla(), Some(&native.logistics_sla_metrics));
                assert_eq!(industry.settlements.len(), 3);
                assert_eq!(industry.paths["p-20"].settled_amount, 0);
                assert_eq!(industry.paths["p-10"].settled_amount, 99);
                assert_eq!(industry.paths["p-30"].settled_amount, 767);
                assert!(!industry.paths.contains_key("p-40"));
            } else {
                assert!(suffix.is_empty());
                assert!(frame.arrival_sla().is_none());
                assert!(industry.settlements.is_empty());
                assert!(industry.paths.is_empty());
            }
            if fail {
                assert_eq!(actual, prefix);
                assert!(candidate.is_none());
                assert!(port.transit_loss.into_staged().is_err());
            } else {
                backing.verify_floor_intact().unwrap();
                assert_eq!(candidate, Some(()));
                assert_eq!(actual.used().calls, 3);
                assert_eq!(actual.used().original_events, 4);
                let originals = stage.indexed_lifecycle_fields_for_test().2.to_vec();
                let root = (*frame.prefix_state_root(MAX_OWNED).unwrap()).clone();
                saved = Some((base.unwrap(), action, originals, root));
            }
        }
        assert_eq!(owner.roots(), &before);
        assert_eq!(world.journal.events.len(), height);
        assert_eq!(owner.metadata(), metadata);
        // Read through the original roots even after a poisoned private drain.
        // with_installed_worker checks the pool after the page store drops.
        let mut q = quota();
        let mut ctx = ControlPageContext::new(memory, &mut q, work(), 1_000_000, no_stop).unwrap();
        let snapshot = owner.snapshot(&mut ctx, MAX_OWNED).unwrap();
        assert_eq!(
            snapshot.pending_actions,
            pending.into_iter().collect::<Vec<_>>()
        );
    });
    // Drop the worker, its pool and the producer's pages before recovery.
    if tail == Tail::Complete {
        let (base, action, originals, root) = saved.unwrap();
        replay::check(base, action, &originals, &root);
    } else {
        assert!(saved.is_none());
    }
}
