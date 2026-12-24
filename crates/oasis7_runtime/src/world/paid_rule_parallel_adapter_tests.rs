//! End-to-end Linux real-process tests for [`PaidParallelRuleRunner`] (#9174).

#[path = "paid_rule_parallel_adapter_fixture.rs"]
mod fixture;

use super::*;
use crate::world::{
    paged_actions::tests::{quota, work},
    paid_rule_budget_scope::{
        LaterBounds,
        runtime_adapter::{
            PaidSerialRuleRunner, ProtectedRulePlanOutcome, execute_protected_rule_plan_with_tail,
        },
    },
};
use fixture::*;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::rule_plan::RuleInputRefV1;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerExecutionErrorV1};
use oasis7_wasm_orchestrator::{
    BatchRange, LogicalUsage, ParallelAdmit, ParallelLimits, ParallelNodeRunner, PortError,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{
    fs::File,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

#[derive(Default)]
pub(super) struct SpawnedWorkerTrace {
    pids: Vec<u32>,
    tempdirs: Vec<std::path::PathBuf>,
    cancel_on_two_live_workers: bool,
    cancelled_after_pending_poll: bool,
}

impl SpawnedWorkerTrace {
    pub(super) fn record<C>(&mut self, child: &SpawnedMeteredWorkerV1<C>) {
        if let Some(pid) = child.pid() {
            self.pids.push(pid);
        }
        if let Some(dir) = child.temp_dir() {
            self.tempdirs.push(dir.to_path_buf());
        }
    }
}

impl PaidParallelRuleRunner<'_> {
    pub(in crate::world) fn spawned_pids(&self) -> &[u32] {
        &self.spawned_trace.pids
    }

    pub(in crate::world) fn spawned_tempdirs(&self) -> &[std::path::PathBuf] {
        &self.spawned_trace.tempdirs
    }

    pub(super) fn cancel_after_pending_poll_if_armed(&mut self, stop: &AtomicBool) {
        if !self.spawned_trace.cancel_on_two_live_workers
            || self.in_flight.len() != 2
            || self.in_flight.iter().any(|entry| {
                !matches!(
                    &entry.kind,
                    InFlightKind::Worker {
                        state: InFlightWorkerState::Running(_),
                        ..
                    }
                )
            })
        {
            return;
        }

        // The real polling pass has returned None with both children still in
        // flight. Deliver external cancellation before the next poll, without
        // racing host startup or waiting for an unbounded rendezvous.
        let pids = &self.spawned_trace.pids;
        assert_eq!(pids.len(), 2);
        assert_ne!(pids[0], pids[1]);
        self.spawned_trace.cancel_on_two_live_workers = false;
        self.spawned_trace.cancelled_after_pending_poll = true;
        thread::scope(|scope| {
            scope
                .spawn(|| stop.store(true, Ordering::Release))
                .join()
                .unwrap();
        });
    }
}

fn zero_later() -> LaterBounds {
    LaterBounds {
        fifo: LogicalUsage::default(),
        due: LogicalUsage::default(),
        commit_preparation: LogicalUsage::default(),
    }
}

fn node<'a>(
    node_id: &'a str,
    inputs: Vec<RuleInputRefV1>,
    max_gas: u64,
    behavior: ParallelGuestBehavior,
) -> DiamondNodeSpec<'a> {
    DiamondNodeSpec {
        node_id,
        inputs,
        max_gas,
        behavior,
    }
}

const fn unary(delta: u8, burn_iters: u32) -> ParallelGuestBehavior {
    ParallelGuestBehavior::UnaryAdd { delta, burn_iters }
}

const fn binary_op(delta: u8, burn_iters: u32) -> ParallelGuestBehavior {
    ParallelGuestBehavior::BinaryAdd { delta, burn_iters }
}

fn three_node_fan_in_rows(
    a_gas: u64,
    a: ParallelGuestBehavior,
    b_gas: u64,
    b: ParallelGuestBehavior,
    c_gas: u64,
    rows: u64,
) -> MultiNodePlanFixture {
    let earlier = |n| RuleInputRefV1::EarlierNode { node: n, column: 0 };
    MultiNodePlanFixture::build(
        vec![
            node("node_a", vec![RuleInputRefV1::Source(0)], a_gas, a),
            node("node_b", vec![RuleInputRefV1::Source(0)], b_gas, b),
            node(
                "node_c",
                vec![earlier(0), earlier(1)],
                c_gas,
                binary_op(0, 0),
            ),
        ],
        2,
        rows,
    )
}

fn three_node_fan_in(
    a_gas: u64,
    a: ParallelGuestBehavior,
    b_gas: u64,
    b: ParallelGuestBehavior,
    c_gas: u64,
) -> MultiNodePlanFixture {
    three_node_fan_in_rows(a_gas, a, b_gas, b, c_gas, 1)
}

type ParallelRunSummary = (
    Vec<Vec<u64>>,
    Vec<RecordedRuleCallReceipt>,
    usize,
    usize,
    Vec<u32>,
    Vec<std::path::PathBuf>,
    LogicalUsage,
);

#[allow(clippy::too_many_arguments)]
fn run_parallel_ok(
    memory: &MemoryBudget,
    worker: &RawCommandWorker<'_>,
    fx: &MultiNodePlanFixture,
    logical_limit: LogicalUsage,
    stop: &AtomicBool,
    source_rows: Vec<u64>,
    max_in_flight: usize,
    host_byte_cap: Option<usize>,
) -> ParallelRunSummary {
    let mut io = quota();
    let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
    let ProtectedRulePlanOutcome {
        value,
        used,
        remaining_ordinary,
        ..
    } = execute_protected_rule_plan_with_tail(
        &mut ctx,
        stop,
        default_floor(),
        logical_limit,
        zero_later(),
        |scope| {
            let layout = build_group_layout(fx);
            let wnodes = build_wire_nodes(fx, &layout.input_widths);
            let mut runner = PaidParallelRuleRunner::new(worker, work())?;
            if let Some(cap) = host_byte_cap {
                runner = runner.with_max_concurrent_host_bytes(cap);
            }
            let staged = runner.stage_with_scope(scope, stop, |runner, term_budget| {
                let mut host = ParallelSingleGroupHost {
                    specs: layout.specs,
                    sites: layout.sites,
                    wnodes,
                    terminals: layout.terminals,
                    source: TestSource(Some(source_rows)),
                    sink: TestSink::default(),
                    runner,
                    parallel: ParallelLimits { max_in_flight },
                    max_rows: fx.rows as usize,
                };
                fx.compiled
                    .stage_parallel_plan(&BINDING, &mut host, term_budget, &mut Running)?;
                Ok(host.sink.0)
            })?;
            let peak = runner.peak_in_flight();
            let waits = runner.wait_for_earlier_count();
            let pids = runner.spawned_pids().to_vec();
            let tempdirs = runner.spawned_tempdirs().to_vec();
            let plain = runner
                .into_receipts()
                .into_iter()
                .map(|r| (*r).clone())
                .collect();
            Ok((staged, plain, peak, waits, pids, tempdirs))
        },
        |_, _, _| Ok(LogicalUsage::default()),
    )
    .unwrap();
    assert!(!ctx.is_poisoned());
    drop(remaining_ordinary);
    (value.0, value.1, value.2, value.3, value.4, value.5, used)
}

fn failure_module_id(cause: &WorkerExecutionErrorV1) -> &str {
    match cause {
        WorkerExecutionErrorV1::Host(h) => &h.legacy_failure().module_id,
        WorkerExecutionErrorV1::Vm(f) => &f.module_id,
    }
}

#[derive(Clone, Copy)]
enum FailureTrigger {
    WorkerWallTime(u64),
    CancelTwoLiveWorkers,
}

fn run_parallel_failure_case(
    memory: &MemoryBudget,
    worker_file: &File,
    fx: &MultiNodePlanFixture,
    logical_limit: LogicalUsage,
    trigger: FailureTrigger,
    stop: &AtomicBool,
    ordinary_limit: u64,
) -> (PaidRuleAdapterError, Vec<u32>, Vec<std::path::PathBuf>) {
    let wall_time_ms = match trigger {
        FailureTrigger::WorkerWallTime(ms) => ms,
        FailureTrigger::CancelTwoLiveWorkers => 10_000,
    };
    let worker = raw_worker_with_wall(
        WorkerExecutableV1::SealedFd(worker_file),
        stop,
        wall_time_ms,
    );
    let mut captured_pids = Vec::new();
    let mut captured_tempdirs = Vec::new();
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(memory, &mut io, work(), ordinary_limit, || false).unwrap();
    let err = execute_protected_rule_plan_with_tail(
        &mut ctx,
        stop,
        default_floor(),
        logical_limit,
        zero_later(),
        |scope| {
            let layout = build_group_layout(fx);
            let wnodes = build_wire_nodes(fx, &layout.input_widths);
            let mut runner = PaidParallelRuleRunner::new(&worker, work())?;
            runner.spawned_trace.cancel_on_two_live_workers =
                matches!(trigger, FailureTrigger::CancelTwoLiveWorkers);
            let res = runner.stage_with_scope(scope, stop, |runner, term_budget| {
                let mut host = ParallelSingleGroupHost {
                    specs: layout.specs,
                    sites: layout.sites,
                    wnodes,
                    terminals: layout.terminals,
                    source: TestSource(Some((0..fx.rows).map(|i| 4 + i).collect())),
                    sink: TestSink::default(),
                    runner,
                    parallel: ParallelLimits { max_in_flight: 4 },
                    max_rows: fx.rows as usize,
                };
                fx.compiled
                    .stage_parallel_plan(&BINDING, &mut host, term_budget, &mut Running)
            });
            if matches!(trigger, FailureTrigger::CancelTwoLiveWorkers) {
                assert!(
                    runner.spawned_trace.cancelled_after_pending_poll,
                    "both workers must complete a real pending poll before cancellation"
                );
            }
            captured_pids = runner.spawned_pids().to_vec();
            captured_tempdirs = runner.spawned_tempdirs().to_vec();
            res
        },
        |_, _, _| panic!("tail phase must not run after parallel failure"),
    )
    .unwrap_err();
    assert!(ctx.is_poisoned());
    (err, captured_pids, captured_tempdirs)
}

#[test]
fn fixture_path_worker_is_refused_before_parallel_dispatch() {
    let stop = AtomicBool::new(false);
    let worker = raw_worker_with_wall(
        WorkerExecutableV1::FixturePath(Path::new("/bin/false")),
        &stop,
        10_000,
    );
    let err = match PaidParallelRuleRunner::new(&worker, work()) {
        Ok(_) => panic!("FixturePath worker must be refused"),
        Err(err) => err,
    };
    assert_eq!(err.kind, PaidRuleFailureKind::SandboxUnavailable);
    assert!(matches!(
        err.budget,
        PaidRuleBudgetError::Logical(PortError::Refused)
    ));
}

#[test]
fn diamond_abcd_parallel_matches_serial_across_concurrency_and_reversed_completion() {
    with_installed_worker(|memory, worker_file| {
        let earlier = |n| RuleInputRefV1::EarlierNode { node: n, column: 0 };
        let fx = MultiNodePlanFixture::build(
            vec![
                node(
                    "node_a",
                    vec![RuleInputRefV1::Source(0)],
                    250_000,
                    unary(1, 12_000),
                ),
                node(
                    "node_b",
                    vec![RuleInputRefV1::Source(0)],
                    250_000,
                    unary(2, 0),
                ),
                node(
                    "node_c",
                    vec![earlier(0), earlier(1)],
                    250_000,
                    binary_op(0, 0),
                ),
                node(
                    "node_d",
                    vec![earlier(0), earlier(2)],
                    250_000,
                    binary_op(1, 0),
                ),
            ],
            3,
            2,
        );

        let logical_limit = LogicalUsage {
            calls: 16,
            fuel: 4_000_000,
            work: 65_536,
            input_bytes: 131_072,
            request_bytes: 524_288,
            output_bytes: 32_768,
            live_bytes: 32_768,
            original_events: 0,
        };

        let baseline = memory.used();
        let stop = AtomicBool::new(false);
        let worker = raw_worker_with_wall(WorkerExecutableV1::SealedFd(worker_file), &stop, 10_000);

        let (serial_rows, serial_receipts, serial_used) = {
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
            let ProtectedRulePlanOutcome {
                value: (rows, receipts),
                used,
                remaining_ordinary,
                ..
            } = execute_protected_rule_plan_with_tail(
                &mut ctx,
                &stop,
                default_floor(),
                logical_limit,
                zero_later(),
                |scope| {
                    let layout = build_group_layout(&fx);
                    let wnodes = build_wire_nodes(&fx, &layout.input_widths);
                    let mut runner = PaidSerialRuleRunner::new(&worker, work())?;
                    let staged = runner.stage_with_scope(scope, &stop, |runner, term_budget| {
                        let mut host = SerialSingleGroupHost {
                            specs: layout.specs,
                            sites: layout.sites,
                            wnodes,
                            terminals: layout.terminals,
                            source: TestSource(Some(vec![2, 3])),
                            sink: TestSink::default(),
                            runner,
                            max_rows: fx.rows as usize,
                        };
                        fx.compiled.stage_serial_plan(
                            &BINDING,
                            &mut host,
                            term_budget,
                            &mut Running,
                        )?;
                        Ok(host.sink.0)
                    })?;
                    let plain: Vec<_> = runner
                        .into_receipts()
                        .into_iter()
                        .map(|r| (*r).clone())
                        .collect();
                    Ok((staged, plain))
                },
                |_, _, _| Ok(LogicalUsage::default()),
            )
            .unwrap();
            drop(remaining_ordinary);
            assert_eq!(rows, vec![vec![11, 14]]);
            assert_eq!(receipts.len(), 8);
            (rows, receipts, used)
        };
        assert_eq!(memory.used(), baseline);

        for max_in_flight in [1usize, 2, 4] {
            let (rows, receipts, peak, _, pids, tempdirs, used) = run_parallel_ok(
                memory,
                &worker,
                &fx,
                logical_limit,
                &stop,
                vec![2, 3],
                max_in_flight,
                None,
            );
            assert_eq!(peak, if max_in_flight >= 2 { 2 } else { 1 });
            assert_eq!(rows, serial_rows);
            assert_eq!(used, serial_used);
            assert_eq!(receipts, serial_receipts);
            assert_all_pids_reaped_and_tempdirs_cleaned(&pids, &tempdirs);
            assert_eq!(memory.used(), baseline);
        }
    });
}

#[test]
fn wait_for_earlier_falls_back_cleanly_on_logical_fuel_and_host_byte_scarcity() {
    with_installed_worker(|memory, worker_file| {
        let fx = three_node_fan_in(8_000, unary(3, 0), 6_000, unary(4, 0), 2_000);
        let tight_fuel = LogicalUsage {
            calls: 8,
            fuel: 10_000,
            work: 65_536,
            input_bytes: 65_536,
            request_bytes: 262_144,
            output_bytes: 16_384,
            live_bytes: 32_768,
            original_events: 0,
        };
        let baseline = memory.used();
        let stop = AtomicBool::new(false);
        let worker = raw_worker_with_wall(WorkerExecutableV1::SealedFd(worker_file), &stop, 10_000);

        let (rows, _, peak, waits, pids, tempdirs, used) =
            run_parallel_ok(memory, &worker, &fx, tight_fuel, &stop, vec![5], 4, None);
        assert_eq!(rows, vec![vec![17]]);
        assert!(waits >= 1 && peak == 1 && used.fuel < 10_000);
        assert_all_pids_reaped_and_tempdirs_cleaned(&pids, &tempdirs);
        assert_eq!(memory.used(), baseline);

        let generous_fuel = LogicalUsage {
            fuel: 50_000,
            ..tight_fuel
        };
        let (rows, _, peak, waits, pids, tempdirs, _) = run_parallel_ok(
            memory,
            &worker,
            &fx,
            generous_fuel,
            &stop,
            vec![5],
            4,
            Some(20 << 20),
        );
        assert_eq!(rows, vec![vec![17]]);
        assert!(waits >= 1 && peak == 1);
        assert_all_pids_reaped_and_tempdirs_cleaned(&pids, &tempdirs);
        assert_eq!(memory.used(), baseline);
    });
}

#[test]
fn first_error_determinism_timeout_and_cancellation_cleanup_all_workers_and_memory() {
    with_installed_worker(|memory, worker_file| {
        let logical_limit = LogicalUsage {
            calls: 8,
            fuel: 4_000_000,
            work: 65_536,
            input_bytes: 65_536,
            request_bytes: 262_144,
            output_bytes: 16_384,
            live_bytes: 32_768,
            original_events: 0,
        };
        let huge_fuel = LogicalUsage {
            fuel: 5_000_000_000,
            ..logical_limit
        };
        let baseline = memory.used();

        // 1. B (node 1) traps immediately while A (node 0) burns 15_000 iterations
        //    and then traps: A's declaration-order trap MUST win!
        {
            let fx = three_node_fan_in(
                500_000,
                ParallelGuestBehavior::TrapAfter { burn_iters: 15_000 },
                500_000,
                ParallelGuestBehavior::TrapAfter { burn_iters: 0 },
                500_000,
            );
            let stop = AtomicBool::new(false);
            let (err, pids, tempdirs) = run_parallel_failure_case(
                memory,
                worker_file,
                &fx,
                logical_limit,
                FailureTrigger::WorkerWallTime(10_000),
                &stop,
                100_000,
            );
            assert_eq!(err.kind, PaidRuleFailureKind::Logical(PortError::Refused));
            let audit = err.failure_audit.as_ref().expect("retained VM trap audit");
            assert!(matches!(audit.cause, WorkerExecutionErrorV1::Vm(_)));
            assert_eq!(failure_module_id(&audit.cause), "mod.node_a");
            assert_all_pids_reaped_and_tempdirs_cleaned(&pids, &tempdirs);
            drop(err);
            assert_eq!(memory.used(), baseline);
        }

        // 2. Wall-clock timeout (`wall_time_ms = 120`) on node_a wins over node_b trap!
        {
            let fx = three_node_fan_in(
                2_000_000_000,
                ParallelGuestBehavior::InfiniteSpin,
                500_000,
                ParallelGuestBehavior::TrapAfter { burn_iters: 0 },
                500_000,
            );
            let stop = AtomicBool::new(false);
            let (err, pids, tempdirs) = run_parallel_failure_case(
                memory,
                worker_file,
                &fx,
                huge_fuel,
                FailureTrigger::WorkerWallTime(120),
                &stop,
                500_000,
            );
            assert_eq!(err.kind, PaidRuleFailureKind::SandboxUnavailable);
            assert!(matches!(
                err.budget,
                PaidRuleBudgetError::Logical(PortError::Unavailable)
            ));
            assert_eq!(
                failure_module_id(&err.failure_audit.as_ref().unwrap().cause),
                "mod.node_a"
            );
            assert_all_pids_reaped_and_tempdirs_cleaned(&pids, &tempdirs);
            drop(err);
            assert_eq!(memory.used(), baseline);
        }

        // 3. Asynchronous host cancellation while BOTH node_a and node_b spin concurrently.
        {
            let fx = three_node_fan_in(
                2_000_000_000,
                ParallelGuestBehavior::InfiniteSpin,
                2_000_000_000,
                ParallelGuestBehavior::InfiniteSpin,
                500_000,
            );
            let stop = AtomicBool::new(false);
            let (err, pids, tempdirs) = run_parallel_failure_case(
                memory,
                worker_file,
                &fx,
                huge_fuel,
                FailureTrigger::CancelTwoLiveWorkers,
                &stop,
                500_000,
            );
            assert!(
                stop.load(Ordering::Acquire),
                "cancellation must be delivered"
            );
            assert_eq!(err.kind, PaidRuleFailureKind::Logical(PortError::Cancelled));
            assert!(matches!(
                err.budget,
                PaidRuleBudgetError::Logical(PortError::Cancelled)
            ));
            assert_eq!(pids.len(), 2);
            assert_eq!(tempdirs.len(), 2);
            assert_ne!(tempdirs[0], tempdirs[1]);
            assert_all_pids_reaped_and_tempdirs_cleaned(&pids, &tempdirs);
            drop(err);
            assert_eq!(memory.used(), baseline);
        }

        // 4. Deferred later-node logical admission error (`max_call_rate = 1` on 2-batch node_b):
        //    Batch 0 succeeds (consuming node_b's 1 allowed call); on Batch 1, node_a runs first
        //    (`has_unsettled_earlier == true`) and node_b hits `CallRateExceeded`.
        //    Earlier node_a VM trap MUST win; when node_a succeeds, node_b's CallRateExceeded surfaces!
        {
            let mk_two_batch = |a_behavior: ParallelGuestBehavior| {
                let mut fx =
                    three_node_fan_in_rows(500_000, a_behavior, 500_000, unary(2, 0), 500_000, 2);
                fx.module_limits[1].max_call_rate = 1;
                fx
            };

            let fx_trap = mk_two_batch(ParallelGuestBehavior::UnaryAddTrapOnBatch1 {
                delta: 1,
                burn_iters: 12_000,
            });
            let stop = AtomicBool::new(false);
            let (err, pids, tempdirs) = run_parallel_failure_case(
                memory,
                worker_file,
                &fx_trap,
                logical_limit,
                FailureTrigger::WorkerWallTime(10_000),
                &stop,
                100_000,
            );
            assert_eq!(err.kind, PaidRuleFailureKind::Logical(PortError::Refused));
            assert_eq!(
                failure_module_id(&err.failure_audit.as_ref().unwrap().cause),
                "mod.node_a"
            );
            assert_all_pids_reaped_and_tempdirs_cleaned(&pids, &tempdirs);
            drop(err);
            assert_eq!(memory.used(), baseline);

            let fx_rate = mk_two_batch(ParallelGuestBehavior::UnaryAdd {
                delta: 1,
                burn_iters: 8_000,
            });
            let stop2 = AtomicBool::new(false);
            let (err2, pids2, tempdirs2) = run_parallel_failure_case(
                memory,
                worker_file,
                &fx_rate,
                logical_limit,
                FailureTrigger::WorkerWallTime(10_000),
                &stop2,
                100_000,
            );
            assert_eq!(err2.kind, PaidRuleFailureKind::CallRateExceeded);
            assert_all_pids_reaped_and_tempdirs_cleaned(&pids2, &tempdirs2);
            drop(err2);
            assert_eq!(memory.used(), baseline);
        }

        // 5. Concurrent `stop` toggled AFTER `wait_one` captured a VM trap must NOT mask the trap.
        {
            let fx = MultiNodePlanFixture::build(
                vec![node(
                    "node_a",
                    vec![RuleInputRefV1::Source(0)],
                    500_000,
                    ParallelGuestBehavior::TrapAfter { burn_iters: 0 },
                )],
                0,
                1,
            );
            let stop = AtomicBool::new(false);
            let worker =
                raw_worker_with_wall(WorkerExecutableV1::SealedFd(worker_file), &stop, 10_000);
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
            let err = execute_protected_rule_plan_with_tail(
                &mut ctx,
                &stop,
                default_floor(),
                logical_limit,
                zero_later(),
                |scope| {
                    let layout = build_group_layout(&fx);
                    let mut runner = PaidParallelRuleRunner::new(&worker, work())?;
                    runner.stage_with_scope(scope, &stop, |runner, term_budget| {
                        use oasis7_wasm_orchestrator::LogicalBudgetPort;
                        let ticket = term_budget.reserve(LogicalUsage {
                            live_bytes: 64,
                            ..Default::default()
                        })?;
                        let res = (|| {
                            let ParallelAdmit::Dispatched(_) = runner.admit(
                                term_budget,
                                0,
                                &layout.sites[0],
                                BatchRange { first: 0, rows: 1 },
                                &[&[4]],
                                false,
                                &mut Running,
                            )?
                            else {
                                panic!("expected Dispatched");
                            };
                            let (idx, completion) = runner.wait_one(term_budget, &mut Running)?;
                            assert_eq!(idx, 0);
                            stop.store(true, Ordering::Release);
                            runner
                                .settle(term_budget, 0, &layout.sites[0], completion, &mut Running)
                                .map(|_| ())
                        })();
                        term_budget.release(ticket);
                        res
                    })
                },
                |_, _, _| panic!("tail phase must not run"),
            )
            .unwrap_err();
            assert_eq!(err.kind, PaidRuleFailureKind::Logical(PortError::Refused));
            assert!(matches!(
                err.failure_audit.as_ref().unwrap().cause,
                WorkerExecutionErrorV1::Vm(_)
            ));
            drop(err);
            drop(ctx);
            assert_eq!(memory.used(), baseline);
        }
    });
}
