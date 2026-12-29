#![allow(unused_imports, dead_code)]
use super::*;

#[test]
fn protected_rule_plan_threads_one_context_hands_off_ordinary_reservation_and_records_receipts() {
    with_installed_worker(|memory, total, file| {
        let fx = SingleNodePlanFixture::build(GuestMode::EchoFive, 2, 4, 2048);
        let stop = AtomicBool::new(false);
        let worker = raw_worker(WorkerExecutableV1::SealedFd(file), &stop);

        let baseline = memory.used();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100, || false).unwrap();

        let floor = ControlBudgetFloor {
            visits: 500,
            work_bytes: 4096,
            ordinary_bytes: 8192,
            nodes: 4,
            read_bytes: 1024,
            write_bytes: 1024,
            operations: 3,
        };
        let later_bounds = LaterBounds {
            fifo: LogicalUsage {
                work: 10,
                original_events: 1,
                ..Default::default()
            },
            due: LogicalUsage {
                work: 5,
                ..Default::default()
            },
            commit_preparation: LogicalUsage {
                work: 15,
                ..Default::default()
            },
        };
        let logical_limit = LogicalUsage {
            calls: 2,
            fuel: 4096,
            work: 100,
            input_bytes: 16_384,
            request_bytes: 65_536,
            output_bytes: 4096,
            live_bytes: 4096,
            original_events: 2,
        };

        let mut rules_pool_drain: Option<MemoryReservation> = None;
        let mut tail_pool_drains: Vec<MemoryReservation> = Vec::with_capacity(3);
        let mut tail_splits = Vec::with_capacity(3);

        let outcome = execute_protected_rule_plan_with_tail(
            &mut ctx,
            &stop,
            floor,
            logical_limit,
            later_bounds,
            |scope| {
                let group = &fx.compiled.plan().groups[0];
                let sched = &fx.compiled.schedules()[0];
                let specs = vec![
                    ColumnSpec {
                        consumers: sched.source(0).unwrap(),
                        min: 0,
                        max: 10,
                    },
                    ColumnSpec {
                        consumers: sched.output(0, 0).unwrap(),
                        min: 0,
                        max: 10,
                    },
                ];
                let sites = vec![SerialCallSite {
                    binding: BINDING,
                    group_id: &group.group_id,
                    node: &group.nodes[0],
                    time: 7,
                    journal_height: 8,
                    world_config_hash: [9; 32],
                    wasm: fx.wasm.clone(),
                    module_limits: &fx.module_limits,
                    effective: &group.nodes[0].batch_limits,
                    outputs: &[(0, 10)],
                    bounds: RuleWireBoundsV1 {
                        max_bytes: 16_384,
                        max_items: 1024,
                    },
                }];
                let widths = [ColumnWidth::Source(0)];
                let fixed = WireEnvelopeFixed {
                    input: 128,
                    request: 256,
                    output: 160,
                };
                let val_bytes = canonical_head_len(1) + canonical_head_len(10);
                let wnodes = vec![WireNode {
                    node_id: &group.nodes[0].node_id,
                    limits: &group.nodes[0].batch_limits,
                    fixed,
                    input_columns: &widths,
                    output_values_bytes: val_bytes,
                }];
                let term_cols = [TerminalColumn { min: 0, max: 10 }];
                let terminals = vec![TerminalSpec {
                    descriptor: &group.sinks[0].adapter,
                    columns: &term_cols,
                }];

                let mut runner = PaidSerialRuleRunner::new(&worker, work())?;
                let staged_rows =
                    runner.stage_with_scope(scope, &stop, |runner, term_budget| {
                        let mut host = SingleGroupHost {
                            specs,
                            sites,
                            wnodes,
                            terminals,
                            source: TestSource(Some(vec![9, 4])),
                            sink: TestSink::default(),
                            runner,
                            max_rows: 2,
                        };
                        fx.compiled.stage_serial_plan(
                            &BINDING,
                            &mut host,
                            term_budget,
                            &mut Running,
                        )?;
                        Ok(host.sink.0)
                    })?;
                let receipts = runner.into_receipts();
                // Drain 100% of remaining unlocked pool while `floor.ordinary_bytes` is already locked!
                let spare = total - memory.used();
                if spare > 0 {
                    rules_pool_drain = Some(memory.reserve(spare, MemoryClass::Ordinary).unwrap());
                }
                assert_paid_rule_adapter_err(
                    &memory.reserve_ordinary(1),
                    "memory.reserve_ordinary(1)",
                );
                Ok((staged_rows, receipts))
            },
            |phase, tail_ctx, held_ordinary| {
                // Continuing `tail_ctx` still has >= `floor.visits` and `floor.work_bytes`!
                tail_ctx.charge_work(10, 128)?;
                // Also drain the bookkeeping bytes freed when `PaidRuleBudgetScope` exited, proving
                // `held_ordinary` (`floor.ordinary_bytes`) remained continuously held across the handoff!
                let spare = total - memory.used();
                if spare > 0 {
                    tail_pool_drains.push(memory.reserve(spare, MemoryClass::Ordinary).unwrap());
                }
                assert_paid_rule_adapter_err(
                    &memory.reserve_ordinary(1),
                    "memory.reserve_ordinary(1)",
                );
                let slice = held_ordinary.split(2048).expect("split protected floor");
                tail_splits.push((phase, slice));
                Ok(match phase {
                    LaterPhase::Fifo => LogicalUsage {
                        work: 7,
                        original_events: 1,
                        ..Default::default()
                    },
                    LaterPhase::Due => LogicalUsage {
                        work: 3,
                        ..Default::default()
                    },
                    LaterPhase::CommitPreparation => LogicalUsage {
                        work: 11,
                        ..Default::default()
                    },
                })
            },
        )
        .unwrap();

        drop(tail_pool_drains);
        drop(rules_pool_drain);
        let (staged, receipts) = outcome.value;
        assert_eq!(staged, vec![vec![5, 5]]);
        assert_eq!(receipts.len(), 2);
        assert_eq!(receipts[0].batch, BatchRange { first: 0, rows: 1 });
        assert_eq!(receipts[1].batch, BatchRange { first: 1, rows: 1 });
        assert_ne!(
            receipts[0].delivery.request_sha256,
            receipts[1].delivery.request_sha256
        );
        assert!(receipts[0].logical.fuel > 0 && receipts[0].logical.fuel < 2048);
        assert_eq!(outcome.used.calls, 2);
        assert_eq!(outcome.used.work, 7 + 3 + 11);
        assert_eq!(outcome.used.original_events, 1);
        assert_eq!(outcome.remaining_ordinary.bytes(), 8192 - 3 * 2048);
        assert_eq!(tail_splits.len(), 3);

        drop(tail_splits);
        drop(receipts);
        drop(outcome.remaining_ordinary);
        drop(ctx);
        assert_eq!(memory.used(), baseline);
    });
}

#[test]
fn cumulative_call_rate_trap_classification_and_protected_floor_reject_without_leaks() {
    with_installed_worker(|memory, _total, file| {
        let stop = AtomicBool::new(false);
        let worker = raw_worker(WorkerExecutableV1::SealedFd(file), &stop);

        // 1. Cumulative `max_call_rate = 1` across 2 batches rejects batch 2 before dispatch.
        {
            let fx = SingleNodePlanFixture::build(GuestMode::EchoFive, 2, 1, 2048);
            let baseline = memory.used();
            let mut io = quota();
            let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100, || false).unwrap();
            let err = execute_protected_rule_plan_with_tail(
                &mut ctx,
                &stop,
                ControlBudgetFloor {
                    visits: 16,
                    work_bytes: 64,
                    ordinary_bytes: 256,
                    nodes: 0,
                    read_bytes: 0,
                    write_bytes: 0,
                    operations: 0,
                },
                LogicalUsage {
                    calls: 4,
                    fuel: 8192,
                    input_bytes: 16_384,
                    request_bytes: 65_536,
                    output_bytes: 4096,
                    live_bytes: 4096,
                    ..Default::default()
                },
                LaterBounds {
                    fifo: LogicalUsage::default(),
                    due: LogicalUsage::default(),
                    commit_preparation: LogicalUsage::default(),
                },
                |scope| {
                    let group = &fx.compiled.plan().groups[0];
                    let sched = &fx.compiled.schedules()[0];
                    let specs = vec![
                        ColumnSpec {
                            consumers: sched.source(0).unwrap(),
                            min: 0,
                            max: 10,
                        },
                        ColumnSpec {
                            consumers: sched.output(0, 0).unwrap(),
                            min: 0,
                            max: 10,
                        },
                    ];
                    let sites = vec![SerialCallSite {
                        binding: BINDING,
                        group_id: &group.group_id,
                        node: &group.nodes[0],
                        time: 7,
                        journal_height: 8,
                        world_config_hash: [9; 32],
                        wasm: fx.wasm.clone(),
                        module_limits: &fx.module_limits,
                        effective: &group.nodes[0].batch_limits,
                        outputs: &[(0, 10)],
                        bounds: RuleWireBoundsV1 {
                            max_bytes: 16_384,
                            max_items: 1024,
                        },
                    }];
                    let widths = [ColumnWidth::Source(0)];
                    let fixed = WireEnvelopeFixed {
                        input: 128,
                        request: 256,
                        output: 160,
                    };
                    let val_bytes = canonical_head_len(1) + canonical_head_len(10);
                    let wnodes = vec![WireNode {
                        node_id: &group.nodes[0].node_id,
                        limits: &group.nodes[0].batch_limits,
                        fixed,
                        input_columns: &widths,
                        output_values_bytes: val_bytes,
                    }];
                    let term_cols = [TerminalColumn { min: 0, max: 10 }];
                    let terminals = vec![TerminalSpec {
                        descriptor: &group.sinks[0].adapter,
                        columns: &term_cols,
                    }];
                    let retry_site = SerialCallSite {
                        binding: BINDING,
                        group_id: &group.group_id,
                        node: &group.nodes[0],
                        time: 7,
                        journal_height: 8,
                        world_config_hash: [9; 32],
                        wasm: fx.wasm.clone(),
                        module_limits: &fx.module_limits,
                        effective: &group.nodes[0].batch_limits,
                        outputs: &[(0, 10)],
                        bounds: RuleWireBoundsV1 {
                            max_bytes: 16_384,
                            max_items: 1024,
                        },
                    };
                    let mut runner = PaidSerialRuleRunner::new(&worker, work())?;
                    let stage_err = runner
                        .stage_with_scope(scope, &stop, |runner, term_budget| {
                            let mut host = SingleGroupHost {
                                specs,
                                sites,
                                wnodes,
                                terminals,
                                source: TestSource(Some(vec![9, 4])),
                                sink: TestSink::default(),
                                runner,
                                max_rows: 2,
                            };
                            fx.compiled.stage_serial_plan(
                                &BINDING,
                                &mut host,
                                term_budget,
                                &mut Running,
                            )
                        })
                        .unwrap_err();
                    // Poisoned runner hides partial receipts and refuses reuse on a fresh TerminalBudget,
                    // preventing cumulative `max_call_rate` counters from being wiped and bypassed.
                    assert!(runner.is_poisoned());
                    assert!(runner.receipts().is_empty());
                    let retry = scope.with_terminal_budget(&stop, |fresh_budget| {
                        let res = runner.run_node(
                            fresh_budget,
                            &retry_site,
                            BatchRange { first: 0, rows: 1 },
                            &[&[9]],
                            &mut Running,
                        );
                        assert_eq!(res.unwrap_err(), PortError::Refused);
                        Ok(())
                    });
                    assert_paid_rule_adapter_err(&retry, "retry");
                    assert!(runner.into_receipts().is_empty());
                    Err::<(), _>(stage_err)
                },
                |_, _, _| panic!("later phase must not run after rule failure"),
            )
            .unwrap_err();
            assert_eq!(err.kind, PaidRuleFailureKind::CallRateExceeded);
            assert!(ctx.is_poisoned());
            drop(err);
            drop(ctx);
            assert_eq!(memory.used(), baseline);
        }

        // 2. Guest VM trap (`unreachable`) surfaces `Logical(PortError::Refused)` with `Vm` audit.
        {
            let fx = SingleNodePlanFixture::build(GuestMode::Trap, 1, 4, 2048);
            let baseline = memory.used();
            let mut io = quota();
            let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100, || false).unwrap();
            let err = execute_protected_rule_plan_with_tail(
                &mut ctx,
                &stop,
                ControlBudgetFloor {
                    visits: 16,
                    work_bytes: 64,
                    ordinary_bytes: 256,
                    nodes: 0,
                    read_bytes: 0,
                    write_bytes: 0,
                    operations: 0,
                },
                LogicalUsage {
                    calls: 2,
                    fuel: 4096,
                    input_bytes: 16_384,
                    request_bytes: 65_536,
                    output_bytes: 4096,
                    live_bytes: 4096,
                    ..Default::default()
                },
                LaterBounds {
                    fifo: LogicalUsage::default(),
                    due: LogicalUsage::default(),
                    commit_preparation: LogicalUsage::default(),
                },
                |scope| {
                    let group = &fx.compiled.plan().groups[0];
                    let sched = &fx.compiled.schedules()[0];
                    let specs = vec![
                        ColumnSpec {
                            consumers: sched.source(0).unwrap(),
                            min: 0,
                            max: 10,
                        },
                        ColumnSpec {
                            consumers: sched.output(0, 0).unwrap(),
                            min: 0,
                            max: 10,
                        },
                    ];
                    let sites = vec![SerialCallSite {
                        binding: BINDING,
                        group_id: &group.group_id,
                        node: &group.nodes[0],
                        time: 7,
                        journal_height: 8,
                        world_config_hash: [9; 32],
                        wasm: fx.wasm.clone(),
                        module_limits: &fx.module_limits,
                        effective: &group.nodes[0].batch_limits,
                        outputs: &[(0, 10)],
                        bounds: RuleWireBoundsV1 {
                            max_bytes: 16_384,
                            max_items: 1024,
                        },
                    }];
                    let widths = [ColumnWidth::Source(0)];
                    let fixed = WireEnvelopeFixed {
                        input: 128,
                        request: 256,
                        output: 160,
                    };
                    let val_bytes = canonical_head_len(1) + canonical_head_len(10);
                    let wnodes = vec![WireNode {
                        node_id: &group.nodes[0].node_id,
                        limits: &group.nodes[0].batch_limits,
                        fixed,
                        input_columns: &widths,
                        output_values_bytes: val_bytes,
                    }];
                    let term_cols = [TerminalColumn { min: 0, max: 10 }];
                    let terminals = vec![TerminalSpec {
                        descriptor: &group.sinks[0].adapter,
                        columns: &term_cols,
                    }];
                    let mut runner = PaidSerialRuleRunner::new(&worker, work())?;
                    runner.stage_with_scope(scope, &stop, |runner, term_budget| {
                        let mut host = SingleGroupHost {
                            specs,
                            sites,
                            wnodes,
                            terminals,
                            source: TestSource(Some(vec![9])),
                            sink: TestSink::default(),
                            runner,
                            max_rows: 1,
                        };
                        fx.compiled.stage_serial_plan(
                            &BINDING,
                            &mut host,
                            term_budget,
                            &mut Running,
                        )
                    })
                },
                |_, _, _| panic!("later phase must not run after VM trap"),
            )
            .unwrap_err();
            assert_eq!(err.kind, PaidRuleFailureKind::Logical(PortError::Refused));
            let audit = err.failure_audit.as_ref().expect("retained VM trap audit");
            assert!(matches!(audit.cause, WorkerExecutionErrorV1::Vm(_)));
            assert!(ctx.is_poisoned());
            drop(err);
            drop(ctx);
            assert_eq!(memory.used(), baseline);
        }

        // 3. Logical `LaterBounds` starvation rejects admission before rule execution.
        {
            let baseline = memory.used();
            let mut io = quota();
            let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100, || false).unwrap();
            let err = execute_protected_rule_plan_with_tail(
                &mut ctx,
                &stop,
                ControlBudgetFloor {
                    visits: 16,
                    work_bytes: 64,
                    ordinary_bytes: 256,
                    nodes: 0,
                    read_bytes: 0,
                    write_bytes: 0,
                    operations: 0,
                },
                LogicalUsage {
                    fuel: 100,
                    ..Default::default()
                },
                LaterBounds {
                    fifo: LogicalUsage {
                        fuel: 60,
                        ..Default::default()
                    },
                    due: LogicalUsage {
                        fuel: 30,
                        ..Default::default()
                    },
                    commit_preparation: LogicalUsage {
                        fuel: 11,
                        ..Default::default()
                    },
                },
                |_| -> Result<(), _> { panic!("rules must not run when LaterBounds exceed limit") },
                |_, _, _| panic!("later phase must not run"),
            )
            .unwrap_err();
            assert_eq!(err.kind, PaidRuleFailureKind::Logical(PortError::Limit));
            assert!(ctx.is_poisoned());
            drop(ctx);
            assert_eq!(memory.used(), baseline);
        }
    });
}

#[test]
fn physical_floor_exact_survival_breach_max_depth_poisoning_and_final_poll_cancel() {
    use std::cell::Cell;

    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let empty_later = LaterBounds {
        fifo: LogicalUsage::default(),
        due: LogicalUsage::default(),
        commit_preparation: LogicalUsage::default(),
    };
    let mk_floor = || ControlBudgetFloor {
        visits: 300,
        work_bytes: 1500,
        ordinary_bytes: 3072,
        nodes: 0,
        read_bytes: 0,
        write_bytes: 0,
        operations: 0,
    };
    let floor = mk_floor();
    // Exact pre-rule budget required by `execute_protected_rule_plan_with_tail` + `PaidRuleBudgetScope`:
    // 10 * COUNTER_WORK (10 * 64 = 640) + COUNTER_WORK (scope::new = 64) = 704 visits;
    // phase_bytes (256) + 6 * COUNTER_BYTES (6 * 320 = 1920) + size_of::<PaidRuleBudgetScope>() (128) bytes.
    let scope_bytes = size_of::<
        PaidRuleBudgetScope<'_, RestrictedControlBacking<'_, '_, '_, fn() -> bool>>,
    >() as u64;
    let phase_bytes =
        (size_of::<LaterBounds>() + size_of::<[(LaterPhase, LogicalUsage); 3]>()) as u64;
    let overhead_visits = 11 * COUNTER_WORK;
    let overhead_bytes = phase_bytes + 6 * (COUNTER_BYTES as u64) + scope_bytes;

    // 1. Exact-floor survival: rules spend 100% of their non-floor budget (`rule_visits = 50`,
    // `rule_bytes = 400`), and the 3 tail phases consume 100.0% of `floor` without erosion!
    {
        let stop = AtomicBool::new(false);
        let mut io = quota();
        let mut allowance = work();
        allowance.visits_remaining = floor.visits + overhead_visits + 50;
        allowance.bytes_remaining = floor.work_bytes + overhead_bytes + 400;
        allowance.max_depth = usize::MAX;
        let mut ctx = ControlPageContext::new(&memory, &mut io, allowance, 100, || false).unwrap();
        let mut splits = Vec::new();
        let outcome = execute_protected_rule_plan_with_tail(
            &mut ctx,
            &stop,
            mk_floor(),
            LogicalUsage::default(),
            empty_later,
            |scope| {
                scope.charge_replay_work(&stop, 50, 400)?;
                Ok(7u32)
            },
            |_phase, tail_ctx, held_ordinary| {
                tail_ctx.charge_work(100, 500)?;
                splits.push(held_ordinary.split(1024).expect("exact 1/3 ordinary floor"));
                Ok(LogicalUsage::default())
            },
        )
        .unwrap();
        assert_eq!(outcome.value, 7);
        assert_eq!(outcome.remaining_ordinary.bytes(), 0);
        // Zero extra visits remain after consuming 100% of `floor`.
        assert_paid_rule_adapter_err(&ctx.charge_work(1, 0), "ctx.charge_work(1, 0)");
        drop(splits);
        drop(outcome);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    // 2. Physical floor breach (`+1` rule visit into `floor`) with `max_depth == usize::MAX`
    // rejects rule execution AND deterministically poisons `ControlPageContext`.
    {
        let stop = AtomicBool::new(false);
        let mut io = quota();
        let mut allowance = work();
        allowance.visits_remaining = floor.visits + overhead_visits + 50;
        allowance.bytes_remaining = floor.work_bytes + overhead_bytes + 400;
        allowance.max_depth = usize::MAX;
        let mut ctx = ControlPageContext::new(&memory, &mut io, allowance, 100, || false).unwrap();
        let err = execute_protected_rule_plan_with_tail(
            &mut ctx,
            &stop,
            mk_floor(),
            LogicalUsage::default(),
            empty_later,
            |scope| {
                // Attempt to spend 51 visits (1 visit into `floor.visits`).
                scope.charge_replay_work(&stop, 51, 400)?;
                Ok(())
            },
            |_, _, _| panic!("tail phase must not run on physical floor breach"),
        )
        .unwrap_err();
        assert_eq!(err.kind, PaidRuleFailureKind::Control);
        assert!(ctx.is_poisoned());
        drop(err);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    // 3. Final-poll cancellation race: `ctx`'s final `contribute` poll sets `stop = true`
    // while returning `false`; outcome is discarded and `ctx` is poisoned with `Cancelled`.
    {
        let polls = Cell::new(0usize);
        // Measure exact poll count on a clean run first.
        {
            let probe_stop = AtomicBool::new(false);
            let mut io = quota();
            let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100, || {
                polls.set(polls.get() + 1);
                false
            })
            .unwrap();
            let ok = execute_protected_rule_plan_with_tail(
                &mut ctx,
                &probe_stop,
                mk_floor(),
                LogicalUsage::default(),
                empty_later,
                |_| Ok(()),
                |_, _, _| Ok(LogicalUsage::default()),
            )
            .unwrap();
            drop(ok);
        }
        let final_poll = polls.get();
        assert!(final_poll > 1);

        let stop = AtomicBool::new(false);
        let seen = Cell::new(0usize);
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100, || {
            let n = seen.get() + 1;
            seen.set(n);
            if n == final_poll {
                stop.store(true, Ordering::Release);
            }
            false
        })
        .unwrap();
        let err = execute_protected_rule_plan_with_tail(
            &mut ctx,
            &stop,
            mk_floor(),
            LogicalUsage::default(),
            empty_later,
            |_| Ok(99u32),
            |_, _, _| Ok(LogicalUsage::default()),
        )
        .unwrap_err();
        assert_eq!(err.kind, PaidRuleFailureKind::Logical(PortError::Cancelled));
        assert!(ctx.is_poisoned());
        drop(err);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

fn assert_paid_rule_adapter_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
