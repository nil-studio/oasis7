//! Capability-gated Runtime rule-plan budget & execution adapter (#9169).
//!
//! Bridges one continuing Tick `ControlPageContext` across:
//! 1. Simultaneous physical `ControlBudgetFloor` (`RestrictedControlWork` + held
//!    `OrdinaryReservation`) and logical `LaterBounds` (`fifo + due + commit_preparation`)
//!    reservations before any WASM rule-plan node executes, prepaying the adapter's
//!    own tail-settlement bookkeeping so 100% of `floor` survives for the tail phases.
//! 2. Capability-gated `PaidSerialRuleRunner` implementing `SerialNodeRunner` over
//!    `TerminalBudget` + `ReservedValue<FrozenRows>`, charging both host work and
//!    overlapping scratch + retained `Ordinary` memory reservations for request
//!    preparation, enforcing cumulative per-instance `max_call_rate` with irrevocable
//!    poison latching on any failure, and capturing ordered `VerifiedUsageFrameV1` +
//!    `LogicalUsage` call receipts and typed failure audits.
//! 3. Post-rule tail execution on the same continuing `ControlPageContext` with intact
//!    handoff of `OrdinaryReservation` (no drop-and-reacquire gap on shared pools).

use super::{
    COUNTER_BYTES, COUNTER_WORK, LaterBounds, LaterPhase, PaidControlBacking, PaidRuleBudgetError,
    PaidRuleBudgetScope, RestrictedControlBacking, terminal::TerminalBudget,
};
use crate::world::capability_authorization_command_stage::RawCommandWorker;
#[cfg(any(test, feature = "test-support"))]
use crate::world::paged_actions::commands::authorization::tick::rule_plan_bench::host;
use oasis7_proto::memory_budget::{MemoryReservation, OrdinaryReservation, ReservedValue};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1,
};
use oasis7_wasm_executor::{
    bounded_worker::MeteredWorkerFailureV1, worker_usage_frame::VerifiedUsageFrameV1,
};
use oasis7_wasm_orchestrator::{
    BatchRange, CancellationPort, FrozenRows, LogicalBudgetArithmetic, LogicalUsage, PortError,
    PreparedSerialCall, SerialCallSite, SerialNodeRunner,
};
use oasis7_world_state::control_page_cbor::{
    ControlBudgetFloor, ControlPageContext, ControlPageError,
};
use std::{
    borrow::Borrow,
    cell::RefCell,
    mem::size_of,
    sync::atomic::{AtomicBool, Ordering},
};

/// Decoded output rows retaining their exact control-memory decode charge until
/// downstream column staging finishes borrowing them.
#[derive(Debug)]
pub(in crate::world) struct RetainedRuleRows(ReservedValue<FrozenRows>);

impl RetainedRuleRows {
    pub(super) fn new(inner: ReservedValue<FrozenRows>) -> Self {
        Self(inner)
    }

    pub(in crate::world) fn reserved_bytes(&self) -> usize {
        self.0.reserved_bytes()
    }
}

impl Borrow<FrozenRows> for RetainedRuleRows {
    fn borrow(&self) -> &FrozenRows {
        &self.0
    }
}

/// Ordered per-call execution evidence captured in logical execution order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::world) struct RecordedRuleCallReceipt {
    pub group_id: String,
    pub node_id: String,
    pub instance_id: String,
    pub batch: BatchRange,
    pub delivery: VerifiedUsageFrameV1,
    pub logical: LogicalUsage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::world) enum PaidRuleFailureKind {
    Control,
    Logical(PortError),
    CallRateExceeded,
    SandboxUnavailable,
}

#[derive(Debug)]
pub(in crate::world) struct PaidRuleAdapterErrorInner {
    pub kind: PaidRuleFailureKind,
    pub budget: PaidRuleBudgetError,
    pub delivery_audit: Option<VerifiedUsageFrameV1>,
    pub failure_audit: Option<ReservedValue<MeteredWorkerFailureV1>>,
}

#[derive(Debug)]
pub(in crate::world) struct PaidRuleAdapterError(Box<PaidRuleAdapterErrorInner>);

impl PaidRuleAdapterError {
    pub(in crate::world) fn new(
        kind: PaidRuleFailureKind,
        budget: PaidRuleBudgetError,
        delivery_audit: Option<VerifiedUsageFrameV1>,
        failure_audit: Option<ReservedValue<MeteredWorkerFailureV1>>,
    ) -> Self {
        Self(Box::new(PaidRuleAdapterErrorInner {
            kind,
            budget,
            delivery_audit,
            failure_audit,
        }))
    }

    pub(in crate::world) fn into_budget(self) -> PaidRuleBudgetError {
        self.0.budget
    }
}

impl std::ops::Deref for PaidRuleAdapterError {
    type Target = PaidRuleAdapterErrorInner;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl From<ControlPageError> for PaidRuleAdapterError {
    fn from(error: ControlPageError) -> Self {
        Self::new(
            PaidRuleFailureKind::Control,
            PaidRuleBudgetError::Control(error),
            None,
            None,
        )
    }
}

impl From<PaidRuleBudgetError> for PaidRuleAdapterError {
    fn from(error: PaidRuleBudgetError) -> Self {
        let kind = match &error {
            PaidRuleBudgetError::Control(_) => PaidRuleFailureKind::Control,
            PaidRuleBudgetError::Logical(port) => PaidRuleFailureKind::Logical(*port),
        };
        Self::new(kind, error, None, None)
    }
}

pub(super) struct InstanceRateEntry {
    pub(super) instance_id: String,
    pub(super) calls: u32,
    pub(super) _fee: MemoryReservation,
}

pub(super) struct CapturedFailureAudit {
    pub(super) kind: PaidRuleFailureKind,
    pub(super) delivery_audit: Option<VerifiedUsageFrameV1>,
    pub(super) failure_audit: Option<ReservedValue<MeteredWorkerFailureV1>>,
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    // Bounded benchmark scratch outside the simulated ordinary pool. Never
    // retain an allocation identity beyond its plan's prepaid metadata.
    static PLAN_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static WIDTHS: RefCell<oasis7_wasm_abi::ArtifactWidthScratch> =
        const { RefCell::new(oasis7_wasm_abi::ArtifactWidthScratch::EMPTY) };
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn width_scope() -> impl Sized {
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

pub(super) struct PrepareStreamBacking<'a, 'b, B> {
    pub(super) scope: RefCell<&'a mut PaidRuleBudgetScope<'b, B>>,
    pub(super) stop: &'a AtomicBool,
    pub(super) worker_stop: &'a AtomicBool,
    pub(super) first: RefCell<Option<PaidRuleBudgetError>>,
    #[cfg(any(test, feature = "test-support"))]
    adapter: Option<bool>,
    #[cfg(any(test, feature = "test-support"))]
    capture: Option<bool>,
}

impl<B: PaidControlBacking> PrepareStreamBacking<'_, '_, B> {
    pub(super) fn is_stopped(&self) -> bool {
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

    pub(super) fn record<T>(&self, res: Result<T, PaidRuleBudgetError>) -> Option<T> {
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
impl<B: PaidControlBacking, C: FnMut() -> bool> super::PreparationDebitRun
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
impl<B: PaidControlBacking, P: FnMut() -> bool> super::PreparationArtifact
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
        // Borrow the page once. Start a fresh admission on each side of
        // every frame. No cancellation result or available credit is cached.
        self.run.replay(
            &mut (page, poisoned),
            |(page, poisoned), run| {
                if traced {
                    host::record_grouped_run(run.debit_count(), true);
                }
                let mut charge = page.protected_work_run(floor);
                PrepareRun { backing, run }.replay_with_meter(
                    traced,
                    #[inline(always)]
                    |v, b| {
                        if **poisoned {
                            return Err(ControlPageError::Poisoned);
                        }
                        charge(v, b).inspect_err(|_| **poisoned = true)
                    },
                )
            },
            |(page, poisoned), bytes| {
                let mut reserve = || {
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
                        if **poisoned {
                            return Err(ControlPageError::Poisoned);
                        }
                        page.charge_and_reserve_protected_ordinary(&floor, bytes)
                            .map(OrdinaryReservation::downgrade)
                            .inspect_err(|_| **poisoned = true)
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
            },
        )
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

pub(super) struct PrepareCancel<'a, 'c, 'b, B> {
    pub(super) backing: &'a PrepareStreamBacking<'a, 'b, B>,
    pub(super) inner: &'c mut dyn CancellationPort,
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

pub(super) fn try_alloc_string(src: &str) -> Result<String, PortError> {
    let mut out = String::new();
    out.try_reserve_exact(src.len())
        .map_err(|_| PortError::Limit)?;
    out.push_str(src);
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_paid_rule_call<'s, B: PaidControlBacking>(
    worker: &RawCommandWorker<'_>,
    cbor_work: &CanonicalCborWorkV1,
    scope: &mut PaidRuleBudgetScope<'_, B>,
    stop: &AtomicBool,
    site: &'s SerialCallSite<'s>,
    batch: BatchRange,
    inputs: &[&[u64]],
    cancellation: &mut dyn CancellationPort,
) -> Result<(PreparedSerialCall<'s>, MemoryReservation), PaidRuleBudgetError> {
    PaidSerialRuleRunner::prepare_paid_call_shared(
        worker,
        cbor_work,
        scope,
        stop,
        site,
        batch,
        inputs,
        cancellation,
    )
}

/// Capability-gated serial rule-plan runner over an authenticated kernel-sealed worker.
pub(in crate::world) struct PaidSerialRuleRunner<'a> {
    worker: &'a RawCommandWorker<'a>,
    cbor_work: CanonicalCborWorkV1,
    instance_rates: Vec<InstanceRateEntry>,
    receipts: Vec<ReservedValue<RecordedRuleCallReceipt>>,
    last_audit: Option<CapturedFailureAudit>,
    poisoned: bool,
}

impl<'a> PaidSerialRuleRunner<'a> {
    /// Mint a rule-plan runner solely from an authenticated `RawCommandWorker`
    /// backed by `SealedFd` or `NativeBoundSealedFd`. `FixturePath` is refused.
    pub(in crate::world) fn new(
        worker: &'a RawCommandWorker<'a>,
        cbor_work: CanonicalCborWorkV1,
    ) -> Result<Self, PaidRuleAdapterError> {
        use crate::world::paged_actions::rule_call_budget::Source;

        Source::from_authenticated_worker(worker).map_err(|err| {
            PaidRuleAdapterError::new(
                PaidRuleFailureKind::SandboxUnavailable,
                PaidRuleBudgetError::Logical(err),
                None,
                None,
            )
        })?;
        Ok(Self {
            worker,
            cbor_work,
            instance_rates: Vec::new(),
            receipts: Vec::new(),
            last_audit: None,
            poisoned: false,
        })
    }

    pub(in crate::world) fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    /// Irrevocably poison this runner, releasing all retained rate/receipt memory
    /// reservations and preventing any further `run_node` execution or partial
    /// receipt extraction.
    pub(in crate::world) fn poison(&mut self) {
        self.poisoned = true;
        let _ = std::mem::take(&mut self.instance_rates);
        let _ = std::mem::take(&mut self.receipts);
    }

    pub(in crate::world) fn receipts(&self) -> &[ReservedValue<RecordedRuleCallReceipt>] {
        if self.poisoned { &[] } else { &self.receipts }
    }

    pub(in crate::world) fn into_receipts(self) -> Vec<ReservedValue<RecordedRuleCallReceipt>> {
        if self.poisoned {
            Vec::new()
        } else {
            self.receipts
        }
    }

    /// Combine a terminal-budget error with any sidecar failure audit captured
    /// during the failed node call, poisoning the runner so partial receipts and
    /// cumulative call-rate counters can never be reused or misread.
    pub(in crate::world) fn promote_budget_error(
        &mut self,
        budget: PaidRuleBudgetError,
    ) -> PaidRuleAdapterError {
        self.poison();
        if let Some(audit) = self.last_audit.take() {
            PaidRuleAdapterError::new(
                audit.kind,
                budget,
                audit.delivery_audit,
                audit.failure_audit,
            )
        } else {
            PaidRuleAdapterError::from(budget)
        }
    }

    /// Execute a multi-group or single-group terminal staging pass on `scope`,
    /// automatically poisoning the runner and promoting sidecar worker audits on
    /// any node, terminal, or cancellation failure.
    pub(in crate::world) fn stage_with_scope<B: PaidControlBacking, T>(
        &mut self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        run: impl FnOnce(&mut Self, &mut TerminalBudget<'_, '_, '_, B>) -> Result<T, PortError>,
    ) -> Result<T, PaidRuleAdapterError> {
        let mut out = None;
        let res = scope.with_terminal_budget(stop, |term_budget| {
            let val = run(self, term_budget)?;
            out = Some(val);
            Ok(())
        });
        match res {
            Ok(()) => out.ok_or_else(|| {
                self.poison();
                PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(PortError::Refused))
            }),
            Err(budget_err) => Err(self.promote_budget_error(budget_err)),
        }
    }

    fn is_cancelled(&self, stop: &AtomicBool) -> bool {
        stop.load(Ordering::Acquire) || self.worker.cancelled.load(Ordering::Acquire)
    }

    fn admit_instance_call<B: PaidControlBacking>(
        &mut self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        instance_id: &str,
        max_call_rate: u32,
    ) -> Result<(), PaidRuleBudgetError> {
        if self.poisoned {
            return Err(PortError::Refused.into());
        }
        if self.is_cancelled(stop) {
            return Err(PortError::Cancelled.into());
        }
        scope.charge_replay_work(
            stop,
            (self.instance_rates.len() as u64).saturating_add(1),
            instance_id.len() as u64,
        )?;
        if self.is_cancelled(stop) {
            return Err(PortError::Cancelled.into());
        }
        if max_call_rate == 0 {
            self.last_audit = Some(CapturedFailureAudit {
                kind: PaidRuleFailureKind::CallRateExceeded,
                delivery_audit: None,
                failure_audit: None,
            });
            return Err(PortError::Limit.into());
        }
        if let Some(entry) = self
            .instance_rates
            .iter_mut()
            .find(|entry| entry.instance_id == instance_id)
        {
            if entry.calls >= max_call_rate {
                self.last_audit = Some(CapturedFailureAudit {
                    kind: PaidRuleFailureKind::CallRateExceeded,
                    delivery_audit: None,
                    failure_audit: None,
                });
                return Err(PortError::Limit.into());
            }
            entry.calls += 1;
            return Ok(());
        }
        let fee_bytes = size_of::<InstanceRateEntry>()
            .checked_add(instance_id.len())
            .ok_or(PortError::Limit)?;
        let overlap_bytes = self
            .instance_rates
            .capacity()
            .checked_mul(size_of::<InstanceRateEntry>())
            .ok_or(PortError::Limit)?;
        let fee = scope.reserve_host_ordinary(stop, fee_bytes)?;
        let _realloc_overlap = scope.reserve_host_ordinary(stop, overlap_bytes)?;
        self.instance_rates
            .try_reserve_exact(1)
            .map_err(|_| PortError::Limit)?;
        let owned_id = try_alloc_string(instance_id)?;
        self.instance_rates.push(InstanceRateEntry {
            instance_id: owned_id,
            calls: 1,
            _fee: fee,
        });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_paid_call_shared<'s, B: PaidControlBacking>(
        worker: &RawCommandWorker<'_>,
        cbor_work: &CanonicalCborWorkV1,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        site: &'s SerialCallSite<'s>,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(PreparedSerialCall<'s>, MemoryReservation), PaidRuleBudgetError> {
        let is_stopped =
            || stop.load(Ordering::Acquire) || worker.cancelled.load(Ordering::Acquire);
        if is_stopped() {
            return Err(PortError::Cancelled.into());
        }
        if inputs.len() != site.node.inputs.len() {
            return Err(PortError::InvalidData.into());
        }
        if batch.rows == 0 {
            return Err(PortError::InvalidData.into());
        }
        if batch.rows > site.effective.rows {
            return Err(PortError::Limit.into());
        }
        let count = usize::try_from(batch.rows).map_err(|_| PortError::Limit)?;
        let eff_input =
            usize::try_from(site.effective.input_bytes).map_err(|_| PortError::Limit)?;

        // Pay host work and reserve both transient preparation scratch (`rows`,
        // `RuleBatchInputV1` CBOR growth, `InputWriter` growth overlap, and
        // `ModuleCallInput` strings) AND the retained `PreparedSerialCall`
        // buffer held live across `dispatch_prepared`.
        let rows_vec_bytes = count
            .checked_mul(size_of::<Vec<u64>>())
            .ok_or(PortError::Limit)?;
        let cells = count.checked_mul(inputs.len()).ok_or(PortError::Limit)?;
        let cells_bytes = cells
            .checked_mul(size_of::<u64>())
            .ok_or(PortError::Limit)?;
        let strings_bytes = site
            .group_id
            .len()
            .checked_add(site.node.node_id.len())
            .and_then(|n| n.checked_add(site.node.module_id.len()))
            .and_then(|n| n.checked_add(site.node.system_id.len()))
            .and_then(|n| n.checked_add(site.node.system_id.len()))
            .and_then(|n| n.checked_add(site.node.interface_version.len()))
            .and_then(|n| n.checked_add(site.node.module_version.len()))
            .and_then(|n| n.checked_add(2048))
            .ok_or(PortError::Limit)?;
        let input_growth = eff_input.checked_mul(2).ok_or(PortError::Limit)?;
        let scratch_bytes = rows_vec_bytes
            .checked_add(cells_bytes)
            .and_then(|n| n.checked_add(input_growth))
            .and_then(|n| n.checked_add(input_growth))
            .and_then(|n| n.checked_add(strings_bytes))
            .ok_or(PortError::Limit)?;
        let retained_call_bytes = size_of::<PreparedSerialCall<'_>>()
            .checked_add(eff_input)
            .and_then(|n| n.checked_add(strings_bytes))
            .ok_or(PortError::Limit)?;

        let prep_visits = (count as u64)
            .saturating_add((cells as u64).div_ceil(8))
            .saturating_add(site.effective.input_bytes.div_ceil(64))
            .saturating_add(32);
        let prep_work_bytes = (cells_bytes as u64)
            .saturating_add(site.effective.input_bytes.saturating_mul(2))
            .saturating_add(strings_bytes as u64);
        scope.charge_replay_work(stop, prep_visits, prep_work_bytes)?;

        let retained_call_fee = scope.reserve_host_ordinary(stop, retained_call_bytes)?;
        let _scratch_fee = scope.reserve_host_ordinary(stop, scratch_bytes)?;

        let local_work = CanonicalCborWorkV1 {
            visits_remaining: cbor_work.visits_remaining,
            bytes_remaining: cbor_work.bytes_remaining,
            max_depth: cbor_work.max_depth,
            max_map_keys: cbor_work.max_map_keys,
            max_key_bytes: cbor_work.max_key_bytes,
        };
        let restricted_work = scope.restrict_cbor_structure(stop, local_work)?;
        let backing = PrepareStreamBacking {
            scope: RefCell::new(scope),
            stop,
            worker_stop: worker.cancelled,
            first: RefCell::new(None),
            #[cfg(any(test, feature = "test-support"))]
            adapter: host::adapter_arm(),
            #[cfg(any(test, feature = "test-support"))]
            capture: host::request_sampling(),
        };
        let prepared = {
            let mut stream = CanonicalCborStreamContextV1::new(&backing, restricted_work, || {
                backing.is_stopped()
            });
            let mut paid_cancel = PrepareCancel {
                backing: &backing,
                inner: cancellation,
            };
            #[cfg(any(test, feature = "test-support"))]
            let _prepare = host::span(|t| &mut t.prepare_call_ns);
            #[cfg(any(test, feature = "test-support"))]
            {
                site.prepare_with_request_sizing(
                    batch,
                    inputs,
                    &mut stream,
                    &mut paid_cancel,
                    || host::span(|t| &mut t.request_sizing_ns),
                    host::fast_sizing(),
                )
            }
            #[cfg(not(any(test, feature = "test-support")))]
            {
                site.prepare(batch, inputs, &mut stream, &mut paid_cancel)
            }
        };
        #[cfg(any(test, feature = "test-support"))]
        if let Ok(call) = &prepared {
            host::verify_sizing(
                site.group_id,
                &site.node.node_id,
                &call.request().input,
                call.request_bytes(),
            );
            host::batch(
                site.wasm.len(),
                call.request().input.len(),
                call.request_bytes(),
            );
        }
        let first_err = backing.first.borrow_mut().take();
        if let Some(first) = first_err {
            return Err(first);
        }
        if is_stopped() {
            return Err(PortError::Cancelled.into());
        }
        Ok((prepared?, retained_call_fee))
    }

    fn prepare_paid_call<'s, B: PaidControlBacking>(
        &self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        site: &'s SerialCallSite<'s>,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(PreparedSerialCall<'s>, MemoryReservation), PaidRuleBudgetError> {
        Self::prepare_paid_call_shared(
            self.worker,
            &self.cbor_work,
            scope,
            stop,
            site,
            batch,
            inputs,
            cancellation,
        )
    }

    fn dispatch_prepared<B: PaidControlBacking>(
        &mut self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        site: &SerialCallSite<'_>,
        batch: BatchRange,
        call: PreparedSerialCall<'_>,
        retained_call_fee: MemoryReservation,
    ) -> Result<RetainedRuleRows, PaidRuleBudgetError> {
        use crate::world::paged_actions::rule_call_budget::{OutputMode, Source};

        let receipt_bytes = size_of::<ReservedValue<RecordedRuleCallReceipt>>()
            .checked_add(site.group_id.len())
            .and_then(|n| n.checked_add(site.node.node_id.len()))
            .and_then(|n| n.checked_add(site.node.instance_id.len()))
            .ok_or(PortError::Limit)?;
        let overlap_bytes = self
            .receipts
            .capacity()
            .checked_mul(size_of::<ReservedValue<RecordedRuleCallReceipt>>())
            .ok_or(PortError::Limit)?;
        let receipt_fee = scope.reserve_host_ordinary(stop, receipt_bytes)?;
        let _realloc_overlap = scope.reserve_host_ordinary(stop, overlap_bytes)?;
        self.receipts
            .try_reserve_exact(1)
            .map_err(|_| PortError::Limit)?;

        let source = Source::from_authenticated_worker(self.worker).map_err(|err| {
            self.last_audit = Some(CapturedFailureAudit {
                kind: PaidRuleFailureKind::SandboxUnavailable,
                delivery_audit: None,
                failure_audit: None,
            });
            PaidRuleBudgetError::Logical(err)
        })?;
        // Keep `retained_call_fee` alive across the entire worker invocation and output decode.
        let (attempt, retained) = source.execute(scope, call, OutputMode::RetainColumns);
        drop(retained_call_fee);

        match attempt.settlement {
            Ok(logical) => {
                if self.is_cancelled(stop) {
                    return Err(PortError::Cancelled.into());
                }
                let delivery = attempt.delivery_audit.ok_or(PortError::InvalidData)?;
                let rows = retained.ok_or(PortError::InvalidData)?;
                let receipt = RecordedRuleCallReceipt {
                    group_id: try_alloc_string(site.group_id)?,
                    node_id: try_alloc_string(&site.node.node_id)?,
                    instance_id: try_alloc_string(&site.node.instance_id)?,
                    batch,
                    delivery,
                    logical,
                };
                self.receipts.push(receipt_fee.retain(receipt));
                Ok(RetainedRuleRows(rows))
            }
            Err(error) => {
                let kind = match &error {
                    PaidRuleBudgetError::Control(_) => PaidRuleFailureKind::Control,
                    PaidRuleBudgetError::Logical(port) => PaidRuleFailureKind::Logical(*port),
                };
                self.last_audit = Some(CapturedFailureAudit {
                    kind,
                    delivery_audit: attempt.delivery_audit,
                    failure_audit: attempt.failure_audit,
                });
                Err(error)
            }
        }
    }
}

impl<'id, 's, 'b, B: PaidControlBacking>
    SerialNodeRunner<TerminalBudget<'id, 's, 'b, B>, RetainedRuleRows>
    for PaidSerialRuleRunner<'_>
{
    fn run_node(
        &mut self,
        budget: &mut TerminalBudget<'id, 's, 'b, B>,
        site: &SerialCallSite<'_>,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<RetainedRuleRows, PortError> {
        if self.poisoned {
            let _ = budget.with_call(|_| Err(PortError::Refused.into()));
            return Err(PortError::Refused);
        }
        let stop_ref = budget.stop_flag();
        if self.is_cancelled(stop_ref) {
            self.poison();
            let _ = budget.with_call(|_| Err(PortError::Cancelled.into()));
            return Err(PortError::Cancelled);
        }
        if let Err(err) = cancellation.check() {
            self.poison();
            let _ = budget.with_call(|_| Err(err.into()));
            return Err(err);
        }
        #[cfg(any(test, feature = "test-support"))]
        let _runner = host::span(|t| &mut t.runner_ns);
        let mut produced = None;
        let outcome = budget.with_call(|scope| {
            self.admit_instance_call(
                scope,
                stop_ref,
                &site.node.instance_id,
                site.module_limits.max_call_rate,
            )?;
            let (prepared, retained_call_fee) =
                self.prepare_paid_call(scope, stop_ref, site, batch, inputs, cancellation)?;
            let rows =
                self.dispatch_prepared(scope, stop_ref, site, batch, prepared, retained_call_fee)?;
            produced = Some(rows);
            Ok(())
        });
        if let Err(err) = outcome {
            self.poison();
            return Err(err);
        }
        if let Err(err) = cancellation.check() {
            self.poison();
            let _ = budget.with_call(|_| Err(err.into()));
            return Err(err);
        }
        produced.ok_or_else(|| {
            self.poison();
            PortError::Refused
        })
    }
}

/// Complete settled outcome of a rule-plan segment + protected FIFO/due/commit tail
/// executed over one continuing `ControlPageContext`.
#[derive(Debug)]
pub(in crate::world) struct ProtectedRulePlanOutcome<T> {
    pub value: T,
    pub used: LogicalUsage,
    pub reserved_live_peak: u64,
    pub remaining_ordinary: OrdinaryReservation,
}

/// Execute a rule-plan candidate inside simultaneous physical `ControlBudgetFloor`
/// (`RestrictedControlWork` + held `OrdinaryReservation`) and logical `LaterBounds`
/// (`fifo + due + commit_preparation`) protection on one continuing Tick
/// `ControlPageContext`, then hand the unlocked `ControlPageContext` and intact
/// `&mut OrdinaryReservation` directly into `(Fifo, Due, CommitPreparation)`.
pub(in crate::world) fn execute_protected_rule_plan_with_tail<'io, C, T>(
    ctx: &mut ControlPageContext<'io, C>,
    stop: &AtomicBool,
    floor: ControlBudgetFloor,
    logical_limit: LogicalUsage,
    later_bounds: LaterBounds,
    run_rules: impl FnOnce(
        &mut PaidRuleBudgetScope<'_, RestrictedControlBacking<'_, '_, 'io, C>>,
    ) -> Result<T, PaidRuleAdapterError>,
    mut run_later_phase: impl FnMut(
        LaterPhase,
        &mut ControlPageContext<'io, C>,
        &mut OrdinaryReservation,
    ) -> Result<LogicalUsage, PaidRuleAdapterError>,
) -> Result<ProtectedRulePlanOutcome<T>, PaidRuleAdapterError>
where
    C: FnMut() -> bool,
{
    let outcome = ctx.contribute::<_, PaidRuleAdapterError>(|ctx| {
        if stop.load(Ordering::Acquire) {
            return Err(PaidRuleBudgetError::Logical(PortError::Cancelled).into());
        }
        let phases = [
            (LaterPhase::Fifo, later_bounds.fifo),
            (LaterPhase::Due, later_bounds.due),
            (
                LaterPhase::CommitPreparation,
                later_bounds.commit_preparation,
            ),
        ];
        let phase_bytes = size_of::<LaterBounds>() + size_of::<[(LaterPhase, LogicalUsage); 3]>();
        // Prepay both the phase descriptor AND the 3-phase post-rule settlement bookkeeping
        // BEFORE locking `floor`, so 100% of `floor` remains available to the tail phases.
        ctx.charge_work(
            COUNTER_WORK + 6 * COUNTER_WORK,
            (phase_bytes + 3 * COUNTER_BYTES) as u64,
        )?;
        let _phase_scratch = ctx
            .reserve_ordinary(phase_bytes)
            .map_err(PaidRuleAdapterError::from)?;

        let mut ledger = LogicalBudgetArithmetic::new(logical_limit);
        for &(_, upper) in &phases {
            ctx.charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
            ledger
                .reserve(upper)
                .map_err(|err| PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(err)))?;
        }
        let tail_outstanding = ledger.outstanding();

        // Lock physical floor (visits, work_bytes, ordinary_bytes, IO, operations) while
        // logical tail bounds remain reserved on `ledger`.
        let ((value, mut post_rules_ledger), mut held_ordinary) =
            ctx.with_protected_budget(floor, |restricted| {
                if stop.load(Ordering::Acquire) {
                    return Err(PaidRuleBudgetError::Logical(PortError::Cancelled).into());
                }
                let mut backing = RestrictedControlBacking::new(restricted);
                let mut scope = PaidRuleBudgetScope::new_with_ledger(&mut backing, ledger)?;
                let value = run_rules(&mut scope)?;
                if stop.load(Ordering::Acquire) {
                    return Err(PaidRuleBudgetError::Logical(PortError::Cancelled).into());
                }
                let post_rules_ledger = scope.into_ledger();
                if post_rules_ledger.outstanding() != tail_outstanding {
                    return Err(PaidRuleBudgetError::Logical(PortError::Refused).into());
                }
                Ok::<_, PaidRuleAdapterError>((value, post_rules_ledger))
            })?;

        // Now full `ctx` (with guaranteed >= `floor` remaining) and `held_ordinary`
        // are available directly to FIFO, Due, and CommitPreparation without any
        // drop-and-reacquire gap on the shared MemoryBudget pool.
        for &(phase, upper) in &phases {
            ctx.charge_work(0, 0)?;
            if stop.load(Ordering::Acquire) {
                return Err(PaidRuleBudgetError::Logical(PortError::Cancelled).into());
            }
            let actual = run_later_phase(phase, ctx, &mut held_ordinary)?;
            ctx.charge_work(0, 0)?;
            post_rules_ledger
                .settle(upper, actual)
                .map_err(|err| PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(err)))?;
        }
        if stop.load(Ordering::Acquire) {
            return Err(PaidRuleBudgetError::Logical(PortError::Cancelled).into());
        }
        if post_rules_ledger.outstanding() != LogicalUsage::default() {
            return Err(PaidRuleBudgetError::Logical(PortError::Refused).into());
        }
        Ok(ProtectedRulePlanOutcome {
            value,
            used: post_rules_ledger.used(),
            reserved_live_peak: post_rules_ledger.reserved_live_peak(),
            remaining_ordinary: held_ordinary,
        })
    })?;

    // Guard the final `ctx.contribute` poll setting `stop` while returning `false`.
    if stop.load(Ordering::Acquire) {
        drop(outcome);
        return ctx.contribute(|_| Err(PaidRuleBudgetError::Logical(PortError::Cancelled).into()));
    }
    Ok(outcome)
}

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
#[path = "paid_rule_runtime_adapter_tests.rs"]
mod tests;
