//! One live terminal group at a time on the host's continuing ledger.
//! Trait settlement rejects caller-supplied usage. The private host still
//! has to authenticate the call and verify its actuals on the borrowed scope.
use super::*;
use oasis7_wasm_orchestrator::{LogicalBudgetPort, TerminalStaging};

// ReservedTerminalGroup charges 32 per terminal, 16 per column and 8
// per cell. Its empty Vecs use try_reserve_exact and finish moves columns.
// Cover requested heap capacity separately from logical bytes. The host
// still owns source, arena, sink copies, execution and traversal work.
const _: () = {
    assert!(size_of::<TerminalStaging<'_>>() <= 2 * 32);
    assert!(size_of::<Vec<u64>>() <= 2 * 16);
    assert!(size_of::<u64>() <= 2 * 8);
};

struct Active {
    live: u64,
    _charge: MemoryReservation,
}

// The unique owner stays on the stack for the whole callback. Its address
// cannot be reused while a ticket is live. No Copy, Clone or public fields.
#[must_use]
pub(in crate::world) struct Ticket<'id>(&'id u8);

pub(in crate::world) struct TerminalBudget<'id, 's, 'a, B> {
    owner: &'id u8,
    stop: &'s AtomicBool,
    scope: &'s mut PaidRuleBudgetScope<'a, B>,
    active: Option<Active>,
    first: Option<PaidRuleBudgetError>,
}

impl<B: PaidControlBacking> PaidRuleBudgetScope<'_, B> {
    // The trusted host must propagate the complete staging result. Drop
    // releases storage on both success and failure and cannot tell us
    // about a failed append, sink or cancellation in the orchestrator.
    pub(in crate::world) fn with_terminal_budget(
        &mut self,
        stop: &AtomicBool,
        stage: impl FnOnce(&mut TerminalBudget<'_, '_, '_, B>) -> Result<(), PortError>,
    ) -> Result<(), PaidRuleBudgetError> {
        self.with_private_segment(stop, 0, |scope| {
            let before = scope.ledger.outstanding();
            let bytes = size_of::<TerminalBudget<'_, '_, '_, B>>()
                + size_of::<Ticket<'_>>()
                + size_of::<LogicalUsage>();
            scope.ctx.charge_work(COUNTER_WORK, bytes as u64)?;
            let _metadata = scope.ctx.reserve_ordinary(bytes)?;
            let owner = 0u8;
            let mut port = TerminalBudget {
                owner: &owner,
                stop,
                scope,
                active: None,
                first: None,
            };
            port.check()?;
            let result = stage(&mut port);
            if let Some(first) = port.first.take() {
                return Err(first);
            }
            result?;
            if port.active.is_some() || port.scope.ledger.outstanding() != before {
                return Err(PortError::Refused.into());
            }
            port.check()
        })
    }
}

impl<'s, B: PaidControlBacking> TerminalBudget<'_, 's, '_, B> {
    fn check(&self) -> Result<(), PaidRuleBudgetError> {
        if self.first.is_some() {
            return Err(PortError::Refused.into());
        }
        if self.stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled.into());
        }
        Ok(())
    }

    pub(in crate::world) fn stop_flag(&self) -> &'s AtomicBool {
        self.stop
    }

    fn latch(&mut self, error: PaidRuleBudgetError) -> PortError {
        let kind = match &error {
            PaidRuleBudgetError::Control(_) => PortError::Refused,
            PaidRuleBudgetError::Logical(e) => *e,
        };
        self.first.get_or_insert(error);
        kind
    }

    pub(in crate::world) fn latch_budget_error(&mut self, error: PaidRuleBudgetError) -> PortError {
        self.latch(error)
    }

    /// Unconditional cleanup reborrow so `ParallelNodeRunner::abort_in_flight`
    /// and `discard_completed` always release outstanding reservations even
    /// after `stop` is set or an earlier error has been latched.
    pub(in crate::world) fn with_cleanup(
        &mut self,
        cleanup: impl FnOnce(&mut PaidRuleBudgetScope<'_, B>),
    ) {
        if self.active.is_some() {
            cleanup(self.scope);
        }
    }

    // Only the private host runner reborrows the paid scope. A live ticket
    // cannot be used as an invocation or as evidence of actual fuel.
    pub(in crate::world) fn with_call(
        &mut self,
        invoke: impl FnOnce(&mut PaidRuleBudgetScope<'_, B>) -> Result<(), PaidRuleBudgetError>,
    ) -> Result<(), PortError> {
        let result = (|| {
            self.check()?;
            if self.active.is_none() {
                return Err(PortError::Refused.into());
            }
            invoke(self.scope)?;
            self.check()
        })();
        result.map_err(|error| self.latch(error))
    }

    /// For a verified one-original-event-per-row terminal only. The host
    /// supplies the exact frozen count once, after all batches are verified
    /// and before handing the rows to the private sink. A failed sink or
    /// late stop discards this debit with the entire terminal segment.
    // dark: #10362, paid cross-stage shadow until production activation.
    #[allow(dead_code)]
    pub(in crate::world) fn charge_row_events(
        &mut self,
        rows: usize,
        group_limit: u64,
    ) -> Result<(), PortError> {
        let stop = self.stop;
        self.with_call(|scope| {
            let count = u64::try_from(rows).map_err(|_| PortError::Limit)?;
            if count > group_limit {
                return Err(PortError::Limit.into());
            }
            let usage = LogicalUsage {
                original_events: count,
                ..Default::default()
            };
            scope.with_reserved_until(usage, |_| Ok(usage), Some(stop))?;
            Ok(())
        })
    }

    /// Reborrows the paid scope for topological settlement without pre-polling
    /// `self.stop` on entry, so `PaidParallelRuleRunner::settle` can inspect an
    /// already captured deterministic VM trap or worker failure before checking
    /// concurrent post-delivery cancellation.
    pub(in crate::world) fn with_settle(
        &mut self,
        settle: impl FnOnce(&mut PaidRuleBudgetScope<'_, B>) -> Result<(), PaidRuleBudgetError>,
    ) -> Result<(), PortError> {
        let result = (|| {
            if self.first.is_some() || self.active.is_none() {
                return Err(PortError::Refused.into());
            }
            settle(self.scope)?;
            self.check()
        })();
        result.map_err(|error| self.latch(error))
    }

    fn hold(&mut self, upper: LogicalUsage) -> Result<(), PaidRuleBudgetError> {
        self.check()?;
        let live = upper.live_bytes;
        if self.active.is_some()
            || live == 0
            || upper
                != (LogicalUsage {
                    live_bytes: live,
                    ..Default::default()
                })
        {
            return Err(PortError::Refused.into());
        }
        let bytes = live.checked_mul(2).ok_or(PortError::Limit)?;
        let capacity = usize::try_from(bytes).map_err(|_| PortError::Limit)?;
        // Prepay release. Drop must not poll an arbitrary cancellation
        // callback, especially on an unwind.
        self.scope
            .ctx
            .charge_work(2 * COUNTER_WORK, 2 * COUNTER_BYTES as u64)?;
        self.scope.ledger.reserve(upper)?;
        self.scope.ctx.charge_work(1, bytes)?;
        self.check()?;
        let charge = self.scope.ctx.reserve_ordinary(capacity)?;
        self.active = Some(Active {
            live,
            _charge: charge,
        });
        Ok(())
    }
}

impl<'id, B: PaidControlBacking> LogicalBudgetPort for TerminalBudget<'id, '_, '_, B> {
    type Reservation = Ticket<'id>;

    fn reserve(&mut self, upper: LogicalUsage) -> Result<Ticket<'id>, PortError> {
        self.hold(upper).map_err(|error| self.latch(error))?;
        Ok(Ticket(self.owner))
    }

    fn settle(&mut self, _: Ticket<'id>, _: LogicalUsage) -> Result<(), PortError> {
        Err(self.latch(PortError::Refused.into()))
    }

    fn release(&mut self, ticket: Ticket<'id>) {
        if !std::ptr::eq(ticket.0, self.owner) {
            self.latch(PortError::Refused.into());
            return;
        }
        let Some(active) = self.active.take() else {
            self.latch(PortError::Refused.into());
            return;
        };
        if let Err(error) = self.scope.ledger.release_live(active.live) {
            self.latch(error.into());
        }
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paid_rule_terminal_budget_tests.rs"]
mod tests;
