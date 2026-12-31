//! Opt-in worker execution. Every callback borrows the one command control
//! briefly; no provider call runs while its context RefCell is borrowed.
use super::*;
use crate::world::{paged_actions::PagedActionError, paid_diagnostic};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamError, ModuleCallErrorCode, ModuleCallFailure,
    ModuleCallRequest, ModuleOutput,
    module_raw_output::{ModuleRawOutputSinkV1, validate_module_output_limits_v1},
};
use oasis7_wasm_executor::bounded_worker::{
    BoundedWorkerSandboxV1, WorkerExecutableV1, WorkerExecutionErrorV1, WorkerLimitsV1,
};
use oasis7_world_state::control_page_cbor::PaidModuleOutput;
use std::sync::atomic::AtomicBool;

pub(in crate::world) struct RawCommandWorker<'a> {
    pub executable: WorkerExecutableV1<'a>,
    pub limits: WorkerLimitsV1,
    pub cancelled: &'a AtomicBool,
    pub maximum_owned: usize,
}
pub(in crate::world) enum IndexedCommandSandbox<'a> {
    Legacy(&'a mut dyn ModuleSandbox),
    Raw(RawCommandWorker<'a>),
}
pub(in crate::world) enum CommandSandboxOutput {
    Legacy(ModuleOutput),
    Paid(PaidModuleOutput),
}
impl CommandSandboxOutput {
    pub(in crate::world) fn output(&self) -> &ModuleOutput {
        match self {
            Self::Legacy(output) => output,
            Self::Paid(output) => output.output(),
        }
    }
}

/// An ordinary call retains the real decoder output or VM verdict until its
/// interpreter has accepted the result.
// dark: #8600
#[allow(dead_code)]
pub(in crate::world) enum PaidRawModuleOutcome {
    Output(PaidModuleOutput),
    Vm(PaidRawModuleFailure),
}

pub(in crate::world) struct PaidRawModuleFailure {
    failure: ModuleCallFailure,
    _fee: MemoryReservation,
}

impl PaidRawModuleFailure {
    pub(in crate::world) fn failure(&self) -> &ModuleCallFailure {
        &self.failure
    }

    pub(in crate::world) fn prepare<C: FnMut() -> bool>(
        module_id: &str,
        trace_id: &str,
        code: ModuleCallErrorCode,
        detail: std::fmt::Arguments<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        let identifiers = module_id
            .len()
            .checked_add(trace_id.len())
            .ok_or(PagedActionError::Invalid("module VM diagnostic length"))?;
        let inline = size_of::<Self>()
            .checked_add(identifiers)
            .ok_or(PagedActionError::Invalid("module VM diagnostic length"))?;
        ctx.charge_work(2, identifiers as u64)?;
        let (detail, fee) =
            paid_diagnostic::prepare(detail, inline, maximum, "module VM diagnostic", ctx)?;
        Ok(Self {
            failure: ModuleCallFailure {
                module_id: module_id.into(),
                trace_id: trace_id.into(),
                code,
                detail,
            },
            _fee: fee,
        })
    }
}

enum RawOutcome {
    Output(PaidModuleOutput),
    Vm(PaidRawModuleFailure),
    DecodeRejected {
        code: ModuleCallErrorCode,
        detail: &'static str,
        _fee: MemoryReservation,
    },
}

#[derive(Clone, Copy)]
enum RawConsumer {
    Command,
    Ordinary,
}

pub use oasis7_runtime_paged_domain_steps::paged_errors::PaidCommandWorkerFailure;
struct InvocationAllocator<'b, 'a, 'tx, 'ctx, R: MerkleNodeReader, W, C> {
    control: &'b IndexedCommandControl<'a, 'tx, 'ctx, R, W, C>,
}
impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    CanonicalCborAllocator for InvocationAllocator<'_, '_, '_, '_, R, W, C>
{
    type Charge = MemoryReservation;
    fn reserve(&self, bytes: usize) -> Result<MemoryReservation, CanonicalCborStreamError> {
        self.control
            .reserve_owned(bytes)
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("command worker admission"))
    }
}
struct OutputSink<'b, 'a, 'tx, 'ctx, R: MerkleNodeReader, W, C> {
    control: &'b IndexedCommandControl<'a, 'tx, 'ctx, R, W, C>,
    request: &'b ModuleCallRequest,
    consumer: RawConsumer,
    maximum_owned: usize,
    entered: bool,
    output: Option<PaidModuleOutput>,
    guest: Option<(ModuleCallErrorCode, &'static str)>,
}
fn marker() -> ModuleCallFailure {
    ModuleCallFailure {
        module_id: String::new(),
        trace_id: String::new(),
        code: ModuleCallErrorCode::InvalidOutput,
        detail: String::new(),
    }
}
impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    ModuleRawOutputSinkV1 for OutputSink<'_, '_, '_, '_, R, W, C>
{
    fn consume_output(&mut self, bytes: &[u8]) -> Result<(), ModuleCallFailure> {
        if self.entered {
            let result: Result<(), ControlPageError> = self.control.with_control(|_, _, _, _| {
                Err(ControlPageError::Invalid("repeated command raw output"))
            });
            let _ = self.control.record(result);
            return Err(marker());
        }
        self.entered = true;
        let result = self.control.with_control(|_, _, _, ctx| {
            ctx.try_decode_module_output_wire(bytes, self.maximum_owned)
        });
        let output = self.control.record(result).map_err(|_| marker())?;
        match output {
            None => {
                self.guest = Some((ModuleCallErrorCode::InvalidOutput, "invalid module output"))
            }
            Some(output) => {
                if matches!(self.consumer, RawConsumer::Command)
                    && let Err(reason) =
                        validate_module_output_limits_v1(self.request, output.output())
                {
                    self.guest = Some(reason);
                } else {
                    self.output = Some(output);
                }
            }
        }
        // A guest rejection is a completed VM outcome. Returning Err here
        // would incorrectly turn it into the worker's Host category.
        Ok(())
    }
}
pub(super) fn execute<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    request: &ModuleCallRequest,
    worker: RawCommandWorker<'_>,
) -> Result<CommandSandboxOutput, StageError> {
    command_outcome(
        control,
        execute_worker(control, request, &worker, RawConsumer::Command)?,
    )
}

// dark: #8600
#[allow(dead_code)]
pub(in crate::world) fn execute_ordinary<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    request: &ModuleCallRequest,
    worker: &RawCommandWorker<'_>,
) -> Result<PaidRawModuleOutcome, StageError> {
    ordinary_outcome(
        control,
        request,
        execute_worker(control, request, worker, RawConsumer::Ordinary)?,
    )
}

fn execute_worker<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    request: &ModuleCallRequest,
    worker: &RawCommandWorker<'_>,
    consumer: RawConsumer,
) -> Result<RawOutcome, StageError> {
    let allocator = InvocationAllocator { control };
    let mut host = BoundedWorkerSandboxV1 {
        executable: match &worker.executable {
            WorkerExecutableV1::FixturePath(path) => WorkerExecutableV1::FixturePath(path),
            WorkerExecutableV1::SealedFd(file) => WorkerExecutableV1::SealedFd(file),
            WorkerExecutableV1::NativeBoundSealedFd { file, descriptor } => {
                WorkerExecutableV1::NativeBoundSealedFd { file, descriptor }
            }
        },
        allocator: &allocator,
        limits: WorkerLimitsV1 {
            address_space_bytes: worker.limits.address_space_bytes,
            max_request_bytes: worker.limits.max_request_bytes,
            max_output_bytes: worker.limits.max_output_bytes,
            wall_time_ms: worker.limits.wall_time_ms,
        },
        cancelled: worker.cancelled,
    };
    run_raw(
        control,
        request,
        worker.maximum_owned,
        consumer,
        &mut |sink, poll, work| {
            host.call_to_typed_with_work_v1(request, sink, &mut || poll(), &mut |v, b| work(v, b))
        },
    )
}

fn command_outcome(
    control: &dyn CommandEffectBackend,
    outcome: RawOutcome,
) -> Result<CommandSandboxOutput, StageError> {
    match outcome {
        RawOutcome::Output(output) => Ok(CommandSandboxOutput::Paid(output)),
        RawOutcome::Vm(failure) => {
            Err(paid_deny(control, "sandbox: ", &failure.failure().detail)?.into())
        }
        RawOutcome::DecodeRejected { detail, _fee, .. } => {
            Err(paid_deny(control, "sandbox: ", detail)?.into())
        }
    }
}

fn ordinary_outcome(
    control: &dyn CommandEffectBackend,
    request: &ModuleCallRequest,
    outcome: RawOutcome,
) -> Result<PaidRawModuleOutcome, StageError> {
    match outcome {
        RawOutcome::Output(output) => Ok(PaidRawModuleOutcome::Output(output)),
        RawOutcome::Vm(failure) => Ok(PaidRawModuleOutcome::Vm(failure)),
        RawOutcome::DecodeRejected { code, detail, _fee } => {
            let bytes = add(
                add(request.module_id.len(), request.trace_id.len())?,
                detail.len(),
            )?;
            control.charge_work_at_depth(4, bytes as u64, 1)?;
            let fee =
                control.reserve_owned(add(bytes, std::mem::size_of::<PaidRawModuleFailure>())?)?;
            Ok(PaidRawModuleOutcome::Vm(PaidRawModuleFailure {
                failure: ModuleCallFailure {
                    module_id: request.module_id.clone(),
                    trace_id: request.trace_id.clone(),
                    code,
                    detail: detail.into(),
                },
                _fee: fee,
            }))
        }
    }
}
// The production caller supplies precisely the typed worker invocation above.
// Tests exercise callback protocol violations through this same one-shot gate.
type RawInvocation<'a> = dyn FnMut(
        &mut dyn ModuleRawOutputSinkV1,
        &mut dyn FnMut() -> bool,
        &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<(), WorkerExecutionErrorV1>
    + 'a;
#[cfg(test)]
#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
pub(in crate::world) fn run_raw_call<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    request: &ModuleCallRequest,
    maximum_owned: usize,
    provider: &mut RawInvocation<'_>,
) -> Result<CommandSandboxOutput, StageError> {
    command_outcome(
        control,
        run_raw(
            control,
            request,
            maximum_owned,
            RawConsumer::Command,
            provider,
        )?,
    )
}

#[cfg(test)]
#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
pub(in crate::world) fn run_ordinary_raw_call<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    request: &ModuleCallRequest,
    maximum_owned: usize,
    provider: &mut RawInvocation<'_>,
) -> Result<PaidRawModuleOutcome, StageError> {
    ordinary_outcome(
        control,
        request,
        run_raw(
            control,
            request,
            maximum_owned,
            RawConsumer::Ordinary,
            provider,
        )?,
    )
}

#[cfg(all(
    test,
    feature = "wasmtime",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(in crate::world) fn audited_ordinary_worker<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    request: &ModuleCallRequest,
    worker: RawCommandWorker<'_>,
) -> Result<PaidRawModuleOutcome, StageError> {
    use oasis7_wasm_executor::bounded_worker::MeteredWorkerOutcomeV1;

    let allocator = InvocationAllocator { control };
    let mut host = BoundedWorkerSandboxV1 {
        executable: worker.executable,
        allocator: &allocator,
        limits: worker.limits,
        cancelled: worker.cancelled,
    };
    let mut delivered = None;
    let outcome = run_ordinary_raw_call(
        control,
        request,
        worker.maximum_owned,
        &mut |sink, poll, work| {
            let receipt = host.call_to_audited_usage_v1(
                request,
                sink,
                &mut || poll(),
                &mut |v, b| work(v, b),
            );
            match receipt {
                MeteredWorkerOutcomeV1::Delivered(frame) => {
                    assert!(delivered.replace(frame.usage).is_none());
                    Ok(())
                }
                MeteredWorkerOutcomeV1::Failed(failure) => {
                    assert!(failure.undelivered.is_none());
                    assert!(failure.trap_fuel.is_none());
                    Err(failure.cause)
                }
            }
        },
    )?;
    match &outcome {
        PaidRawModuleOutcome::Output(output) => {
            let usage = delivered.expect("missing sealed worker usage");
            assert_eq!(usage.fuel_limit, request.limits.max_gas);
            assert!((1..usage.fuel_limit).contains(&usage.fuel_used));
            assert_eq!(usage.output_bytes, output.output().output_bytes);
        }
        PaidRawModuleOutcome::Vm(failure) => {
            assert!(delivered.is_none());
            assert_eq!(failure.failure().code, ModuleCallErrorCode::OutOfFuel);
        }
    }
    Ok(outcome)
}

fn run_raw<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    request: &ModuleCallRequest,
    maximum_owned: usize,
    consumer: RawConsumer,
    provider: &mut RawInvocation<'_>,
) -> Result<RawOutcome, StageError> {
    // Worker diagnostics are bounded to 4096 bytes and two 256-byte identity
    // strings by this exact backend. This charge also owns their typed root.
    let root = match consumer {
        RawConsumer::Command => std::mem::size_of::<PaidCommandWorkerFailure>(),
        RawConsumer::Ordinary => std::mem::size_of::<PaidCommandWorkerFailure>()
            .max(std::mem::size_of::<PaidRawModuleFailure>()),
    };
    let failure_fee = control.reserve_owned(4096 + 512 + root)?;
    let mut sink = OutputSink {
        control,
        request,
        consumer,
        maximum_owned,
        entered: false,
        output: None,
        guest: None,
    };
    let stopped = std::cell::Cell::new(false);
    let mut poll = || {
        if stopped.get() {
            return true;
        }
        let failed = control
            .record(control.with_control(|_, _, _, ctx| ctx.charge_work(0, 0)))
            .is_err();
        stopped.set(failed);
        failed
    };
    let mut work = |visits, bytes| {
        if stopped.get() {
            return false;
        }
        let failed = control
            .record(control.with_control(|_, _, _, ctx| ctx.charge_work(visits, bytes)))
            .is_err();
        stopped.set(failed);
        !failed
    };
    // No with_io loan may surround the real provider invocation.
    let result = provider(&mut sink, &mut poll, &mut work);
    if control.has_failure() {
        // The existing outer command frame is the sole owner of first-cause
        // extraction. Leave the actual typed value and its fee in that slot.
        return Err(WorldError::JournalMismatch.into());
    }
    match result {
        Err(WorkerExecutionErrorV1::Host(failure)) => Err(StageError::Worker(
            PaidCommandWorkerFailure::new(failure, failure_fee),
        )),
        Err(WorkerExecutionErrorV1::Vm(failure)) => {
            if sink.entered {
                return Err(StageError::Invalid("VM failure after command raw output"));
            }
            Ok(RawOutcome::Vm(PaidRawModuleFailure {
                failure,
                _fee: failure_fee,
            }))
        }
        Ok(()) => {
            if !sink.entered {
                let result: Result<(), ControlPageError> = control.with_control(|_, _, _, _| {
                    Err(ControlPageError::Invalid("missing command raw output"))
                });
                return Err(control.record(result).unwrap_err().into());
            }
            if let Some((code, detail)) = sink.guest {
                return Ok(RawOutcome::DecodeRejected {
                    code,
                    detail,
                    _fee: failure_fee,
                });
            }
            sink.output
                .take()
                .map(RawOutcome::Output)
                .ok_or(StageError::Invalid("missing paid command output"))
        }
    }
}
