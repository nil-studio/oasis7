//! Protect a caller-specified minimum for later work on this same context.
//! The host owns the policy and the eventual consumer of the reservation.
use super::{ControlPageContext, ControlPageError, Result, ValueTreeError};
use oasis7_proto::memory_budget::{
    BorrowedOrdinaryFrame, MemoryBudget, MemoryLimitExceeded, OrdinaryReservation, OrdinaryZeroHint,
};
use std::cell::RefCell;

/// Aggregate lower bounds, never credit. IO and control operations are
/// checked at admission and cannot be consumed through this view.
#[derive(Clone, Copy, Debug)]
pub struct ControlBudgetFloor {
    pub visits: u64,
    pub work_bytes: u64,
    pub ordinary_bytes: usize,
    pub nodes: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub operations: u64,
}

/// Exclusive replay of work and frames under a fixed floor. No operation
/// here can spend IO, reset work, or replace the cancellation callback.
/// The sequence never carries credit or a memory admission across calls.
#[doc(hidden)]
pub struct ProtectedWorkSequence<'s, 'io, C> {
    page: &'s mut ControlPageContext<'io, C>,
    floor: ControlBudgetFloor,
    admitted: bool,
}

impl<'io, C: FnMut() -> bool> ControlPageContext<'io, C> {
    /// Lazy. Even a leaked RefCell borrow must fail at the first debit,
    /// after arming the poison latch, not when constructing the sequence.
    #[doc(hidden)]
    #[inline]
    pub fn protected_work_sequence(
        &mut self,
        floor: ControlBudgetFloor,
    ) -> ProtectedWorkSequence<'_, 'io, C> {
        ProtectedWorkSequence {
            page: self,
            floor,
            admitted: false,
        }
    }
}

impl<'io, C: FnMut() -> bool> ProtectedWorkSequence<'_, 'io, C> {
    #[inline]
    pub fn charge(&mut self, visits: u64, bytes: u64) -> Result<()> {
        if !self.admitted {
            self.page
                .charge_protected_work(&self.floor, visits, bytes)?;
            self.admitted = self.floor.ordinary_bytes == 0;
            return Ok(());
        }
        // The first successful admission checked the callback borrow and
        // all static bounds. Only remaining work and pool capacity can vary.
        let ctx = &mut *self.page;
        if ctx.poisoned {
            return Err(ControlPageError::Poisoned);
        }
        ctx.poisoned = true;
        ControlPageContext::poll_cancelled(ctx.cancelled.get_mut())?;
        let held = ctx.memory.borrow_ordinary_zero()?;
        ControlPageContext::poll_cancelled(ctx.cancelled.get_mut())?;
        self.floor.check_work(ctx, visits, bytes)?;
        let work = ctx.work.as_mut().ok_or(ControlPageError::Poisoned)?;
        ControlPageContext::<C>::debit_work(work, visits, bytes, 0)?;
        ControlPageContext::poll_cancelled(ctx.cancelled.get_mut())?;
        ControlPageContext::poll_cancelled(ctx.cancelled.get_mut())?;
        drop(held);
        ctx.poisoned = false;
        Ok(())
    }

    #[inline]
    pub fn charge_and_reserve(&mut self, bytes: usize) -> Result<OrdinaryReservation> {
        if !self.admitted {
            let frame = self
                .page
                .charge_and_reserve_protected_ordinary(&self.floor, bytes)?;
            self.admitted = self.floor.ordinary_bytes == 0;
            return Ok(frame);
        }
        self.charge_then_admit(bytes, MemoryBudget::reserve_ordinary)
    }

    /// For transient frames only. The guard borrows the pool, leaving the
    /// sequence available for nested debits while the frame is live.
    #[doc(hidden)]
    #[inline]
    pub fn charge_frame(&mut self, bytes: usize) -> Result<impl Sized + use<'io, C>> {
        enum Frame<'a> {
            Owned { _guard: OrdinaryReservation },
            Scoped { _guard: BorrowedOrdinaryFrame<'a> },
        }
        // Preserve the original first admission and nonzero floor path.
        if !self.admitted {
            return Ok(Frame::Owned {
                _guard: self.charge_and_reserve(bytes)?,
            });
        }
        Ok(Frame::Scoped {
            _guard: self.charge_then_admit(bytes, MemoryBudget::borrow_ordinary_frame)?,
        })
    }

    #[inline]
    fn charge_then_admit<T>(
        &mut self,
        bytes: usize,
        admit: impl FnOnce(&'io MemoryBudget, usize) -> std::result::Result<T, MemoryLimitExceeded>,
    ) -> Result<T> {
        self.charge(1, bytes as u64)?;
        // A successful debit still covers the floor. Acquire fresh pool
        // guards in the same order, including after a capacity-changing poll.
        let ctx = &mut *self.page;
        ctx.poisoned = true;
        let cancelled = ctx.cancelled.get_mut();
        ControlPageContext::poll_cancelled(cancelled)?;
        let _held = ctx.memory.borrow_ordinary_zero()?;
        ControlPageContext::poll_cancelled(cancelled)?;
        let frame = admit(ctx.memory, bytes)?;
        ControlPageContext::poll_cancelled(cancelled)?;
        ControlPageContext::poll_cancelled(cancelled)?;
        ctx.poisoned = false;
        Ok(frame)
    }
}

/// Only a shared borrow escapes to the callback. No context, pool handle,
/// recovery allocation, IO, operation counter or work reset is exposed.
pub struct RestrictedControlWork<'s, 'io, C> {
    context: RefCell<&'s mut ControlPageContext<'io, C>>,
    floor: ControlBudgetFloor,
}

fn enough(left: u64, cost: u64, floor: u64, name: &'static str) -> Result<()> {
    if left.checked_sub(cost).is_none_or(|after| after < floor) {
        return Err(ValueTreeError::ResourceLimited(name).into());
    }
    Ok(())
}

impl ControlBudgetFloor {
    fn check_work<C>(
        &self,
        ctx: &ControlPageContext<'_, C>,
        visits: u64,
        bytes: u64,
    ) -> Result<()> {
        let work = ctx.work.as_ref().ok_or(ControlPageError::Poisoned)?;
        enough(
            work.visits_remaining,
            visits,
            self.visits,
            "protected visits",
        )?;
        enough(
            work.bytes_remaining,
            bytes,
            self.work_bytes,
            "protected work bytes",
        )
    }

    fn check_floor<C>(&self, ctx: &ControlPageContext<'_, C>) -> Result<()> {
        self.check_work(ctx, 0, 0)?;
        enough(ctx.io.nodes_remaining, 0, self.nodes, "protected IO nodes")?;
        enough(
            ctx.io.read_bytes_remaining,
            0,
            self.read_bytes,
            "protected IO reads",
        )?;
        enough(
            ctx.io.write_bytes_remaining,
            0,
            self.write_bytes,
            "protected IO writes",
        )?;
        enough(ctx.operations, 0, self.operations, "protected operations")
    }
}

impl<'io, C: FnMut() -> bool> ControlPageContext<'io, C> {
    /// Run once inside the continuing cancellation and poison boundary.
    /// Transfer the same ordinary reservation only after final admission.
    /// Its owner must hand off the charge intact or split it for consumers.
    /// Releasing and reacquiring from a shared pool cannot guarantee capacity.
    pub fn with_protected_budget<T, E: From<ControlPageError>>(
        &mut self,
        floor: ControlBudgetFloor,
        run: impl FnOnce(&RestrictedControlWork<'_, 'io, C>) -> std::result::Result<T, E>,
    ) -> std::result::Result<(T, OrdinaryReservation), E> {
        self.run_protected(
            floor,
            |memory, bytes| Ok(memory.reserve_ordinary(bytes)?),
            run,
        )
    }

    /// Like with_protected_budget, but the floor is never handed to the caller.
    /// Keep the guard through the final cancellation check in contribute.
    pub fn with_protected_work<T, E: From<ControlPageError>>(
        &mut self,
        floor: ControlBudgetFloor,
        run: impl FnOnce(&RestrictedControlWork<'_, 'io, C>) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        if floor.ordinary_bytes != 0 {
            return self
                .with_protected_budget(floor, run)
                .map(|(value, _)| value);
        }
        self.run_protected(floor, |memory, _| Ok(memory.borrow_ordinary_zero()?), run)
            .map(|(value, _)| value)
    }

    /// Equivalent to a single charge inside with_protected_work. Preserve
    /// both pairs of cancellation polls and the original admission order.
    /// No user callback can retain a restricted view or catch a debit error.
    #[inline]
    pub fn charge_protected_work(
        &mut self,
        floor: &ControlBudgetFloor,
        visits: u64,
        bytes: u64,
    ) -> Result<()> {
        if floor.ordinary_bytes != 0 {
            return self.with_protected_work(*floor, |view| view.charge_work(visits, bytes));
        }
        self.with_zero_floor_debit(floor, false, None, visits, bytes, |_, _| Ok(()))
    }

    /// A lazy sequence of individual charges under one immutable floor.
    /// The exclusive borrow prevents IO, operations or work resets between
    /// charges. A successful charge also proves that the remaining work
    /// still covers the floor. No credit or memory guard spans charges.
    #[inline]
    pub fn protected_work_run(
        &mut self,
        floor: ControlBudgetFloor,
    ) -> impl FnMut(u64, u64) -> Result<()> + '_ {
        self.protected_work_run_with_hint(floor, None)
    }

    /// A hint changes only where the atomic comparison starts. Revalidate
    /// after the first poll on every charge, including on an admitted run.
    #[inline]
    pub fn protected_work_run_with_hint<'a>(
        &'a mut self,
        floor: ControlBudgetFloor,
        mut hint: Option<&'a mut OrdinaryZeroHint>,
    ) -> impl FnMut(u64, u64) -> Result<()> + 'a {
        let mut admitted = false;
        // Inline the debit itself, not just the constructor. A captured
        // cancellation flag can otherwise leave a call per codec step.
        #[inline(always)]
        move |visits, bytes| {
            if floor.ordinary_bytes != 0 {
                return self.charge_protected_work(&floor, visits, bytes);
            }
            self.with_zero_floor_debit(
                &floor,
                admitted,
                hint.as_deref_mut(),
                visits,
                bytes,
                |_, _| Ok(()),
            )?;
            admitted = true;
            Ok(())
        }
    }

    // Private continuations cannot expose the page or keep the callback.
    // Keep the poison latch armed until the last operation succeeds.
    #[inline]
    fn with_zero_floor_debit<T>(
        &mut self,
        floor: &ControlBudgetFloor,
        admitted: bool,
        hint: Option<&mut OrdinaryZeroHint>,
        visits: u64,
        bytes: u64,
        after: impl FnOnce(&Self, &mut C) -> Result<T>,
    ) -> Result<T> {
        debug_assert_eq!(floor.ordinary_bytes, 0);
        // Only this debit has access to the page. The cancellation callback
        // receives no view. Arm the poison latch before its first invocation
        // so errors and unwinds leave it set without a catch/resume boundary.
        let unhealthy = self.is_poisoned();
        self.poisoned = true;
        if unhealthy {
            return Err(ControlPageError::Poisoned);
        }
        // No intervening operation borrows the callback. Take its checked
        // borrow once, but never cache the outcome of a cancellation poll.
        let mut cancelled = self.cancelled.borrow_mut();
        Self::poll_cancelled(&mut cancelled)?;
        if !admitted {
            floor.check_floor(self)?;
        }
        let held = match hint {
            Some(hint) => hint.borrow(self.memory)?,
            None => self.memory.borrow_ordinary_zero()?,
        };
        Self::poll_cancelled(&mut cancelled)?;
        floor.check_work(self, visits, bytes)?;
        let work = self.work.as_mut().ok_or(ControlPageError::Poisoned)?;
        Self::debit_work(work, visits, bytes, 0)?;
        // The inner and outer exit polls both see the guard and a spent debit.
        Self::poll_cancelled(&mut cancelled)?;
        Self::poll_cancelled(&mut cancelled)?;
        drop(held);
        let result = after(self, &mut cancelled)?;
        self.poisoned = false;
        Ok(result)
    }

    /// Pay one host allocation and reserve it on the same control page.
    /// The debit remains spent if the second admission or a later poll fails.
    /// Each operation retains its own guard, floor check and four polls.
    #[inline]
    pub fn charge_and_reserve_protected_ordinary(
        &mut self,
        floor: &ControlBudgetFloor,
        bytes: usize,
    ) -> Result<OrdinaryReservation> {
        if floor.ordinary_bytes != 0 {
            self.charge_protected_work(floor, 1, bytes as u64)?;
            return self.with_protected_work(*floor, |r| r.reserve_ordinary(bytes));
        }
        self.with_zero_floor_debit(floor, false, None, 1, bytes as u64, |ctx, cancelled| {
            // The pool can change in every poll. Re-admit after the debit
            // guard is gone, even for a zero-byte frame. Declare the frame
            // last so failure releases it before the second floor guard.
            Self::poll_cancelled(cancelled)?;
            floor.check_floor(ctx)?;
            let _held = ctx.memory.borrow_ordinary_zero()?;
            Self::poll_cancelled(cancelled)?;
            let reservation = ctx.memory.reserve_ordinary(bytes)?;
            Self::poll_cancelled(cancelled)?;
            Self::poll_cancelled(cancelled)?;
            Ok(reservation)
        })
    }

    fn run_protected<T, E: From<ControlPageError>, G>(
        &mut self,
        floor: ControlBudgetFloor,
        admit: impl FnOnce(&'io MemoryBudget, usize) -> Result<G>,
        run: impl FnOnce(&RestrictedControlWork<'_, 'io, C>) -> std::result::Result<T, E>,
    ) -> std::result::Result<(T, G), E> {
        self.contribute(|ctx| {
            floor.check_floor(ctx)?;
            let held = admit(ctx.memory, floor.ordinary_bytes)?;
            let view = RestrictedControlWork {
                context: RefCell::new(ctx),
                floor,
            };
            Ok((run(&view)?, held))
        })
    }
}

impl<C: FnMut() -> bool> RestrictedControlWork<'_, '_, C> {
    /// Tighten a nested encoder's structural limits without granting it
    /// any of the parent's visits or bytes. The caller must still charge
    /// actual work on this view, including the real nesting depth.
    pub fn restrict_cbor_structure(
        &self,
        mut local: super::CanonicalCborWorkV1,
    ) -> Result<super::CanonicalCborWorkV1> {
        self.context.borrow_mut().run(|ctx| {
            let parent = ctx.work.as_ref().ok_or(ControlPageError::Poisoned)?;
            local.max_depth = local.max_depth.min(parent.max_depth);
            local.max_map_keys = local.max_map_keys.min(parent.max_map_keys);
            local.max_key_bytes = local.max_key_bytes.min(parent.max_key_bytes);
            Ok(local)
        })
    }

    pub fn check(&self) -> Result<()> {
        self.context.borrow_mut().run(|_| Ok(()))
    }

    /// Check both dimensions before touching either. All debits occur on
    /// the original work counter and remain spent on failure or unwind.
    pub fn charge_work(&self, visits: u64, bytes: u64) -> Result<()> {
        self.charge_work_at_depth(visits, bytes, 0)
    }

    /// A nested consumer must report its actual depth, even for a zero-cost
    /// visit. The original page owns the depth limit and both work counters.
    pub fn charge_work_at_depth(&self, visits: u64, bytes: u64, depth: usize) -> Result<()> {
        self.context.borrow_mut().run(|ctx| {
            self.floor.check_work(ctx, visits, bytes)?;
            let work = ctx.work.as_mut().ok_or(ControlPageError::Poisoned)?;
            ControlPageContext::<C>::debit_work(work, visits, bytes, depth)
        })
    }

    pub fn reserve_ordinary(&self, bytes: usize) -> Result<OrdinaryReservation> {
        self.context
            .borrow_mut()
            .run(|ctx| Ok(ctx.memory.reserve_ordinary(bytes)?))
    }
}

#[cfg(test)]
#[path = "control_page_protected_tests.rs"]
mod tests;
