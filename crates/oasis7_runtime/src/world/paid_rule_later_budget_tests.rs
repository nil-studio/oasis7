use super::*;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::MemoryBudget;

fn usage(n: u64) -> LogicalUsage {
    LogicalUsage {
        calls: n,
        fuel: n,
        work: n,
        input_bytes: n,
        request_bytes: n,
        output_bytes: n,
        live_bytes: n,
        original_events: n,
    }
}

fn later(n: u64) -> LaterBounds {
    LaterBounds {
        fifo: usage(n),
        due: usage(n),
        commit_preparation: usage(n),
    }
}

#[test]
fn protected_tail_tracks_concurrent_peak_and_returns_only_unused_capacity() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let stop = AtomicBool::new(false);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let mut budget = PaidRuleBudgetScope::new(&mut ctx, usage(8)).unwrap();
    let baseline = memory.used();
    budget
        .with_protected_tail(
            &stop,
            later(2),
            |rules| {
                assert_eq!(rules.ledger.outstanding(), usage(6));
                rules.with_reserved(usage(2), |_| Ok(usage(2)))?;
                Ok(())
            },
            |phase, charge| {
                charge(1, 1, 1)?;
                Ok(match phase {
                    LaterPhase::Fifo => usage(1),
                    LaterPhase::Due => usage(0),
                    LaterPhase::CommitPreparation => usage(2),
                })
            },
        )
        .unwrap();
    assert_eq!(budget.ledger.outstanding(), usage(0));
    assert_eq!(budget.reserved_live_peak(), 8);
    assert_eq!(
        budget.used(),
        LogicalUsage {
            live_bytes: 0,
            ..usage(5)
        }
    );
    assert_eq!(memory.used(), baseline);
    budget.with_reserved(usage(3), |_| Ok(usage(3))).unwrap();
    assert_eq!(
        budget.used(),
        LogicalUsage {
            live_bytes: 0,
            ..usage(8)
        }
    );
    assert!(matches!(
        budget.with_reserved(usage(1), |_| panic!("insufficient")),
        Err(PaidRuleBudgetError::Logical(PortError::Limit))
    ));
}

#[test]
fn protected_tail_rejects_overflow_and_each_short_dimension_before_rules() {
    for dimension in 0..=8 {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let mut cap = usage(3);
        let mut bounds = later(1);
        match dimension {
            0 => cap.calls -= 1,
            1 => cap.fuel -= 1,
            2 => cap.work -= 1,
            3 => cap.input_bytes -= 1,
            4 => cap.request_bytes -= 1,
            5 => cap.output_bytes -= 1,
            6 => cap.live_bytes -= 1,
            7 => cap.original_events -= 1,
            _ => {
                cap.fuel = u64::MAX;
                bounds.fifo.fuel = u64::MAX;
            }
        }
        let mut budget = PaidRuleBudgetScope::new(&mut ctx, cap).unwrap();
        let baseline = memory.used();
        let result = budget.with_protected_tail(
            &AtomicBool::new(false),
            bounds,
            |_| panic!("rules ran without a protected tail"),
            |_, _| panic!("late phase ran without admission"),
        );
        assert!(matches!(
            result,
            Err(PaidRuleBudgetError::Logical(PortError::Limit))
        ));
        assert_eq!(budget.ledger, LogicalBudgetArithmetic::new(cap));
        assert_eq!(memory.used(), baseline);
        drop(budget);
        assert!(ctx.is_poisoned());
    }
}

#[test]
fn protected_tail_discards_late_failure_and_preserves_earlier_settlement() {
    for case in 0..4 {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let stop = AtomicBool::new(false);
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let mut budget = PaidRuleBudgetScope::new(&mut ctx, usage(10)).unwrap();
        budget.with_reserved(usage(1), |_| Ok(usage(1))).unwrap();
        let prior = budget.ledger;
        let baseline = memory.used();
        let mut reached = Vec::new();
        let result = budget.with_protected_tail(
            &stop,
            later(2),
            |rules| {
                rules.with_reserved(usage(1), |_| Ok(usage(1)))?;
                Ok(())
            },
            |phase, _| {
                reached.push(phase);
                match (phase, case) {
                    (LaterPhase::Due, 0) => return Err(PortError::Refused.into()),
                    (LaterPhase::Due, 1) => stop.store(true, Ordering::Release),
                    // Spare capacity from FIFO cannot cover commit overuse.
                    (LaterPhase::CommitPreparation, 2) => return Ok(usage(3)),
                    (LaterPhase::CommitPreparation, 3) => stop.store(true, Ordering::Release),
                    _ => {}
                }
                Ok(usage(1))
            },
        );
        let expected = match case {
            0 => PortError::Refused,
            2 => PortError::Limit,
            _ => PortError::Cancelled,
        };
        assert!(matches!(result, Err(PaidRuleBudgetError::Logical(e)) if e == expected));
        assert_eq!(reached.len(), if case < 2 { 2 } else { 3 });
        assert_eq!(budget.ledger, prior);
        assert_eq!(memory.used(), baseline);
        drop(budget);
        assert!(ctx.is_poisoned());
    }
}

#[test]
fn protected_tail_refuses_swallowed_control_errors_and_last_check_cancellation() {
    use std::cell::Cell;

    for cancel in [false, true] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let completed = Cell::new(false);
        let held = Cell::new(0);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || {
            // Cancel only after both temporary reservations have retired.
            completed.get() && memory.used() == held.get()
        })
        .unwrap();
        let mut budget = PaidRuleBudgetScope::new(&mut ctx, usage(4)).unwrap();
        held.set(memory.used());
        let prior = budget.ledger;
        let result = budget.with_protected_tail(
            &AtomicBool::new(false),
            later(1),
            |_| Ok(()),
            |phase, charge| {
                if phase == LaterPhase::CommitPreparation {
                    if cancel {
                        completed.set(true);
                    } else {
                        assert!(charge(0, 0, usize::MAX).is_err());
                    }
                }
                Ok(usage(1))
            },
        );
        assert!(matches!(result, Err(PaidRuleBudgetError::Control(_))));
        assert_eq!(budget.ledger, prior);
        assert_eq!(memory.used(), held.get());
        drop(budget);
        assert!(ctx.is_poisoned());
    }
}
