use super::*;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(super) enum WorkerResponseTarget<'a> {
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
pub(super) fn run_shared_response<A, T: serde::Serialize, C: FnMut() -> bool>(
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
    let obs_prep_start = observation::is_enabled().then(Instant::now);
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
    #[cfg(feature = "wasmtime")]
    let request_start =
        (mode == Some("usage-v1") && obs_prep_start.is_some() && crate::worker_bench::enabled())
            .then(Instant::now);
    #[cfg(feature = "wasmtime")]
    let input = crate::prepared_worker::benchmark::catalog::reference::RequestFile::new(
        input,
        mode == Some("usage-v1"),
    );
    let mut writer = BoundedRequestWriter {
        #[cfg(feature = "wasmtime")]
        digest_probe: input.digest_probe(),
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
    let req_wire_bytes = request_max.saturating_sub(writer.left);
    #[cfg(feature = "wasmtime")]
    writer.inner.finish(r, req_wire_bytes).map_err(|_| {
        failure(
            r,
            ModuleCallErrorCode::SandboxUnavailable,
            "worker reference projection",
        )
    })?;
    #[cfg(feature = "wasmtime")]
    if let Some(probe) = writer.digest_probe.take() {
        probe.publish(req_wire_bytes);
    }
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
    #[cfg(feature = "wasmtime")]
    let request_ns = request_start.map_or(0, |t| t.elapsed().as_nanos() as u64);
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
                .custom_flags(O_NOFOLLOW_LINUX)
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
    #[cfg(feature = "wasmtime")]
    if mode == Some("usage-v1") {
        crate::prepared_worker::benchmark::configure_child(&mut command, r, output_max);
    }
    #[cfg(feature = "wasmtime")]
    let detail = if request_start.is_some() {
        crate::worker_bench::linux::attach(&mut command, &directory.0, open)
    } else {
        None
    };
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
    #[cfg(feature = "wasmtime")]
    let spawn_start = detail.as_ref().map(|_| Instant::now());
    let spawn_res = command.spawn();
    #[cfg(feature = "wasmtime")]
    let spawn_ns = spawn_start.map_or(0, |t| t.elapsed().as_nanos() as u64);
    let prep_ns = obs_prep_start.map_or(0, |t| t.elapsed().as_nanos() as u64);
    observation::record_spawn(false, spawn_res.is_ok(), req_wire_bytes, prep_ns);
    let mut process = Process(spawn_res.map_err(|_| {
        failure(
            r,
            ModuleCallErrorCode::SandboxUnavailable,
            "limited worker spawn",
        )
    })?);
    let start = Instant::now();
    #[cfg(feature = "wasmtime")]
    let mut exit_wait_ns = 0;
    let mut resp_wire_bytes = 0u64;
    let post_spawn = (|| -> Result<Option<ModuleCallFailure>, ModuleCallFailure> {
        let status =
            loop {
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
                if let Some(status) = process.0.try_wait().map_err(|_| {
                    failure(r, ModuleCallErrorCode::SandboxUnavailable, "worker wait")
                })? {
                    break status;
                }
                std::thread::sleep(Duration::from_millis(2));
            };
        #[cfg(feature = "wasmtime")]
        if detail.is_some() {
            exit_wait_ns = start.elapsed().as_nanos() as u64;
        }
        if !status.success() {
            return Err(failure(
                r,
                ModuleCallErrorCode::SandboxUnavailable,
                "worker failed within hard limit",
            ));
        }
        let mut result = OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW_LINUX)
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
        resp_wire_bytes = metadata.len();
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
            result.read_exact(part).map_err(|_| {
                failure(r, ModuleCallErrorCode::InvalidOutput, "worker result read")
            })?;
        }
        if host.cancelled.load(Ordering::Acquire) || cancelled() {
            return Err(failure(
                r,
                ModuleCallErrorCode::Interrupted,
                "worker final cancellation",
            ));
        }
        sink.consume_output(&bytes).map(|_| None)
    })();
    let wait_ns = start.elapsed().as_nanos() as u64;
    observation::record_completion(matches!(post_spawn, Ok(None)), resp_wire_bytes, 0, wait_ns);
    #[cfg(feature = "wasmtime")]
    if matches!(post_spawn, Ok(None))
        && let Some(file) = detail
    {
        let _ = crate::worker_bench::linux::collect(
            file,
            request_ns,
            spawn_ns,
            prep_ns,
            exit_wait_ns,
            wait_ns,
        );
    }
    post_spawn
}
