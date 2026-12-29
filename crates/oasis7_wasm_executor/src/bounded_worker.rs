//! One real VM invocation in a kernel-address-space-limited process.
//! Unsupported hosts never fall back to the in-process compiler. The host
//! allocator must be its actual invocation pool; its charge survives wait().
use oasis7_wasm_abi::{
    CanonicalCborAllocator, ModuleCallErrorCode, ModuleCallFailure, ModuleCallRequest,
    ModuleOutput, ModuleSandbox,
    module_raw_output::{ModuleRawOutputSinkV1, ModuleSandboxRawOutputV1},
};
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(crate) const O_NOFOLLOW_LINUX: i32 = 0x20000;
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
pub(crate) const O_NOFOLLOW_LINUX: i32 = 0x8000;
#[path = "bounded_worker_child.rs"]
mod child;
#[cfg(all(
    feature = "wasmtime",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[path = "bounded_worker_replay.rs"]
mod replay;
#[cfg(feature = "wasmtime")]
#[path = "bounded_worker_spawned.rs"]
mod spawned;
#[cfg(all(
    feature = "wasmtime",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[path = "bounded_worker_usage.rs"]
mod usage_transport;
pub use child::{worker_main_v1, worker_main_with_native_verifier_v1};
#[cfg(all(
    feature = "wasmtime",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub use replay::NativeReplayRequestErrorV1;
#[cfg(feature = "wasmtime")]
pub use spawned::{SpawnedMeteredWorkerStartV1, SpawnedMeteredWorkerV1};
#[path = "bounded_worker_native_bound.rs"]
mod native_bound;
pub use native_bound::NativeEnvironmentVerifierV1;
#[path = "bounded_worker_exec.rs"]
mod executable;
pub use executable::WorkerExecutableV1;
#[path = "bounded_worker_handshake.rs"]
mod handshake;
#[path = "bounded_worker_regex.rs"]
mod regex_batch;
pub use regex_batch::{
    REGEX_RESPONSE_HEADER_BYTES_V2, RegexDiagnosticV2, RegexProbeV1, RegexResultsV1,
    RegexWorkerErrorV1, RegexWorkerErrorV2,
};
#[path = "bounded_worker_observation.rs"]
pub mod observation;
pub use observation::{
    BoundedWorkerObservationGuardV1, BoundedWorkerObservationSnapshotV1,
    LinuxWorkerRssObservationV1, enable_bounded_worker_observation_v1, sample_linux_process_rss_v1,
    snapshot_bounded_worker_observation_v1, try_reset_self_vm_hwm_v1,
};

pub struct WorkerLimitsV1 {
    pub address_space_bytes: u64,
    pub max_request_bytes: u64,
    pub max_output_bytes: u64,
    pub wall_time_ms: u64,
}
/// The executable is an installed trusted oasis7-wasm-worker binary, not a
/// module-selected command. Namespace installation/authentication is the host's
/// responsibility. Limits are explicit; no machine-wide quota is increased.
pub struct BoundedWorkerSandboxV1<'a, A> {
    pub executable: WorkerExecutableV1<'a>,
    pub allocator: &'a A,
    pub limits: WorkerLimitsV1,
    pub cancelled: &'a AtomicBool,
}
fn short(s: &str) -> String {
    let mut n = s.len().min(256);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    s[..n].to_owned()
}
fn failure(
    r: &ModuleCallRequest,
    code: ModuleCallErrorCode,
    message: &'static str,
) -> ModuleCallFailure {
    ModuleCallFailure {
        module_id: short(&r.module_id),
        trace_id: short(&r.trace_id),
        code,
        detail: message.into(),
    }
}
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn encode_failure(code: &ModuleCallErrorCode) -> u8 {
    match code {
        ModuleCallErrorCode::Trap => 1,
        ModuleCallErrorCode::Timeout => 2,
        ModuleCallErrorCode::OutOfFuel => 3,
        ModuleCallErrorCode::Interrupted => 4,
        ModuleCallErrorCode::OutputTooLarge => 5,
        ModuleCallErrorCode::EffectLimitExceeded => 6,
        ModuleCallErrorCode::EmitLimitExceeded => 7,
        ModuleCallErrorCode::CapsDenied => 8,
        ModuleCallErrorCode::PolicyDenied => 9,
        ModuleCallErrorCode::SandboxUnavailable => 10,
        ModuleCallErrorCode::InvalidOutput => 11,
    }
}
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn decode_failure(code: u8) -> Option<ModuleCallErrorCode> {
    Some(match code {
        1 => ModuleCallErrorCode::Trap,
        2 => ModuleCallErrorCode::Timeout,
        3 => ModuleCallErrorCode::OutOfFuel,
        4 => ModuleCallErrorCode::Interrupted,
        5 => ModuleCallErrorCode::OutputTooLarge,
        6 => ModuleCallErrorCode::EffectLimitExceeded,
        7 => ModuleCallErrorCode::EmitLimitExceeded,
        8 => ModuleCallErrorCode::CapsDenied,
        9 => ModuleCallErrorCode::PolicyDenied,
        10 => ModuleCallErrorCode::SandboxUnavailable,
        11 => ModuleCallErrorCode::InvalidOutput,
        _ => return None,
    })
}
/// A genuine host/resource/protocol failure in this exact invocation. It must
/// poison a formal transaction, not become a committable business failure.
#[derive(Debug)]
pub struct WorkerHostFailureV1 {
    failure: ModuleCallFailure,
}
impl WorkerHostFailureV1 {
    pub fn legacy_failure(&self) -> &ModuleCallFailure {
        &self.failure
    }
}
#[derive(Debug)]
pub enum WorkerExecutionErrorV1 {
    Host(WorkerHostFailureV1),
    Vm(ModuleCallFailure),
}
/// Audit-only observation after the trusted worker has returned a complete,
/// verified, unsaturated success frame but host delivery subsequently failed.
/// This is not a success receipt, a VM failure cost or permission to commit.
#[cfg(feature = "wasmtime")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UndeliveredUsageV1 {
    pub request_sha256: [u8; 32],
    pub output_sha256: [u8; 32],
    pub fuel_limit: u64,
    pub fuel_used: u64,
    pub output_bytes: u64,
}

/// The Store's observed fuel delta after a non-saturated VM trap.
/// This does not imply a minimum executable budget or authorize settlement.
#[cfg(feature = "wasmtime")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrapFuelObservationV1 {
    pub request_sha256: [u8; 32],
    pub fuel_limit: u64,
    pub fuel_used: u64,
}

#[cfg(feature = "wasmtime")]
#[derive(Debug)]
pub struct MeteredWorkerFailureV1 {
    pub cause: WorkerExecutionErrorV1,
    /// None means no verified measurement. Never substitute zero or the limit.
    pub undelivered: Option<UndeliveredUsageV1>,
    pub trap_fuel: Option<TrapFuelObservationV1>,
}

/// Keep the audit record inline without a fallible allocation on the
/// failure path. Only Delivered contains a usable execution receipt.
#[cfg(feature = "wasmtime")]
#[derive(Debug)]
#[must_use]
pub enum MeteredWorkerOutcomeV1 {
    Delivered(crate::worker_usage_frame::VerifiedUsageFrameV1),
    Failed(MeteredWorkerFailureV1),
}

pub(crate) fn host_failure(failure: ModuleCallFailure) -> WorkerExecutionErrorV1 {
    WorkerExecutionErrorV1::Host(WorkerHostFailureV1 { failure })
}
impl WorkerExecutionErrorV1 {
    fn legacy(self) -> ModuleCallFailure {
        match self {
            Self::Host(host) => host.failure,
            Self::Vm(vm) => vm,
        }
    }
}
impl<A: CanonicalCborAllocator> BoundedWorkerSandboxV1<'_, A> {
    pub fn call_to_typed_v1(
        &mut self,
        request: &ModuleCallRequest,
        sink: &mut dyn ModuleRawOutputSinkV1,
    ) -> Result<(), WorkerExecutionErrorV1> {
        self.call_to_typed_with_cancel_v1(request, sink, &mut || false)
    }
    /// Execute once with the caller's continuing cancellation context. The
    /// callback is borrowed only for each poll, never retained by the worker.
    pub fn call_to_typed_with_cancel_v1(
        &mut self,
        request: &ModuleCallRequest,
        sink: &mut dyn ModuleRawOutputSinkV1,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), WorkerExecutionErrorV1> {
        self.call_to_typed_with_work_v1(request, sink, cancelled, &mut |_, _| true)
    }
    /// `work` returns true only when this actual visit/byte operation is
    /// admitted. A false result stops execution as Host failure; the caller
    /// retains its original typed context cause outside this bool bridge.
    pub fn call_to_typed_with_work_v1(
        &mut self,
        request: &ModuleCallRequest,
        sink: &mut dyn ModuleRawOutputSinkV1,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> Result<(), WorkerExecutionErrorV1> {
        let diagnostic_bytes =
            4096 + request.module_id.len().min(256) + request.trace_id.len().min(256);
        if !work(4, diagnostic_bytes as u64) {
            return Err(host_failure(ModuleCallFailure {
                module_id: String::new(),
                trace_id: String::new(),
                code: ModuleCallErrorCode::Interrupted,
                detail: String::new(),
            }));
        }
        if !matches!(
            self.executable,
            WorkerExecutableV1::SealedFd(_) | WorkerExecutableV1::NativeBoundSealedFd { .. }
        ) {
            return Err(WorkerExecutionErrorV1::Host(WorkerHostFailureV1 {
                failure: failure(
                    request,
                    ModuleCallErrorCode::SandboxUnavailable,
                    "typed worker requires sealed native executable",
                ),
            }));
        }
        self.component_typed_with_work(request, sink, cancelled, work)
    }
    fn component_typed(
        &mut self,
        request: &ModuleCallRequest,
        sink: &mut dyn ModuleRawOutputSinkV1,
    ) -> Result<(), WorkerExecutionErrorV1> {
        self.component_typed_with_work(request, sink, &mut || false, &mut |_, _| true)
    }
    fn component_typed_with_work(
        &mut self,
        request: &ModuleCallRequest,
        sink: &mut dyn ModuleRawOutputSinkV1,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> Result<(), WorkerExecutionErrorV1> {
        match self.execute_component(request, sink, cancelled, work) {
            Ok(None) => Ok(()),
            Ok(Some(vm)) => Err(WorkerExecutionErrorV1::Vm(vm)),
            Err(failure) => Err(WorkerExecutionErrorV1::Host(WorkerHostFailureV1 {
                failure,
            })),
        }
    }
}
#[cfg(feature = "wasmtime")]
impl<A: CanonicalCborAllocator> BoundedWorkerSandboxV1<'_, A> {
    /// Preserve the original typed interface for callers without failure audit.
    pub fn call_to_typed_with_usage_v1(
        &mut self,
        request: &ModuleCallRequest,
        sink: &mut dyn ModuleRawOutputSinkV1,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> Result<crate::WasmExecutionUsageV1, WorkerExecutionErrorV1> {
        match self.call_to_audited_usage_v1(request, sink, cancelled, work) {
            MeteredWorkerOutcomeV1::Delivered(frame) => Ok(frame.usage),
            MeteredWorkerOutcomeV1::Failed(failure) => Err(failure.cause),
        }
    }
}
#[cfg(all(
    feature = "wasmtime",
    not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))
))]
impl<A: CanonicalCborAllocator> BoundedWorkerSandboxV1<'_, A> {
    /// Unsupported platforms cannot produce bounded-process usage evidence.
    pub fn call_to_audited_usage_v1(
        &mut self,
        request: &ModuleCallRequest,
        _sink: &mut dyn ModuleRawOutputSinkV1,
        _cancelled: &mut impl FnMut() -> bool,
        _work: &mut impl FnMut(u64, u64) -> bool,
    ) -> MeteredWorkerOutcomeV1 {
        MeteredWorkerOutcomeV1::Failed(MeteredWorkerFailureV1 {
            cause: host_failure(failure(
                request,
                ModuleCallErrorCode::SandboxUnavailable,
                "usage worker unsupported on this platform",
            )),
            undelivered: None,
            trap_fuel: None,
        })
    }
}

impl<A: CanonicalCborAllocator> ModuleSandboxRawOutputV1 for BoundedWorkerSandboxV1<'_, A> {
    fn call_to(
        &mut self,
        request: &ModuleCallRequest,
        sink: &mut dyn ModuleRawOutputSinkV1,
    ) -> Result<(), ModuleCallFailure> {
        self.component_typed(request, sink)
            .map_err(WorkerExecutionErrorV1::legacy)
    }
}
impl<A: CanonicalCborAllocator> ModuleSandbox for BoundedWorkerSandboxV1<'_, A> {
    fn call(&mut self, r: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        Err(failure(
            r,
            ModuleCallErrorCode::SandboxUnavailable,
            "bounded worker requires admitted raw output consumer",
        ))
    }
}
impl<A: CanonicalCborAllocator> BoundedWorkerSandboxV1<'_, A> {
    fn admit_component(
        &self,
        r: &ModuleCallRequest,
        extra: u64,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> Result<A::Charge, ModuleCallFailure> {
        if !work(1, 0) {
            return Err(failure(
                r,
                ModuleCallErrorCode::Interrupted,
                "worker admission work",
            ));
        }
        let fee = self
            .limits
            .address_space_bytes
            .checked_add(self.limits.max_output_bytes)
            .and_then(|n| n.checked_add(128 << 10))
            .and_then(|n| n.checked_add(extra))
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| {
                failure(
                    r,
                    ModuleCallErrorCode::SandboxUnavailable,
                    "worker admission overflow",
                )
            })?;
        let charge = self.allocator.reserve(fee).map_err(|_| {
            failure(
                r,
                ModuleCallErrorCode::SandboxUnavailable,
                "worker pool admission",
            )
        })?;
        if self.cancelled.load(Ordering::Acquire) || cancelled() {
            return Err(failure(
                r,
                ModuleCallErrorCode::Interrupted,
                "worker cancelled",
            ));
        }
        if r.module_id.len() > 256
            || r.trace_id.len() > 256
            || r.entrypoint.len() > 256
            || r.wasm_hash.len() != 64
            || self.limits.address_space_bytes == 0
            || self.limits.max_request_bytes == 0
            || self.limits.max_output_bytes == 0
            || self.limits.wall_time_ms == 0
            || r.limits.max_output_bytes > self.limits.max_output_bytes
        {
            return Err(failure(
                r,
                ModuleCallErrorCode::SandboxUnavailable,
                "worker explicit limits",
            ));
        }
        Ok(charge)
    }

    fn execute_component(
        &mut self,
        r: &ModuleCallRequest,
        sink: &mut dyn ModuleRawOutputSinkV1,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> Result<Option<ModuleCallFailure>, ModuleCallFailure> {
        let _charge = self.admit_component(r, 0, cancelled, work)?;
        #[cfg(all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ))]
        {
            run(self, r, sink, cancelled, work)
        }
        #[cfg(not(all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )))]
        {
            let _ = sink;
            Err(failure(
                r,
                ModuleCallErrorCode::SandboxUnavailable,
                "kernel worker limit unsupported on this platform",
            ))
        }
    }
}
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn run<A>(
    host: &BoundedWorkerSandboxV1<'_, A>,
    r: &ModuleCallRequest,
    sink: &mut dyn ModuleRawOutputSinkV1,
    cancelled: &mut impl FnMut() -> bool,
    work: &mut impl FnMut(u64, u64) -> bool,
) -> Result<Option<ModuleCallFailure>, ModuleCallFailure> {
    if let WorkerExecutableV1::NativeBoundSealedFd { descriptor, .. } = &host.executable {
        if descriptor.is_empty() || descriptor.len() > 1 << 20 {
            return Err(failure(
                r,
                ModuleCallErrorCode::SandboxUnavailable,
                "native-bound descriptor limit",
            ));
        }
        return run_shared_with_work(
            host,
            r,
            &native_bound::NativeBoundRequestV1 {
                request: r,
                descriptor,
            },
            sink,
            WorkerProtocolV1 {
                mode: Some("--oasis7-native-bound-worker-v1"),
                request_max: host.limits.max_request_bytes,
                output_max: host.limits.max_output_bytes,
            },
            cancelled,
            work,
        );
    }
    run_shared_with_work(
        host,
        r,
        r,
        sink,
        WorkerProtocolV1 {
            mode: None,
            request_max: host.limits.max_request_bytes,
            output_max: host.limits.max_output_bytes,
        },
        cancelled,
        work,
    )
}
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
struct WorkerProtocolV1<'a> {
    mode: Option<&'a str>,
    request_max: u64,
    output_max: u64,
}
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn run_shared<A, T: serde::Serialize, C: FnMut() -> bool>(
    host: &BoundedWorkerSandboxV1<'_, A>,
    r: &ModuleCallRequest,
    payload: &T,
    sink: &mut dyn ModuleRawOutputSinkV1,
    protocol: WorkerProtocolV1<'_>,
    cancelled: &mut C,
) -> Result<Option<ModuleCallFailure>, ModuleCallFailure> {
    run_shared_with_work(host, r, payload, sink, protocol, cancelled, &mut |_, _| {
        true
    })
}
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn run_shared_with_work<A, T: serde::Serialize, C: FnMut() -> bool>(
    host: &BoundedWorkerSandboxV1<'_, A>,
    r: &ModuleCallRequest,
    payload: &T,
    sink: &mut dyn ModuleRawOutputSinkV1,
    protocol: WorkerProtocolV1<'_>,
    cancelled: &mut C,
    work: &mut impl FnMut(u64, u64) -> bool,
) -> Result<Option<ModuleCallFailure>, ModuleCallFailure> {
    run_shared_response(
        host,
        r,
        payload,
        WorkerResponseTarget::Raw(sink),
        protocol,
        cancelled,
        work,
    )
}
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[cfg(feature = "wasmtime")]
trait FramedWorkerResponse {
    fn receive(
        &mut self,
        input: &mut std::fs::File,
        length: u64,
        cancelled: &mut dyn FnMut() -> bool,
        work: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<(), ModuleCallFailure>;
}
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[path = "bounded_worker_response.rs"]
mod response;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
use response::{WorkerResponseTarget, run_shared_response};

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[path = "bounded_worker_request_writer.rs"]
mod request_writer;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
use request_writer::{BoundedRequestWriter, REQUEST_WRITE_BUF_BYTES};
