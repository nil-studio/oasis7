//! World-free and wasmtime-free paged execution error, stage error, and clock delta contracts.

use oasis7_formal_protocol::incremental_execution::ExecutionError;
use oasis7_proto::memory_budget::{MemoryLimitExceeded, MemoryReservation};
use oasis7_runtime_kernel::signer::ReceiptAdmissionError;
use oasis7_wasm_executor::bounded_worker::{RegexWorkerErrorV2, WorkerHostFailureV1};
use oasis7_world_state::WorldError;
use oasis7_world_state::control_page_cbor::ControlPageError;

/// The genuine worker Host category remains typed and owns its diagnostic fee.
#[derive(Debug)]
pub struct PaidCommandWorkerFailure {
    failure: WorkerHostFailureV1,
    _fee: MemoryReservation,
}

impl PaidCommandWorkerFailure {
    pub fn new(failure: WorkerHostFailureV1, fee: MemoryReservation) -> Self {
        Self { failure, _fee: fee }
    }

    pub fn failure(&self) -> &WorkerHostFailureV1 {
        &self.failure
    }
}

#[derive(Debug)]
pub struct PaidRuleWorkerFailure {
    failure: RegexWorkerErrorV2<MemoryReservation>,
    _fee: MemoryReservation,
}

impl PaidRuleWorkerFailure {
    pub fn new(failure: RegexWorkerErrorV2<MemoryReservation>, fee: MemoryReservation) -> Self {
        Self { failure, _fee: fee }
    }

    pub fn failure(&self) -> &RegexWorkerErrorV2<MemoryReservation> {
        &self.failure
    }

    pub fn reserved_owned_bytes(&self) -> usize {
        self._fee.bytes()
    }
}

#[derive(Debug)]
pub enum StageError {
    Invalid(&'static str),
    Memory(MemoryLimitExceeded),
    Control(ControlPageError),
    World(WorldError),
    PaidWorld {
        error: WorldError,
        _fee: MemoryReservation,
    },
    Signer(ReceiptAdmissionError),
    Worker(PaidCommandWorkerFailure),
}

impl std::fmt::Display for StageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Memory(error) => std::fmt::Display::fmt(error, f),
            Self::Control(error) => std::fmt::Display::fmt(error, f),
            Self::World(error) | Self::PaidWorld { error, .. } => write!(f, "{error:?}"),
            Self::Signer(error) => std::fmt::Display::fmt(error, f),
            Self::Worker(error) => write!(f, "{error:?}"),
        }
    }
}

impl From<MemoryLimitExceeded> for StageError {
    fn from(e: MemoryLimitExceeded) -> Self {
        Self::Memory(e)
    }
}

impl From<ControlPageError> for StageError {
    fn from(e: ControlPageError) -> Self {
        Self::Control(e)
    }
}

impl From<WorldError> for StageError {
    fn from(e: WorldError) -> Self {
        Self::World(e)
    }
}

impl From<ReceiptAdmissionError> for StageError {
    fn from(e: ReceiptAdmissionError) -> Self {
        Self::Signer(e)
    }
}

pub fn paid_world_error(error: WorldError, fee: MemoryReservation) -> PagedActionError {
    StageError::PaidWorld { error, _fee: fee }.into()
}

#[derive(Debug)]
pub struct PagedEffectFailure(pub StageError);

impl PagedEffectFailure {
    pub fn world_error(&self) -> Option<&WorldError> {
        match &self.0 {
            StageError::World(error) | StageError::PaidWorld { error, .. } => Some(error),
            _ => None,
        }
    }
}

impl std::fmt::Display for PagedEffectFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, f)
    }
}

impl std::error::Error for PagedEffectFailure {}

pub fn stage_error(error: StageError) -> PagedActionError {
    match error {
        StageError::Worker(error) => PagedActionError::Worker(error),
        error => PagedActionError::Effects(PagedEffectFailure(error)),
    }
}

impl From<StageError> for PagedActionError {
    fn from(error: StageError) -> Self {
        stage_error(error)
    }
}

#[derive(Debug)]
pub enum PagedActionError {
    Page(ControlPageError),
    Execution(ExecutionError),
    World(WorldError),
    Invalid(&'static str),
    Unsupported(&'static str),
    Effects(PagedEffectFailure),
    Worker(PaidCommandWorkerFailure),
    RuleWorker(PaidRuleWorkerFailure),
}

impl From<ControlPageError> for PagedActionError {
    fn from(e: ControlPageError) -> Self {
        Self::Page(e)
    }
}

impl From<ExecutionError> for PagedActionError {
    fn from(e: ExecutionError) -> Self {
        Self::Execution(e)
    }
}

impl From<WorldError> for PagedActionError {
    fn from(e: WorldError) -> Self {
        Self::World(e)
    }
}

impl From<MemoryLimitExceeded> for PagedActionError {
    fn from(e: MemoryLimitExceeded) -> Self {
        Self::Execution(ExecutionError::Memory(e))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TickClockDelta {
    next_tick: u64,
}

impl TickClockDelta {
    pub fn unchanged(now: u64) -> Self {
        Self { next_tick: now }
    }

    pub fn ordinary_after(before: u64) -> Self {
        Self {
            next_tick: before.saturating_add(1),
        }
    }

    pub fn time(self) -> u64 {
        self.next_tick
    }
}

pub fn preview_rolling_sequence_id(next_id: u64, era: u64) -> (u64, u64, u64) {
    let allocated = next_id.max(1);
    if allocated == u64::MAX {
        (allocated, 1, era.saturating_add(1))
    } else {
        (allocated, allocated + 1, era)
    }
}
