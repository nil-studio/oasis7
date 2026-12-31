//! Scoped, private logical accounting over the continuing paid context.
//! Not a worker invocation, authority, persistent receipt, or public budget port.
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_wasm_orchestrator::{LogicalBudgetArithmetic, LogicalUsage, PortError};
use oasis7_world_state::control_page_cbor::{
    ControlBudgetFloor, ControlPageContext, ControlPageError, RestrictedControlWork,
};
use std::{
    mem::size_of,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Debug)]
pub(in crate::world) enum PaidRuleBudgetError {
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

// Let the benchmark replay a codec run through the concrete control page.
// The scalar comparator still invokes the allocator for each debit.
#[cfg(any(test, feature = "test-support"))]
pub(in crate::world) trait PreparationDebitRun {
    type Output;
    fn debit_count(&self) -> usize;
    fn request_sampling(&self) -> Option<bool> {
        None
    }
    fn replay(self, debit: impl FnMut(u64, u64) -> Result<(), ControlPageError>) -> Self::Output;
}

// Only the typed element pass can span groups and their frame guards.
// The replay owns no IO handle and cannot enter the cancellation port.
#[cfg(any(test, feature = "test-support"))]
pub(in crate::world) trait PreparationArtifact {
    type Output;
    fn replay<C: FnMut() -> bool>(
        self,
        page: &mut ControlPageContext<'_, C>,
        floor: ControlBudgetFloor,
        poisoned: &mut bool,
    ) -> Self::Output;
}

/// Abstract control-page backing so rule-plan accounting runs identically on a
/// full `ControlPageContext` or inside `RestrictedControlWork` while a physical
/// `ControlBudgetFloor` is locked for FIFO, due jobs, and commit preparation.
pub(in crate::world) trait PaidControlBacking {
    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<(), ControlPageError>;
    #[cfg(any(test, feature = "test-support"))]
    fn charge_preparation_work(&mut self, visits: u64, bytes: u64) -> Result<(), ControlPageError> {
        self.charge_work(visits, bytes)
    }
    #[cfg(any(test, feature = "test-support"))]
    fn with_preparation_artifact<T: PreparationArtifact>(
        &mut self,
        task: T,
    ) -> Result<T::Output, T> {
        Err(task)
    }

    // Only consecutive codec work. No IO, frame, cancellation port or
    // application callback may be invoked by the run between its debits.
    #[cfg(any(test, feature = "test-support"))]
    fn with_preparation_debits<T: PreparationDebitRun>(&mut self, run: T) -> T::Output {
        run.replay(|visits, bytes| self.charge_work(visits, bytes))
    }

    fn charge_work_at_depth(
        &mut self,
        visits: u64,
        bytes: u64,
        depth: usize,
    ) -> Result<(), ControlPageError>;
    fn reserve_ordinary(&mut self, bytes: usize) -> Result<MemoryReservation, ControlPageError>;
    #[cfg(any(test, feature = "test-support"))]
    fn charge_and_reserve(&mut self, bytes: usize) -> Result<MemoryReservation, ControlPageError> {
        self.charge_work(1, bytes as u64)?;
        self.reserve_ordinary(bytes)
    }
    fn restrict_cbor_structure(
        &mut self,
        local: CanonicalCborWorkV1,
    ) -> Result<CanonicalCborWorkV1, ControlPageError>;
    fn contribute<T, E: From<ControlPageError>>(
        &mut self,
        op: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<T, E>;
}

impl<'io, C: FnMut() -> bool> PaidControlBacking for ControlPageContext<'io, C> {
    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<(), ControlPageError> {
        ControlPageContext::charge_work(self, visits, bytes)
    }

    fn charge_work_at_depth(
        &mut self,
        visits: u64,
        bytes: u64,
        depth: usize,
    ) -> Result<(), ControlPageError> {
        ControlPageContext::charge_work_at_depth(self, visits, bytes, depth)
    }

    fn reserve_ordinary(&mut self, bytes: usize) -> Result<MemoryReservation, ControlPageError> {
        self.memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(ControlPageError::from)
    }

    fn restrict_cbor_structure(
        &mut self,
        local: CanonicalCborWorkV1,
    ) -> Result<CanonicalCborWorkV1, ControlPageError> {
        let zero = ControlBudgetFloor {
            visits: 0,
            work_bytes: 0,
            ordinary_bytes: 0,
            nodes: 0,
            read_bytes: 0,
            write_bytes: 0,
            operations: 0,
        };
        self.with_protected_budget(zero, |view| view.restrict_cbor_structure(local))
            .map(|(restricted, _)| restricted)
    }

    fn contribute<T, E: From<ControlPageError>>(
        &mut self,
        op: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<T, E> {
        ControlPageContext::contribute(self, op)
    }
}

pub(in crate::world) struct RestrictedControlBacking<'r, 's, 'io, C> {
    inner: &'r RestrictedControlWork<'s, 'io, C>,
    poisoned: bool,
}

impl<'r, 's, 'io, C: FnMut() -> bool> RestrictedControlBacking<'r, 's, 'io, C> {
    pub(in crate::world) fn new(inner: &'r RestrictedControlWork<'s, 'io, C>) -> Self {
        Self {
            inner,
            poisoned: false,
        }
    }

    fn ensure_healthy(&self) -> Result<(), ControlPageError> {
        if self.poisoned {
            return Err(ControlPageError::Poisoned);
        }
        Ok(())
    }

    fn poison_underlying(&mut self) {
        self.poisoned = true;
        // Poison the continuing ControlPageContext even when `max_depth == usize::MAX`.
        if self.inner.charge_work_at_depth(0, 0, usize::MAX).is_ok() {
            let _ = self.inner.charge_work(u64::MAX, 0);
            let _ = self.inner.charge_work(1, 0);
        }
    }
}

impl<C: FnMut() -> bool> PaidControlBacking for RestrictedControlBacking<'_, '_, '_, C> {
    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<(), ControlPageError> {
        self.ensure_healthy()?;
        self.inner.charge_work(visits, bytes).inspect_err(|_| {
            self.poisoned = true;
        })
    }

    fn charge_work_at_depth(
        &mut self,
        visits: u64,
        bytes: u64,
        depth: usize,
    ) -> Result<(), ControlPageError> {
        self.ensure_healthy()?;
        self.inner
            .charge_work_at_depth(visits, bytes, depth)
            .inspect_err(|_| {
                self.poisoned = true;
            })
    }

    fn reserve_ordinary(&mut self, bytes: usize) -> Result<MemoryReservation, ControlPageError> {
        self.ensure_healthy()?;
        self.inner
            .reserve_ordinary(bytes)
            .map(|reservation| reservation.downgrade())
            .inspect_err(|_| {
                self.poisoned = true;
            })
    }

    fn restrict_cbor_structure(
        &mut self,
        local: CanonicalCborWorkV1,
    ) -> Result<CanonicalCborWorkV1, ControlPageError> {
        self.ensure_healthy()?;
        self.inner.restrict_cbor_structure(local).inspect_err(|_| {
            self.poisoned = true;
        })
    }

    fn contribute<T, E: From<ControlPageError>>(
        &mut self,
        op: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<T, E> {
        struct PoisonGuard<'a, 'r, 's, 'io, C: FnMut() -> bool> {
            backing: &'a mut RestrictedControlBacking<'r, 's, 'io, C>,
            armed: bool,
        }
        impl<C: FnMut() -> bool> Drop for PoisonGuard<'_, '_, '_, '_, C> {
            fn drop(&mut self) {
                if self.armed {
                    self.backing.poison_underlying();
                }
            }
        }

        self.ensure_healthy()?;
        if let Err(err) = self.inner.check() {
            self.poisoned = true;
            return Err(err.into());
        }
        let mut guard = PoisonGuard {
            backing: self,
            armed: true,
        };
        let value = op(guard.backing)?;
        guard.backing.inner.check()?;
        guard.armed = false;
        Ok(value)
    }
}

/// Individually admitted bounds from the host, never execution grants.
/// They cover logical capacity only. The host still owns the work, memory
/// and IO protection on the physical control page.
#[derive(Clone, Copy, Debug)]
pub(in crate::world) struct LaterBounds {
    pub fifo: LogicalUsage,
    pub due: LogicalUsage,
    pub commit_preparation: LogicalUsage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::world) enum LaterPhase {
    Fifo,
    Due,
    CommitPreparation,
}

/// This owner borrows one context for its entire lifetime, so a caller
/// cannot settle into a new context after a failure. The arithmetic is
/// distinct from the actual allocator and work accounting of the host.
pub(in crate::world) struct PaidRuleBudgetScope<'a, B> {
    ctx: &'a mut B,
    ledger: LogicalBudgetArithmetic,
    _metadata: MemoryReservation,
}

// Conservative fixed fees for the private counter snapshots and arithmetic.
// These are separate from any allocation/invocation charged by the operation.
const COUNTER_WORK: u64 = 64;
const COUNTER_BYTES: usize = 4 * size_of::<LogicalBudgetArithmetic>();

impl<'a, B: PaidControlBacking> PaidRuleBudgetScope<'a, B> {
    pub(in crate::world) fn new(
        ctx: &'a mut B,
        limit: LogicalUsage,
    ) -> Result<Self, PaidRuleBudgetError> {
        Self::new_with_ledger(ctx, LogicalBudgetArithmetic::new(limit))
    }

    pub(in crate::world) fn new_with_ledger(
        ctx: &'a mut B,
        ledger: LogicalBudgetArithmetic,
    ) -> Result<Self, PaidRuleBudgetError> {
        let metadata = ctx.contribute(|ctx| {
            ctx.charge_work(COUNTER_WORK, size_of::<Self>() as u64)?;
            Ok::<_, PaidRuleBudgetError>(ctx.reserve_ordinary(size_of::<Self>())?)
        })?;
        Ok(Self {
            ctx,
            ledger,
            _metadata: metadata,
        })
    }

    pub(in crate::world) fn into_ledger(self) -> LogicalBudgetArithmetic {
        self.ledger
    }

    pub(in crate::world) fn used(&self) -> LogicalUsage {
        self.ledger.used()
    }

    pub(in crate::world) fn reserved_live_peak(&self) -> u64 {
        self.ledger.reserved_live_peak()
    }

    pub(in crate::world) fn restrict_cbor_structure(
        &mut self,
        stop: &AtomicBool,
        local: CanonicalCborWorkV1,
    ) -> Result<CanonicalCborWorkV1, PaidRuleBudgetError> {
        if stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled.into());
        }
        let restricted = self.ctx.restrict_cbor_structure(local)?;
        if stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled.into());
        }
        Ok(restricted)
    }

    pub(in crate::world) fn reserve_host_ordinary(
        &mut self,
        stop: &AtomicBool,
        bytes: usize,
    ) -> Result<MemoryReservation, PaidRuleBudgetError> {
        if stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled.into());
        }
        #[cfg(any(test, feature = "test-support"))]
        let reservation = self.ctx.charge_and_reserve(bytes)?;
        #[cfg(not(any(test, feature = "test-support")))]
        let reservation = {
            self.ctx.charge_work(1, bytes as u64)?;
            self.ctx.reserve_ordinary(bytes)?
        };
        if stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled.into());
        }
        Ok(reservation)
    }

    // The segment fee already covers the post-delivery comparison. Debit
    // the additional scan separately on the same physical control page.
    pub(in crate::world) fn charge_replay_work(
        &mut self,
        stop: &AtomicBool,
        visits: u64,
        bytes: u64,
    ) -> Result<(), PaidRuleBudgetError> {
        self.checked_debit(stop, |ctx| ctx.charge_work(visits, bytes))
    }

    #[cfg(any(test, feature = "test-support"))]
    #[inline(always)]
    pub(in crate::world) fn charge_preparation_work(
        &mut self,
        stop: &AtomicBool,
        visits: u64,
        bytes: u64,
    ) -> Result<(), PaidRuleBudgetError> {
        self.checked_debit(stop, |ctx| ctx.charge_preparation_work(visits, bytes))
    }

    #[inline(always)]
    fn checked_debit(
        &mut self,
        stop: &AtomicBool,
        debit: impl FnOnce(&mut B) -> Result<(), ControlPageError>,
    ) -> Result<(), PaidRuleBudgetError> {
        Self::checked_work(stop, || debit(self.ctx))
    }

    #[inline(always)]
    fn checked_work<T>(
        stop: &AtomicBool,
        debit: impl FnOnce() -> Result<T, ControlPageError>,
    ) -> Result<T, PaidRuleBudgetError> {
        if stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled.into());
        }
        let value = debit()?;
        // A successful control callback may still set the independent flag.
        if stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled.into());
        }
        Ok(value)
    }

    // Reject an impossible replay before starting any worker. The arithmetic
    // copy includes prior settlements and every outstanding tail reservation.
    // Only the next call needs its full upper bound. An exact replay must use
    // the recorded amount for each preceding call, or fail independently.
    // Nothing from this projection is installed or available as credit.
    pub(in crate::world) fn check_replay_capacity(
        &mut self,
        stop: &AtomicBool,
        pairs: impl Iterator<Item = (LogicalUsage, LogicalUsage)>,
    ) -> Result<(), PaidRuleBudgetError> {
        self.ctx.contribute(|ctx| {
            ctx.charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
            let _scratch = ctx.reserve_ordinary(COUNTER_BYTES)?;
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
    pub(in crate::world) fn with_private_segment(
        &mut self,
        stop: &AtomicBool,
        comparison_bytes: usize,
        operation: impl FnOnce(&mut PaidRuleBudgetScope<'_, B>) -> Result<(), PaidRuleBudgetError>,
    ) -> Result<(), PaidRuleBudgetError> {
        let current = self.ledger;
        let next = self.ctx.contribute(|ctx| {
            if stop.load(Ordering::Acquire) {
                return Err(PaidRuleBudgetError::Logical(PortError::Cancelled));
            }
            ctx.charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
            ctx.charge_work(comparison_bytes as u64, comparison_bytes as u64)?;
            let scratch = ctx.reserve_ordinary(COUNTER_BYTES + size_of::<Self>())?;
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
    pub(in crate::world) fn with_protected_tail(
        &mut self,
        stop: &AtomicBool,
        bounds: LaterBounds,
        rules: impl FnOnce(&mut PaidRuleBudgetScope<'_, B>) -> Result<(), PaidRuleBudgetError>,
        mut prepare: impl FnMut(
            LaterPhase,
            &mut dyn FnMut(u64, u64, usize) -> Result<(), ControlPageError>,
        ) -> Result<LogicalUsage, PaidRuleBudgetError>,
    ) -> Result<(), PaidRuleBudgetError> {
        self.with_private_segment(stop, 0, |candidate| {
            let bytes = size_of::<LaterBounds>() + size_of::<[(LaterPhase, LogicalUsage); 3]>();
            candidate.ctx.charge_work(COUNTER_WORK, bytes as u64)?;
            let _scratch = candidate.ctx.reserve_ordinary(bytes)?;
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
    pub(in crate::world) fn with_reserved(
        &mut self,
        upper: LogicalUsage,
        operation: impl FnOnce(&mut B) -> Result<LogicalUsage, PaidRuleBudgetError>,
    ) -> Result<LogicalUsage, PaidRuleBudgetError> {
        self.with_reserved_until(upper, operation, None)
    }

    /// Some callers also own a worker cancellation flag. Check it after the
    /// last context callback, while the ledger is still a private copy.
    pub(in crate::world) fn with_reserved_until(
        &mut self,
        upper: LogicalUsage,
        operation: impl FnOnce(&mut B) -> Result<LogicalUsage, PaidRuleBudgetError>,
        stop: Option<&AtomicBool>,
    ) -> Result<LogicalUsage, PaidRuleBudgetError> {
        let mut next = self.ledger;
        let actual = self.ctx.contribute(|ctx| {
            ctx.charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
            let _scratch = ctx.reserve_ordinary(COUNTER_BYTES)?;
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

    /// Attempt to reserve `upper` on the shared logical ledger for a parallel
    /// wave call. When `has_unsettled_earlier` is true and logical capacity is
    /// temporarily held by an earlier unsettled call (`PortError::Limit`),
    /// returns `Ok(false)` without poisoning the continuing control context so
    /// the scheduler can return `ParallelAdmit::WaitForEarlier`.
    pub(in crate::world) fn try_reserve_parallel_logical(
        &mut self,
        stop: &AtomicBool,
        upper: LogicalUsage,
        has_unsettled_earlier: bool,
    ) -> Result<bool, PaidRuleBudgetError> {
        if stop.load(Ordering::Acquire) {
            return self.ctx.contribute(|_| Err(PortError::Cancelled.into()));
        }
        self.ctx.charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
        let _scratch = self.ctx.reserve_ordinary(COUNTER_BYTES)?;
        if stop.load(Ordering::Acquire) {
            return self.ctx.contribute(|_| Err(PortError::Cancelled.into()));
        }
        let mut next = self.ledger;
        match next.reserve(upper) {
            Ok(()) => {
                self.ledger = next;
                Ok(true)
            }
            Err(PortError::Limit) if has_unsettled_earlier => Ok(false),
            Err(err) => self.ctx.contribute(|_| Err(err.into())),
        }
    }

    /// Settle a previously admitted parallel call's `upper` reservation with
    /// verified `actual` usage in strict declaration order.
    pub(in crate::world) fn settle_parallel_logical(
        &mut self,
        stop: &AtomicBool,
        upper: LogicalUsage,
        actual: LogicalUsage,
    ) -> Result<(), PaidRuleBudgetError> {
        if stop.load(Ordering::Acquire) {
            return self.ctx.contribute(|_| Err(PortError::Cancelled.into()));
        }
        let mut next = self.ledger;
        self.ctx.contribute(|ctx| {
            ctx.charge_work(COUNTER_WORK, 0)?;
            next.settle(upper, actual)?;
            Ok::<_, PaidRuleBudgetError>(())
        })?;
        if stop.load(Ordering::Acquire) {
            return self.ctx.contribute(|_| Err(PortError::Cancelled.into()));
        }
        self.ledger = next;
        Ok(())
    }

    /// Release an unspent or aborted parallel call's `upper` reservation
    /// (`outstanding -= upper`, `used += 0`) during failure cleanup.
    pub(in crate::world) fn release_parallel_logical(&mut self, upper: LogicalUsage) {
        let _ = self.ctx.charge_work(COUNTER_WORK, 0);
        let mut next = self.ledger;
        if next.settle(upper, LogicalUsage::default()).is_ok() {
            self.ledger = next;
        }
    }

    pub(in crate::world) fn backing_mut(&mut self) -> &mut B {
        self.ctx
    }
}

#[cfg(all(
    feature = "wasmtime",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[path = "paid_decision_batch.rs"]
pub(in crate::world) mod decision_batch;

#[path = "paid_rule_terminal_budget.rs"]
pub(in crate::world) mod terminal;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
// keep(dead_code): capability-gated runtime RulePlan worker budget adapter and replay helpers
#[allow(dead_code)]
#[path = "paid_rule_runtime_adapter.rs"]
pub(in crate::world) mod runtime_adapter;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
// keep(dead_code): capability-gated multi-group serial RulePlan execution evidence accessors
#[allow(dead_code)]
#[path = "paid_rule_plan_evidence.rs"]
pub(in crate::world) mod plan_evidence;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
// keep(dead_code): capability-gated multi-group serial RulePlan host and evidence helpers
#[allow(dead_code)]
#[path = "paid_rule_plan_host.rs"]
pub(in crate::world) mod plan_host;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
// keep(dead_code): capability-gated bounded parallel RulePlan worker runner for multi-node groups
#[allow(dead_code)]
#[path = "paid_rule_parallel_adapter.rs"]
pub(in crate::world) mod parallel_adapter;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
// keep(dead_code): capability-gated multi-group parallel RulePlan host and benchmark surface
#[allow(dead_code)]
#[path = "paid_rule_plan_parallel_host.rs"]
pub(in crate::world) mod parallel_plan_host;

#[cfg(all(test, feature = "test_tier_full"))]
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
                    let _actual_allocation = ctx.reserve_ordinary(128)?;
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

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paid_rule_later_budget_tests.rs"]
mod later_tests;
