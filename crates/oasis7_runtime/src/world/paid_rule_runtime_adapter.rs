//! Capability-gated Runtime rule-plan budget & execution adapter (#9169).
//!
//! Bridges one continuing Tick `ControlPageContext` across:
//! 1. Simultaneous physical `ControlBudgetFloor` (`RestrictedControlWork` + held
//!    `OrdinaryReservation`) and logical `LaterBounds` (`fifo + due + commit_preparation`)
//!    reservations before any WASM rule-plan node executes.
//! 2. Capability-gated `PaidSerialRuleRunner` implementing `SerialNodeRunner` over
//!    `TerminalBudget` + `ReservedValue<FrozenRows>`, preparing each request on the
//!    continuing control backing, enforcing cumulative per-instance `max_call_rate`
//!    across groups/batches, and capturing ordered `VerifiedUsageFrameV1` + `LogicalUsage`
//!    call receipts and typed failure audits.
//! 3. Post-rule tail execution on the same continuing `ControlPageContext` with intact
//!    handoff of `OrdinaryReservation` (no drop-and-reacquire gap on shared pools).

use super::{
    COUNTER_BYTES, COUNTER_WORK, LaterBounds, LaterPhase, PaidControlBacking, PaidRuleBudgetError,
    PaidRuleBudgetScope, RestrictedControlBacking, terminal::TerminalBudget,
};
use crate::world::capability_authorization_command_stage::RawCommandWorker;
use oasis7_proto::memory_budget::{MemoryReservation, OrdinaryReservation, ReservedValue};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1,
};
use oasis7_wasm_executor::{
    bounded_worker::{MeteredWorkerFailureV1, WorkerExecutableV1},
    worker_usage_frame::VerifiedUsageFrameV1,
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

struct InstanceRateEntry {
    instance_id: String,
    calls: u32,
    _fee: MemoryReservation,
}

struct PrepareStreamBacking<'a, 'b, B> {
    scope: RefCell<&'a mut PaidRuleBudgetScope<'b, B>>,
    stop: &'a AtomicBool,
    first: RefCell<Option<PaidRuleBudgetError>>,
}

impl<B: PaidControlBacking> PrepareStreamBacking<'_, '_, B> {
    fn record<T>(&self, res: Result<T, PaidRuleBudgetError>) -> Option<T> {
        match res {
            Ok(val) => Some(val),
            Err(err) => {
                self.first.borrow_mut().get_or_insert(err);
                None
            }
        }
    }
}

impl<B: PaidControlBacking> CanonicalCborAllocator for PrepareStreamBacking<'_, '_, B> {
    type Charge = MemoryReservation;

    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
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

/// Capability-gated serial rule-plan runner over an authenticated kernel-sealed worker.
pub(in crate::world) struct PaidSerialRuleRunner<'a> {
    worker: &'a RawCommandWorker<'a>,
    cbor_work: CanonicalCborWorkV1,
    instance_rates: Vec<InstanceRateEntry>,
    receipts: Vec<ReservedValue<RecordedRuleCallReceipt>>,
    last_error: Option<PaidRuleAdapterError>,
}

impl<'a> PaidSerialRuleRunner<'a> {
    /// Mint a rule-plan runner solely from an authenticated `RawCommandWorker`
    /// backed by `SealedFd` or `NativeBoundSealedFd`. `FixturePath` is refused.
    pub(in crate::world) fn new(
        worker: &'a RawCommandWorker<'a>,
        cbor_work: CanonicalCborWorkV1,
    ) -> Result<Self, PaidRuleAdapterError> {
        match &worker.executable {
            WorkerExecutableV1::SealedFd(_) | WorkerExecutableV1::NativeBoundSealedFd { .. } => {
                Ok(Self {
                    worker,
                    cbor_work,
                    instance_rates: Vec::new(),
                    receipts: Vec::new(),
                    last_error: None,
                })
            }
            WorkerExecutableV1::FixturePath(_) => Err(PaidRuleAdapterError::new(
                PaidRuleFailureKind::SandboxUnavailable,
                PaidRuleBudgetError::Logical(PortError::Refused),
                None,
                None,
            )),
        }
    }

    pub(in crate::world) fn receipts(&self) -> &[ReservedValue<RecordedRuleCallReceipt>] {
        &self.receipts
    }

    pub(in crate::world) fn into_receipts(self) -> Vec<ReservedValue<RecordedRuleCallReceipt>> {
        self.receipts
    }

    pub(in crate::world) fn take_last_error(&mut self) -> Option<PaidRuleAdapterError> {
        self.last_error.take()
    }

    fn admit_instance_call<B: PaidControlBacking>(
        &mut self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        instance_id: &str,
        max_call_rate: u32,
    ) -> Result<(), PaidRuleBudgetError> {
        scope.charge_replay_work(
            stop,
            (self.instance_rates.len() as u64).saturating_add(1),
            instance_id.len() as u64,
        )?;
        if max_call_rate == 0 {
            self.last_error = Some(PaidRuleAdapterError::new(
                PaidRuleFailureKind::CallRateExceeded,
                PaidRuleBudgetError::Logical(PortError::Limit),
                None,
                None,
            ));
            return Err(PortError::Limit.into());
        }
        if let Some(entry) = self
            .instance_rates
            .iter_mut()
            .find(|entry| entry.instance_id == instance_id)
        {
            if entry.calls >= max_call_rate {
                self.last_error = Some(PaidRuleAdapterError::new(
                    PaidRuleFailureKind::CallRateExceeded,
                    PaidRuleBudgetError::Logical(PortError::Limit),
                    None,
                    None,
                ));
                return Err(PortError::Limit.into());
            }
            entry.calls += 1;
            return Ok(());
        }
        let fee_bytes = size_of::<InstanceRateEntry>().saturating_add(instance_id.len());
        let fee = scope.reserve_host_ordinary(stop, fee_bytes)?;
        self.instance_rates
            .try_reserve(1)
            .map_err(|_| PortError::Limit)?;
        let mut owned_id = String::new();
        owned_id
            .try_reserve_exact(instance_id.len())
            .map_err(|_| PortError::Limit)?;
        owned_id.push_str(instance_id);
        self.instance_rates.push(InstanceRateEntry {
            instance_id: owned_id,
            calls: 1,
            _fee: fee,
        });
        Ok(())
    }

    fn prepare_paid_call<'s, B: PaidControlBacking>(
        &self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        site: &'s SerialCallSite<'s>,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<PreparedSerialCall<'s>, PaidRuleBudgetError> {
        let local_work = CanonicalCborWorkV1 {
            visits_remaining: self.cbor_work.visits_remaining,
            bytes_remaining: self.cbor_work.bytes_remaining,
            max_depth: self.cbor_work.max_depth,
            max_map_keys: self.cbor_work.max_map_keys,
            max_key_bytes: self.cbor_work.max_key_bytes,
        };
        let restricted_work = scope.restrict_cbor_structure(stop, local_work)?;
        let backing = PrepareStreamBacking {
            scope: RefCell::new(scope),
            stop,
            first: RefCell::new(None),
        };
        let prepared = {
            let mut stream = CanonicalCborStreamContextV1::new(&backing, restricted_work, || {
                stop.load(Ordering::Acquire)
            });
            site.prepare(batch, inputs, &mut stream, cancellation)
        };
        if let Some(first) = backing.first.into_inner() {
            return Err(first);
        }
        Ok(prepared?)
    }

    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64"),
        feature = "wasmtime"
    ))]
    fn dispatch_prepared<B: PaidControlBacking>(
        &mut self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        site: &SerialCallSite<'_>,
        batch: BatchRange,
        call: PreparedSerialCall<'_>,
    ) -> Result<RetainedRuleRows, PaidRuleBudgetError> {
        use crate::world::paged_actions::rule_call_budget::{OutputMode, Source};

        let receipt_bytes = size_of::<RecordedRuleCallReceipt>()
            .saturating_add(site.group_id.len())
            .saturating_add(site.node.node_id.len())
            .saturating_add(site.node.instance_id.len());
        let receipt_fee = scope.reserve_host_ordinary(stop, receipt_bytes)?;
        self.receipts.try_reserve(1).map_err(|_| PortError::Limit)?;

        let source = Source::from_authenticated_worker(self.worker).map_err(|err| {
            self.last_error = Some(PaidRuleAdapterError::new(
                PaidRuleFailureKind::SandboxUnavailable,
                PaidRuleBudgetError::Logical(err),
                None,
                None,
            ));
            PaidRuleBudgetError::Logical(err)
        })?;
        let (attempt, retained) = source.execute(scope, call, OutputMode::RetainColumns);
        match attempt.settlement {
            Ok(logical) => {
                let delivery = attempt.delivery_audit.ok_or(PortError::InvalidData)?;
                let rows = retained.ok_or(PortError::InvalidData)?;
                let receipt = RecordedRuleCallReceipt {
                    group_id: site.group_id.to_owned(),
                    node_id: site.node.node_id.clone(),
                    instance_id: site.node.instance_id.clone(),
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
                let mapped = match &error {
                    PaidRuleBudgetError::Control(_) => {
                        PaidRuleBudgetError::Control(ControlPageError::Invalid("rule call failed"))
                    }
                    PaidRuleBudgetError::Logical(port) => PaidRuleBudgetError::Logical(*port),
                };
                self.last_error = Some(PaidRuleAdapterError::new(
                    kind,
                    error,
                    attempt.delivery_audit,
                    attempt.failure_audit,
                ));
                Err(mapped)
            }
        }
    }

    #[cfg(not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64"),
        feature = "wasmtime"
    )))]
    fn dispatch_prepared<B: PaidControlBacking>(
        &mut self,
        _scope: &mut PaidRuleBudgetScope<'_, B>,
        _stop: &AtomicBool,
        _site: &SerialCallSite<'_>,
        _batch: BatchRange,
        _call: PreparedSerialCall<'_>,
    ) -> Result<RetainedRuleRows, PaidRuleBudgetError> {
        self.last_error = Some(PaidRuleAdapterError::new(
            PaidRuleFailureKind::SandboxUnavailable,
            PaidRuleBudgetError::Logical(PortError::Refused),
            None,
            None,
        ));
        Err(PortError::Refused.into())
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
        cancellation.check()?;
        let stop = budget.stop_flag() as *const AtomicBool;
        let mut produced = None;
        // SAFETY: `stop` borrows `TerminalBudget.stop` with lifetime `'s`, which outlives `with_call`.
        let stop_ref = unsafe { &*stop };
        let outcome = budget.with_call(|scope| {
            self.admit_instance_call(
                scope,
                stop_ref,
                &site.node.instance_id,
                site.module_limits.max_call_rate,
            )?;
            let prepared =
                self.prepare_paid_call(scope, stop_ref, site, batch, inputs, cancellation)?;
            let rows = self.dispatch_prepared(scope, stop_ref, site, batch, prepared)?;
            produced = Some(rows);
            Ok(())
        });
        if let Err(err) = outcome {
            self.instance_rates.clear();
            self.receipts.clear();
            return Err(err);
        }
        if let Err(err) = cancellation.check() {
            self.instance_rates.clear();
            self.receipts.clear();
            return Err(err);
        }
        produced.ok_or(PortError::Refused)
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
    ctx.contribute(|ctx| {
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
        ctx.charge_work(COUNTER_WORK, phase_bytes as u64)?;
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

        // Lock physical floor (visits, work_bytes, ordinary_bytes, IO, operations) while
        // logical tail bounds remain reserved on `ledger`.
        let ((value, mut post_rules_ledger), mut held_ordinary) =
            ctx.with_protected_budget(floor, |restricted| {
                if stop.load(Ordering::Acquire) {
                    return Err(PaidRuleBudgetError::Logical(PortError::Cancelled).into());
                }
                let mut backing = RestrictedControlBacking(restricted);
                let mut scope = PaidRuleBudgetScope::new_with_ledger(&mut backing, ledger)?;
                let value = run_rules(&mut scope)?;
                if stop.load(Ordering::Acquire) {
                    return Err(PaidRuleBudgetError::Logical(PortError::Cancelled).into());
                }
                Ok::<_, PaidRuleAdapterError>((value, scope.into_ledger()))
            })?;

        // Now full `ctx` (with guaranteed >= `floor` remaining) and `held_ordinary`
        // are available directly to FIFO, Due, and CommitPreparation without any
        // drop-and-reacquire gap on the shared MemoryBudget pool.
        for &(phase, upper) in &phases {
            ctx.charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
            if stop.load(Ordering::Acquire) {
                return Err(PaidRuleBudgetError::Logical(PortError::Cancelled).into());
            }
            let actual = run_later_phase(phase, ctx, &mut held_ordinary)?;
            ctx.charge_work(COUNTER_WORK, 0)?;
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
    })
}

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
#[path = "paid_rule_runtime_adapter_tests.rs"]
mod tests;
