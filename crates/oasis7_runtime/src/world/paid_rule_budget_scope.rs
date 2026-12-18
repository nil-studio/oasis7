//! Scoped, private logical accounting over the continuing paid context.
//! Not a worker invocation, authority, persistent receipt, or public budget port.
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_wasm_orchestrator::{LogicalBudgetArithmetic, LogicalUsage, PortError};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::{
    mem::size_of,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Debug)]
pub(super) enum PaidRuleBudgetError {
    Control(ControlPageError),
    Logical(PortError),
}

impl From<ControlPageError> for PaidRuleBudgetError {
    fn from(error: ControlPageError) -> Self {
        Self::Control(error)
    }
}

impl From<PortError> for PaidRuleBudgetError {
    fn from(error: PortError) -> Self {
        Self::Logical(error)
    }
}

/// Individually admitted bounds from the host, never execution grants.
/// They cover logical capacity only. The host still owns the work, memory
/// and IO protection on the physical control page.
pub(super) struct LaterBounds {
    pub fifo: LogicalUsage,
    pub due: LogicalUsage,
    pub commit_preparation: LogicalUsage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum LaterPhase {
    Fifo,
    Due,
    CommitPreparation,
}

/// This owner borrows one context for its entire lifetime, so a caller
/// cannot settle into a new context after a failure. The arithmetic is
/// distinct from the actual allocator and work accounting of the host.
pub(super) struct PaidRuleBudgetScope<'a, 'io, C> {
    ctx: &'a mut ControlPageContext<'io, C>,
    ledger: LogicalBudgetArithmetic,
    _metadata: MemoryReservation,
}

// Conservative fixed fees for the private counter snapshots and arithmetic.
// These are separate from any allocation/invocation charged by the operation.
const COUNTER_WORK: u64 = 64;
const COUNTER_BYTES: usize = 4 * size_of::<LogicalBudgetArithmetic>();

impl<'a, 'io, C: FnMut() -> bool> PaidRuleBudgetScope<'a, 'io, C> {
    pub(super) fn new(
        ctx: &'a mut ControlPageContext<'io, C>,
        limit: LogicalUsage,
    ) -> Result<Self, PaidRuleBudgetError> {
        let metadata = ctx.contribute(|ctx| {
            ctx.charge_work(COUNTER_WORK, size_of::<Self>() as u64)?;
            Ok::<_, PaidRuleBudgetError>(
                ctx.memory_budget()
                    .reserve(size_of::<Self>(), MemoryClass::Ordinary)
                    .map_err(ControlPageError::from)?,
            )
        })?;
        Ok(Self {
            ctx,
            ledger: LogicalBudgetArithmetic::new(limit),
            _metadata: metadata,
        })
    }

    pub(super) fn used(&self) -> LogicalUsage {
        self.ledger.used()
    }

    pub(super) fn reserved_live_peak(&self) -> u64 {
        self.ledger.reserved_live_peak()
    }

    // The segment fee already covers the post-delivery comparison. Debit
    // the additional scan separately on the same physical control page.
    pub(super) fn charge_replay_work(
        &mut self,
        stop: &AtomicBool,
        visits: u64,
        bytes: u64,
    ) -> Result<(), PaidRuleBudgetError> {
        if stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled.into());
        }
        self.ctx.charge_work(visits, bytes)?;
        // A successful control callback may still set the independent flag.
        if stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled.into());
        }
        Ok(())
    }

    // Reject an impossible replay before starting any worker. The arithmetic
    // copy includes prior settlements and every outstanding tail reservation.
    // Only the next call needs its full upper bound. An exact replay must use
    // the recorded amount for each preceding call, or fail independently.
    // Nothing from this projection is installed or available as credit.
    pub(super) fn check_replay_capacity(
        &mut self,
        stop: &AtomicBool,
        pairs: impl Iterator<Item = (LogicalUsage, LogicalUsage)>,
    ) -> Result<(), PaidRuleBudgetError> {
        self.ctx.contribute(|ctx| {
            ctx.charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
            let _scratch = ctx
                .memory_budget()
                .reserve(COUNTER_BYTES, MemoryClass::Ordinary)
                .map_err(ControlPageError::from)?;
            let mut projected = self.ledger;
            for (upper, recorded) in pairs {
                ctx.charge_work(2 * COUNTER_WORK, COUNTER_BYTES as u64)?;
                if stop.load(Ordering::Acquire) {
                    return Err(PortError::Cancelled.into());
                }
                projected.reserve(upper)?;
                projected.settle(upper, recorded)?;
            }
            Ok::<_, PaidRuleBudgetError>(())
        })?;
        if stop.load(Ordering::Acquire) {
            return self.ctx.contribute(|_| Err(PortError::Cancelled.into()));
        }
        Ok(())
    }

    // Keep the current limit, prior settlements and peak. Only arithmetic
    // is provisional. The control page and physical work never fork.
    pub(super) fn with_private_segment(
        &mut self,
        stop: &AtomicBool,
        comparison_bytes: usize,
        operation: impl FnOnce(&mut PaidRuleBudgetScope<'_, 'io, C>) -> Result<(), PaidRuleBudgetError>,
    ) -> Result<(), PaidRuleBudgetError> {
        let current = self.ledger;
        let next = self.ctx.contribute(|ctx| {
            if stop.load(Ordering::Acquire) {
                return Err(PaidRuleBudgetError::Logical(PortError::Cancelled));
            }
            ctx.charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
            ctx.charge_work(comparison_bytes as u64, comparison_bytes as u64)?;
            let scratch = ctx
                .memory_budget()
                .reserve(COUNTER_BYTES + size_of::<Self>(), MemoryClass::Ordinary)
                .map_err(ControlPageError::from)?;
            let mut provisional = PaidRuleBudgetScope {
                ctx,
                ledger: current,
                _metadata: scratch,
            };
            operation(&mut provisional)?;
            Ok(provisional.ledger)
        })?;
        // The final control callback itself may set the independent stop flag.
        if stop.load(Ordering::Acquire) {
            return self.ctx.contribute(|_| Err(PortError::Cancelled.into()));
        }
        self.ledger = next;
        Ok(())
    }

    /// Keep all three later bounds outstanding during rule execution.
    /// Only the private arithmetic can advance here. Both callbacks may
    /// operate on discardable candidates only, never perform a durable
    /// commit or dispatch external effects. The host must verify actuals.
    /// Preparation can charge work at its real depth, but cannot substitute
    /// a different control page or reset the continuing work counter.
    pub(super) fn with_protected_tail(
        &mut self,
        stop: &AtomicBool,
        bounds: LaterBounds,
        rules: impl FnOnce(&mut PaidRuleBudgetScope<'_, 'io, C>) -> Result<(), PaidRuleBudgetError>,
        mut prepare: impl FnMut(
            LaterPhase,
            &mut dyn FnMut(u64, u64, usize) -> Result<(), ControlPageError>,
        ) -> Result<LogicalUsage, PaidRuleBudgetError>,
    ) -> Result<(), PaidRuleBudgetError> {
        self.with_private_segment(stop, 0, |candidate| {
            let bytes = size_of::<LaterBounds>() + size_of::<[(LaterPhase, LogicalUsage); 3]>();
            candidate.ctx.charge_work(COUNTER_WORK, bytes as u64)?;
            let _scratch = candidate
                .ctx
                .memory_budget()
                .reserve(bytes, MemoryClass::Ordinary)
                .map_err(ControlPageError::from)?;
            let phases = [
                (LaterPhase::Fifo, bounds.fifo),
                (LaterPhase::Due, bounds.due),
                (LaterPhase::CommitPreparation, bounds.commit_preparation),
            ];
            for &(_, upper) in &phases {
                candidate
                    .ctx
                    .charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
                candidate.ledger.reserve(upper)?;
            }
            if stop.load(Ordering::Acquire) {
                return Err(PortError::Cancelled.into());
            }
            rules(candidate)?;
            for &(phase, upper) in &phases {
                candidate
                    .ctx
                    .charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
                if stop.load(Ordering::Acquire) {
                    return Err(PortError::Cancelled.into());
                }
                let actual = prepare(phase, &mut |visits, bytes, depth| {
                    candidate.ctx.charge_work_at_depth(visits, bytes, depth)
                })?;
                candidate.ctx.charge_work(COUNTER_WORK, 0)?;
                candidate.ledger.settle(upper, actual)?;
            }
            Ok(())
        })
    }

    /// Reserve and settle once in this scope, without exposing an arithmetic
    /// token. The operation must use the existing paid allocator/work context
    /// for actual work and allocations, release its temporary allocations
    /// before returning, and return independently established logical usage.
    /// This helper cannot authenticate that evidence or roll back external
    /// side effects; use it only inside a private, abortable host candidate.
    ///
    /// No counters are installed until the continuing context's final
    /// cancellation check succeeds. A failed operation poisons that context.
    pub(super) fn with_reserved(
        &mut self,
        upper: LogicalUsage,
        operation: impl FnOnce(
            &mut ControlPageContext<'io, C>,
        ) -> Result<LogicalUsage, PaidRuleBudgetError>,
    ) -> Result<LogicalUsage, PaidRuleBudgetError> {
        self.with_reserved_until(upper, operation, None)
    }

    /// Some callers also own a worker cancellation flag. Check it after the
    /// last context callback, while the ledger is still a private copy.
    pub(super) fn with_reserved_until(
        &mut self,
        upper: LogicalUsage,
        operation: impl FnOnce(
            &mut ControlPageContext<'io, C>,
        ) -> Result<LogicalUsage, PaidRuleBudgetError>,
        stop: Option<&AtomicBool>,
    ) -> Result<LogicalUsage, PaidRuleBudgetError> {
        let mut next = self.ledger;
        let actual = self.ctx.contribute(|ctx| {
            ctx.charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
            let _scratch = ctx
                .memory_budget()
                .reserve(COUNTER_BYTES, MemoryClass::Ordinary)
                .map_err(ControlPageError::from)?;
            next.reserve(upper)?;
            let actual = operation(ctx)?;
            ctx.charge_work(COUNTER_WORK, 0)?;
            next.settle(upper, actual)?;
            Ok::<_, PaidRuleBudgetError>(actual)
        })?;
        if stop.is_some_and(|s| s.load(Ordering::Acquire)) {
            return self.ctx.contribute(|_| Err(PortError::Cancelled.into()));
        }
        self.ledger = next;
        Ok(actual)
    }
}

#[path = "paid_rule_terminal_budget.rs"]
pub(super) mod terminal;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::paged_actions::tests::{quota, work};
    use oasis7_proto::memory_budget::MemoryBudget;
    use std::cell::Cell;

    fn limit() -> LogicalUsage {
        LogicalUsage {
            calls: 2,
            fuel: 10,
            live_bytes: 128,
            ..Default::default()
        }
    }

    #[test]
    fn scoped_accounting_reuses_context_and_releases_metadata() {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let baseline = memory.used();
        let mut budget = PaidRuleBudgetScope::new(&mut ctx, limit()).unwrap();
        assert!(memory.used() > baseline);
        let held = memory.used();
        let upper = LogicalUsage {
            calls: 1,
            fuel: 6,
            live_bytes: 128,
            ..Default::default()
        };
        let actual = LogicalUsage { fuel: 4, ..upper };
        assert_eq!(
            budget
                .with_reserved(upper, |ctx| {
                    ctx.charge_work(1, 8)?;
                    let _actual_allocation = ctx
                        .memory_budget()
                        .reserve(128, MemoryClass::Ordinary)
                        .map_err(ControlPageError::from)?;
                    Ok(actual)
                })
                .unwrap(),
            actual
        );
        assert_eq!(memory.used(), held);
        assert_eq!(budget.used().fuel, 4);
        assert_eq!(budget.used().live_bytes, 0);
        assert_eq!(budget.reserved_live_peak(), 128);
        budget.with_reserved(upper, |_| Ok(upper)).unwrap();
        assert_eq!(budget.used().fuel, 10);
        let entered = Cell::new(false);
        assert!(matches!(
            budget.with_reserved(upper, |_| {
                entered.set(true);
                Ok(upper)
            }),
            Err(PaidRuleBudgetError::Logical(PortError::Limit))
        ));
        assert!(!entered.get());
        assert_eq!(budget.used().fuel, 10);
        assert_eq!(memory.used(), held);
        drop(budget);
        assert_eq!(memory.used(), baseline);
        assert!(ctx.is_poisoned());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn replay_capacity_charges_each_pair_and_checks_the_last_stop() {
        let exact = 6 * COUNTER_WORK; // scope, copy, two reserves and two settlements
        let mut final_poll = None;
        for (visits, cancel) in [(exact, false), (exact - 1, false), (exact, true)] {
            let memory = MemoryBudget::new(1 << 20, 0).unwrap();
            let mut io = quota();
            let mut allowance = work();
            allowance.visits_remaining = visits;
            let stop = AtomicBool::new(false);
            let polls = Cell::new(0);
            let mut ctx = ControlPageContext::new(&memory, &mut io, allowance, 0, || {
                polls.set(polls.get() + 1);
                if cancel && Some(polls.get()) == final_poll {
                    stop.store(true, Ordering::Release);
                }
                false
            })
            .unwrap();
            let mut budget = PaidRuleBudgetScope::new(&mut ctx, limit()).unwrap();
            let held = memory.used();
            let upper = LogicalUsage {
                calls: 1,
                fuel: 6,
                ..Default::default()
            };
            let recorded = LogicalUsage { fuel: 4, ..upper };
            let result = budget.check_replay_capacity(&stop, [(upper, recorded); 2].into_iter());
            assert_eq!(budget.used(), LogicalUsage::default());
            assert_eq!(memory.used(), held);
            drop(budget);
            assert_eq!(ctx.is_poisoned(), result.is_err());
            drop(ctx);
            assert_eq!(memory.used(), 0);
            if cancel {
                assert!(matches!(
                    result,
                    Err(PaidRuleBudgetError::Logical(PortError::Cancelled))
                ));
            } else if visits < exact {
                assert!(matches!(result, Err(PaidRuleBudgetError::Control(_))));
            } else {
                result.unwrap();
                final_poll = Some(polls.get());
            }
        }
    }

    #[test]
    fn invalid_actual_and_final_cancellation_do_not_publish_counters() {
        for cancel in [false, true] {
            let memory = MemoryBudget::new(1 << 20, 0).unwrap();
            let mut io = quota();
            let stopped = Cell::new(false);
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || stopped.get())
                    .unwrap();
            let mut budget = PaidRuleBudgetScope::new(&mut ctx, limit()).unwrap();
            let held = memory.used();
            let upper = LogicalUsage {
                calls: 1,
                fuel: 5,
                ..Default::default()
            };
            let result = budget.with_reserved(upper, |_| {
                stopped.set(cancel);
                Ok(LogicalUsage {
                    fuel: if cancel { 5 } else { 6 },
                    ..upper
                })
            });
            if cancel {
                assert!(matches!(result, Err(PaidRuleBudgetError::Control(_))));
            } else {
                assert!(matches!(
                    result,
                    Err(PaidRuleBudgetError::Logical(PortError::Limit))
                ));
            }
            assert_eq!(budget.used(), LogicalUsage::default());
            assert_eq!(memory.used(), held);
            drop(budget);
            assert!(ctx.is_poisoned());
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }
}

#[cfg(test)]
#[path = "paid_rule_later_budget_tests.rs"]
mod later_tests;
