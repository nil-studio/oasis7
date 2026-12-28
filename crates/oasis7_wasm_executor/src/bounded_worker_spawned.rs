//! Non-blocking metered worker child lifecycle for bounded parallel waves (#9174).
//!
//! Preserves 1-to-1 admission, kernel seals, `PR_SET_PDEATHSIG(SIGKILL)`,
//! `RLIMIT_AS`, `RLIMIT_CORE=0`, request digest verification, trap audit, and
//! unsaturated `VerifiedUsageFrameV1` checks with `call_to_audited_usage_v1`.
//! Field drop order guarantees `Child::kill() + wait()` and private directory
//! removal complete BEFORE the caller's memory pool `Charge` is released, and
//! failure outcomes stay inline without fallible heap allocation.

use super::*;
use crate::worker_usage_frame::{USAGE_PREFIX_BYTES_V1, VerifiedUsageFrameV1, usage_body_len_v1};

#[must_use]
pub enum SpawnedMeteredWorkerStartV1<C> {
    Spawned(SpawnedMeteredWorkerV1<C>),
    Failed(MeteredWorkerFailureV1),
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
struct SpawnTempDir(Option<std::path::PathBuf>);

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
impl SpawnTempDir {
    fn clean(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
impl Drop for SpawnTempDir {
    fn drop(&mut self) {
        self.clean();
    }
}

pub struct SpawnedMeteredWorkerV1<C> {
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    process: Option<std::process::Child>,
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    directory: SpawnTempDir,
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    result_path: std::path::PathBuf,
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    response_max: u64,
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    request_hash: [u8; 32],
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    meta_request: ModuleCallRequest,
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    wall_time: std::time::Duration,
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    started_at: std::time::Instant,
    /// Declared last so `Drop` kills/waits `process` and deletes `directory`
    /// before releasing the host invocation memory pool reservation.
    _charge: C,
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
impl<C> Drop for SpawnedMeteredWorkerV1<C> {
    fn drop(&mut self) {
        self.abort_v1();
    }
}

fn host_fail_outcome(
    request: &ModuleCallRequest,
    code: ModuleCallErrorCode,
    detail: &'static str,
) -> MeteredWorkerFailureV1 {
    MeteredWorkerFailureV1 {
        cause: host_failure(failure(request, code, detail)),
        undelivered: None,
        trap_fuel: None,
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
impl<C> SpawnedMeteredWorkerV1<C> {
    pub fn pid(&self) -> Option<u32> {
        self.process.as_ref().map(std::process::Child::id)
    }

    pub fn temp_dir(&self) -> Option<&std::path::Path> {
        self.directory.0.as_deref()
    }

    pub fn is_finished(&self) -> bool {
        self.process.is_none()
    }

    /// Kill and reap the child process (if still running) and delete its
    /// private temporary directory. The pool reservation `_charge` remains
    /// held until this `SpawnedMeteredWorkerV1` value itself is dropped.
    pub fn abort_v1(&mut self) {
        if let Some(mut child) = self.process.take() {
            observation::record_abort();
            let _ = child.kill();
            let _ = child.wait();
        }
        self.directory.clean();
    }

    /// Non-blocking poll: returns `None` while the child process is still
    /// running within its wall deadline, or `Some(MeteredWorkerOutcomeV1)` once
    /// exited, cancelled, or timed out.
    pub fn try_poll_v1(
        &mut self,
        host_cancelled: &AtomicBool,
        sink: &mut dyn ModuleRawOutputSinkV1,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> Option<MeteredWorkerOutcomeV1> {
        if self.process.is_none() {
            return Some(MeteredWorkerOutcomeV1::Failed(host_fail_outcome(
                &self.meta_request,
                ModuleCallErrorCode::SandboxUnavailable,
                "spawned worker already consumed",
            )));
        }
        if !work(1, 0) {
            self.abort_v1();
            return Some(MeteredWorkerOutcomeV1::Failed(host_fail_outcome(
                &self.meta_request,
                ModuleCallErrorCode::Interrupted,
                "worker poll work",
            )));
        }
        if host_cancelled.load(Ordering::Acquire) || cancelled() {
            self.abort_v1();
            return Some(MeteredWorkerOutcomeV1::Failed(host_fail_outcome(
                &self.meta_request,
                ModuleCallErrorCode::Interrupted,
                "worker cancelled",
            )));
        }
        if self.started_at.elapsed() >= self.wall_time {
            self.abort_v1();
            return Some(MeteredWorkerOutcomeV1::Failed(host_fail_outcome(
                &self.meta_request,
                ModuleCallErrorCode::Timeout,
                "worker wall deadline",
            )));
        }
        let status = match self.process.as_mut().unwrap().try_wait() {
            Ok(None) => return None,
            Ok(Some(status)) => {
                // `try_wait()` has already reaped the exited OS child.
                self.process = None;
                status
            }
            Err(_) => {
                self.abort_v1();
                return Some(MeteredWorkerOutcomeV1::Failed(host_fail_outcome(
                    &self.meta_request,
                    ModuleCallErrorCode::SandboxUnavailable,
                    "worker wait",
                )));
            }
        };
        let outcome = self.consume_exited_response(status, host_cancelled, sink, cancelled, work);
        self.directory.clean();
        Some(outcome)
    }

    fn consume_exited_response(
        &self,
        status: std::process::ExitStatus,
        host_cancelled: &AtomicBool,
        sink: &mut dyn ModuleRawOutputSinkV1,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> MeteredWorkerOutcomeV1 {
        let mut receiver = usage_transport::UsageReceiver {
            expected_request: None,
            request: &self.meta_request,
            sink,
            verified: None,
            trap_fuel: None,
        };
        let mut resp_wire_bytes = 0u64;
        let step = self.read_usage_file(
            status,
            &mut receiver,
            &mut resp_wire_bytes,
            host_cancelled,
            cancelled,
            work,
        );
        if observation::is_enabled() {
            let wait_ns = self.started_at.elapsed().as_nanos() as u64;
            observation::record_completion(step.is_ok(), resp_wire_bytes, 0, wait_ns);
        }
        match step {
            Ok(frame) => MeteredWorkerOutcomeV1::Delivered(frame),
            Err(cause) => {
                let undelivered = receiver.verified.map(|frame| UndeliveredUsageV1 {
                    request_sha256: frame.request_sha256,
                    output_sha256: frame.output_sha256,
                    fuel_limit: frame.usage.fuel_limit,
                    fuel_used: frame.usage.fuel_used,
                    output_bytes: frame.usage.output_bytes,
                });
                MeteredWorkerOutcomeV1::Failed(MeteredWorkerFailureV1 {
                    cause,
                    undelivered,
                    trap_fuel: receiver.trap_fuel,
                })
            }
        }
    }

    fn read_usage_file(
        &self,
        status: std::process::ExitStatus,
        receiver: &mut usage_transport::UsageReceiver<'_>,
        resp_wire_bytes_out: &mut u64,
        host_cancelled: &AtomicBool,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> Result<VerifiedUsageFrameV1, WorkerExecutionErrorV1> {
        use std::{fs::OpenOptions, os::unix::fs::OpenOptionsExt};
        use usage_transport::ReceiveUsage;

        let r = &self.meta_request;
        if !status.success() {
            return Err(host_failure(failure(
                r,
                ModuleCallErrorCode::SandboxUnavailable,
                "worker failed within hard limit",
            )));
        }
        let mut result = OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW_LINUX)
            .open(&self.result_path)
            .map_err(|_| {
                host_failure(failure(
                    r,
                    ModuleCallErrorCode::InvalidOutput,
                    "worker result",
                ))
            })?;
        let metadata = result.metadata().map_err(|_| {
            host_failure(failure(
                r,
                ModuleCallErrorCode::InvalidOutput,
                "worker result metadata",
            ))
        })?;
        *resp_wire_bytes_out = metadata.len();
        if !metadata.is_file()
            || metadata.len() < 9
            || metadata.len() > self.response_max.max(4096).saturating_add(9)
        {
            return Err(host_failure(failure(
                r,
                ModuleCallErrorCode::InvalidOutput,
                "worker result file bound",
            )));
        }
        let mut header = [0; 9];
        if !work(1, header.len() as u64) {
            return Err(host_failure(failure(
                r,
                ModuleCallErrorCode::Interrupted,
                "worker header work",
            )));
        }
        result.read_exact(&mut header).map_err(|_| {
            host_failure(failure(
                r,
                ModuleCallErrorCode::InvalidOutput,
                "worker truncated result",
            ))
        })?;
        let length = u64::from_be_bytes(header[1..].try_into().unwrap());
        let max_len = if header[0] == 0 {
            self.response_max
        } else {
            4096
        };
        if length > max_len
            || result
                .metadata()
                .map_err(|_| {
                    host_failure(failure(
                        r,
                        ModuleCallErrorCode::InvalidOutput,
                        "worker result metadata",
                    ))
                })?
                .len()
                .checked_sub(9)
                != Some(length)
        {
            return Err(host_failure(failure(
                r,
                ModuleCallErrorCode::InvalidOutput,
                "worker rejected or invalid result",
            )));
        }
        if host_cancelled.load(Ordering::Acquire) || cancelled() {
            return Err(host_failure(failure(
                r,
                ModuleCallErrorCode::Interrupted,
                "worker final cancellation",
            )));
        }
        if header[0] == usage_transport::TRAP_TAG {
            let vm = receiver
                .receive_trap(
                    &mut result,
                    length,
                    self.request_hash,
                    &mut || host_cancelled.load(Ordering::Acquire) || cancelled(),
                    work,
                )
                .map_err(host_failure)?;
            return Err(WorkerExecutionErrorV1::Vm(vm));
        }
        if header[0] != 0 {
            let code = decode_failure(header[0]).ok_or_else(|| {
                host_failure(failure(
                    r,
                    ModuleCallErrorCode::InvalidOutput,
                    "worker unknown failure",
                ))
            })?;
            if !work(2, length * 2) {
                return Err(host_failure(failure(
                    r,
                    ModuleCallErrorCode::Interrupted,
                    "worker failure buffer work",
                )));
            }
            let mut detail = vec![0; length as usize];
            result.read_exact(&mut detail).map_err(|_| {
                host_failure(failure(
                    r,
                    ModuleCallErrorCode::InvalidOutput,
                    "worker failure frame read",
                ))
            })?;
            if !work(2, length * 2) {
                return Err(host_failure(failure(
                    r,
                    ModuleCallErrorCode::Interrupted,
                    "worker failure text work",
                )));
            }
            let text = String::from_utf8(detail).map_err(|_| {
                host_failure(failure(
                    r,
                    ModuleCallErrorCode::InvalidOutput,
                    "worker failure UTF8",
                ))
            })?;
            if host_cancelled.load(Ordering::Acquire) || cancelled() {
                return Err(host_failure(failure(
                    r,
                    ModuleCallErrorCode::Interrupted,
                    "worker final cancellation",
                )));
            }
            return Err(WorkerExecutionErrorV1::Vm(ModuleCallFailure {
                module_id: short(&r.module_id),
                trace_id: short(&r.trace_id),
                code,
                detail: text,
            }));
        }
        receiver
            .receive(
                &mut result,
                length,
                self.request_hash,
                &mut || host_cancelled.load(Ordering::Acquire) || cancelled(),
                work,
            )
            .map_err(host_failure)?;
        receiver.verified.ok_or_else(|| {
            host_failure(failure(
                r,
                ModuleCallErrorCode::InvalidOutput,
                "missing usage",
            ))
        })
    }
}

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
impl<C> SpawnedMeteredWorkerV1<C> {
    pub fn pid(&self) -> Option<u32> {
        None
    }

    pub fn temp_dir(&self) -> Option<&std::path::Path> {
        None
    }

    pub fn is_finished(&self) -> bool {
        true
    }

    pub fn abort_v1(&mut self) {}

    pub fn try_poll_v1(
        &mut self,
        _host_cancelled: &AtomicBool,
        _sink: &mut dyn ModuleRawOutputSinkV1,
        _cancelled: &mut impl FnMut() -> bool,
        _work: &mut impl FnMut(u64, u64) -> bool,
    ) -> Option<MeteredWorkerOutcomeV1> {
        let _ = &self._charge;
        Some(MeteredWorkerOutcomeV1::Failed(MeteredWorkerFailureV1 {
            cause: host_failure(ModuleCallFailure {
                module_id: String::new(),
                trace_id: String::new(),
                code: ModuleCallErrorCode::SandboxUnavailable,
                detail: "usage worker unsupported on this platform".into(),
            }),
            undelivered: None,
            trap_fuel: None,
        }))
    }
}

impl<C> SpawnedMeteredWorkerV1<C> {
    pub fn wait_v1(
        mut self,
        host_cancelled: &AtomicBool,
        sink: &mut dyn ModuleRawOutputSinkV1,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> MeteredWorkerOutcomeV1 {
        loop {
            if let Some(outcome) = self.try_poll_v1(host_cancelled, sink, cancelled, work) {
                return outcome;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
impl<A: CanonicalCborAllocator> BoundedWorkerSandboxV1<'_, A> {
    pub fn spawn_audited_usage_v1(
        &mut self,
        request: &ModuleCallRequest,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> SpawnedMeteredWorkerStartV1<A::Charge> {
        self.spawn_metered_worker_internal(request, None, cancelled, work)
    }

    pub fn spawn_replayed_usage_v1(
        &mut self,
        request: &ModuleCallRequest,
        expected_request: [u8; 32],
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> SpawnedMeteredWorkerStartV1<A::Charge> {
        self.spawn_metered_worker_internal(request, Some(expected_request), cancelled, work)
    }

    fn spawn_metered_worker_internal(
        &mut self,
        request: &ModuleCallRequest,
        expected_request: Option<[u8; 32]>,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> SpawnedMeteredWorkerStartV1<A::Charge> {
        use sha2::{Digest, Sha256};
        use std::{
            fs::{DirBuilder, OpenOptions},
            os::unix::{
                fs::{DirBuilderExt, OpenOptionsExt},
                process::CommandExt,
            },
            path::Path,
            process::{Command, Stdio},
            sync::Arc,
            time::{Duration, Instant},
        };

        let fail = |code, detail| {
            SpawnedMeteredWorkerStartV1::Failed(host_fail_outcome(request, code, detail))
        };

        if !work(
            4,
            (4096 + request.module_id.len().min(256) + request.trace_id.len().min(256)) as u64,
        ) {
            return fail(ModuleCallErrorCode::Interrupted, "usage admission");
        }
        if request.limits.max_gas == 0 {
            return fail(
                ModuleCallErrorCode::SandboxUnavailable,
                "usage requires explicit fuel",
            );
        }
        if !matches!(
            self.executable,
            WorkerExecutableV1::SealedFd(_) | WorkerExecutableV1::NativeBoundSealedFd { .. }
        ) {
            return fail(
                ModuleCallErrorCode::SandboxUnavailable,
                "usage requires sealed executable",
            );
        }
        let charge =
            match self.admit_component(request, USAGE_PREFIX_BYTES_V1 as u64, cancelled, work) {
                Ok(charge) => charge,
                Err(err) => {
                    return SpawnedMeteredWorkerStartV1::Failed(MeteredWorkerFailureV1 {
                        cause: host_failure(err),
                        undelivered: None,
                        trap_fuel: None,
                    });
                }
            };
        let Ok(response_max) = usage_body_len_v1(self.limits.max_output_bytes) else {
            return fail(
                ModuleCallErrorCode::OutputTooLarge,
                "worker usage frame bound",
            );
        };

        let obs_prep_start = observation::is_enabled().then(Instant::now);
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir_path = std::env::temp_dir().join(format!(
            "oasis7-spawned-worker-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        if DirBuilder::new().mode(0o700).create(&dir_path).is_err() {
            return fail(
                ModuleCallErrorCode::SandboxUnavailable,
                "worker private directory",
            );
        }
        let directory = SpawnTempDir(Some(dir_path.clone()));
        let request_path = dir_path.join("request");
        let result_path = dir_path.join("result");
        let open = |p: &Path| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(p)
        };
        let Ok(input) = open(&request_path) else {
            return fail(
                ModuleCallErrorCode::SandboxUnavailable,
                "worker request file",
            );
        };
        let Ok(output) = open(&result_path) else {
            return fail(
                ModuleCallErrorCode::SandboxUnavailable,
                "worker result file",
            );
        };

        let input = crate::prepared_worker::benchmark::catalog::reference::RequestFile::new(
            input,
            matches!(&self.executable, WorkerExecutableV1::SealedFd(_)),
        );
        let mut writer = BoundedRequestWriter {
            #[cfg(feature = "worker-request-bench")]
            digest_probe: input.digest_probe(),
            inner: input,
            buf: [0u8; REQUEST_WRITE_BUF_BYTES],
            buf_len: 0,
            left: self.limits.max_request_bytes,
            cancelled: self.cancelled,
            extra: cancelled,
            work: &mut *work,
            digest: Some(Sha256::new()),
        };
        let mode = match &self.executable {
            WorkerExecutableV1::NativeBoundSealedFd { descriptor, .. } => {
                if descriptor.is_empty() || descriptor.len() > 1 << 20 {
                    return fail(
                        ModuleCallErrorCode::SandboxUnavailable,
                        "native-bound descriptor limit",
                    );
                }
                if serde_cbor::to_writer(
                    &mut writer,
                    &native_bound::NativeBoundRequestV1 {
                        request,
                        descriptor,
                    },
                )
                .is_err()
                {
                    return fail(
                        ModuleCallErrorCode::SandboxUnavailable,
                        "worker request bounded encoding",
                    );
                }
                "--oasis7-native-bound-usage-worker-v1"
            }
            WorkerExecutableV1::SealedFd(_) => {
                if serde_cbor::to_writer(&mut writer, request).is_err() {
                    return fail(
                        ModuleCallErrorCode::SandboxUnavailable,
                        "worker request bounded encoding",
                    );
                }
                "usage-v1"
            }
            WorkerExecutableV1::FixturePath(_) => unreachable!("sealed executable checked above"),
        };
        if writer.flush().is_err() {
            return fail(
                ModuleCallErrorCode::SandboxUnavailable,
                "worker request flush",
            );
        }
        let req_wire_bytes = self.limits.max_request_bytes.saturating_sub(writer.left);
        if writer.inner.finish(request, req_wire_bytes).is_err() {
            return fail(
                ModuleCallErrorCode::SandboxUnavailable,
                "worker reference projection",
            );
        }
        #[cfg(feature = "worker-request-bench")]
        if let Some(probe) = writer.digest_probe.take() {
            probe.publish(req_wire_bytes);
        }
        let request_hash: [u8; 32] = writer
            .digest
            .take()
            .expect("metered request digest initialized")
            .finalize()
            .into();
        drop(writer);

        let is_cancelled = |extra: &mut dyn FnMut() -> bool| {
            self.cancelled.load(Ordering::Acquire)
                || extra()
                || self.cancelled.load(Ordering::Acquire)
        };
        match expected_request {
            None => {
                if is_cancelled(cancelled) {
                    return fail(ModuleCallErrorCode::Interrupted, "worker request cancelled");
                }
            }
            Some(expected) => {
                if is_cancelled(cancelled) || !work(1, 32) || is_cancelled(cancelled) {
                    return fail(
                        ModuleCallErrorCode::Interrupted,
                        "worker replay request admission",
                    );
                }
                if request_hash != expected {
                    return fail(
                        ModuleCallErrorCode::SandboxUnavailable,
                        "worker replay request mismatch",
                    );
                }
            }
        }

        let Ok(program) = executable::path(&self.executable) else {
            return fail(
                ModuleCallErrorCode::SandboxUnavailable,
                "worker executable kernel seals",
            );
        };
        let Ok(stdin_file) = OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW_LINUX)
            .open(&request_path)
        else {
            return fail(
                ModuleCallErrorCode::SandboxUnavailable,
                "worker input reopen",
            );
        };
        let mut command = Command::new(program);
        if mode == "--oasis7-native-bound-usage-worker-v1" {
            command
                .arg("--oasis7-native-bound-usage-worker-v1")
                .arg(self.limits.max_request_bytes.to_string())
                .arg(self.limits.max_output_bytes.to_string())
                .arg(self.limits.address_space_bytes.to_string());
        } else {
            command
                .arg("--oasis7-wasm-worker-v1")
                .arg(self.limits.max_request_bytes.to_string())
                .arg(self.limits.max_output_bytes.to_string())
                .arg(self.limits.address_space_bytes.to_string())
                .arg(mode);
        }
        command
            .stdin(stdin_file)
            .stdout(output)
            .stderr(Stdio::null())
            .env_clear();

        if mode == "usage-v1"
            && crate::prepared_worker::benchmark::catalog::dispatch(
                &mut command,
                request,
                self.limits.max_output_bytes,
            )
            && obs_prep_start.is_some()
            && crate::worker_bench::enabled()
        {
            crate::worker_bench::linux::attach_parallel(&mut command, &dir_path, open);
        }

        let cap = self.limits.address_space_bytes;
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
        let spawn_res = command.spawn();
        let prep_ns = obs_prep_start.map_or(0, |t| t.elapsed().as_nanos() as u64);
        observation::record_spawn(true, spawn_res.is_ok(), req_wire_bytes, prep_ns);
        let Ok(child) = spawn_res else {
            return fail(
                ModuleCallErrorCode::SandboxUnavailable,
                "limited worker spawn",
            );
        };
        let meta_request = ModuleCallRequest {
            module_id: short(&request.module_id),
            wasm_hash: request.wasm_hash.clone(),
            trace_id: short(&request.trace_id),
            entrypoint: String::new(),
            input: Vec::new(),
            wasm_bytes: Arc::from(&[][..]),
            limits: request.limits.clone(),
        };
        SpawnedMeteredWorkerStartV1::Spawned(SpawnedMeteredWorkerV1 {
            process: Some(child),
            directory,
            result_path,
            response_max,
            request_hash,
            meta_request,
            wall_time: Duration::from_millis(self.limits.wall_time_ms),
            started_at: Instant::now(),
            _charge: charge,
        })
    }
}

#[cfg(all(
    not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )),
    feature = "wasmtime"
))]
impl<A: CanonicalCborAllocator> BoundedWorkerSandboxV1<'_, A> {
    pub fn spawn_audited_usage_v1(
        &mut self,
        request: &ModuleCallRequest,
        _cancelled: &mut impl FnMut() -> bool,
        _work: &mut impl FnMut(u64, u64) -> bool,
    ) -> SpawnedMeteredWorkerStartV1<A::Charge> {
        SpawnedMeteredWorkerStartV1::Failed(host_fail_outcome(
            request,
            ModuleCallErrorCode::SandboxUnavailable,
            "usage worker unsupported on this platform",
        ))
    }

    pub fn spawn_replayed_usage_v1(
        &mut self,
        request: &ModuleCallRequest,
        _expected_request: [u8; 32],
        _cancelled: &mut impl FnMut() -> bool,
        _work: &mut impl FnMut(u64, u64) -> bool,
    ) -> SpawnedMeteredWorkerStartV1<A::Charge> {
        SpawnedMeteredWorkerStartV1::Failed(host_fail_outcome(
            request,
            ModuleCallErrorCode::SandboxUnavailable,
            "usage worker unsupported on this platform",
        ))
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
mod tests {
    use super::*;
    use oasis7_wasm_abi::ModuleLimits;
    use std::{
        io::Write,
        os::unix::process::ExitStatusExt,
        process::ExitStatus,
        sync::Arc,
        time::{Duration, Instant},
    };

    struct DummySink;
    impl ModuleRawOutputSinkV1 for DummySink {
        fn consume_output(&mut self, _bytes: &[u8]) -> Result<(), ModuleCallFailure> {
            panic!("unexpected success frame");
        }
    }

    #[test]
    fn read_usage_file_preserves_non_trap_vm_failure_detail_above_256_bytes() {
        let dir_path = std::env::temp_dir().join(format!(
            "oasis7-spawned-unit-{}-long-detail",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir_path);
        std::fs::create_dir_all(&dir_path).unwrap();
        let directory = SpawnTempDir(Some(dir_path.clone()));
        let result_path = dir_path.join("result");
        let long_detail = "vm-non-trap-failure-".to_owned() + &"d".repeat(330);
        assert_eq!(long_detail.len(), 350);

        {
            let mut file = std::fs::File::create(&result_path).unwrap();
            let mut header = [0u8; 9];
            header[0] = super::encode_failure(&ModuleCallErrorCode::OutOfFuel);
            header[1..].copy_from_slice(&(long_detail.len() as u64).to_be_bytes());
            file.write_all(&header).unwrap();
            file.write_all(long_detail.as_bytes()).unwrap();
            file.flush().unwrap();
        }

        let worker = SpawnedMeteredWorkerV1 {
            process: None,
            directory,
            result_path,
            response_max: 4096,
            request_hash: [0x11; 32],
            meta_request: ModuleCallRequest {
                module_id: "mod-unit".into(),
                wasm_hash: "00".repeat(32),
                trace_id: "trace-unit".into(),
                entrypoint: String::new(),
                input: Vec::new(),
                wasm_bytes: Arc::from(&[][..]),
                limits: ModuleLimits {
                    max_mem_bytes: 1 << 20,
                    max_gas: 4096,
                    max_output_bytes: 4096,
                    max_effects: 8,
                    max_emits: 8,
                    max_call_rate: 8,
                },
            },
            wall_time: Duration::from_secs(5),
            started_at: Instant::now(),
            _charge: (),
        };

        let stop = AtomicBool::new(false);
        let mut sink = DummySink;
        let outcome = worker.consume_exited_response(
            ExitStatus::from_raw(0),
            &stop,
            &mut sink,
            &mut || false,
            &mut |_, _| true,
        );
        match outcome {
            MeteredWorkerOutcomeV1::Failed(MeteredWorkerFailureV1 {
                cause: WorkerExecutionErrorV1::Vm(vm),
                trap_fuel: None,
                undelivered: None,
            }) => {
                assert_eq!(vm.code, ModuleCallErrorCode::OutOfFuel);
                assert_eq!(vm.detail.len(), 350);
                assert_eq!(vm.detail, long_detail);
            }
            other => panic!("expected Vm failure with 350-byte detail, got {other:?}"),
        }
        drop(worker);
        assert!(!dir_path.exists());
    }
}
