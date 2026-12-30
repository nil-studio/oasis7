//! Unit tests for `PagedTransitLossRulePort` and `MultiStagePagedRulePort`
//! over real `TickFrame` candidates (`#10362`).

use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::rule_plan::RuleDescriptorRefV1;
use oasis7_wasm_orchestrator::{ExecutionBinding, FrozenRows, PortError};
use oasis7_world_state::control_page_cbor::ControlPageContext;

use super::{MultiStagePagedRulePort, PagedTransitLossRulePort};
use crate::{
    World,
    world::{
        capability_authorization_command_stage::IndexedCommandControl,
        paged_actions::{
            commands::authorization::tick::{
                TickFrame,
                rule_plan::{
                    RuntimeRuleDomainPort,
                    tests::{MAX_OWNED, bootstrap_paged_owner},
                },
            },
            tests::{Pages, limits, no_stop, parent, quota, work},
        },
        rules::{
            factory_wear_rule_adapter::factory_wear_source_descriptor_v1,
            transit_loss_rule_adapter::{
                compute_transit_loss_v1_amount, tests::sample_due_world,
                transit_loss_sink_descriptor_v1, transit_loss_source_descriptor_v1,
            },
        },
    },
};

fn sample_binding() -> ExecutionBinding {
    ExecutionBinding {
        execution: [0x21; 32],
        plan: [0x22; 32],
        candidate_read_point: [0x23; 32],
    }
}

fn world_with_due_jobs() -> World {
    let mut world = sample_due_world();
    world.state.time -= 1; // TickFrame::begin advances to the ordinary fixture's read point.
    world
}

#[test]
fn paged_transit_loss_port_matches_native_and_enforces_fail_closed_guards() {
    let memory = MemoryBudget::new(64 * 1024 * 1024, 0).unwrap();
    let world = world_with_due_jobs();
    let native = world.prepare_due_material_transits_at(10);
    let (owner, p) = bootstrap_paged_owner(world, &memory);
    let before = owner.roots().clone();
    let mut sink = p.clone();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 2_000_000, no_stop).unwrap();
    let mut tx =
        ExecutionTransaction::begin(parent(before), [9; 32], &p, &memory, limits()).unwrap();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap();

    let b = sample_binding();
    let src = transit_loss_source_descriptor_v1();
    let sink_desc = transit_loss_sink_descriptor_v1();
    let mut port = PagedTransitLossRulePort::new(&owner.state().world, MAX_OWNED);

    let frozen = port.freeze_group(&frame, &b, &src, 16, 8).expect("freeze");
    assert_eq!((frozen.row_count(), frozen.column_count()), (3, 3));
    assert_eq!(port.freeze_calls, 1);
    assert_eq!(
        port.freeze_group(&frame, &b, &src, 16, 8),
        Err(PortError::Refused)
    );

    let losses: Vec<u64> = (0..3)
        .map(|i| {
            compute_transit_loss_v1_amount(
                frozen.column(0).unwrap()[i],
                frozen.column(1).unwrap()[i],
                frozen.column(2).unwrap()[i],
            )
            .unwrap()
        })
        .collect();
    let out = FrozenRows::try_new(3, vec![losses], 16, 4).unwrap();
    port.stage_terminal(&mut frame, &b, &sink_desc, &out, MAX_OWNED)
        .expect("stage");
    assert_eq!((port.stage_calls, port.staged_original_events), (1, 3));
    let staged = port.into_staged().expect("into_staged");
    assert_eq!(staged.staged_event_bodies(), native.bodies.as_slice());
    assert_eq!(
        staged.logistics_sla_metrics(),
        &native.logistics_sla_metrics
    );

    // Over-limit loss must fail closed without staging.
    let mut bad_port = PagedTransitLossRulePort::new(&owner.state().world, MAX_OWNED);
    let _ = bad_port.freeze_group(&frame, &b, &src, 16, 8).unwrap();
    let over = FrozenRows::try_new(3, vec![vec![501, 0, 0]], 16, 4).unwrap();
    assert_eq!(
        bad_port.stage_terminal(&mut frame, &b, &sink_desc, &over, MAX_OWNED),
        Err(PortError::InvalidData)
    );
    assert_eq!(bad_port.stage_calls, 0);
}

#[test]
fn multi_stage_paged_port_routes_by_descriptor_and_rejects_unknown() {
    let memory = MemoryBudget::new(64 * 1024 * 1024, 0).unwrap();
    let (owner, p) = bootstrap_paged_owner(world_with_due_jobs(), &memory);
    let before = owner.roots().clone();
    let mut sink = p.clone();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 2_000_000, no_stop).unwrap();
    let mut tx =
        ExecutionTransaction::begin(parent(before), [7; 32], &p, &memory, limits()).unwrap();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAX_OWNED).unwrap();
    let frame = TickFrame::begin(&owner, &control).unwrap();

    let b = sample_binding();
    let mut multi = MultiStagePagedRulePort::new(&owner.state().world, 1 << 20);
    let fw_rows = multi
        .freeze_group(&frame, &b, &factory_wear_source_descriptor_v1(), 16, 8)
        .expect("factory-wear freeze");
    assert_eq!(fw_rows.row_count(), 0);
    assert_eq!(multi.factory_wear.freeze_calls, 1);
    assert_eq!(multi.transit_loss.freeze_calls, 0);

    let tl_rows = multi
        .freeze_group(&frame, &b, &transit_loss_source_descriptor_v1(), 16, 8)
        .expect("transit-loss freeze");
    assert_eq!(tl_rows.row_count(), 3);
    assert_eq!(multi.transit_loss.freeze_calls, 1);

    let unknown = RuleDescriptorRefV1 {
        id: "domain.unknown".into(),
        version: "v1".into(),
        hash: [0x99; 32],
    };
    assert_eq!(
        multi.freeze_group(&frame, &b, &unknown, 16, 8),
        Err(PortError::Refused)
    );

    let digest = || {
        frame
            .contribute(|c| {
                RuntimeRuleDomainPort::<Pages, Pages, _>::candidate_overlay_digest(&multi, c)
            })
            .unwrap()
    };
    assert_eq!(digest(), digest());
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
mod paid_tail {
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
                let control = IndexedCommandControl::new(
                    &mut tx, &pages, &mut sink, &mut ctx, 8192, MAX_OWNED,
                )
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
}
