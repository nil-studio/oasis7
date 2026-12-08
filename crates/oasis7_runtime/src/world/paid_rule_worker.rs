//! Real regex worker bridge over the one continuing indexed control.
//! Results are retained DATA; neither an immutable FD nor a match grants
//! invocation, actor, native-host or commit authority.
use super::capability_authorization_command_stage::{
    CommandEffectBackend, IndexedCommandControl, RawCommandWorker,
};
use super::effect_event_stage::StageError;
use super::paged_actions::PagedActionError;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_wasm_abi::{CanonicalCborAllocator, CanonicalCborStreamError};
use oasis7_wasm_executor::bounded_worker::{
    BoundedWorkerSandboxV1, RegexDiagnosticV2, RegexProbeV1, RegexResultsV1, RegexWorkerErrorV2,
    WorkerExecutableV1, WorkerLimitsV1,
};
use oasis7_world_state::control_page_cbor::ControlPageError;
use std::mem::size_of;

#[derive(Debug)]
pub struct PaidRuleWorkerFailure {
    failure: RegexWorkerErrorV2<MemoryReservation>,
    _fee: MemoryReservation,
}
impl PaidRuleWorkerFailure {
    pub fn failure(&self) -> &RegexWorkerErrorV2<MemoryReservation> {
        &self.failure
    }
    pub(in crate::world) fn reserved_owned_bytes(&self) -> usize {
        self._fee.bytes()
    }
}

pub(in crate::world) enum PaidRegexOutcome {
    Values(RegexResultsV1<MemoryReservation>),
    Invalid(RegexDiagnosticV2<MemoryReservation>),
}

struct Allocator<'call, 'io, 'parent, 'ctx, R: MerkleNodeReader, W, C> {
    control: &'call IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
}
impl<R, W, C> CanonicalCborAllocator for Allocator<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    type Charge = MemoryReservation;
    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        self.control
            .reserve_owned(bytes)
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("Rule regex worker allocation"))
    }
    fn charge_work(&self, visits: u64, bytes: u64) -> Result<(), CanonicalCborStreamError> {
        self.control
            .charge_work_at_depth(visits, bytes, 0)
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("Rule regex worker work"))
    }
}

fn original<R, W, C>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
) -> Option<PagedActionError>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    if let Some((error, _fee)) = control.take_owned_failure() {
        return Some(StageError::PaidWorld { error, _fee }.into());
    }
    control.take_failure().map(PagedActionError::from)
}

fn executable<'a>(source: &'a WorkerExecutableV1<'_>) -> WorkerExecutableV1<'a> {
    match source {
        WorkerExecutableV1::FixturePath(path) => WorkerExecutableV1::FixturePath(path),
        WorkerExecutableV1::SealedFd(file) => WorkerExecutableV1::SealedFd(file),
        WorkerExecutableV1::NativeBoundSealedFd { file, descriptor } => {
            WorkerExecutableV1::NativeBoundSealedFd { file, descriptor }
        }
    }
}

pub(in crate::world) fn execute_regex<R, W, C>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    worker: &RawCommandWorker<'_>,
    probes: &[RegexProbeV1<'_>],
) -> Result<PaidRegexOutcome, PagedActionError>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let failure_fee = control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, 0)?;
                    // Same closed backend host diagnostics as the raw invocation:
                    // bounded identity strings and static/short host failure messages.
                    // Invalid-pattern text uses its separate actual-length v2 owner.
                    Ok::<_, PagedActionError>(ctx.memory_budget().reserve(
                        size_of::<PaidRuleWorkerFailure>() + 4096 + 512,
                        MemoryClass::Ordinary,
                    )?)
                })
            })
        })
        .map_err(|fallback| original(control).unwrap_or(fallback))?;
    let allocator = Allocator { control };
    let mut provider = BoundedWorkerSandboxV1 {
        executable: executable(&worker.executable),
        allocator: &allocator,
        limits: WorkerLimitsV1 {
            address_space_bytes: worker.limits.address_space_bytes,
            max_request_bytes: worker.limits.max_request_bytes,
            max_output_bytes: worker.limits.max_output_bytes,
            wall_time_ms: worker.limits.wall_time_ms,
        },
        cancelled: worker.cancelled,
    };
    let mut poll = || {
        let result = control.with_control(|_, _, _, ctx| ctx.charge_work(0, 0));
        control.record(result).is_err()
    };
    let mut work = |visits, bytes| {
        let result = control.with_control(|_, _, _, ctx| ctx.charge_work(visits, bytes));
        control.record(result).is_ok()
    };
    // No RefCell or context loan survives into spawn, wait, codec or callbacks.
    let result =
        provider.match_regex_batch_iter_v2_with_work(probes.iter().copied(), &mut poll, &mut work);
    let gate = control.with_control(|_, _, _, ctx| {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(0, 0)
    });
    let _ = control.record(gate);
    if let Some(error) = original(control) {
        drop(result);
        drop(failure_fee);
        return Err(error);
    }
    match result {
        Ok(values) => {
            drop(failure_fee);
            Ok(PaidRegexOutcome::Values(values))
        }
        Err(RegexWorkerErrorV2::InvalidPattern(diagnostic)) => {
            drop(failure_fee);
            Ok(PaidRegexOutcome::Invalid(diagnostic))
        }
        Err(failure) => {
            // Latch both actual controls without recording a new marker over
            // this original typed provider failure and its retained owner.
            let _ = control.with_control::<()>(|_, _, _, _| {
                Err(ControlPageError::Invalid("Rule regex provider failed"))
            });
            Err(PagedActionError::RuleWorker(PaidRuleWorkerFailure {
                failure,
                _fee: failure_fee,
            }))
        }
    }
}
