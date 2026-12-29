//! Capability-gated Runtime bounded parallel rule-plan runner (#9174).
//! Bridges [`ParallelNodeRunner`] over [`PaidRuleBudgetScope`] and kernel-sealed
//! [`SpawnedMeteredWorkerV1`] workers with deterministic topological settlement.

use super::{
    PaidControlBacking, PaidRuleBudgetError, PaidRuleBudgetScope,
    runtime_adapter::{
        CapturedFailureAudit, InstanceRateEntry, PaidRuleAdapterError, PaidRuleFailureKind,
        RecordedRuleCallReceipt, RetainedRuleRows, prepare_paid_rule_call, try_alloc_string,
    },
    terminal::TerminalBudget,
};
#[cfg(any(test, feature = "test-support"))]
use crate::world::paged_actions::commands::authorization::tick::rule_plan_bench::host;
use crate::world::{
    capability_authorization_command_stage::RawCommandWorker,
    paged_actions::rule_call_budget::{Admission, RawOutput, Sink, Source},
};
use oasis7_proto::memory_budget::{MemoryReservation, ReservedValue};
use oasis7_wasm_abi::{CanonicalCborWorkV1, ModuleCallErrorCode};
use oasis7_wasm_executor::{
    bounded_worker::{
        BoundedWorkerSandboxV1, MeteredWorkerFailureV1, MeteredWorkerOutcomeV1,
        SpawnedMeteredWorkerStartV1, SpawnedMeteredWorkerV1, WorkerExecutableV1,
        WorkerExecutionErrorV1, WorkerLimitsV1,
    },
    worker_usage_frame::VerifiedUsageFrameV1,
};
use oasis7_wasm_orchestrator::{
    BatchRange, CancellationPort, FrozenRows, LogicalUsage, OwnedPreparedSerialCall, ParallelAdmit,
    ParallelNodeRunner, PortError, SerialCallSite,
};
use std::{
    cell::RefCell,
    mem::size_of,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

fn upper_for_owned(call: &OwnedPreparedSerialCall) -> LogicalUsage {
    let req = call.request();
    LogicalUsage {
        calls: 1,
        fuel: req.limits.max_gas,
        input_bytes: req.input.len() as u64,
        request_bytes: call.request_bytes(),
        output_bytes: req.limits.max_output_bytes,
        ..LogicalUsage::default()
    }
}

fn reserve_vec_push<B: PaidControlBacking, T>(
    vec: &mut Vec<T>,
    scope: &mut PaidRuleBudgetScope<'_, B>,
    stop: &AtomicBool,
    elem_bytes: usize,
) -> Result<MemoryReservation, PaidRuleBudgetError> {
    let overlap = vec
        .capacity()
        .checked_mul(size_of::<T>())
        .ok_or(PortError::Limit)?;
    let fee = scope.reserve_host_ordinary(stop, elem_bytes)?;
    let _realloc_overlap = scope.reserve_host_ordinary(stop, overlap)?;
    vec.try_reserve_exact(1).map_err(|_| PortError::Limit)?;
    Ok(fee)
}

struct DecodeCheck<'a, 'b, 'c, B> {
    admission: &'a Admission<'b, B>,
    stop: &'a AtomicBool,
    worker_stop: &'a AtomicBool,
    inner: &'c mut dyn CancellationPort,
}

impl<B: PaidControlBacking> CancellationPort for DecodeCheck<'_, '_, '_, B> {
    fn check(&mut self) -> Result<(), PortError> {
        if self.stop.load(Ordering::Acquire)
            || self.worker_stop.load(Ordering::Acquire)
            || !self.admission.work(1, 0)
        {
            return Err(PortError::Cancelled);
        }
        self.inner.check()
    }
}

/// Move-only handle for an admitted, currently in-flight parallel worker call.
#[derive(Debug)]
pub(in crate::world) struct ParallelRuleTicket {
    ticket_id: u64,
    node_index: usize,
}

struct WorkerCallSlot {
    batch: BatchRange,
    call: OwnedPreparedSerialCall,
    upper: LogicalUsage,
    failure_fee: MemoryReservation,
    retained_call_fee: MemoryReservation,
}

type PolledSlot = (usize, Option<MeteredWorkerOutcomeV1>, Option<RawOutput>);

#[allow(clippy::large_enum_variant)]
enum ParallelCompletionPayload {
    Worker {
        slot: WorkerCallSlot,
        outcome: MeteredWorkerOutcomeV1,
        raw: Option<RawOutput>,
    },
    DeferredAdmitError {
        kind: PaidRuleFailureKind,
        port: PortError,
    },
}

/// Move-only private completion holding an unsettled logical reservation and
/// raw verified worker delivery (or captured failure) until topological
/// settlement reaches `node_index`.
pub(in crate::world) struct ParallelRuleCompletion {
    node_index: usize,
    payload: ParallelCompletionPayload,
}

impl ParallelRuleCompletion {
    fn upper(&self) -> LogicalUsage {
        match &self.payload {
            ParallelCompletionPayload::Worker { slot, .. } => slot.upper,
            ParallelCompletionPayload::DeferredAdmitError { .. } => LogicalUsage::default(),
        }
    }
}

enum InFlightWorkerState {
    Running(SpawnedMeteredWorkerV1<MemoryReservation>),
    ImmediateFailure(MeteredWorkerFailureV1),
}

#[allow(clippy::large_enum_variant)]
enum InFlightKind {
    Worker {
        slot: WorkerCallSlot,
        host_bytes: usize,
        state: InFlightWorkerState,
    },
    DeferredAdmitError {
        kind: PaidRuleFailureKind,
        port: PortError,
    },
}

struct InFlightEntry {
    ticket_id: u64,
    node_index: usize,
    kind: InFlightKind,
}

impl InFlightEntry {
    fn abort(&mut self) {
        if let InFlightKind::Worker {
            state: InFlightWorkerState::Running(child),
            ..
        } = &mut self.kind
        {
            child.abort_v1();
        }
    }

    fn host_bytes(&self) -> usize {
        match &self.kind {
            InFlightKind::Worker { host_bytes, .. } => *host_bytes,
            InFlightKind::DeferredAdmitError { .. } => 0,
        }
    }

    fn upper(&self) -> LogicalUsage {
        match &self.kind {
            InFlightKind::Worker { slot, .. } => slot.upper,
            InFlightKind::DeferredAdmitError { .. } => LogicalUsage::default(),
        }
    }
}

struct DeferredPreparedCall {
    node_index: usize,
    batch: BatchRange,
    call: OwnedPreparedSerialCall,
    upper: LogicalUsage,
    retained_call_fee: MemoryReservation,
}

/// Capability-gated bounded parallel rule-plan runner over authenticated
/// kernel-sealed [`SpawnedMeteredWorkerV1`] child processes.
pub(in crate::world) struct PaidParallelRuleRunner<'a> {
    worker: &'a RawCommandWorker<'a>,
    cbor_work: CanonicalCborWorkV1,
    max_concurrent_host_bytes: Option<usize>,
    in_flight_host_bytes: usize,
    next_ticket_id: u64,
    in_flight: Vec<InFlightEntry>,
    in_flight_backing_fee: Option<MemoryReservation>,
    deferred_prepared: Option<DeferredPreparedCall>,
    instance_rates: Vec<InstanceRateEntry>,
    receipts: Vec<ReservedValue<RecordedRuleCallReceipt>>,
    last_audit: Option<CapturedFailureAudit>,
    peak_in_flight: usize,
    wait_for_earlier_count: usize,
    #[cfg(test)]
    spawned_trace: tests::SpawnedWorkerTrace,
    poisoned: bool,
}

impl Drop for PaidParallelRuleRunner<'_> {
    fn drop(&mut self) {
        for mut entry in std::mem::take(&mut self.in_flight) {
            entry.abort();
        }
        self.in_flight_backing_fee = None;
    }
}

impl<'a> PaidParallelRuleRunner<'a> {
    /// Mint a bounded parallel rule-plan runner solely from an authenticated
    /// `RawCommandWorker` backed by `SealedFd` or `NativeBoundSealedFd`.
    pub(in crate::world) fn new(
        worker: &'a RawCommandWorker<'a>,
        cbor_work: CanonicalCborWorkV1,
    ) -> Result<Self, PaidRuleAdapterError> {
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
            max_concurrent_host_bytes: None,
            in_flight_host_bytes: 0,
            next_ticket_id: 1,
            in_flight: Vec::new(),
            in_flight_backing_fee: None,
            deferred_prepared: None,
            instance_rates: Vec::new(),
            receipts: Vec::new(),
            last_audit: None,
            peak_in_flight: 0,
            wait_for_earlier_count: 0,
            #[cfg(test)]
            spawned_trace: Default::default(),
            poisoned: false,
        })
    }

    pub(in crate::world) fn with_max_concurrent_host_bytes(mut self, limit_bytes: usize) -> Self {
        self.max_concurrent_host_bytes = Some(limit_bytes);
        self
    }

    pub(in crate::world) fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    pub(in crate::world) fn peak_in_flight(&self) -> usize {
        self.peak_in_flight
    }

    pub(in crate::world) fn wait_for_earlier_count(&self) -> usize {
        self.wait_for_earlier_count
    }

    fn poison_preserve_inflight(&mut self) {
        self.poisoned = true;
        self.deferred_prepared = None;
        let _ = std::mem::take(&mut self.instance_rates);
        let _ = std::mem::take(&mut self.receipts);
    }

    pub(in crate::world) fn poison(&mut self) {
        self.poison_preserve_inflight();
        for mut entry in std::mem::take(&mut self.in_flight) {
            entry.abort();
        }
        self.in_flight_backing_fee = None;
        self.in_flight_host_bytes = 0;
    }

    pub(in crate::world) fn receipts(&self) -> &[ReservedValue<RecordedRuleCallReceipt>] {
        if self.poisoned { &[] } else { &self.receipts }
    }

    pub(in crate::world) fn into_receipts(mut self) -> Vec<ReservedValue<RecordedRuleCallReceipt>> {
        if self.poisoned {
            Vec::new()
        } else {
            std::mem::take(&mut self.receipts)
        }
    }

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

    pub(in crate::world) fn stage_with_scope<B: PaidControlBacking, T>(
        &mut self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        run: impl FnOnce(&mut Self, &mut TerminalBudget<'_, '_, '_, B>) -> Result<T, PortError>,
    ) -> Result<T, PaidRuleAdapterError> {
        let mut out = None;
        let res = scope.with_terminal_budget(stop, |term_budget| {
            out = Some(run(self, term_budget)?);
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

    fn record_first_audit(&mut self, audit: CapturedFailureAudit) {
        if self.last_audit.is_none() {
            self.last_audit = Some(audit);
        }
    }

    fn record_rate_exceeded(&mut self) -> PaidRuleBudgetError {
        self.record_first_audit(CapturedFailureAudit {
            kind: PaidRuleFailureKind::CallRateExceeded,
            delivery_audit: None,
            failure_audit: None,
        });
        PortError::Limit.into()
    }

    fn instance_rate_has_room(&self, instance_id: &str, max_call_rate: u32) -> bool {
        max_call_rate > 0
            && !self
                .instance_rates
                .iter()
                .any(|e| e.instance_id == instance_id && e.calls >= max_call_rate)
    }

    fn commit_instance_rate<B: PaidControlBacking>(
        &mut self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        instance_id: &str,
        max_call_rate: u32,
    ) -> Result<(), PaidRuleBudgetError> {
        if let Some(entry) = self
            .instance_rates
            .iter_mut()
            .find(|e| e.instance_id == instance_id)
        {
            if entry.calls >= max_call_rate {
                return Err(self.record_rate_exceeded());
            }
            entry.calls += 1;
            return Ok(());
        }
        let elem_bytes = size_of::<InstanceRateEntry>()
            .checked_add(instance_id.len())
            .ok_or(PortError::Limit)?;
        let fee = reserve_vec_push(&mut self.instance_rates, scope, stop, elem_bytes)?;
        self.instance_rates.push(InstanceRateEntry {
            instance_id: try_alloc_string(instance_id)?,
            calls: 1,
            _fee: fee,
        });
        Ok(())
    }

    fn reserve_in_flight_slot<B: PaidControlBacking>(
        &mut self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
    ) -> Result<(), PaidRuleBudgetError> {
        if self.in_flight.len() < self.in_flight.capacity() {
            return Ok(());
        }
        let elem = size_of::<InFlightEntry>();
        let next_bytes = self
            .in_flight
            .len()
            .checked_add(1)
            .and_then(|c| c.checked_mul(elem))
            .ok_or(PortError::Limit)?;
        let new_fee = scope.reserve_host_ordinary(stop, next_bytes)?;
        self.in_flight
            .try_reserve_exact(1)
            .map_err(|_| PortError::Limit)?;
        let actual_bytes = self
            .in_flight
            .capacity()
            .checked_mul(elem)
            .ok_or(PortError::Limit)?;
        let retained = if actual_bytes > next_bytes {
            match scope.reserve_host_ordinary(stop, actual_bytes) {
                Ok(exact) => {
                    drop(new_fee);
                    exact
                }
                Err(err) => {
                    self.in_flight.shrink_to_fit();
                    return Err(err);
                }
            }
        } else {
            new_fee
        };
        self.in_flight_backing_fee = Some(retained);
        Ok(())
    }

    fn enqueue_deferred_admit_error<B: PaidControlBacking>(
        &mut self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        node_index: usize,
        kind: PaidRuleFailureKind,
        port: PortError,
    ) -> Result<ParallelAdmit<ParallelRuleTicket>, PaidRuleBudgetError> {
        self.reserve_in_flight_slot(scope, stop)?;
        let ticket_id = self.next_ticket_id;
        self.next_ticket_id = self.next_ticket_id.saturating_add(1);
        self.in_flight.push(InFlightEntry {
            ticket_id,
            node_index,
            kind: InFlightKind::DeferredAdmitError { kind, port },
        });
        Ok(ParallelAdmit::Dispatched(ParallelRuleTicket {
            ticket_id,
            node_index,
        }))
    }

    fn executable_copy(&self) -> Result<WorkerExecutableV1<'a>, PortError> {
        match &self.worker.executable {
            WorkerExecutableV1::SealedFd(file) => Ok(WorkerExecutableV1::SealedFd(file)),
            WorkerExecutableV1::NativeBoundSealedFd { file, descriptor } => {
                Ok(WorkerExecutableV1::NativeBoundSealedFd { file, descriptor })
            }
            WorkerExecutableV1::FixturePath(_) => Err(PortError::Refused),
        }
    }

    fn worker_limits_copy(&self) -> WorkerLimitsV1 {
        WorkerLimitsV1 {
            address_space_bytes: self.worker.limits.address_space_bytes,
            max_request_bytes: self.worker.limits.max_request_bytes,
            max_output_bytes: self.worker.limits.max_output_bytes,
            wall_time_ms: self.worker.limits.wall_time_ms,
        }
    }
}

#[path = "paid_rule_parallel_adapter_lifecycle.rs"]
mod lifecycle;

impl<'id, 's, 'b, B: PaidControlBacking>
    ParallelNodeRunner<TerminalBudget<'id, 's, 'b, B>, RetainedRuleRows>
    for PaidParallelRuleRunner<'_>
{
    type Ticket = ParallelRuleTicket;
    type Completion = ParallelRuleCompletion;

    fn admit(
        &mut self,
        budget: &mut TerminalBudget<'id, 's, 'b, B>,
        node_index: usize,
        site: &SerialCallSite<'_>,
        batch: BatchRange,
        inputs: &[&[u64]],
        has_unsettled_earlier: bool,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<ParallelAdmit<Self::Ticket>, PortError> {
        #[cfg(any(test, feature = "test-support"))]
        let _runner = host::span(|t| &mut t.runner_ns);
        if self.poisoned {
            let _ = budget.with_call(|_| Err(PortError::Refused.into()));
            return Err(PortError::Refused);
        }
        let stop_ref = budget.stop_flag();
        if self.is_cancelled(stop_ref) {
            self.poison_preserve_inflight();
            let _ = budget.with_call(|_| Err(PortError::Cancelled.into()));
            return Err(PortError::Cancelled);
        }
        if let Err(err) = cancellation.check() {
            self.poison_preserve_inflight();
            let _ = budget.with_call(|_| Err(err.into()));
            return Err(err);
        }

        let mut outcome = None;
        let call_res = budget.with_call(|scope| {
            outcome = Some(self.admit_on_scope(
                scope,
                stop_ref,
                node_index,
                site,
                batch,
                inputs,
                has_unsettled_earlier,
                cancellation,
            )?);
            Ok(())
        });

        match call_res {
            Ok(()) => outcome.ok_or_else(|| {
                self.poison_preserve_inflight();
                PortError::Refused
            }),
            Err(port_err) => {
                self.poison_preserve_inflight();
                Err(port_err)
            }
        }
    }

    fn wait_one(
        &mut self,
        budget: &mut TerminalBudget<'id, 's, 'b, B>,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(usize, Self::Completion), PortError> {
        #[cfg(any(test, feature = "test-support"))]
        let _block = host::span(|t| &mut t.block_ns);
        let stop_ref = budget.stop_flag();
        loop {
            let mut ready = None;
            let poll_res = budget.with_call(|scope| {
                ready = self.poll_one_on_scope(scope, stop_ref, cancellation)?;
                Ok(())
            });
            match poll_res {
                Ok(()) => {
                    if let Some(done) = ready {
                        return Ok(done);
                    }
                    #[cfg(test)]
                    self.cancel_after_pending_poll_if_armed(stop_ref);
                    #[cfg(any(test, feature = "test-support"))]
                    let _backoff = host::span(|t| &mut t.backoff_ns);
                    std::thread::sleep(Duration::from_micros(250));
                }
                Err(port_err) => {
                    self.poison_preserve_inflight();
                    return Err(port_err);
                }
            }
        }
    }

    fn settle(
        &mut self,
        budget: &mut TerminalBudget<'id, 's, 'b, B>,
        node_index: usize,
        site: &SerialCallSite<'_>,
        completion: Self::Completion,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<RetainedRuleRows, PortError> {
        let stop_ref = budget.stop_flag();
        #[cfg(any(test, feature = "test-support"))]
        let _merge = host::span(|t| &mut t.merge_ns);
        let mut completion_opt = Some(completion);
        let mut out_rows = None;

        let call_res = budget.with_settle(|scope| {
            let comp = completion_opt.take().ok_or(PortError::Refused)?;
            out_rows = Some(self.settle_on_scope(
                scope,
                stop_ref,
                node_index,
                site,
                comp,
                cancellation,
            )?);
            Ok(())
        });

        if let Some(unconsumed) = completion_opt.take() {
            let upper = unconsumed.upper();
            drop(unconsumed);
            release_unconsumed_upper(budget, upper);
            self.poison_preserve_inflight();
        }
        match call_res {
            Ok(()) => out_rows.ok_or_else(|| {
                self.poison_preserve_inflight();
                budget.latch_budget_error(PortError::Refused.into())
            }),
            Err(port_err) => {
                self.poison_preserve_inflight();
                Err(port_err)
            }
        }
    }

    fn abort_in_flight(
        &mut self,
        budget: &mut TerminalBudget<'id, 's, 'b, B>,
        node_index: usize,
        ticket: Self::Ticket,
    ) {
        if let Some(pos) = self
            .in_flight
            .iter()
            .position(|e| e.ticket_id == ticket.ticket_id && e.node_index == node_index)
        {
            let mut entry = self.in_flight.remove(pos);
            self.in_flight_host_bytes =
                self.in_flight_host_bytes.saturating_sub(entry.host_bytes());
            entry.abort();
            let upper = entry.upper();
            drop(entry);
            release_unconsumed_upper(budget, upper);
        }
        self.poison_preserve_inflight();
    }

    fn discard_completed(
        &mut self,
        budget: &mut TerminalBudget<'id, 's, 'b, B>,
        _node_index: usize,
        completion: Self::Completion,
    ) {
        let upper = completion.upper();
        drop(completion);
        release_unconsumed_upper(budget, upper);
        self.poison_preserve_inflight();
    }
}

fn release_unconsumed_upper<B: PaidControlBacking>(
    budget: &mut TerminalBudget<'_, '_, '_, B>,
    upper: LogicalUsage,
) {
    if upper != LogicalUsage::default() {
        budget.with_cleanup(|scope| scope.release_parallel_logical(upper));
    }
}

#[cfg(test)]
#[path = "../../tests/unit/paid_rule_parallel_adapter_tests.rs"]
mod tests;
