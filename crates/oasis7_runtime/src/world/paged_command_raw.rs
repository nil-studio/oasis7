//! Opt-in worker execution. Every callback borrows the one command control
//! briefly; no provider call runs while its context RefCell is borrowed.
use super::*;
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamError, ModuleCallErrorCode, ModuleCallFailure,
    ModuleCallRequest, ModuleOutput,
    module_raw_output::{ModuleRawOutputSinkV1, validate_module_output_limits_v1},
};
use oasis7_wasm_executor::bounded_worker::{
    BoundedWorkerSandboxV1, WorkerExecutableV1, WorkerExecutionErrorV1, WorkerHostFailureV1,
    WorkerLimitsV1,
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
/// DATA returned by the one-shot provider gate, before any consumer suffix.
/// In particular, pure/state rules and output limits belong to that consumer.
pub(in crate::world) enum PaidRawModuleOutcome {
    Output(PaidModuleOutput),
    Vm(PaidRawModuleFailure),
}
/// The original VM category, code and detail remain funded and borrowable.
/// The concrete failure is dropped before its same-pool reservation.
pub(in crate::world) struct PaidRawModuleFailure {
    failure: ModuleCallFailure,
    _fee: MemoryReservation,
}
impl ModuleVmFailureView for PaidRawModuleFailure {
    fn failure(&self) -> &ModuleCallFailure {
        &self.failure
    }
}
impl PaidRawModuleFailure {
    pub(in crate::world) fn failure(&self) -> &ModuleCallFailure {
        &self.failure
    }
}
/// The genuine worker Host category remains typed and owns its diagnostic fee.
#[derive(Debug)]
pub struct PaidCommandWorkerFailure {
    failure: WorkerHostFailureV1,
    _fee: MemoryReservation,
}
impl PaidCommandWorkerFailure {
    pub fn failure(&self) -> &WorkerHostFailureV1 {
        &self.failure
    }
}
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
            Some(output) => self.output = Some(output),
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
    let outcome = execute_outcome(control, request, worker)?;
    outcome.into_command(control, request)
}
pub(in crate::world) fn execute_outcome<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    request: &ModuleCallRequest,
    worker: RawCommandWorker<'_>,
) -> Result<PaidRawModuleOutcome, StageError> {
    execute_outcome_borrowed(control, request, &worker)
}
/// Reuse the actual authenticated worker configuration for source and policy
/// calls. Each invocation still enters the one original provider gate.
pub(in crate::world) fn execute_outcome_borrowed<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    request: &ModuleCallRequest,
    worker: &RawCommandWorker<'_>,
) -> Result<PaidRawModuleOutcome, StageError> {
    let allocator = InvocationAllocator { control };
    let maximum_owned = worker.maximum_owned;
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
    run_raw_outcome(control, request, maximum_owned, &mut |sink, poll, work| {
        host.call_to_typed_with_work_v1(request, sink, &mut || poll(), &mut |v, b| work(v, b))
    })
}
// The production caller supplies precisely the typed worker invocation above.
// Tests exercise callback protocol violations through this same one-shot gate.
type RawInvocation<'a> = dyn FnMut(
        &mut dyn ModuleRawOutputSinkV1,
        &mut dyn FnMut() -> bool,
        &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<(), WorkerExecutionErrorV1>
    + 'a;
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
    let outcome = run_raw_outcome(control, request, maximum_owned, provider)?;
    outcome.into_command(control, request)
}
impl PaidRawModuleOutcome {
    pub(in crate::world) fn into_command<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        self,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        request: &ModuleCallRequest,
    ) -> Result<CommandSandboxOutput, StageError> {
        match self {
            PaidRawModuleOutcome::Output(output) => {
                if let Err((_, detail)) = validate_module_output_limits_v1(request, output.output())
                {
                    // The old command sink released an over-limit decoded graph
                    // before allocating its denial. Restore that overlap boundary.
                    drop(output);
                    return Err(paid_deny(control, "sandbox: ", detail)?.into());
                }
                Ok(CommandSandboxOutput::Paid(output))
            }
            PaidRawModuleOutcome::Vm(failure) => {
                Err(paid_deny(control, "sandbox: ", &failure.failure().detail)?.into())
            }
        }
    }
}
/// The shared gate deliberately does not interpret a successful output's
/// effect/emit/byte limits. The original command adapter above still does so;
/// the ordinary Rule suffix must first apply its own pure/new-state contract.
pub(in crate::world) fn run_raw_outcome<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    request: &ModuleCallRequest,
    maximum_owned: usize,
    provider: &mut RawInvocation<'_>,
) -> Result<PaidRawModuleOutcome, StageError> {
    // Worker diagnostics are bounded to 4096 bytes and two 256-byte identity
    // strings by this exact backend. This charge also owns their typed root.
    let failure_fee = control.reserve_owned(
        4096 + 512
            + std::mem::size_of::<PaidCommandWorkerFailure>()
                .max(std::mem::size_of::<PaidRawModuleFailure>()),
    )?;
    let mut sink = OutputSink {
        control,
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
        Err(WorkerExecutionErrorV1::Host(failure)) => {
            Err(StageError::Worker(PaidCommandWorkerFailure {
                failure,
                _fee: failure_fee,
            }))
        }
        Err(WorkerExecutionErrorV1::Vm(failure)) => {
            if sink.entered {
                return Err(StageError::Invalid("VM failure after command raw output"));
            }
            Ok(PaidRawModuleOutcome::Vm(PaidRawModuleFailure {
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
                let bytes = add(
                    add(request.module_id.len(), request.trace_id.len())?,
                    detail.len(),
                )?;
                control.charge_work_at_depth(4, bytes as u64, 1)?;
                let fee = control
                    .reserve_owned(add(bytes, std::mem::size_of::<PaidRawModuleFailure>())?)?;
                let failure = ModuleCallFailure {
                    module_id: request.module_id.clone(),
                    trace_id: request.trace_id.clone(),
                    code,
                    detail: detail.to_owned(),
                };
                return Ok(PaidRawModuleOutcome::Vm(PaidRawModuleFailure {
                    failure,
                    _fee: fee,
                }));
            }
            sink.output
                .take()
                .map(PaidRawModuleOutcome::Output)
                .ok_or(StageError::Invalid("missing paid command output"))
        }
    }
}
