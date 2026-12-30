//! Paid transit continuation checks with a real sealed worker.
use super::*;
#[test]
fn paged_paid_tail_stages_only_complete_outputs_at_the_private_read_point() {
    check_paged_paid_tail(1, 1, false);
}

#[test]
fn paged_paid_tail_rolls_back_when_one_call_is_missing() {
    check_paged_paid_tail(2, 1, true);
}

#[test]
fn paged_paid_tail_rolls_back_when_one_original_event_is_missing() {
    check_paged_paid_tail(1, 2, true);
}

// Each case owns its worker and private frame. Keep both batches in one
// execution so the failure cases must discard the verified first receipt.
fn check_paged_paid_tail(consumed: u64, events: u64, fail: bool) {
    use crate::world::{
        paged_actions::commands::authorization::tick::rule_plan::tests::{
            raw_worker, with_installed_worker,
        },
        paid_rule_budget_scope::runtime_adapter::PaidRuleFailureKind,
        rule_plan_stage_dispatch::StageLogicalLedger,
        rules::transit_loss_rule_adapter::tests::paid_worker::{FrozenBatchCase, paid_batches},
    };
    use oasis7_wasm_orchestrator::{LogicalBudgetPort, LogicalUsage, SinkPort};
    use std::sync::atomic::AtomicBool;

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

    with_installed_worker(|memory, file| {
        let stop = AtomicBool::new(false);
        let mut worker = raw_worker(file, &stop);
        worker.limits.max_output_bytes = 65_536;
        let world = world_with_due_jobs();
        let native = world.prepare_due_material_transits_at(10);
        let (owner, pages) = bootstrap_paged_owner(world, memory);
        let before = owner.roots().clone();
        let world = &owner.state().world;
        let height = world.journal.events.len();
        let baseline = memory.used();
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
            let mut port = MultiStagePagedRulePort::new(world, 1 << 20);
            let point = frame
                .compute_rule_candidate_read_point(&port, MAX_OWNED)
                .unwrap();
            let binding = ExecutionBinding {
                candidate_read_point: point,
                ..sample_binding()
            };
            let frozen = port
                .freeze_group(&frame, &binding, &transit_loss_source_descriptor_v1(), 3, 3)
                .unwrap();
            assert_eq!(port.transit_loss.seen_read_points, [point]);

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
            let case = FrozenBatchCase {
                binding,
                time: frame.clock.time(),
                journal_height: height as u64,
                rows: &frozen,
                batch_size: 2,
                call_rate: 2,
            };
            let actual = paid_batches(
                &worker,
                memory,
                case,
                &mut Terminal(
                    |b: &ExecutionBinding, d: &RuleDescriptorRefV1, r: &FrozenRows| {
                        assert_eq!(*b, binding);
                        port.stage_terminal(&mut frame, b, d, r, MAX_OWNED)
                    },
                ),
                Some(ledger),
                fail.then_some(PaidRuleFailureKind::Logical(PortError::Limit)),
            );
            assert_eq!(port.factory_wear.freeze_calls, 0);
            if fail {
                assert_eq!(actual, prefix);
                assert_eq!(port.transit_loss.stage_calls, 0);
                assert!(port.transit_loss.into_staged().is_err());
            } else {
                assert_eq!(actual.used().calls, 3);
                assert_eq!(actual.used().original_events, 4);
                assert_eq!(port.transit_loss.stage_calls, 1);
                let staged = port.transit_loss.into_staged().unwrap();
                assert_eq!(staged.staged_event_bodies(), native.bodies.as_slice());
                assert_eq!(
                    staged.logistics_sla_metrics(),
                    &native.logistics_sla_metrics
                );
            }
        }
        assert_eq!(owner.roots(), &before);
        assert_eq!(world.journal.events.len(), height);
        assert_eq!(memory.used(), baseline);
    });
}
