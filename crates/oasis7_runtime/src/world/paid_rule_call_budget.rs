//! Five counters for one already prepared call, inside a discardable candidate.
//! No invocation rights, plan selection, schedule charges or publication.
//! Work callbacks and physical allocations use the continuing host context.
#[cfg(any(test, feature = "test-support"))]
use crate::world::paged_actions::commands::authorization::tick::rule_plan_bench::host;
use crate::world::{
    capability_authorization_command_stage::RawCommandWorker,
    paid_rule_budget_scope::{PaidControlBacking, PaidRuleBudgetError, PaidRuleBudgetScope},
};
#[cfg(all(test, feature = "test_tier_full"))]
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_proto::memory_budget::{MemoryReservation, ReservedValue};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamError, ModuleCallErrorCode, ModuleCallFailure,
    module_raw_output::ModuleRawOutputSinkV1,
};
use oasis7_wasm_executor::{
    bounded_worker::{
        BoundedWorkerSandboxV1, MeteredWorkerFailureV1, MeteredWorkerOutcomeV1, WorkerExecutableV1,
        WorkerExecutionErrorV1, WorkerLimitsV1,
    },
    worker_usage_frame::VerifiedUsageFrameV1,
};
use oasis7_wasm_orchestrator::{
    CancellationPort, FrozenRows, LogicalUsage, PortError, PreparedSerialCall,
};
#[cfg(all(test, feature = "test_tier_full"))]
use oasis7_world_state::control_page_cbor::ControlPageContext;
use oasis7_world_state::control_page_cbor::ControlPageError;
use std::{
    cell::RefCell,
    mem::size_of,
    sync::atomic::{AtomicBool, Ordering},
};

// Only an authenticated `RawCommandWorker` holding a kernel-sealed FD (or
// nested tests) can construct `Source`; `FixturePath` is unconditionally refused.
pub(in crate::world) struct Source<'a> {
    executable: WorkerExecutableV1<'a>,
    limits: WorkerLimitsV1,
    cancelled: &'a AtomicBool,
    max_decode_owned: usize,
}

#[derive(Debug)]
#[must_use]
pub(in crate::world) struct Attempt {
    // The only settlement verdict. A later refusal may still retain evidence
    // of a complete delivery to the private raw sink.
    pub(in crate::world) settlement: Result<LogicalUsage, PaidRuleBudgetError>,
    pub(in crate::world) delivery_audit: Option<VerifiedUsageFrameV1>,
    pub(in crate::world) failure_audit: Option<ReservedValue<MeteredWorkerFailureV1>>,
}

// These are comparison inputs only. The host must authenticate the full
// ordered sequence, the call sites and authorization to reexecute separately.
#[derive(Clone, Copy)]
pub(in crate::world) struct ExpectedCall {
    pub(in crate::world) delivery: VerifiedUsageFrameV1,
    pub(in crate::world) logical: LogicalUsage,
}

impl ExpectedCall {
    // These counters are known before dispatch. The prepared request length
    // excludes the native descriptor, which the worker binds in its digest.
    // This neither authenticates the receipt nor establishes replay rights.
    pub(in crate::world) fn is_consistent_with(&self, call: &PreparedSerialCall<'_>) -> bool {
        let bound = upper(call);
        let usage = self.delivery.usage;
        self.logical.calls == 1
            && self.logical.work == 0
            && self.logical.live_bytes == 0
            && self.logical.original_events == 0
            && self.logical.input_bytes == bound.input_bytes
            && self.logical.request_bytes == bound.request_bytes
            && usage.fuel_limit == bound.fuel
            && usage.output_bytes <= bound.output_bytes
            && self.logical.fuel == usage.fuel_used
            && usage.fuel_used < usage.fuel_limit
            && self.logical.output_bytes == usage.output_bytes
    }
}

#[must_use]
pub(in crate::world) struct SegmentAttempt {
    pub(in crate::world) settlement: Result<(), PaidRuleBudgetError>,
    // Diagnostics for the last attempted call, even when final admission
    // fails. No successful prefix can be installed from this information.
    pub(in crate::world) last_index: Option<usize>,
    pub(in crate::world) delivery_audit: Option<VerifiedUsageFrameV1>,
    pub(in crate::world) failure_audit: Option<ReservedValue<MeteredWorkerFailureV1>>,
}

#[derive(Clone, Copy)]
pub(in crate::world) enum ReplayChecks {
    AtDispatch,
    NativeSegment,
}

impl<'a> Source<'a> {
    pub(in crate::world) fn from_authenticated_worker(
        worker: &'a RawCommandWorker<'a>,
    ) -> Result<Self, PortError> {
        let executable = match &worker.executable {
            WorkerExecutableV1::SealedFd(file) => WorkerExecutableV1::SealedFd(file),
            WorkerExecutableV1::NativeBoundSealedFd { file, descriptor } => {
                WorkerExecutableV1::NativeBoundSealedFd { file, descriptor }
            }
            WorkerExecutableV1::FixturePath(_) => return Err(PortError::Refused),
        };
        Ok(Self {
            executable,
            limits: WorkerLimitsV1 {
                address_space_bytes: worker.limits.address_space_bytes,
                max_request_bytes: worker.limits.max_request_bytes,
                max_output_bytes: worker.limits.max_output_bytes,
                wall_time_ms: worker.limits.wall_time_ms,
            },
            cancelled: worker.cancelled,
            max_decode_owned: worker.maximum_owned,
        })
    }

    fn replay_source(&self) -> Result<Source<'_>, PaidRuleBudgetError> {
        let executable = match &self.executable {
            WorkerExecutableV1::SealedFd(file) => WorkerExecutableV1::SealedFd(file),
            WorkerExecutableV1::NativeBoundSealedFd { file, descriptor } => {
                WorkerExecutableV1::NativeBoundSealedFd { file, descriptor }
            }
            WorkerExecutableV1::FixturePath(_) => return Err(PortError::Refused.into()),
        };
        Ok(Source {
            executable,
            limits: WorkerLimitsV1 {
                address_space_bytes: self.limits.address_space_bytes,
                max_request_bytes: self.limits.max_request_bytes,
                max_output_bytes: self.limits.max_output_bytes,
                wall_time_ms: self.limits.wall_time_ms,
            },
            cancelled: self.cancelled,
            max_decode_owned: self.max_decode_owned,
        })
    }

    // Check the same descriptor and wire limit as dispatch without borrowing
    // an allocator or exposing the control page to the executor.
    fn precheck_native<B: PaidControlBacking>(
        &self,
        budget: &mut PaidRuleBudgetScope<'_, B>,
        calls: &[PreparedSerialCall<'_>],
        expected: &[ExpectedCall],
    ) -> Result<(), PaidRuleBudgetError> {
        use oasis7_wasm_executor::bounded_worker::NativeReplayRequestErrorV1 as Error;
        let source = self.replay_source()?;
        let worker = BoundedWorkerSandboxV1 {
            executable: source.executable,
            limits: source.limits,
            allocator: &(),
            cancelled: source.cancelled,
        };
        for (call, record) in calls.iter().zip(expected) {
            let mut first = None;
            let charge = RefCell::new(|visits, bytes| {
                if first.is_some() {
                    return false;
                }
                first = budget
                    .charge_replay_work(self.cancelled, visits, bytes)
                    .err();
                first.is_none()
            });
            let checked = worker.check_native_replay_request_v1(
                call.request(),
                record.delivery.request_sha256,
                &mut || !charge.borrow_mut()(0, 0),
                &mut |visits, bytes| charge.borrow_mut()(visits, bytes),
            );
            // A denied control charge can also set the stop flag. Preserve
            // the original error before interpreting the executor verdict.
            if let Some(error) = first {
                return Err(error);
            }
            match checked {
                Ok(()) => {}
                Err(Error::Cancelled) => return Err(PortError::Cancelled.into()),
                Err(Error::DigestMismatch | Error::Encoding | Error::InvalidDescriptorLength) => {
                    return Err(PortError::InvalidData.into());
                }
                Err(Error::RequestTooLarge | Error::NotNativeBound | Error::WorkRefused) => {
                    return Err(PortError::Refused.into());
                }
            }
        }
        Ok(())
    }

    // Consume a concrete pre-admitted sequence. No lazy user callback can
    // claim a shorter length or choose the next request from a worker result.
    pub(in crate::world) fn check_segment<B: PaidControlBacking>(
        self,
        budget: &mut PaidRuleBudgetScope<'_, B>,
        calls: std::vec::IntoIter<PreparedSerialCall<'_>>,
        expected: &[ExpectedCall],
    ) -> SegmentAttempt {
        self.compare_segment(budget, calls, expected, ReplayChecks::AtDispatch)
    }

    // NativeSegment only adds an early check. Both modes retain the
    // per-dispatch check and compare complete measured results afterwards.
    pub(in crate::world) fn compare_segment<B: PaidControlBacking>(
        self,
        budget: &mut PaidRuleBudgetScope<'_, B>,
        calls: std::vec::IntoIter<PreparedSerialCall<'_>>,
        expected: &[ExpectedCall],
        checks: ReplayChecks,
    ) -> SegmentAttempt {
        let mut last_index = None;
        let mut delivery_audit = None;
        let mut failure_audit = None;
        let settlement = budget.with_private_segment(
            self.cancelled,
            std::mem::size_of_val(expected),
            |provisional| {
                if expected.is_empty() || calls.len() != expected.len() {
                    return Err(PortError::InvalidData.into());
                }
                // Reject contradictory evidence anywhere in a native segment
                // before attempting even the first private worker call.
                if matches!(
                    &self.executable,
                    WorkerExecutableV1::NativeBoundSealedFd { .. }
                ) {
                    // Borrow the remaining calls in execution order. Leave
                    // the iterator intact for the actual replay below.
                    for (call, record) in calls.as_slice().iter().zip(expected) {
                        let bytes = (size_of::<ExpectedCall>() + size_of::<LogicalUsage>()) as u64;
                        provisional.charge_replay_work(self.cancelled, bytes, bytes)?;
                        if !record.is_consistent_with(call) {
                            return Err(PortError::InvalidData.into());
                        }
                    }
                    provisional.check_replay_capacity(
                        self.cancelled,
                        calls
                            .as_slice()
                            .iter()
                            .zip(expected)
                            .map(|(call, record)| (upper(call), record.logical)),
                    )?;
                }
                if matches!(checks, ReplayChecks::NativeSegment) {
                    self.precheck_native(provisional, calls.as_slice(), expected)?;
                }
                for (index, (call, record)) in calls.zip(expected).enumerate() {
                    let worker = self.replay_source()?;
                    last_index = Some(index);
                    // The native digest binds the borrowed descriptor as well as
                    // the call. Keep unbound controls on the original audit path.
                    let attempt = match &worker.executable {
                        WorkerExecutableV1::NativeBoundSealedFd { .. } => worker.run_checked(
                            provisional,
                            call,
                            Some(record.delivery.request_sha256),
                        ),
                        _ => worker.run(provisional, call),
                    };
                    delivery_audit = attempt.delivery_audit;
                    failure_audit = attempt.failure_audit;
                    let actual = attempt.settlement?;
                    if delivery_audit != Some(record.delivery) || actual != record.logical {
                        return Err(PortError::InvalidData.into());
                    }
                }
                Ok(())
            },
        );
        SegmentAttempt {
            settlement,
            last_index,
            delivery_audit,
            failure_audit,
        }
    }
}

fn upper(call: &PreparedSerialCall<'_>) -> LogicalUsage {
    let request = call.request();
    LogicalUsage {
        calls: 1,
        fuel: request.limits.max_gas,
        input_bytes: request.input.len() as u64,
        request_bytes: call.request_bytes(),
        output_bytes: request.limits.max_output_bytes,
        ..LogicalUsage::default()
    }
}

// The worker needs separate callbacks for polling, work and allocation.
// Never keep a context borrow across a call into the worker.
pub(in crate::world) struct Admission<'a, B> {
    pub(in crate::world) ctx: RefCell<&'a mut B>,
    pub(in crate::world) first: RefCell<Option<ControlPageError>>,
}

impl<B: PaidControlBacking> Admission<'_, B> {
    fn record<T>(&self, result: Result<T, ControlPageError>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.first.borrow_mut().get_or_insert(error);
                None
            }
        }
    }

    pub(in crate::world) fn work(&self, visits: u64, bytes: u64) -> bool {
        if self.first.borrow().is_some() {
            return false;
        }
        self.record(self.ctx.borrow_mut().charge_work(visits, bytes))
            .is_some()
    }
}

impl<B: PaidControlBacking> CanonicalCborAllocator for Admission<'_, B> {
    type Charge = MemoryReservation;
    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        let reserved = self.ctx.borrow_mut().reserve_ordinary(bytes);
        self.record(reserved)
            .ok_or(CanonicalCborStreamError::ResourceLimited(
                "rule worker allocation",
            ))
    }
}

// Keep the raw bytes ahead of their reservation in drop order. After strict
// decoding we can hand the same reservation to the columns without a gap.
pub(in crate::world) struct RawOutput {
    pub(in crate::world) bytes: Vec<u8>,
    pub(in crate::world) fee: MemoryReservation,
}

pub(in crate::world) enum OutputMode {
    Audit { expected_request: Option<[u8; 32]> },
    RetainColumns,
}

pub(in crate::world) struct Sink<'a, 'b, B> {
    pub(in crate::world) admission: &'a Admission<'b, B>,
    pub(in crate::world) maximum: usize,
    pub(in crate::world) raw: Option<RawOutput>,
}

impl<B: PaidControlBacking> Sink<'_, '_, B> {
    fn accept(&mut self, bytes: &[u8]) -> Result<(), ControlPageError> {
        if self.raw.is_some() {
            return Err(ControlPageError::Invalid("repeated raw rule result"));
        }
        // The strict decoder bounds row counts and widths by remaining
        // bytes before allocation. Cover raw, both row and column Vecs
        // (24 bytes per header and 8 per value) plus scalar temporaries.
        let owned = bytes
            .len()
            .checked_mul(128)
            .and_then(|n| n.checked_add(4096))
            .filter(|&n| n <= self.maximum)
            .ok_or(ControlPageError::Invalid("rule output ownership limit"))?;
        let mut ctx = self.admission.ctx.borrow_mut();
        ctx.charge_work(owned as u64, owned as u64)?;
        let reservation = ctx.reserve_ordinary(owned)?;
        let mut raw = Vec::new();
        raw.try_reserve_exact(bytes.len())
            .map_err(|_| ControlPageError::Invalid("rule output allocation"))?;
        raw.extend_from_slice(bytes);
        self.raw = Some(RawOutput {
            bytes: raw,
            fee: reservation,
        });
        Ok(())
    }
}

impl<B: PaidControlBacking> ModuleRawOutputSinkV1 for Sink<'_, '_, B> {
    fn consume_output(&mut self, bytes: &[u8]) -> Result<(), ModuleCallFailure> {
        let accepted = self.accept(bytes);
        self.admission
            .record(accepted)
            .ok_or_else(|| ModuleCallFailure {
                module_id: String::new(),
                trace_id: String::new(),
                code: ModuleCallErrorCode::SandboxUnavailable,
                detail: String::new(),
            })
    }
}

struct Check<'a, 'b, B>(&'a Admission<'b, B>, &'a AtomicBool);

impl<B: PaidControlBacking> CancellationPort for Check<'_, '_, B> {
    fn check(&mut self) -> Result<(), PortError> {
        if self.1.load(Ordering::Acquire) || !self.0.work(1, 0) {
            return Err(PortError::Cancelled);
        }
        Ok(())
    }
}

impl Source<'_> {
    pub(in crate::world) fn run<B: PaidControlBacking>(
        self,
        budget: &mut PaidRuleBudgetScope<'_, B>,
        call: PreparedSerialCall<'_>,
    ) -> Attempt {
        self.run_checked(budget, call, None)
    }

    pub(in crate::world) fn run_checked<B: PaidControlBacking>(
        self,
        budget: &mut PaidRuleBudgetScope<'_, B>,
        call: PreparedSerialCall<'_>,
        expected_request: Option<[u8; 32]>,
    ) -> Attempt {
        self.execute(budget, call, OutputMode::Audit { expected_request })
            .0
    }

    // Only initial private candidate execution retains columns;
    // replay continues to compare receipts and retire all decoded columns.
    pub(in crate::world) fn execute<B: PaidControlBacking>(
        self,
        budget: &mut PaidRuleBudgetScope<'_, B>,
        call: PreparedSerialCall<'_>,
        mode: OutputMode,
    ) -> (Attempt, Option<ReservedValue<FrozenRows>>) {
        let mut retained = None;
        let bound = upper(&call);
        let mut delivery_audit = None;
        let mut failure_audit = None;
        let stop = self.cancelled;
        let settlement = budget.with_reserved_until(
            bound,
            |ctx| {
                // The typed worker error owns two capped IDs and up to 4096
                // bytes of detail. Retain that charge until the audit drops.
                let size = 4096 + 512 + size_of::<Attempt>();
                ctx.charge_work(16, size as u64)?;
                let fee = ctx.reserve_ordinary(size)?;
                let admission = Admission {
                    ctx: RefCell::new(ctx),
                    first: RefCell::new(None),
                };
                let mut sink = Sink {
                    admission: &admission,
                    maximum: self.max_decode_owned,
                    raw: None,
                };
                let mut worker = BoundedWorkerSandboxV1 {
                    executable: self.executable,
                    limits: self.limits,
                    allocator: &admission,
                    cancelled: stop,
                };
                let mut cancelled = || !admission.work(0, 0);
                let mut work = |v, b| admission.work(v, b);
                let outcome = match mode {
                    OutputMode::Audit {
                        expected_request: Some(digest),
                    } => worker.call_to_replayed_usage_v1(
                        call.request(),
                        digest,
                        &mut sink,
                        &mut cancelled,
                        &mut work,
                    ),
                    OutputMode::Audit {
                        expected_request: None,
                    }
                    | OutputMode::RetainColumns => worker.call_to_audited_usage_v1(
                        call.request(),
                        &mut sink,
                        &mut cancelled,
                        &mut work,
                    ),
                };
                match outcome {
                    MeteredWorkerOutcomeV1::Failed(failure) => {
                        failure_audit = Some(fee.retain(failure))
                    }
                    MeteredWorkerOutcomeV1::Delivered(frame) => delivery_audit = Some(frame),
                }
                // The worker can wrap the real first control error as an
                // interruption or a host refusal. Keep both classifications.
                if let Some(first) = admission.first.take() {
                    return Err(first.into());
                }
                // A concurrent stop must not mask a VM trap or another host
                // refusal. Only classify an actual host interruption as cancellation.
                if let Some(audit) = &failure_audit
                    && let WorkerExecutionErrorV1::Host(host) = &audit.cause
                    && host.legacy_failure().code == ModuleCallErrorCode::Interrupted
                    && stop.load(Ordering::Acquire)
                {
                    return Err(PortError::Cancelled.into());
                }
                let frame = delivery_audit.ok_or(PortError::Refused)?;
                let raw = sink.raw.ok_or(PortError::InvalidData)?;
                let usage = frame.usage;
                if usage.fuel_limit != bound.fuel
                    || usage.fuel_used >= usage.fuel_limit
                    || usage.output_bytes != raw.bytes.len() as u64
                {
                    return Err(PortError::InvalidData.into());
                }
                #[cfg(any(test, feature = "test-support"))]
                let decode = host::span(|t| &mut t.decode_ns);
                let columns = call.into_columns(&raw.bytes, &mut Check(&admission, stop));
                if let Some(first) = admission.first.take() {
                    return Err(first.into());
                }
                #[cfg(any(test, feature = "test-support"))]
                drop(decode);
                let columns = columns?;
                if matches!(mode, OutputMode::RetainColumns) {
                    // Column capacities are opaque. Keep the full decode bound
                    // until the value drops, without estimating from row counts.
                    drop(raw.bytes);
                    retained = Some(raw.fee.retain(columns));
                }
                Ok(LogicalUsage {
                    fuel: usage.fuel_used,
                    output_bytes: usage.output_bytes,
                    ..bound
                })
            },
            Some(stop),
        );
        // Delivery and decoding can precede a final control or stop refusal.
        if settlement.is_err() {
            retained = None;
        }
        (
            Attempt {
                settlement,
                delivery_audit,
                failure_audit,
            },
            retained,
        )
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "../../tests/unit/paid_rule_call_budget_tests.rs"]
mod tests;
