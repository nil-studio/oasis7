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

pub(in crate::world) struct TerminalBudget<'id, 's, 'a, 'io, C> {
    owner: &'id u8,
    stop: &'s AtomicBool,
    scope: &'s mut PaidRuleBudgetScope<'a, 'io, C>,
    active: Option<Active>,
    first: Option<PaidRuleBudgetError>,
}

impl<'io, C: FnMut() -> bool> PaidRuleBudgetScope<'_, 'io, C> {
    // The trusted host must propagate the complete staging result. Drop
    // releases storage on both success and failure and cannot tell us
    // about a failed append, sink or cancellation in the orchestrator.
    pub(in crate::world) fn with_terminal_budget(
        &mut self,
        stop: &AtomicBool,
        stage: impl FnOnce(&mut TerminalBudget<'_, '_, '_, 'io, C>) -> Result<(), PortError>,
    ) -> Result<(), PaidRuleBudgetError> {
        self.with_private_segment(stop, 0, |scope| {
            let before = scope.ledger.outstanding();
            let bytes = size_of::<TerminalBudget<'_, '_, '_, 'io, C>>()
                + size_of::<Ticket<'_>>()
                + size_of::<LogicalUsage>();
            scope.ctx.charge_work(COUNTER_WORK, bytes as u64)?;
            let _metadata = scope
                .ctx
                .memory_budget()
                .reserve(bytes, MemoryClass::Ordinary)
                .map_err(ControlPageError::from)?;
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

impl<'io, C: FnMut() -> bool> TerminalBudget<'_, '_, '_, 'io, C> {
    fn check(&self) -> Result<(), PaidRuleBudgetError> {
        if self.first.is_some() {
            return Err(PortError::Refused.into());
        }
        if self.stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled.into());
        }
        Ok(())
    }

    fn latch(&mut self, error: PaidRuleBudgetError) -> PortError {
        let kind = match &error {
            PaidRuleBudgetError::Control(_) => PortError::Refused,
            PaidRuleBudgetError::Logical(e) => *e,
        };
        self.first.get_or_insert(error);
        kind
    }

    // Only the private host runner reborrows the paid scope. A live ticket
    // cannot be used as an invocation or as evidence of actual fuel.
    pub(in crate::world) fn with_call(
        &mut self,
        invoke: impl FnOnce(&mut PaidRuleBudgetScope<'_, 'io, C>) -> Result<(), PaidRuleBudgetError>,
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
        let charge = self
            .scope
            .ctx
            .memory_budget()
            .reserve(capacity, MemoryClass::Ordinary)
            .map_err(ControlPageError::from)?;
        self.active = Some(Active {
            live,
            _charge: charge,
        });
        Ok(())
    }
}

impl<'id, C: FnMut() -> bool> LogicalBudgetPort for TerminalBudget<'id, '_, '_, '_, C> {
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

#[cfg(test)]
#[path = "paid_rule_terminal_budget_tests.rs"]
mod tests;
