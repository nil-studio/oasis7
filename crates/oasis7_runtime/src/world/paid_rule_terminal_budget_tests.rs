use super::*;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_orchestrator::{
    BatchRange, CancellationPort, ExecutionBinding, FrozenRows, ReservedTerminalGroup, SinkPort,
    TerminalColumn, TerminalGroupLimits, TerminalSpec, rule_plan::RuleDescriptorRefV1,
};

fn live(n: u64) -> LogicalUsage {
    LogicalUsage {
        live_bytes: n,
        ..Default::default()
    }
}

struct Running;
impl CancellationPort for Running {
    fn check(&mut self) -> Result<(), PortError> {
        Ok(())
    }
}

struct Sink {
    count: usize,
    fail: bool,
}
impl SinkPort for Sink {
    fn stage(
        &mut self,
        binding: &ExecutionBinding,
        _: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        assert_eq!(binding.plan, [2; 32]);
        assert_eq!(rows.column(0), Some(&[7][..]));
        self.count += 1;
        if self.fail && self.count == 2 {
            return Err(PortError::Refused);
        }
        Ok(())
    }
}

#[test]
fn terminal_budget_spans_groups_and_preserves_later_reservations() {
    let descriptor = RuleDescriptorRefV1 {
        id: "sink".into(),
        version: "1".into(),
        hash: [4; 32],
    };
    let columns = [TerminalColumn { min: 0, max: 10 }];
    let specs = [
        TerminalSpec {
            descriptor: &descriptor,
            columns: &columns,
        },
        TerminalSpec {
            descriptor: &descriptor,
            columns: &columns,
        },
    ];
    let binding = ExecutionBinding {
        execution: [1; 32],
        plan: [2; 32],
        candidate_read_point: [3; 32],
    };
    let limits = TerminalGroupLimits {
        max_rows: 1,
        max_terminals: 2,
        max_columns: 2,
        live_bytes: 112,
    };
    for (available, fail) in [(116, false), (115, false), (116, true)] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let stop = AtomicBool::new(false);
        let mut ledger = PaidRuleBudgetScope::new(
            &mut ctx,
            LogicalUsage {
                calls: 3,
                ..live(available)
            },
        )
        .unwrap();
        let bound = LogicalUsage {
            calls: 1,
            ..live(1)
        };
        ledger.with_reserved(bound, |_| Ok(bound)).unwrap();
        let mut sink = Sink { count: 0, fail };
        let mut phases = 0;
        let result = ledger.with_protected_tail(
            &stop,
            LaterBounds {
                fifo: live(1),
                due: live(1),
                commit_preparation: live(1),
            },
            |budget| {
                budget.with_terminal_budget(&stop, |port| {
                    let baseline = memory.used();
                    for rows in [0, 1, 1] {
                        let mut group = ReservedTerminalGroup::new(
                            port,
                            binding,
                            &specs,
                            rows,
                            limits,
                            &mut Running,
                        )?;
                        let bytes = group.reserved_logical_bytes() as usize;
                        assert_eq!(memory.used(), baseline + 2 * bytes);
                        if rows != 0 {
                            group.with_budget(|b| {
                                b.with_call(|scope| {
                                    scope.with_reserved(bound, |_| Ok(bound))?;
                                    Ok(())
                                })
                            })?;
                            let batch = BatchRange { first: 0, rows: 1 };
                            for index in 0..2 {
                                group.append(index, batch, &[&[7]], &mut Running)?;
                            }
                        }
                        group.stage_all(&mut sink, &mut Running)?;
                        assert_eq!(memory.used(), baseline);
                    }
                    Ok(())
                })
            },
            |_, _| {
                phases += 1;
                Ok(live(1))
            },
        );
        let ok = !fail && available == 116;
        assert_eq!(result.is_ok(), ok);
        assert_eq!(
            sink.count,
            if ok {
                4
            } else if fail {
                2
            } else {
                0
            }
        );
        assert_eq!(phases, if ok { 3 } else { 0 });
        assert_eq!(ledger.used().calls, if ok { 3 } else { 1 });
        assert_eq!(ledger.reserved_live_peak(), if ok { 116 } else { 1 });
        drop(ledger);
        assert_eq!(ctx.is_poisoned(), !ok);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn terminal_budget_latches_rejections_and_lost_tickets() {
    for case in [
        "lost", "foreign", "overlap", "settle", "zero", "mixed", "overflow", "idle", "call",
        "physical", "cancel",
    ] {
        let stop = AtomicBool::new(false);
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let mut ledger = PaidRuleBudgetScope::new(&mut ctx, live(u64::MAX)).unwrap();
        let result = ledger.with_terminal_budget(&stop, |port| {
            match case {
                "zero" => {
                    assert_terminal_budget_err(&port.reserve(live(0)), "port.reserve(live(0))")
                }
                "mixed" => assert_terminal_budget_err(
                    &port.reserve(LogicalUsage {
                        calls: 1,
                        ..live(1)
                    }),
                    "port.reserve(LogicalUsage { calls: 1, ..live(1) })",
                ),
                "overflow" => assert!(matches!(
                    port.reserve(live(u64::MAX)),
                    Err(PortError::Limit)
                )),
                "idle" => assert_terminal_budget_err(
                    &port.with_call(|_| panic!()),
                    "port.with_call(|_| panic!())",
                ),
                "physical" => {
                    let remaining = (1 << 20) - memory.used();
                    let held = memory
                        .reserve(remaining - 111, MemoryClass::Ordinary)
                        .unwrap();
                    assert_terminal_budget_err(&port.reserve(live(56)), "port.reserve(live(56))");
                    drop(held);
                }
                _ => {
                    let ticket = port.reserve(live(56))?;
                    match case {
                        "lost" => return Ok(()),
                        "foreign" => {
                            static OTHER: u8 = 1;
                            port.release(Ticket(&OTHER));
                            assert!(port.active.is_some());
                        }
                        "overlap" => assert_terminal_budget_err(
                            &port.reserve(live(56)),
                            "port.reserve(live(56))",
                        ),
                        "settle" => {
                            assert_eq!(port.settle(ticket, live(56)), Err(PortError::Refused));
                            return Ok(());
                        }
                        "call" => assert_eq!(
                            port.with_call(|_| Err(PortError::Limit.into())),
                            Err(PortError::Limit)
                        ),
                        "cancel" => stop.store(true, Ordering::Release),
                        _ => unreachable!(),
                    }
                    port.release(ticket);
                }
            }
            Ok(())
        });
        assert_terminal_budget_err(&result, &format!("{case}"));
        if case == "physical" {
            assert!(matches!(result, Err(PaidRuleBudgetError::Control(_))));
        }
        assert_eq!(ledger.reserved_live_peak(), 0);
        drop(ledger);
        assert!(ctx.is_poisoned());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn terminal_budget_returns_charge_on_unwind() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let mut ledger = PaidRuleBudgetScope::new(&mut ctx, live(56)).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ledger.with_terminal_budget(&AtomicBool::new(false), |port| {
            let _ticket = port.reserve(live(56))?;
            panic!("abort staging");
        })
    }));
    assert_terminal_budget_err(&result, "result");
    assert_eq!(ledger.reserved_live_peak(), 0);
    drop(ledger);
    assert!(ctx.is_poisoned());
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn terminal_budget_holds_exact_capacity_and_checks_after_release() {
    use std::cell::Cell;
    for cancel in [false, true] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let stop = AtomicBool::new(false);
        let mut io = quota();
        let released = Cell::new(false);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || {
            if released.get() && cancel {
                stop.store(true, Ordering::Release);
            }
            false
        })
        .unwrap();
        let mut ledger = PaidRuleBudgetScope::new(&mut ctx, live(56)).unwrap();
        let result = ledger.with_terminal_budget(&stop, |port| {
            let held = memory
                .reserve((1 << 20) - memory.used() - 112, MemoryClass::Ordinary)
                .unwrap();
            let ticket = port.reserve(live(56))?;
            assert_terminal_budget_err(
                &memory.reserve(1, MemoryClass::Ordinary),
                "memory.reserve(1, MemoryClass::Ordinary)",
            );
            port.release(ticket);
            let reclaimed = memory.reserve(112, MemoryClass::Ordinary).unwrap();
            drop((held, reclaimed));
            released.set(true);
            Ok(())
        });
        if cancel {
            assert!(matches!(
                result,
                Err(PaidRuleBudgetError::Logical(PortError::Cancelled))
            ));
        } else {
            result.unwrap();
        }
        assert_eq!(ledger.reserved_live_peak(), if cancel { 0 } else { 56 });
        drop(ledger);
        assert_eq!(ctx.is_poisoned(), cancel);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

fn assert_terminal_budget_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: &str,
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
