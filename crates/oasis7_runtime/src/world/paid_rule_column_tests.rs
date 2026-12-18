//! Delivery is not permission to publish or to retain uncharged data.
use super::*;

fn allowance(calls: u64) -> LogicalUsage {
    LogicalUsage {
        calls,
        fuel: 8192,
        input_bytes: 16384,
        request_bytes: 65536,
        output_bytes: 4096,
        ..Default::default()
    }
}

#[test]
fn serial_budget_columns_keep_the_original_decode_charge() {
    fixture(|memory, file| {
        let good = call(memory, Guest::Good, 1024);
        let stop = AtomicBool::new(false);
        let baseline = memory.used();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
        let mut budget = PaidRuleBudgetScope::new(&mut ctx, allowance(2)).unwrap();
        let held = memory.used();
        let (attempt, columns) = source(file, &stop).execute(
            &mut budget,
            good.prepare(memory),
            OutputMode::RetainColumns,
        );
        let used = attempt.settlement.unwrap();
        assert_eq!(budget.used(), used);
        let frame = attempt.delivery_audit.unwrap();
        assert_eq!(frame.usage.output_bytes, used.output_bytes);
        let fee = used.output_bytes as usize * 128 + 4096;
        let columns = columns.unwrap();
        assert!(columns.uses_budget(memory));
        assert_eq!(columns.reserved_bytes(), fee);
        assert_eq!(memory.used(), held + fee);
        // Auditing the same request again must not retain a second result.
        let (audit, replayed) = source(file, &stop).execute(
            &mut budget,
            good.prepare(memory),
            OutputMode::Audit {
                expected_request: Some(frame.request_sha256),
            },
        );
        assert!(replayed.is_none());
        assert_eq!(audit.settlement.unwrap(), used);
        assert_eq!(audit.delivery_audit, Some(frame));
        assert_eq!(memory.used(), held + fee);
        drop(budget);
        drop(ctx);
        assert_eq!(memory.used(), baseline + fee);
        assert_eq!((columns.row_count(), columns.column_count()), (1, 1));
        assert_eq!(columns.column(0), Some([5].as_slice()));
        drop(columns);
        assert_eq!(memory.used(), baseline);
    });
}

#[test]
fn serial_budget_columns_refuse_invalid_rows_and_exhausted_calls() {
    fixture(|memory, file| {
        let stop = AtomicBool::new(false);
        let good = call(memory, Guest::Good, 1024);
        let wrong = call(memory, Guest::WrongRow, 1024);
        for (calls, second) in [(2, &wrong), (1, &good)] {
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
            let mut budget = PaidRuleBudgetScope::new(&mut ctx, allowance(calls)).unwrap();
            let prior = source(file, &stop)
                .run(&mut budget, good.prepare(memory))
                .settlement
                .unwrap();
            let held = memory.used();
            let (attempt, columns) = source(file, &stop).execute(
                &mut budget,
                second.prepare(memory),
                OutputMode::RetainColumns,
            );
            assert!(columns.is_none());
            assert!(attempt.settlement.is_err());
            assert_eq!(attempt.delivery_audit.is_some(), calls == 2);
            assert!(attempt.failure_audit.is_none());
            assert_eq!(budget.used(), prior);
            assert_eq!(memory.used(), held);
            drop(budget);
            assert!(ctx.is_poisoned());
        }
    });
}

#[test]
fn serial_budget_columns_drop_on_final_control_or_stop_refusal() {
    fixture(|memory, file| {
        let good = call(memory, Guest::Good, 1024);
        for atomic in [false, true] {
            let stop = AtomicBool::new(false);
            let cancel_at = Cell::new(None);
            let running = Cell::new(false);
            let mut io = quota();
            let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100_000, || {
                if let Some(target) = cancel_at.get() {
                    if memory.used() >= target + (512 << 20) {
                        running.set(true);
                    } else if running.get() && memory.used() == target {
                        stop.store(atomic, Ordering::Release);
                        return !atomic;
                    }
                }
                false
            })
            .unwrap();
            let mut budget = PaidRuleBudgetScope::new(&mut ctx, allowance(2)).unwrap();
            let prior = source(file, &stop)
                .run(&mut budget, good.prepare(memory))
                .settlement
                .unwrap();
            let held = memory.used();
            // Only the decoded value remains after ledger scratch retires.
            cancel_at.set(Some(held + prior.output_bytes as usize * 128 + 4096));
            let (attempt, columns) = source(file, &stop).execute(
                &mut budget,
                good.prepare(memory),
                OutputMode::RetainColumns,
            );
            assert!(running.get() && attempt.delivery_audit.is_some());
            assert!(columns.is_none());
            if atomic {
                assert!(matches!(
                    attempt.settlement,
                    Err(PaidRuleBudgetError::Logical(PortError::Cancelled))
                ));
            } else {
                assert!(matches!(
                    attempt.settlement,
                    Err(PaidRuleBudgetError::Control(ControlPageError::Value(
                        ValueTreeError::Cancelled
                    )))
                ));
            }
            assert_eq!(budget.used(), prior);
            assert_eq!(memory.used(), held);
            drop(budget);
            assert!(ctx.is_poisoned());
        }
    });
}
