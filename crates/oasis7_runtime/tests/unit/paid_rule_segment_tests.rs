//! Use actual independent worker measurements as comparison material.
use super::*;

fn record(memory: &MemoryBudget, file: &File, fixture: &Fixture) -> ExpectedCall {
    let stop = AtomicBool::new(false);
    let attempt = once(
        memory,
        source(file, &stop),
        fixture,
        upper(&fixture.prepare(memory)),
        || false,
    );
    ExpectedCall {
        delivery: attempt.delivery_audit.unwrap(),
        logical: attempt.settlement.unwrap(),
    }
}

fn limit(calls: u64) -> LogicalUsage {
    LogicalUsage {
        calls,
        fuel: 8192,
        input_bytes: 16384,
        request_bytes: 65536,
        output_bytes: 4096,
        ..Default::default()
    }
}

fn check(
    memory: &MemoryBudget,
    file: &File,
    fixtures: &[&Fixture],
    records: &[ExpectedCall],
    calls: u64,
) -> SegmentAttempt {
    let stop = AtomicBool::new(false);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
    let mut budget = PaidRuleBudgetScope::new(&mut ctx, limit(calls)).unwrap();
    let prepared = fixtures
        .iter()
        .map(|f| f.prepare(memory))
        .collect::<Vec<_>>();
    let outcome = source(file, &stop).check_segment(&mut budget, prepared.into_iter(), records);
    if outcome.settlement.is_ok() {
        let used = budget.used();
        assert_eq!(used.calls, records.len() as u64);
        assert_eq!(
            used.fuel,
            records.iter().map(|r| r.logical.fuel).sum::<u64>()
        );
        assert_eq!(
            used.input_bytes,
            records.iter().map(|r| r.logical.input_bytes).sum::<u64>()
        );
        assert_eq!(
            used.request_bytes,
            records.iter().map(|r| r.logical.request_bytes).sum::<u64>()
        );
        assert_eq!(
            used.output_bytes,
            records.iter().map(|r| r.logical.output_bytes).sum::<u64>()
        );
    } else {
        assert_eq!(budget.used(), LogicalUsage::default());
    }
    drop(budget);
    assert_eq!(ctx.is_poisoned(), outcome.settlement.is_err());
    outcome
}

#[test]
fn serial_segment_checks_order_and_exact_count() {
    fixture(|memory, file| {
        let a = call(memory, Guest::Good, 1024);
        let b = call(memory, Guest::Good, 2048);
        let first = record(memory, file, &a);
        let second = record(memory, file, &b);
        assert_ne!(
            first.delivery.request_sha256,
            second.delivery.request_sha256
        );
        let records = [first, second];
        let ok = check(memory, file, &[&a, &b], &records, 2);
        ok.settlement.unwrap();
        assert_eq!(ok.last_index, Some(1));
        assert_eq!(ok.delivery_audit, Some(second.delivery));

        let wrong = check(memory, file, &[&b, &a], &records, 2);
        assert_eq!(wrong.last_index, Some(0));
        assert_eq!(wrong.delivery_audit, Some(second.delivery));
        assert!(matches!(
            wrong.settlement,
            Err(PaidRuleBudgetError::Logical(PortError::InvalidData))
        ));
        for result in [
            check(memory, file, &[], &[], 2),
            check(memory, file, &[&a], &records, 2),
            check(memory, file, &[&a, &b], &records[..1], 2),
        ] {
            assert!(result.settlement.is_err());
            assert_eq!(result.last_index, None);
            assert!(result.delivery_audit.is_none() && result.failure_audit.is_none());
        }
    });
}

#[test]
fn serial_segment_discards_prefix_on_substitution_or_worker_failure() {
    fixture(|memory, file| {
        let good = call(memory, Guest::Good, 1024);
        let record = record(memory, file, &good);
        let mutations: &[fn(&mut ExpectedCall)] = &[
            |r| r.delivery.request_sha256[0] ^= 1,
            |r| r.delivery.output_sha256[0] ^= 1,
            |r| r.delivery.usage.fuel_used += 1,
            |r| r.logical.request_bytes += 1,
        ];
        for mutate in mutations {
            let mut other = record;
            mutate(&mut other);
            let result = check(memory, file, &[&good, &good], &[record, other], 2);
            assert!(matches!(
                result.settlement,
                Err(PaidRuleBudgetError::Logical(PortError::InvalidData))
            ));
            assert_eq!(result.last_index, Some(1));
            assert_eq!(result.delivery_audit, Some(record.delivery));
            assert!(result.failure_audit.is_none());
        }

        let trap = call(memory, Guest::Trap, 1024);
        let failed = check(memory, file, &[&good, &trap], &[record; 2], 2);
        assert!(failed.settlement.is_err() && failed.delivery_audit.is_none());
        assert_eq!(failed.last_index, Some(1));
        assert!(failed.failure_audit.unwrap().trap_fuel.is_some());
    });
}

#[test]
fn serial_segment_preserves_prior_settlement_on_later_limit() {
    fixture(|memory, file| {
        let good = call(memory, Guest::Good, 1024);
        let expected = record(memory, file, &good);
        let stop = AtomicBool::new(false);
        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
        let mut budget = PaidRuleBudgetScope::new(&mut ctx, limit(2)).unwrap();
        let first = source(file, &stop).run(&mut budget, good.prepare(memory));
        assert_eq!(first.settlement.unwrap(), expected.logical);
        let calls = vec![good.prepare(memory), good.prepare(memory)];
        let result =
            source(file, &stop).check_segment(&mut budget, calls.into_iter(), &[expected; 2]);
        assert!(matches!(
            result.settlement,
            Err(PaidRuleBudgetError::Logical(PortError::Limit))
        ));
        assert_eq!(result.last_index, Some(1));
        assert!(result.delivery_audit.is_none() && result.failure_audit.is_none());
        assert_eq!(budget.used(), expected.logical);
        drop(budget);
        assert!(ctx.is_poisoned());
    });
}

#[test]
fn serial_segment_checks_stop_after_last_delivery() {
    fixture(|memory, file| {
        let good = call(memory, Guest::Good, 1024);
        let expected = record(memory, file, &good);
        let stop = AtomicBool::new(false);
        let baseline = memory.used();
        let held = Cell::new(usize::MAX);
        let started = Cell::new(false);
        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100_000, || {
            if memory.used() >= baseline + (512 << 20) {
                started.set(true);
            } else if started.get() && memory.used() == held.get() {
                // Only after the segment's provisional ledger has dropped.
                stop.store(true, Ordering::Release);
            }
            false
        })
        .unwrap();
        let mut budget = PaidRuleBudgetScope::new(&mut ctx, limit(1)).unwrap();
        held.set(memory.used());
        let calls = vec![good.prepare(memory)];
        let result = source(file, &stop).check_segment(&mut budget, calls.into_iter(), &[expected]);
        assert!(stop.load(Ordering::Acquire));
        assert_eq!(result.delivery_audit, Some(expected.delivery));
        assert!(matches!(
            result.settlement,
            Err(PaidRuleBudgetError::Logical(PortError::Cancelled))
        ));
        assert_eq!(budget.used(), LogicalUsage::default());
        drop(budget);
        assert!(ctx.is_poisoned());
    });
}

#[test]
fn protected_tail_keeps_later_calls_out_of_the_real_worker_budget() {
    use crate::world::paid_rule_budget_scope::{LaterBounds, LaterPhase};
    fixture(|memory, file| {
        let good = call(memory, Guest::Good, 1024);
        let expected = record(memory, file, &good);
        for available in [3, 4] {
            let stop = AtomicBool::new(false);
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
            let mut budget = PaidRuleBudgetScope::new(&mut ctx, limit(available)).unwrap();
            let one = LogicalUsage {
                calls: 1,
                ..Default::default()
            };
            let mut delivered = None;
            let mut order = Vec::new();
            let result = budget.with_protected_tail(
                &stop,
                LaterBounds {
                    fifo: one,
                    due: one,
                    commit_preparation: one,
                },
                |ledger| {
                    let calls = vec![good.prepare(memory)];
                    let attempt =
                        source(file, &stop).check_segment(ledger, calls.into_iter(), &[expected]);
                    delivered = attempt.delivery_audit;
                    attempt.settlement
                },
                |phase, _| {
                    order.push(phase);
                    Ok(one)
                },
            );
            if available == 3 {
                assert!(matches!(
                    result,
                    Err(PaidRuleBudgetError::Logical(PortError::Limit))
                ));
                assert!(order.is_empty());
                assert!(delivered.is_none());
                assert_eq!(budget.used(), LogicalUsage::default());
            } else {
                result.unwrap();
                assert_eq!(delivered, Some(expected.delivery));
                assert_eq!(
                    order,
                    [
                        LaterPhase::Fifo,
                        LaterPhase::Due,
                        LaterPhase::CommitPreparation
                    ]
                );
                assert_eq!(
                    budget.used(),
                    LogicalUsage {
                        calls: 4,
                        ..expected.logical
                    }
                );
            }
            drop(budget);
            assert_eq!(ctx.is_poisoned(), available == 3);
        }
    });
}

#[test]
fn serial_segment_native_replay_refuses_an_unbound_receipt_before_launch() {
    fixture(|memory, file| {
        let good = call(memory, Guest::Good, 1024);
        let expected = record(memory, file, &good);
        let stop = AtomicBool::new(false);
        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
        let mut ledger = PaidRuleBudgetScope::new(&mut ctx, limit(2)).unwrap();
        let first = source(file, &stop).run(&mut ledger, good.prepare(memory));
        assert_eq!(first.settlement.unwrap(), expected.logical);
        let mut native = source(file, &stop);
        native.executable = WorkerExecutableV1::NativeBoundSealedFd {
            file,
            descriptor: b"test-descriptor",
        };
        let attempt = native.check_segment(
            &mut ledger,
            vec![good.prepare(memory)].into_iter(),
            &[expected],
        );
        assert!(matches!(
            attempt.settlement,
            Err(PaidRuleBudgetError::Logical(PortError::Refused))
        ));
        assert_eq!(attempt.last_index, Some(0));
        assert!(attempt.delivery_audit.is_none());
        let audit = attempt.failure_audit.unwrap();
        assert!(audit.trap_fuel.is_none() && audit.undelivered.is_none());
        let WorkerExecutionErrorV1::Host(error) = &audit.cause else {
            panic!("unexpected VM invocation")
        };
        assert_eq!(
            error.legacy_failure().detail,
            "worker replay request mismatch"
        );
        assert_eq!(ledger.used(), expected.logical);
        drop(ledger);
        assert!(ctx.is_poisoned());
    });
}

#[test]
fn serial_segment_native_rejects_contradictions_before_the_first_call() {
    fixture(|memory, file| {
        let good = call(memory, Guest::Good, 1024);
        let first = record(memory, file, &good);
        let mutations: &[fn(&mut ExpectedCall)] = &[
            |r| r.logical.calls = 2,
            |r| r.logical.work = 1,
            |r| r.logical.live_bytes = 1,
            |r| r.logical.original_events = 1,
            |r| r.logical.fuel += 1,
            |r| r.delivery.usage.output_bytes += 1,
            |r| r.delivery.usage.fuel_limit = r.logical.fuel,
            |r| {
                r.logical.fuel = r.delivery.usage.fuel_limit + 1;
                r.delivery.usage.fuel_used = r.logical.fuel;
            },
        ];
        let baseline = memory.used();
        for mutate in mutations {
            let mut second = first;
            mutate(&mut second);
            let stop = AtomicBool::new(false);
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
            let mut ledger = PaidRuleBudgetScope::new(&mut ctx, limit(3)).unwrap();
            ledger
                .with_reserved(first.logical, |_| Ok(first.logical))
                .unwrap();
            let peak = ledger.reserved_live_peak();
            let mut native = source(file, &stop);
            native.executable = WorkerExecutableV1::NativeBoundSealedFd {
                file,
                descriptor: b"test-descriptor",
            };
            // Reaching the first unbound digest would yield a host refusal.
            let attempt = native.check_segment(
                &mut ledger,
                vec![good.prepare(memory), good.prepare(memory)].into_iter(),
                &[first, second],
            );
            assert!(matches!(
                attempt.settlement,
                Err(PaidRuleBudgetError::Logical(PortError::InvalidData))
            ));
            assert_eq!(attempt.last_index, None);
            assert!(attempt.delivery_audit.is_none() && attempt.failure_audit.is_none());
            assert_eq!(ledger.used(), first.logical);
            assert_eq!(ledger.reserved_live_peak(), peak);
            drop(ledger);
            assert!(ctx.is_poisoned());
            drop(ctx);
            assert_eq!(memory.used(), baseline);
        }
    });
}

#[test]
fn serial_segment_native_pairs_each_receipt_with_its_prepared_call() {
    fixture(|memory, file| {
        let a = call(memory, Guest::Good, 1024);
        let b = call(memory, Guest::Good, 2048);
        let first = record(memory, file, &a);
        let second = record(memory, file, &b);
        let maximum = upper(&b.prepare(memory)).output_bytes;
        let baseline = memory.used();
        // Even a receipt with internally consistent counters can describe
        // another call. None of the mutations changes the request digest.
        let mut wrong_input = second;
        wrong_input.logical.input_bytes += 1;
        let mut wrong_length = second;
        wrong_length.logical.request_bytes += 1;
        let mut wrong_limit = second;
        wrong_limit.delivery.usage.fuel_limit += 1;
        let mut excessive = second;
        excessive.logical.output_bytes = maximum + 1;
        excessive.delivery.usage.output_bytes = excessive.logical.output_bytes;

        for tail in [
            wrong_input,
            wrong_length,
            wrong_limit,
            excessive,
            first,
            second,
        ] {
            let stop = AtomicBool::new(false);
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
            let mut ledger = PaidRuleBudgetScope::new(&mut ctx, limit(3)).unwrap();
            ledger
                .with_reserved(first.logical, |_| Ok(first.logical))
                .unwrap();
            let mut native = source(file, &stop);
            native.executable = WorkerExecutableV1::NativeBoundSealedFd {
                file,
                descriptor: b"test-descriptor",
            };
            let attempt = native.check_segment(
                &mut ledger,
                vec![a.prepare(memory), b.prepare(memory)].into_iter(),
                &[first, tail],
            );
            // Only the matching pair reaches the separate native digest
            // check. The unbound control receipt must still be refused.
            if tail.delivery == second.delivery && tail.logical == second.logical {
                assert_eq!(attempt.last_index, Some(0));
                assert!(attempt.failure_audit.is_some());
                assert!(matches!(
                    attempt.settlement,
                    Err(PaidRuleBudgetError::Logical(PortError::Refused))
                ));
            } else {
                assert_eq!(attempt.last_index, None);
                assert!(attempt.failure_audit.is_none());
                assert!(matches!(
                    attempt.settlement,
                    Err(PaidRuleBudgetError::Logical(PortError::InvalidData))
                ));
            }
            assert!(attempt.delivery_audit.is_none());
            assert_eq!(ledger.used(), first.logical);
            drop(attempt);
            drop(ledger);
            assert!(ctx.is_poisoned());
            drop(ctx);
            assert_eq!(memory.used(), baseline);
        }
    });
}

#[test]
fn serial_segment_native_charges_and_polls_through_the_last_record() {
    fixture(|memory, file| {
        let good = call(memory, Guest::Good, 1024);
        let first = record(memory, file, &good);
        let mut records = [first; 2];
        records[1].logical.calls = 0;
        // Ledger and segment setup, then both comparison and preflight.
        let exact = 64
            + 64
            + 2 * std::mem::size_of_val(&records) as u64
            + records.len() as u64 * size_of::<LogicalUsage>() as u64;
        let mut final_poll = None;
        for (visits, cancel) in [(exact, false), (exact - 1, false), (exact, true)] {
            let stop = AtomicBool::new(false);
            let polls = Cell::new(0);
            let mut io = quota();
            let mut allowance = work();
            allowance.visits_remaining = visits;
            let mut ctx = ControlPageContext::new(memory, &mut io, allowance, 100_000, || {
                polls.set(polls.get() + 1);
                if cancel && final_poll == Some(polls.get()) {
                    stop.store(true, Ordering::Release);
                }
                false
            })
            .unwrap();
            let mut ledger = PaidRuleBudgetScope::new(&mut ctx, limit(2)).unwrap();
            let mut native = source(file, &stop);
            native.executable = WorkerExecutableV1::NativeBoundSealedFd {
                file,
                descriptor: b"test-descriptor",
            };
            let attempt = native.check_segment(
                &mut ledger,
                vec![good.prepare(memory), good.prepare(memory)].into_iter(),
                &records,
            );
            assert_eq!(attempt.last_index, None);
            assert!(attempt.delivery_audit.is_none() && attempt.failure_audit.is_none());
            assert_eq!(ledger.used(), LogicalUsage::default());
            drop(ledger);
            assert!(ctx.is_poisoned());
            drop(ctx);
            let error = attempt.settlement.unwrap_err();
            if cancel {
                assert!(matches!(
                    error,
                    PaidRuleBudgetError::Logical(PortError::Cancelled)
                ));
            } else if visits < exact {
                assert!(matches!(
                    error,
                    PaidRuleBudgetError::Control(ControlPageError::Value(
                        ValueTreeError::ResourceLimited("control consumer visits")
                    ))
                ));
            } else {
                assert!(matches!(
                    error,
                    PaidRuleBudgetError::Logical(PortError::InvalidData)
                ));
                final_poll = Some(polls.get());
            }
        }
    });
}

#[test]
fn serial_segment_native_checks_capacity_before_dispatch_with_protected_tail() {
    use crate::world::paid_rule_budget_scope::LaterBounds;
    fixture(|memory, file| {
        let a = call(memory, Guest::Good, 1024);
        let b = call(memory, Guest::Good, 2048);
        let first = record(memory, file, &a);
        let second = record(memory, file, &b);
        let used = first.logical;
        let high = upper(&b.prepare(memory));
        let baseline = memory.used();
        // One previous settlement, the two calls and three pending phases.
        // There is room for the first actual plus the second upper, but
        // never enough fuel to reserve both call maxima simultaneously.
        let exact = LogicalUsage {
            calls: 6,
            fuel: 2 * used.fuel + high.fuel,
            input_bytes: 2 * used.input_bytes + high.input_bytes,
            request_bytes: 2 * used.request_bytes + high.request_bytes,
            output_bytes: 2 * used.output_bytes + high.output_bytes,
            ..Default::default()
        };
        let one = LogicalUsage {
            calls: 1,
            ..Default::default()
        };
        for axis in ["calls", "fuel", "input", "request", "output", "exact"] {
            let mut cap = exact;
            match axis {
                "calls" => cap.calls -= 1,
                "fuel" => cap.fuel -= 1,
                "input" => cap.input_bytes -= 1,
                "request" => cap.request_bytes -= 1,
                "output" => cap.output_bytes -= 1,
                "exact" => (),
                _ => unreachable!(),
            }
            let stop = AtomicBool::new(false);
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
            let mut budget = PaidRuleBudgetScope::new(&mut ctx, cap).unwrap();
            budget.with_reserved(used, |_| Ok(used)).unwrap();
            let result = budget.with_protected_tail(
                &stop,
                LaterBounds {
                    fifo: one,
                    due: one,
                    commit_preparation: one,
                },
                |rules| {
                    let mut native = source(file, &stop);
                    native.executable = WorkerExecutableV1::NativeBoundSealedFd {
                        file,
                        descriptor: b"test-descriptor",
                    };
                    let attempt = native.check_segment(
                        rules,
                        vec![a.prepare(memory), b.prepare(memory)].into_iter(),
                        &[first, second],
                    );
                    // Exact capacity reaches the independent digest check.
                    // The unbound fixture still cannot authorize a call.
                    assert_eq!(attempt.last_index, (axis == "exact").then_some(0));
                    assert_eq!(attempt.failure_audit.is_some(), axis == "exact");
                    assert!(attempt.delivery_audit.is_none());
                    attempt.settlement
                },
                |_, _| panic!("rejected replay must not enter the tail"),
            );
            if axis == "exact" {
                assert!(matches!(
                    result,
                    Err(PaidRuleBudgetError::Logical(PortError::Refused))
                ));
            } else {
                assert!(matches!(
                    result,
                    Err(PaidRuleBudgetError::Logical(PortError::Limit))
                ));
            }
            assert_eq!(budget.used(), used);
            drop(budget);
            assert!(ctx.is_poisoned());
            drop(ctx);
            assert_eq!(memory.used(), baseline);
        }
    });
}

// Independent wire oracle for the precheck only. This fixture descriptor
// does not authorize the sealed worker to execute a native request.
fn bound_record(mut record: ExpectedCall, call: &PreparedSerialCall<'_>) -> (ExpectedCall, u64) {
    #[derive(serde::Serialize)]
    struct Envelope<'a> {
        request: &'a oasis7_wasm_abi::ModuleCallRequest,
        descriptor: &'a [u8],
    }
    let bytes = serde_cbor::to_vec(&Envelope {
        request: call.request(),
        descriptor: b"test-descriptor",
    })
    .unwrap();
    record.delivery.request_sha256 = Sha256::digest(&bytes).into();
    (record, bytes.len() as u64)
}

#[test]
fn serial_segment_native_checks_late_digest_before_first_dispatch() {
    fixture(|memory, file| {
        let a = call(memory, Guest::Good, 1024);
        let b = call(memory, Guest::Good, 2048);
        let (first, _) = bound_record(record(memory, file, &a), &a.prepare(memory));
        let (second, _) = bound_record(record(memory, file, &b), &b.prepare(memory));
        for case in ["late", "descriptor", "unbound", "matching"] {
            let stop = AtomicBool::new(false);
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
            let mut ledger = PaidRuleBudgetScope::new(&mut ctx, limit(3)).unwrap();
            ledger
                .with_reserved(first.logical, |_| Ok(first.logical))
                .unwrap();
            let peak = ledger.reserved_live_peak();
            let mut native = source(file, &stop);
            let mut records = [first, second];
            let calls = vec![a.prepare(memory), b.prepare(memory)];
            if case != "unbound" {
                native.executable = WorkerExecutableV1::NativeBoundSealedFd {
                    file,
                    descriptor: if case == "descriptor" {
                        b"other-descriptor"
                    } else {
                        b"test-descriptor"
                    },
                };
            }
            if case == "late" {
                native
                    .precheck_native(&mut ledger, &calls, &records)
                    .unwrap();
                records[1].delivery.request_sha256[0] ^= 1;
            }
            // A valid pair must reach dispatch. Fail the independent worker
            // limit check there before it can execute the fixture.
            native.limits.max_output_bytes = 0;
            let attempt = native.compare_segment(
                &mut ledger,
                calls.into_iter(),
                &records,
                ReplayChecks::NativeSegment,
            );
            if case == "matching" {
                assert_eq!(attempt.last_index, Some(0));
                assert!(attempt.delivery_audit.is_none() && attempt.failure_audit.is_some());
                assert!(attempt.settlement.is_err());
            } else {
                assert_eq!(attempt.last_index, None);
                assert!(attempt.delivery_audit.is_none() && attempt.failure_audit.is_none());
                if case == "unbound" {
                    assert!(matches!(
                        attempt.settlement,
                        Err(PaidRuleBudgetError::Logical(PortError::Refused))
                    ));
                } else {
                    assert!(matches!(
                        attempt.settlement,
                        Err(PaidRuleBudgetError::Logical(PortError::InvalidData))
                    ));
                }
            }
            assert_eq!(ledger.used(), first.logical);
            assert_eq!(ledger.reserved_live_peak(), peak);
            drop(ledger);
            assert!(ctx.is_poisoned());
        }
    });
}

#[test]
fn serial_segment_native_debits_both_wire_passes_and_final_digest() {
    fixture(|memory, file| {
        let a = call(memory, Guest::Good, 1024);
        let calls = [a.prepare(memory), a.prepare(memory)];
        let (first, len) = bound_record(record(memory, file, &a), &calls[0]);
        let exact = size_of::<PaidRuleBudgetScope<'_, ControlPageContext<'_, fn() -> bool>>>()
            as u64
            + 2 * (2 * len + 32);
        let mut final_poll = None;
        for (bytes, cap, cancel) in [
            (exact, len, false),
            (exact - 1, len, false),
            (exact, len - 1, false),
            (exact, len, true),
        ] {
            let stop = AtomicBool::new(false);
            let polls = Cell::new(0);
            let mut io = quota();
            let mut allowance = work();
            allowance.bytes_remaining = bytes;
            let mut ctx = ControlPageContext::new(memory, &mut io, allowance, 100_000, || {
                polls.set(polls.get() + 1);
                if cancel && final_poll == Some(polls.get()) {
                    stop.store(true, Ordering::Release);
                }
                false
            })
            .unwrap();
            let mut ledger = PaidRuleBudgetScope::new(&mut ctx, limit(2)).unwrap();
            let mut native = source(file, &stop);
            native.executable = WorkerExecutableV1::NativeBoundSealedFd {
                file,
                descriptor: b"test-descriptor",
            };
            native.limits.max_request_bytes = cap;
            let checked = native.precheck_native(&mut ledger, &calls, &[first; 2]);
            assert_eq!(ledger.used(), LogicalUsage::default());
            drop(ledger);
            drop(ctx);
            if cancel {
                assert!(matches!(
                    checked,
                    Err(PaidRuleBudgetError::Logical(PortError::Cancelled))
                ));
            } else if bytes < exact {
                assert!(matches!(
                    checked,
                    Err(PaidRuleBudgetError::Control(ControlPageError::Value(
                        ValueTreeError::ResourceLimited("control consumer bytes")
                    )))
                ));
            } else if cap < len {
                assert!(matches!(
                    checked,
                    Err(PaidRuleBudgetError::Logical(PortError::Refused))
                ));
            } else {
                checked.unwrap();
                final_poll = Some(polls.get());
            }
        }
    });
}
