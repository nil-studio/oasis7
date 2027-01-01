//! Private ordered decisions over the indexed control, after any protected
//! rule-plan segment. The caller owns the admitted artifact and authorization.
//! No plan execution, protected tail grant, replay or publication rights.
use super::runtime_adapter::PrepareStreamBacking;
use super::*;
use crate::domains::SystemDecision;
use crate::world::capability_authorization_command_stage::{
    CommandEffectBackend, IndexedCommandControl, PaidRawModuleFailure, PaidRawModuleOutcome,
    RawCommandWorker, audited_ordinary_worker,
};
use crate::world::effect_event_stage::StageError;
use crate::world::paged_actions::commands::authorization::tick::decision_source::Source;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_wasm_abi::{
    CanonicalCborStreamContextV1, ModuleCallRequest, measure_module_call_request_v1,
    module_raw_output::validate_module_output_limits_v1,
};
use oasis7_wasm_executor::bounded_worker::WorkerExecutableV1;
use std::cell::RefCell;

#[path = "paid_decision_release.rs"]
pub(in crate::world) mod release;

#[path = "paid_decision_history.rs"]
pub(in crate::world) mod history;

#[path = "paid_decision_input.rs"]
mod input;

#[derive(Debug)]
pub(in crate::world) enum Failure {
    Budget(PaidRuleBudgetError),
    Stage(StageError),
    Vm(PaidRawModuleFailure),
    Invalid,
}

impl From<PaidRuleBudgetError> for Failure {
    fn from(error: PaidRuleBudgetError) -> Self {
        Self::Budget(error)
    }
}

impl From<ControlPageError> for Failure {
    fn from(error: ControlPageError) -> Self {
        Self::Budget(error.into())
    }
}

impl From<StageError> for Failure {
    fn from(error: StageError) -> Self {
        Self::Stage(error)
    }
}

fn check(stop: &AtomicBool) -> Result<(), Failure> {
    if stop.load(Ordering::Acquire) {
        return Err(Failure::Budget(PortError::Cancelled.into()));
    }
    Ok(())
}

fn upper<B: PaidControlBacking>(
    scope: &mut PaidRuleBudgetScope<'_, B>,
    request: &ModuleCallRequest,
    stop: &AtomicBool,
    work: CanonicalCborWorkV1,
) -> Result<LogicalUsage, Failure> {
    let restricted = scope.restrict_cbor_structure(stop, work)?;
    let backing = PrepareStreamBacking {
        scope: RefCell::new(scope),
        stop,
        worker_stop: stop,
        first: RefCell::new(None),
        #[cfg(any(test, feature = "test-support"))]
        adapter: None,
        #[cfg(any(test, feature = "test-support"))]
        capture: None,
    };
    let mut stream =
        CanonicalCborStreamContextV1::new(&backing, restricted, || backing.is_stopped());
    let measured = measure_module_call_request_v1(request, &mut stream);
    if let Some(first) = backing.first.borrow_mut().take() {
        return Err(first.into());
    }
    check(stop)?;
    Ok(LogicalUsage {
        calls: 1,
        input_bytes: request.input.len() as u64,
        request_bytes: measured.map_err(|_| Failure::Invalid)?.encoded_bytes,
        fuel: request.limits.max_gas,
        output_bytes: request.limits.max_output_bytes,
        ..Default::default()
    })
}

/// Comparison input supplied by the owner, never derived from a row.
/// Matching these fields is not proof of activation or release authority.
#[derive(Clone, Copy)]
pub(in crate::world) struct Admission<'a> {
    pub module: &'static str,
    pub version: &'static str,
    pub origin: &'static str,
    pub digest: [u8; 32],
    pub max_bytes: usize,
    pub limits: &'a oasis7_wasm_abi::ModuleLimits,
}

impl Admission<'_> {
    fn matches<D: SystemDecision>(&self) -> bool {
        self.module == D::MODULE && self.version == D::VERSION && self.origin == D::ORIGIN
    }

    fn verify<D: SystemDecision>(
        &self,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
        template: &ModuleCallRequest,
    ) -> Result<(), Failure> {
        use crate::world::rule_plan_candidate::{check_artifact_bytes, matches_hex};
        use crate::world::rule_plan_compile_candidate::PlanCandidateError;

        let width = 4 * 256 + 64 + size_of::<oasis7_wasm_abi::ModuleLimits>();
        ctx.charge_work(12, 2 * width as u64)?;
        if self.module.len() > 256
            || self.origin.len() > 256
            || self.version.len() > 256
            || !self.matches::<D>()
            || template.module_id != self.module
            || template.entrypoint != "call"
            || template.trace_id.is_empty()
            || !template.input.is_empty()
            || &template.limits != self.limits
            || self.limits.max_gas == 0
            || !matches_hex(&template.wasm_hash, &self.digest)
        {
            return Err(Failure::Invalid);
        }
        match check_artifact_bytes(&self.digest, &template.wasm_bytes, self.max_bytes, ctx) {
            Ok(()) => Ok(()),
            Err(PlanCandidateError::Control(error)) => Err(error.into()),
            Err(_) => Err(Failure::Invalid),
        }
    }
}

/// The ledger is private until the entire scan and its last cancellation
/// point succeed. Never install an individual row or refund physical work.
pub(in crate::world) struct Batch<'a, 'io, 'tx, 'ctx, R: MerkleNodeReader, W, C> {
    control: &'a IndexedCommandControl<'io, 'tx, 'ctx, R, W, C>,
    stop: &'a AtomicBool,
    admission: Admission<'a>,
    template: &'a ModuleCallRequest,
    ledger: Option<LogicalBudgetArithmetic>,
    _fee: MemoryReservation,
}

impl<'a, 'io, 'tx, 'ctx, R, W, C> Batch<'a, 'io, 'tx, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in crate::world) fn new<D: SystemDecision>(
        source: Source<'a, 'io, 'tx, 'ctx, R, W, C>,
        stop: &'a AtomicBool,
        ledger: LogicalBudgetArithmetic,
        admission: Admission<'a>,
        release: release::Release<'_>,
        template: &'a ModuleCallRequest,
    ) -> Result<Self, Failure> {
        check(stop)?;
        let control = source.control();
        let (base, view) = source.modules();
        if control.has_failure() || !view.has_overlay() {
            return Err(Failure::Invalid);
        }
        control
            .charge_work_at_depth(COUNTER_WORK, size_of::<Self>() as u64, 1)
            .map_err(StageError::from)?;
        let fee = control
            .reserve_owned(size_of::<Self>())
            .map_err(StageError::from)?;
        check(stop)?;
        control.with_io(|_, _, _, ctx| {
            admission.verify::<D>(ctx, template)?;
            check(stop)?;
            release
                .verify(ctx, admission, template, base, view)
                .map_err(release::failure)
        })?;
        check(stop)?;
        Ok(Self {
            admission,
            template,
            control,
            stop,
            ledger: Some(ledger),
            _fee: fee,
        })
    }

    /// One row owns both the encoded action and the typed consumer.
    /// Its return value and all effects remain private until finish.
    pub(in crate::world) fn call<D: SystemDecision>(
        &mut self,
        fuel: u64,
        decision: D,
        worker: RawCommandWorker<'_>,
        work: CanonicalCborWorkV1,
    ) -> Result<(D::Output, LogicalUsage), Failure> {
        let ledger = self.ledger.take().ok_or(Failure::Invalid)?;
        check(self.stop)?;
        if self.control.has_failure()
            || !std::ptr::eq(self.stop, worker.cancelled)
            || !matches!(&worker.executable, WorkerExecutableV1::SealedFd(_))
        {
            return Err(Failure::Invalid);
        }
        let paid = self.control.with_io(|_, _, _, ctx| {
            ctx.charge_work(3, 2 * 3 * 256)?;
            if !self.admission.matches::<D>() {
                return Err(Failure::Invalid);
            }
            input::prepare(ctx, self.template, fuel, &decision, self.stop)
        })?;
        let request = &*paid;
        // Carry outstanding logical reservations through every row. Borrow
        // the continuing page once for CBOR sizing, not once per byte.
        // The loan must end before the worker or consumer can re-enter.
        let (reserved, bound, metadata) = self.control.with_io(|_, _, _, ctx| {
            let mut scope = PaidRuleBudgetScope::new_with_ledger(ctx, ledger)?;
            let bound = upper(&mut scope, request, self.stop, work)?;
            if !scope.try_reserve_parallel_logical(self.stop, bound, false)? {
                return Err(Failure::Budget(PortError::Limit.into()));
            }
            // Retain the paid metadata while releasing the control loan.
            Ok((scope.ledger, bound, scope._metadata))
        })?;
        check(self.stop)?;
        let (outcome, receipt) = audited_ordinary_worker(self.control, request, worker)?;
        let output = match outcome {
            PaidRawModuleOutcome::Output(output) => output,
            PaidRawModuleOutcome::Vm(failure) => return Err(Failure::Vm(failure)),
        };
        check(self.stop)?;
        let usage = receipt.ok_or(Failure::Invalid)?.usage;
        if usage.fuel_limit != bound.fuel
            || usage.fuel_used >= bound.fuel
            || usage.output_bytes != output.output().output_bytes
            || validate_module_output_limits_v1(request, output.output()).is_err()
        {
            return Err(Failure::Invalid);
        }
        let value = decision.accept(output.output()).ok_or(Failure::Invalid)?;
        drop(output);
        drop(paid);
        check(self.stop)?;
        if self.control.has_failure() {
            return Err(Failure::Invalid);
        }
        let actual = LogicalUsage {
            fuel: usage.fuel_used,
            output_bytes: usage.output_bytes,
            ..bound
        };
        let next = self.control.with_io(|_, _, _, ctx| {
            let mut scope = PaidRuleBudgetScope {
                ctx,
                ledger: reserved,
                _metadata: metadata,
            };
            scope.settle_parallel_logical(self.stop, bound, actual)?;
            Ok::<_, PaidRuleBudgetError>(scope.into_ledger())
        })?;
        self.ledger = Some(next);
        Ok((value, actual))
    }

    pub(in crate::world) fn finish(self) -> Result<LogicalBudgetArithmetic, Failure> {
        let ledger = self.ledger.ok_or(Failure::Invalid)?;
        if self.control.has_failure() {
            return Err(Failure::Invalid);
        }
        self.control
            .charge_work_at_depth(COUNTER_WORK, 0, 1)
            .map_err(StageError::from)?;
        check(self.stop)?;
        Ok(ledger)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::paged_actions::tests::{quota, work};
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::{ModuleLimits, encode_canonical_cbor};

    #[test]
    fn exact_request_and_each_cumulative_limit_before_dispatch() {
        let request = ModuleCallRequest {
            module_id: "fixture".into(),
            wasm_hash: "7".repeat(64),
            trace_id: "9".repeat(64),
            entrypoint: "call".into(),
            input: vec![24, 23, 0],
            limits: ModuleLimits {
                max_gas: 90,
                max_output_bytes: 64,
                ..Default::default()
            },
            wasm_bytes: vec![0, 23, 24, 255].into(),
        };
        let expected = LogicalUsage {
            calls: 1,
            input_bytes: 3,
            request_bytes: encode_canonical_cbor(&request).unwrap().len() as u64,
            fuel: 90,
            output_bytes: 64,
            ..Default::default()
        };
        let stop = AtomicBool::new(false);
        for short in 0..=5 {
            let mut limit = LogicalUsage {
                calls: 2,
                input_bytes: 6,
                request_bytes: 2 * expected.request_bytes,
                fuel: 98,
                output_bytes: 69,
                ..Default::default()
            };
            match short {
                1 => limit.calls -= 1,
                2 => limit.input_bytes -= 1,
                3 => limit.request_bytes -= 1,
                4 => limit.fuel -= 1,
                5 => limit.output_bytes -= 1,
                _ => {}
            }
            let memory = MemoryBudget::new(1 << 20, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
            let baseline = memory.used();
            let mut scope = PaidRuleBudgetScope::new(&mut ctx, limit).unwrap();
            let local = CanonicalCborWorkV1 {
                visits_remaining: 100_000,
                bytes_remaining: 1 << 20,
                max_depth: 32,
                max_map_keys: 64,
                max_key_bytes: 256,
            };
            let bound = upper(&mut scope, &request, &stop, local).unwrap();
            assert_eq!(bound, expected);
            let actual = LogicalUsage {
                fuel: 8,
                output_bytes: 5,
                ..bound
            };
            let first = scope.try_reserve_parallel_logical(&stop, bound, false);
            assert!(first.unwrap());
            scope.settle_parallel_logical(&stop, bound, actual).unwrap();
            let next = scope.try_reserve_parallel_logical(&stop, bound, false);
            if short == 0 {
                assert!(next.unwrap());
                scope.settle_parallel_logical(&stop, bound, bound).unwrap();
                assert_eq!(scope.used(), limit);
            } else {
                assert!(matches!(
                    next,
                    Err(PaidRuleBudgetError::Logical(PortError::Limit))
                ));
                assert_eq!(scope.used(), actual);
            }
            drop(scope);
            assert_eq!(ctx.is_poisoned(), short != 0);
            assert_eq!(memory.used(), baseline);
        }
    }
}
