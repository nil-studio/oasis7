//! CBOR request-preparation stream backing and cancellation helpers for `paid_rule_runtime_adapter`.

#[cfg(any(test, feature = "test-support"))]
use crate::world::paged_actions::commands::authorization::tick::rule_plan_bench::host;
use oasis7_proto::memory_budget::MemoryReservation;
#[cfg(any(test, feature = "test-support"))]
use oasis7_proto::memory_budget::OrdinaryReservation;
use oasis7_wasm_abi::{CanonicalCborAllocator, CanonicalCborStreamError};
use oasis7_wasm_orchestrator::{CancellationPort, PortError};
#[cfg(any(test, feature = "test-support"))]
use oasis7_world_state::control_page_cbor::{
    ControlBudgetFloor, ControlPageContext, ControlPageError,
};
use std::{
    cell::RefCell,
    sync::atomic::{AtomicBool, Ordering},
};

use super::super::{PaidControlBacking, PaidRuleBudgetError, PaidRuleBudgetScope};

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    // Bounded benchmark scratch outside the simulated ordinary pool. Never
    // retain an allocation identity beyond its plan's prepaid metadata.
    static PLAN_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static WIDTHS: RefCell<oasis7_wasm_abi::ArtifactWidthScratch> =
        const { RefCell::new(oasis7_wasm_abi::ArtifactWidthScratch::EMPTY) };
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn width_scope() -> impl Sized {
    struct Plan(std::marker::PhantomData<std::rc::Rc<()>>);
    impl Drop for Plan {
        fn drop(&mut self) {
            let depth = PLAN_DEPTH.get() - 1;
            PLAN_DEPTH.set(depth);
            if depth != 0 {
                return;
            }
            WIDTHS.with_borrow_mut(|slots| {
                host::record_width_reuse(slots.reuse_counts());
                slots.clear();
            });
        }
    }
    host::grouped_sizing().then(|| {
        PLAN_DEPTH.set(PLAN_DEPTH.get() + 1);
        Plan(std::marker::PhantomData)
    })
}

pub(crate) struct PrepareStreamBacking<'a, 'b, B> {
    pub(crate) scope: RefCell<&'a mut PaidRuleBudgetScope<'b, B>>,
    pub(crate) stop: &'a AtomicBool,
    pub(crate) worker_stop: &'a AtomicBool,
    pub(crate) first: RefCell<Option<PaidRuleBudgetError>>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) adapter: Option<bool>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) capture: Option<bool>,
}

impl<B: PaidControlBacking> PrepareStreamBacking<'_, '_, B> {
    pub(crate) fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire) || self.worker_stop.load(Ordering::Acquire)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[cold]
    fn preparation_failure(
        &self,
        error: PaidRuleBudgetError,
    ) -> Result<(), CanonicalCborStreamError> {
        self.record::<()>(Err(error));
        Err(CanonicalCborStreamError::ResourceLimited(
            "rule request preparation work",
        ))
    }

    pub(crate) fn record<T>(&self, res: Result<T, PaidRuleBudgetError>) -> Option<T> {
        match res {
            Ok(val) => Some(val),
            Err(err) => {
                self.first.borrow_mut().get_or_insert(err);
                None
            }
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
struct PrepareRun<'r, 'a, 'b, B, C> {
    backing: &'r PrepareStreamBacking<'a, 'b, B>,
    run: oasis7_wasm_abi::CanonicalCborWorkRun<'r, C>,
}

#[cfg(any(test, feature = "test-support"))]
impl<B: PaidControlBacking, C: FnMut() -> bool> super::super::PreparationDebitRun
    for PrepareRun<'_, '_, '_, B, C>
{
    type Output = Result<(), CanonicalCborStreamError>;

    #[inline]
    fn request_sampling(&self) -> Option<bool> {
        self.backing.capture
    }

    #[inline]
    fn debit_count(&self) -> usize {
        self.run.debit_count()
    }

    #[inline]
    fn replay(self, debit: impl FnMut(u64, u64) -> Result<(), ControlPageError>) -> Self::Output {
        let traced = self.backing.capture.unwrap_or_else(host::sample_debit_run);
        self.replay_with_meter(traced, debit)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<B: PaidControlBacking, C: FnMut() -> bool> PrepareRun<'_, '_, '_, B, C> {
    #[inline]
    fn replay_with_meter(
        self,
        traced: bool,
        debit: impl FnMut(u64, u64) -> Result<(), ControlPageError>,
    ) -> Result<(), CanonicalCborStreamError> {
        if traced {
            self.replay_with_sampling::<true>(debit)
        } else {
            self.replay_with_sampling::<false>(debit)
        }
    }

    // Select once per group. Keep the physical debit, cancellation checks
    // and first-error handling identical in both specializations.
    #[inline]
    fn replay_with_sampling<const SAMPLE: bool>(
        self,
        mut debit: impl FnMut(u64, u64) -> Result<(), ControlPageError>,
    ) -> Result<(), CanonicalCborStreamError> {
        let backing = self.backing;
        self.run.replay(|v, b| {
            if backing.is_stopped() {
                backing.record::<()>(Err(PortError::Cancelled.into()));
                return Err(CanonicalCborStreamError::Cancelled);
            }
            let _sample = if SAMPLE {
                host::sample_work(backing.adapter)
            } else {
                None
            };
            let result = PaidRuleBudgetScope::<B>::checked_work(backing.stop, || debit(v, b));
            backing
                .record(result)
                .ok_or(CanonicalCborStreamError::ResourceLimited(
                    "rule request preparation work",
                ))
        })
    }
}

#[cfg(any(test, feature = "test-support"))]
struct PrepareArtifact<'r, 'a, 'b, B, C> {
    backing: &'r PrepareStreamBacking<'a, 'b, B>,
    run: oasis7_wasm_abi::CanonicalCborArtifactRun<'r, C>,
}

#[cfg(any(test, feature = "test-support"))]
impl<B: PaidControlBacking, P: FnMut() -> bool> super::super::PreparationArtifact
    for PrepareArtifact<'_, '_, '_, B, P>
{
    type Output = Result<(), CanonicalCborStreamError>;

    fn replay<C: FnMut() -> bool>(
        self,
        page: &mut ControlPageContext<'_, C>,
        floor: ControlBudgetFloor,
        poisoned: &mut bool,
    ) -> Self::Output {
        let backing = self.backing;
        let traced = backing
            .capture
            .expect("artifact replay requires request sampling");
        host::record_artifact_replay(traced, self.run.element_count());
        let mode = host::artifact_meter(self.run.element_count());
        if mode != host::ArtifactMeter::Groups {
            let owned = mode == host::ArtifactMeter::OwnedSequence;
            return if traced {
                self.replay_sequence::<true, _>(page, floor, poisoned, owned)
            } else {
                self.replay_sequence::<false, _>(page, floor, poisoned, owned)
            };
        }
        self.run.replay(
            &mut (page, poisoned),
            |(page, poisoned), run| {
                PrepareRun { backing, run }.replay_checked(
                    traced,
                    poisoned,
                    page.protected_work_run(floor),
                )
            },
            |(page, poisoned), bytes| {
                backing.replay_frame(traced, poisoned, || {
                    page.charge_and_reserve_protected_ordinary(&floor, bytes)
                        .map(OrdinaryReservation::downgrade)
                })
            },
        )
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<B: PaidControlBacking, P: FnMut() -> bool> PrepareArtifact<'_, '_, '_, B, P> {
    // Specialize both short groups and the frame together. Only the sampling
    // decision is invariant. Cancellation and the live budget are not.
    fn replay_sequence<const TRACED: bool, C: FnMut() -> bool>(
        self,
        page: &mut ControlPageContext<'_, C>,
        floor: ControlBudgetFloor,
        poisoned: &mut bool,
        owned: bool,
    ) -> Result<(), CanonicalCborStreamError> {
        let backing = self.backing;
        // One exclusive meter, including frames. Never reused by another
        // request, even when the immutable width stream is a cache hit.
        let mut meter = page.protected_work_sequence(floor);
        // Select once per artifact so neither frame guard pays a per-byte
        // mode check or carries storage for the other guard type.
        if owned {
            return self.run.replay(
                &mut (&mut meter, poisoned),
                |(meter, poisoned), run| {
                    PrepareRun { backing, run }
                        .replay_checked(TRACED, poisoned, |v, b| meter.charge(v, b))
                },
                |(meter, poisoned), bytes| {
                    backing.replay_frame(TRACED, poisoned, || meter.charge_and_reserve(bytes))
                },
            );
        }
        self.run.replay(
            &mut (&mut meter, poisoned),
            |(meter, poisoned), run| {
                PrepareRun { backing, run }
                    .replay_checked(TRACED, poisoned, |v, b| meter.charge(v, b))
            },
            |(meter, poisoned), bytes| {
                backing.replay_frame(TRACED, poisoned, || meter.charge_frame(bytes))
            },
        )
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<B: PaidControlBacking, P: FnMut() -> bool> PrepareRun<'_, '_, '_, B, P> {
    #[inline]
    fn replay_checked(
        self,
        traced: bool,
        poisoned: &mut bool,
        mut charge: impl FnMut(u64, u64) -> Result<(), ControlPageError>,
    ) -> Result<(), CanonicalCborStreamError> {
        if traced {
            host::record_grouped_run(self.run.debit_count(), true);
        }
        self.replay_with_meter(
            traced,
            #[inline(always)]
            |v, b| {
                if *poisoned {
                    return Err(ControlPageError::Poisoned);
                }
                charge(v, b).inspect_err(|_| *poisoned = true)
            },
        )
    }
}

#[cfg(any(test, feature = "test-support"))]
impl<B: PaidControlBacking> PrepareStreamBacking<'_, '_, B> {
    #[inline]
    fn replay_frame<T>(
        &self,
        traced: bool,
        poisoned: &mut bool,
        admit: impl FnOnce() -> Result<T, ControlPageError>,
    ) -> Result<host::MeteredFrame<T>, CanonicalCborStreamError> {
        let backing = self;
        let reserve = || {
            if backing.is_stopped() {
                backing.record::<()>(Err(PortError::Cancelled.into()));
                return Err(CanonicalCborStreamError::Cancelled);
            }
            if traced {
                host::reserve();
            }
            let result = PaidRuleBudgetScope::<B>::checked_work(backing.stop, || {
                if traced {
                    host::record_reserve_arm(true);
                }
                if *poisoned {
                    return Err(ControlPageError::Poisoned);
                }
                admit().inspect_err(|_| *poisoned = true)
            });
            backing
                .record(result)
                .ok_or(CanonicalCborStreamError::ResourceLimited(
                    "rule request preparation allocation",
                ))
        };
        if traced {
            host::meter_frame(reserve)
        } else {
            reserve().map(host::unobserved_frame)
        }
    }
}

impl<'a, 'b, B: PaidControlBacking> CanonicalCborAllocator for PrepareStreamBacking<'a, 'b, B> {
    type Charge = MemoryReservation;

    #[cfg(any(test, feature = "test-support"))]
    fn observe_artifact(&self) -> impl Sized {
        host::request_artifact()
    }

    #[cfg(any(test, feature = "test-support"))]
    fn reserve_frame(
        &self,
        bytes: usize,
    ) -> Result<impl Sized + use<'a, 'b, B>, CanonicalCborStreamError> {
        if self.capture == Some(false) {
            return self.reserve(bytes).map(host::unobserved_frame);
        }
        host::meter_frame(|| self.reserve(bytes))
    }

    #[cfg(any(test, feature = "test-support"))]
    fn charge_artifact<C: FnMut() -> bool>(
        &self,
        run: oasis7_wasm_abi::CanonicalCborArtifactRun<'_, C>,
    ) -> Result<(), CanonicalCborStreamError> {
        if !host::artifact_replay() || self.capture.is_none() {
            return run.replay_default(self);
        }
        // End the scope borrow before the ordinary allocator can re-enter.
        let attempt = self
            .scope
            .borrow_mut()
            .backing_mut()
            .with_preparation_artifact(PrepareArtifact { backing: self, run });
        match attempt {
            Ok(outcome) => outcome,
            Err(task) => task.run.replay_default(self),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    fn with_width_scratch<T>(
        &self,
        f: impl FnOnce(Option<&mut oasis7_wasm_abi::ArtifactWidthScratch>) -> T,
    ) -> T {
        // Nested or standalone preparations retain no allocation key.
        if PLAN_DEPTH.get() != 1 {
            return f(None);
        }
        WIDTHS.with(|slots| f(slots.try_borrow_mut().ok().as_deref_mut()))
    }

    #[cfg(any(test, feature = "test-support"))]
    fn charge_run<C: FnMut() -> bool>(
        &self,
        run: oasis7_wasm_abi::CanonicalCborWorkRun<'_, C>,
    ) -> Result<(), CanonicalCborStreamError> {
        if self.capture.is_none() && !host::grouped_sizing() {
            return run.replay(|v, b| self.charge_work(v, b));
        }
        // This backing is private to prepare_paid_call_shared. Its codec
        // predicate reads only the independent stop flags. Keep every
        // entry check, physical debit and post-debit stop check in order.
        if self.capture.is_none() && host::scalar_debits() {
            host::record_work_run(false);
            return run.replay(|v, b| self.charge_work(v, b));
        }
        self.scope
            .borrow_mut()
            .backing_mut()
            .with_preparation_debits(PrepareRun { backing: self, run })
    }

    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        if self.is_stopped() {
            self.record::<()>(Err(PortError::Cancelled.into()));
            return Err(CanonicalCborStreamError::Cancelled);
        }
        #[cfg(any(test, feature = "test-support"))]
        if self.capture != Some(false) {
            host::reserve();
        }
        let reserved = self
            .scope
            .borrow_mut()
            .reserve_host_ordinary(self.stop, bytes);
        self.record(reserved)
            .ok_or(CanonicalCborStreamError::ResourceLimited(
                "rule request preparation allocation",
            ))
    }

    fn charge_work(&self, visits: u64, bytes: u64) -> Result<(), CanonicalCborStreamError> {
        if self.is_stopped() {
            self.record::<()>(Err(PortError::Cancelled.into()));
            return Err(CanonicalCborStreamError::Cancelled);
        }
        #[cfg(any(test, feature = "test-support"))]
        let _sample = if self.capture == Some(false) {
            None
        } else {
            host::sample_work(self.adapter)
        };
        #[cfg(any(test, feature = "test-support"))]
        if self.adapter == Some(true) {
            let charged = self
                .scope
                .borrow_mut()
                .charge_preparation_work(self.stop, visits, bytes);
            return match charged {
                Ok(()) => Ok(()),
                Err(error) => self.preparation_failure(error),
            };
        }
        let charged = self
            .scope
            .borrow_mut()
            .charge_replay_work(self.stop, visits, bytes);
        self.record(charged)
            .ok_or(CanonicalCborStreamError::ResourceLimited(
                "rule request preparation work",
            ))
    }
}

pub(crate) struct PrepareCancel<'a, 'c, 'b, B> {
    pub(crate) backing: &'a PrepareStreamBacking<'a, 'b, B>,
    pub(crate) inner: &'c mut dyn CancellationPort,
}

impl<B: PaidControlBacking> CancellationPort for PrepareCancel<'_, '_, '_, B> {
    fn check(&mut self) -> Result<(), PortError> {
        if self.backing.is_stopped() {
            self.backing.record::<()>(Err(PortError::Cancelled.into()));
            return Err(PortError::Cancelled);
        }
        if self.backing.charge_work(1, 0).is_err() {
            return Err(PortError::Refused);
        }
        self.inner.check()
    }
}

pub(crate) fn try_alloc_string(src: &str) -> Result<String, PortError> {
    let mut out = String::new();
    out.try_reserve_exact(src.len())
        .map_err(|_| PortError::Limit)?;
    out.push_str(src);
    Ok(out)
}
