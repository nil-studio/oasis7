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
#[path = "bounded_worker_child.rs"]
mod child;
#[cfg(all(
    feature = "wasmtime",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[path = "bounded_worker_replay.rs"]
mod replay;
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
enum WorkerResponseTarget<'a> {
    Raw(&'a mut dyn ModuleRawOutputSinkV1),
    #[cfg(feature = "wasmtime")]
    Framed(&'a mut dyn FramedWorkerResponse),
    #[cfg(feature = "wasmtime")]
    Usage(&'a mut dyn usage_transport::ReceiveUsage),
}
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn run_shared_response<A, T: serde::Serialize, C: FnMut() -> bool>(
    host: &BoundedWorkerSandboxV1<'_, A>,
    r: &ModuleCallRequest,
    payload: &T,
    target: WorkerResponseTarget<'_>,
    protocol: WorkerProtocolV1<'_>,
    cancelled: &mut C,
    work: &mut impl FnMut(u64, u64) -> bool,
) -> Result<Option<ModuleCallFailure>, ModuleCallFailure> {
    let WorkerProtocolV1 {
        mode,
        request_max,
        output_max,
    } = protocol;
    #[cfg(feature = "wasmtime")]
    use sha2::{Digest, Sha256};
    #[cfg(feature = "wasmtime")]
    let metered = matches!(&target, WorkerResponseTarget::Usage(_));
    #[cfg(feature = "wasmtime")]
    let response_max = if metered {
        crate::worker_usage_frame::usage_body_len_v1(output_max).map_err(|_| {
            failure(
                r,
                ModuleCallErrorCode::OutputTooLarge,
                "worker usage frame bound",
            )
        })?
    } else {
        output_max
    };
    #[cfg(not(feature = "wasmtime"))]
    let response_max = output_max;
    use std::{
        fs::{DirBuilder, OpenOptions},
        os::unix::{
            fs::{DirBuilderExt, OpenOptionsExt},
            process::CommandExt,
        },
        path::Path,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    struct Directory(std::path::PathBuf);
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let directory = Directory(std::env::temp_dir().join(format!(
        "oasis7-worker-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )));
    DirBuilder::new()
        .mode(0o700)
        .create(&directory.0)
        .map_err(|_| {
            failure(
                r,
                ModuleCallErrorCode::SandboxUnavailable,
                "worker private directory",
            )
        })?;
    let request_path = directory.0.join("request");
    let result_path = directory.0.join("result");
    let open = |p: &Path| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(p)
    };
    let input = open(&request_path).map_err(|_| {
        failure(
            r,
            ModuleCallErrorCode::SandboxUnavailable,
            "worker request file",
        )
    })?;
    let output = open(&result_path).map_err(|_| {
        failure(
            r,
            ModuleCallErrorCode::SandboxUnavailable,
            "worker result file",
        )
    })?;
    let mut writer = BoundedRequestWriter {
        inner: input,
        buf: [0u8; REQUEST_WRITE_BUF_BYTES],
        buf_len: 0,
        left: request_max,
        cancelled: host.cancelled,
        extra: cancelled,
        work: &mut *work,
        #[cfg(feature = "wasmtime")]
        digest: metered.then(Sha256::new),
    };
    serde_cbor::to_writer(&mut writer, payload).map_err(|_| {
        failure(
            r,
            ModuleCallErrorCode::SandboxUnavailable,
            "worker request bounded encoding",
        )
    })?;
    writer.flush().map_err(|_| {
        failure(
            r,
            ModuleCallErrorCode::SandboxUnavailable,
            "worker request flush",
        )
    })?;
    #[cfg(feature = "wasmtime")]
    let request_hash: Option<[u8; 32]> =
        writer.digest.take().map(|digest| digest.finalize().into());
    drop(writer);
    #[cfg(feature = "wasmtime")]
    if let WorkerResponseTarget::Usage(receiver) = &target {
        receiver.check_request(
            request_hash,
            &mut || {
                host.cancelled.load(Ordering::Acquire)
                    || cancelled()
                    || host.cancelled.load(Ordering::Acquire)
            },
            work,
        )?;
    }
    let program = executable::path(&host.executable).map_err(|_| {
        failure(
            r,
            ModuleCallErrorCode::SandboxUnavailable,
            "worker executable kernel seals",
        )
    })?;
    let mut command = Command::new(program);
    command
        .arg(if mode == Some("--oasis7-wasm-worker-handshake-v1") {
            "--oasis7-wasm-worker-handshake-v1"
        } else if mode == Some("--oasis7-native-bound-worker-v1") {
            "--oasis7-native-bound-worker-v1"
        } else if mode == Some("--oasis7-native-bound-usage-worker-v1") {
            "--oasis7-native-bound-usage-worker-v1"
        } else if mode == Some("--oasis7-native-bound-regex-worker-v1") {
            "--oasis7-native-bound-regex-worker-v1"
        } else if mode == Some("--oasis7-native-bound-regex-worker-v2") {
            "--oasis7-native-bound-regex-worker-v2"
        } else {
            "--oasis7-wasm-worker-v1"
        })
        .arg(request_max.to_string())
        .arg(output_max.to_string())
        .arg(host.limits.address_space_bytes.to_string());
    if let Some(mode) = mode.filter(|mode| {
        *mode != "--oasis7-wasm-worker-handshake-v1"
            && *mode != "--oasis7-native-bound-worker-v1"
            && *mode != "--oasis7-native-bound-usage-worker-v1"
            && *mode != "--oasis7-native-bound-regex-worker-v1"
            && *mode != "--oasis7-native-bound-regex-worker-v2"
    }) {
        command.arg(mode);
    }
    command
        .stdin(
            OpenOptions::new()
                .read(true)
                .custom_flags(0x20000)
                .open(&request_path)
                .map_err(|_| {
                    failure(
                        r,
                        ModuleCallErrorCode::SandboxUnavailable,
                        "worker input reopen",
                    )
                })?,
        )
        .stdout(output)
        .stderr(Stdio::null())
        .env_clear();
    let cap = host.limits.address_space_bytes;
    #[repr(C)]
    struct Limit {
        soft: u64,
        hard: u64,
    }
    unsafe extern "C" {
        fn setrlimit(resource: i32, limit: *const Limit) -> i32;
        fn prctl(option: i32, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> i32;
        fn getppid() -> i32;
    }
    let parent_pid = std::process::id() as i32;
    // SAFETY: after fork this closure makes only direct Linux resource/process syscalls;
    // no allocator, lock, diagnostic formatting or Wasmtime runs before exec.
    unsafe {
        command.pre_exec(move || {
            // Kill an orphan even if the host dies without running Rust Drop.
            // Recheck the parent to close death-before-prctl registration.
            if prctl(1, 9, 0, 0, 0) != 0 || getppid() != parent_pid {
                return Err(std::io::Error::from_raw_os_error(10));
            }
            let limit = Limit {
                soft: cap,
                hard: cap,
            };
            if setrlimit(9, &limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let core = Limit { soft: 0, hard: 0 };
            if setrlimit(4, &core) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    struct Process(std::process::Child);
    impl Drop for Process {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut process = Process(command.spawn().map_err(|_| {
        failure(
            r,
            ModuleCallErrorCode::SandboxUnavailable,
            "limited worker spawn",
        )
    })?);
    let start = Instant::now();
    let status = loop {
        if !work(1, 0) {
            return Err(failure(
                r,
                ModuleCallErrorCode::Interrupted,
                "worker poll work",
            ));
        }
        if host.cancelled.load(Ordering::Acquire) || cancelled() {
            return Err(failure(
                r,
                ModuleCallErrorCode::Interrupted,
                "worker cancelled",
            ));
        }
        if start.elapsed() >= Duration::from_millis(host.limits.wall_time_ms) {
            return Err(failure(
                r,
                ModuleCallErrorCode::Timeout,
                "worker wall deadline",
            ));
        }
        if let Some(status) = process
            .0
            .try_wait()
            .map_err(|_| failure(r, ModuleCallErrorCode::SandboxUnavailable, "worker wait"))?
        {
            break status;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    if !status.success() {
        return Err(failure(
            r,
            ModuleCallErrorCode::SandboxUnavailable,
            "worker failed within hard limit",
        ));
    }
    let mut result = OpenOptions::new()
        .read(true)
        .custom_flags(0x20000)
        .open(&result_path)
        .map_err(|_| failure(r, ModuleCallErrorCode::InvalidOutput, "worker result"))?;
    let metadata = result.metadata().map_err(|_| {
        failure(
            r,
            ModuleCallErrorCode::InvalidOutput,
            "worker result metadata",
        )
    })?;
    if !metadata.is_file()
        || metadata.len() < 9
        || metadata.len() > response_max.max(4096).saturating_add(9)
    {
        return Err(failure(
            r,
            ModuleCallErrorCode::InvalidOutput,
            "worker result file bound",
        ));
    }
    let mut header = [0; 9];
    if !work(1, header.len() as u64) {
        return Err(failure(
            r,
            ModuleCallErrorCode::Interrupted,
            "worker header work",
        ));
    }
    result.read_exact(&mut header).map_err(|_| {
        failure(
            r,
            ModuleCallErrorCode::InvalidOutput,
            "worker truncated result",
        )
    })?;
    let length = u64::from_be_bytes(header[1..].try_into().unwrap());
    if length > if header[0] == 0 { response_max } else { 4096 }
        || result
            .metadata()
            .map_err(|_| {
                failure(
                    r,
                    ModuleCallErrorCode::InvalidOutput,
                    "worker result metadata",
                )
            })?
            .len()
            .checked_sub(9)
            != Some(length)
    {
        return Err(failure(
            r,
            ModuleCallErrorCode::InvalidOutput,
            "worker rejected or invalid result",
        ));
    }
    if host.cancelled.load(Ordering::Acquire) || cancelled() {
        return Err(failure(
            r,
            ModuleCallErrorCode::Interrupted,
            "worker final cancellation",
        ));
    }
    #[cfg(feature = "wasmtime")]
    if header[0] == usage_transport::TRAP_TAG {
        let (WorkerResponseTarget::Usage(receiver), Some(hash)) = (target, request_hash) else {
            return Err(failure(
                r,
                ModuleCallErrorCode::InvalidOutput,
                "unexpected metered trap",
            ));
        };
        return receiver
            .receive_trap(
                &mut result,
                length,
                hash,
                &mut || host.cancelled.load(Ordering::Acquire) || cancelled(),
                work,
            )
            .map(Some);
    }
    if header[0] != 0 {
        let code = decode_failure(header[0]).ok_or_else(|| {
            failure(
                r,
                ModuleCallErrorCode::InvalidOutput,
                "worker unknown failure",
            )
        })?;
        if !work(2, length * 2) {
            return Err(failure(
                r,
                ModuleCallErrorCode::Interrupted,
                "worker failure buffer work",
            ));
        }
        let mut detail = vec![0; length as usize];
        result.read_exact(&mut detail).map_err(|_| {
            failure(
                r,
                ModuleCallErrorCode::InvalidOutput,
                "worker failure frame read",
            )
        })?;
        if !work(2, length * 2) {
            return Err(failure(
                r,
                ModuleCallErrorCode::Interrupted,
                "worker failure text work",
            ));
        }
        let detail = std::str::from_utf8(&detail)
            .map_err(|_| failure(r, ModuleCallErrorCode::InvalidOutput, "worker failure UTF8"))?
            .to_owned();
        if host.cancelled.load(Ordering::Acquire) || cancelled() {
            return Err(failure(
                r,
                ModuleCallErrorCode::Interrupted,
                "worker final cancellation",
            ));
        }
        return Ok(Some(ModuleCallFailure {
            module_id: short(&r.module_id),
            trace_id: short(&r.trace_id),
            code,
            detail,
        }));
    }
    #[cfg(feature = "wasmtime")]
    let sink = match target {
        WorkerResponseTarget::Framed(receiver) => {
            return receiver
                .receive(&mut result, length, cancelled, work)
                .map(|()| None);
        }
        WorkerResponseTarget::Usage(receiver) => {
            let hash = request_hash.ok_or_else(|| {
                failure(
                    r,
                    ModuleCallErrorCode::InvalidOutput,
                    "missing request digest",
                )
            })?;
            return receiver
                .receive(
                    &mut result,
                    length,
                    hash,
                    &mut || host.cancelled.load(Ordering::Acquire) || cancelled(),
                    work,
                )
                .map(|()| None);
        }
        WorkerResponseTarget::Raw(sink) => sink,
    };
    #[cfg(not(feature = "wasmtime"))]
    let WorkerResponseTarget::Raw(sink) = target;
    if !work(1, length) {
        return Err(failure(
            r,
            ModuleCallErrorCode::Interrupted,
            "worker output buffer work",
        ));
    }
    let mut bytes = vec![
        0;
        usize::try_from(length).map_err(|_| failure(
            r,
            ModuleCallErrorCode::OutputTooLarge,
            "worker output size"
        ))?
    ];
    for part in bytes.chunks_mut(64 << 10) {
        if host.cancelled.load(Ordering::Acquire) || cancelled() {
            return Err(failure(
                r,
                ModuleCallErrorCode::Interrupted,
                "worker result cancellation",
            ));
        }
        if !work(1, part.len() as u64) {
            return Err(failure(
                r,
                ModuleCallErrorCode::Interrupted,
                "worker result read work",
            ));
        }
        result
            .read_exact(part)
            .map_err(|_| failure(r, ModuleCallErrorCode::InvalidOutput, "worker result read"))?;
    }
    if host.cancelled.load(Ordering::Acquire) || cancelled() {
        return Err(failure(
            r,
            ModuleCallErrorCode::Interrupted,
            "worker final cancellation",
        ));
    }
    sink.consume_output(&bytes).map(|_| None)
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
const REQUEST_WRITE_BUF_BYTES: usize = 8 << 10;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
struct BoundedRequestWriter<'a, W, C, F> {
    inner: W,
    buf: [u8; REQUEST_WRITE_BUF_BYTES],
    buf_len: usize,
    left: u64,
    cancelled: &'a AtomicBool,
    extra: &'a mut C,
    work: &'a mut F,
    #[cfg(feature = "wasmtime")]
    digest: Option<sha2::Sha256>,
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
impl<W: Write, C: FnMut() -> bool, F: FnMut(u64, u64) -> bool> Write
    for BoundedRequestWriter<'_, W, C, F>
{
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.cancelled.load(Ordering::Acquire) || (self.extra)() {
            return Err(std::io::Error::other("cancelled"));
        }
        let b = &b[..b.len().min(64 << 10)];
        if !(self.work)(1, b.len() as u64) {
            return Err(std::io::Error::other("worker request work"));
        }
        self.left = self
            .left
            .checked_sub(b.len() as u64)
            .ok_or_else(|| std::io::Error::other("request bound"))?;
        #[cfg(feature = "wasmtime")]
        if let Some(digest) = &mut self.digest {
            use sha2::Digest;
            if !(self.work)(1, b.len() as u64) {
                return Err(std::io::Error::other("worker request digest work"));
            }
            digest.update(b);
        }
        if b.len() > self.buf.len() - self.buf_len {
            if self.buf_len > 0 {
                self.inner.write_all(&self.buf[..self.buf_len])?;
                self.buf_len = 0;
            }
            if b.len() >= self.buf.len() {
                self.inner.write_all(b)?;
                return Ok(b.len());
            }
        }
        self.buf[self.buf_len..self.buf_len + b.len()].copy_from_slice(b);
        self.buf_len += b.len();
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.buf_len > 0 {
            self.inner.write_all(&self.buf[..self.buf_len])?;
            self.buf_len = 0;
        }
        self.inner.flush()
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod request_writer_tests {
    use super::*;

    #[derive(Default)]
    struct CountingWriter {
        bytes: Vec<u8>,
        write_calls: usize,
        flushes: usize,
    }

    impl Write for CountingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.write_calls += 1;
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.flushes += 1;
            Ok(())
        }
    }

    #[test]
    fn coalesces_small_writes_without_changing_bytes_or_work_accounting() {
        let stop = AtomicBool::new(false);
        let mut extra = || false;
        let mut work_bytes = 0u64;
        let mut work = |visits: u64, bytes: u64| {
            assert_eq!(visits, 1);
            work_bytes += bytes;
            true
        };
        let mut writer = BoundedRequestWriter {
            inner: CountingWriter::default(),
            buf: [0u8; REQUEST_WRITE_BUF_BYTES],
            buf_len: 0,
            left: 8192,
            cancelled: &stop,
            extra: &mut extra,
            work: &mut work,
            #[cfg(feature = "wasmtime")]
            digest: None,
        };
        for i in 0..4225usize {
            writer.write_all(&[(i % 251) as u8]).unwrap();
        }
        assert_eq!(writer.inner.write_calls, 0);
        writer.flush().unwrap();
        assert_eq!(writer.inner.write_calls, 1);
        assert_eq!(writer.inner.flushes, 1);
        assert_eq!(writer.inner.bytes.len(), 4225);
        for (i, byte) in writer.inner.bytes.iter().enumerate() {
            assert_eq!(*byte, (i % 251) as u8);
        }
        assert_eq!(work_bytes, 4225);
    }

    #[test]
    fn enforces_bound_and_cancellation_without_flushing_on_drop() {
        let stop = AtomicBool::new(false);
        let mut extra = || false;
        let mut work = |_: u64, _: u64| true;
        let mut writer = BoundedRequestWriter {
            inner: CountingWriter::default(),
            buf: [0u8; REQUEST_WRITE_BUF_BYTES],
            buf_len: 0,
            left: 4,
            cancelled: &stop,
            extra: &mut extra,
            work: &mut work,
            #[cfg(feature = "wasmtime")]
            digest: None,
        };
        writer.write_all(b"abc").unwrap();
        assert!(writer.write_all(b"de").is_err());
        assert_eq!(writer.inner.write_calls, 0);
        drop(writer);

        stop.store(true, Ordering::Release);
        let mut writer = BoundedRequestWriter {
            inner: CountingWriter::default(),
            buf: [0u8; REQUEST_WRITE_BUF_BYTES],
            buf_len: 0,
            left: 64,
            cancelled: &stop,
            extra: &mut extra,
            work: &mut work,
            #[cfg(feature = "wasmtime")]
            digest: None,
        };
        assert!(writer.write_all(b"a").is_err());
        assert_eq!(writer.inner.write_calls, 0);
    }

    #[test]
    fn handles_chunks_larger_than_buffer_in_order() {
        let stop = AtomicBool::new(false);
        let mut extra = || false;
        let mut work = |_: u64, _: u64| true;
        let mut writer = BoundedRequestWriter {
            inner: CountingWriter::default(),
            buf: [0u8; REQUEST_WRITE_BUF_BYTES],
            buf_len: 0,
            left: 32 << 10,
            cancelled: &stop,
            extra: &mut extra,
            work: &mut work,
            #[cfg(feature = "wasmtime")]
            digest: None,
        };
        let big = vec![0x7au8; REQUEST_WRITE_BUF_BYTES + 123];
        writer.write_all(b"head").unwrap();
        writer.write_all(&big).unwrap();
        writer.write_all(b"tail").unwrap();
        writer.flush().unwrap();
        assert_eq!(writer.inner.write_calls, 3);
        assert_eq!(&writer.inner.bytes[..4], b"head");
        assert_eq!(&writer.inner.bytes[4..4 + big.len()], big.as_slice());
        assert_eq!(&writer.inner.bytes[4 + big.len()..], b"tail");
    }
}
