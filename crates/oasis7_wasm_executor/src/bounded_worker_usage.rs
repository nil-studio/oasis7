//! Opt-in metered transport. Reuses the existing process admission and
//! response path; the legacy Worker protocol remains unchanged.
use super::*;
use crate::worker_usage_frame::{
    USAGE_PREFIX_BYTES_V1, UsageBodyErrorV1, VerifiedUsageFrameV1, read_verified_usage_body_v1,
    usage_body_len_v1, write_usage_body_v1,
};
use sha2::{Digest, Sha256};

#[path = "bounded_worker_trap.rs"]
mod trap;
pub(super) use trap::TRAP_TAG;

pub(super) struct UsageReceiver<'a> {
    pub(super) request: &'a ModuleCallRequest,
    pub(super) sink: &'a mut dyn ModuleRawOutputSinkV1,
    pub(super) expected_request: Option<[u8; 32]>,
    pub(super) verified: Option<VerifiedUsageFrameV1>,
    pub(super) trap_fuel: Option<TrapFuelObservationV1>,
}

pub(super) trait ReceiveUsage {
    fn check_request(
        &self,
        actual: Option<[u8; 32]>,
        cancelled: &mut dyn FnMut() -> bool,
        work: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<(), ModuleCallFailure>;

    fn receive_trap(
        &mut self,
        input: &mut std::fs::File,
        length: u64,
        hash: [u8; 32],
        cancelled: &mut dyn FnMut() -> bool,
        work: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<ModuleCallFailure, ModuleCallFailure>;

    fn receive(
        &mut self,
        input: &mut std::fs::File,
        length: u64,
        hash: [u8; 32],
        cancelled: &mut dyn FnMut() -> bool,
        work: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<(), ModuleCallFailure>;
}

impl ReceiveUsage for UsageReceiver<'_> {
    fn check_request(
        &self,
        actual: Option<[u8; 32]>,
        cancelled: &mut dyn FnMut() -> bool,
        work: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<(), ModuleCallFailure> {
        let Some(expected) = self.expected_request else {
            // The last encoding or digest charge can request cancellation
            // even when it admits the work. Check before resolving the image.
            if cancelled() {
                return Err(failure(
                    self.request,
                    ModuleCallErrorCode::Interrupted,
                    "worker request cancelled",
                ));
            }
            return Ok(());
        };
        if cancelled() || !work(1, 32) || cancelled() {
            return Err(failure(
                self.request,
                ModuleCallErrorCode::Interrupted,
                "worker replay request admission",
            ));
        }
        if actual != Some(expected) {
            return Err(failure(
                self.request,
                ModuleCallErrorCode::SandboxUnavailable,
                "worker replay request mismatch",
            ));
        }
        Ok(())
    }

    fn receive_trap(
        &mut self,
        input: &mut std::fs::File,
        length: u64,
        hash: [u8; 32],
        cancelled: &mut dyn FnMut() -> bool,
        work: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<ModuleCallFailure, ModuleCallFailure> {
        trap::receive(self, input, length, hash, cancelled, work)
    }

    fn receive(
        &mut self,
        input: &mut std::fs::File,
        length: u64,
        hash: [u8; 32],
        cancelled: &mut dyn FnMut() -> bool,
        work: &mut dyn FnMut(u64, u64) -> bool,
    ) -> Result<(), ModuleCallFailure> {
        let request = self.request;
        let count = length
            .checked_sub(USAGE_PREFIX_BYTES_V1 as u64)
            .filter(|count| *count <= request.limits.max_output_bytes)
            .and_then(|count| usize::try_from(count).ok())
            .ok_or_else(|| failure(request, ModuleCallErrorCode::InvalidOutput, "usage length"))?;
        if cancelled() || !work(1, count as u64) {
            return Err(failure(
                request,
                ModuleCallErrorCode::Interrupted,
                "usage buffer work",
            ));
        }
        let mut output = Vec::new();
        output.try_reserve_exact(count).map_err(|_| {
            failure(
                request,
                ModuleCallErrorCode::SandboxUnavailable,
                "usage buffer allocation",
            )
        })?;
        output.resize(count, 0);
        let frame = read_verified_usage_body_v1(
            input,
            length,
            hash,
            request.limits.max_gas,
            request.limits.max_output_bytes,
            &mut output,
            |bytes| !cancelled() && work(1, bytes),
        )
        .map_err(|error| {
            let code = if matches!(error, UsageBodyErrorV1::Interrupted) {
                ModuleCallErrorCode::Interrupted
            } else {
                ModuleCallErrorCode::InvalidOutput
            };
            failure(request, code, "invalid or interrupted usage body")
        })?;
        let usage = frame.usage;
        if usage.fuel_used < usage.fuel_limit {
            self.verified = Some(frame);
        }
        if cancelled() || !work(1, 0) {
            return Err(failure(
                request,
                ModuleCallErrorCode::Interrupted,
                "invalid or interrupted usage body",
            ));
        }
        // The final admission callback may itself observe a stop request.
        // Check both sources before classifying saturation or exposing bytes.
        if cancelled() {
            return Err(failure(
                request,
                ModuleCallErrorCode::Interrupted,
                "usage final cancellation",
            ));
        }
        // #9410: zero remaining Store fuel can describe a successful
        // but saturated measurement. It is not sufficient evidence of
        // exact logical usage for the new rule-plan settlement path.
        // Preserve the legacy worker path; refuse before any publication.
        if usage.fuel_used == usage.fuel_limit {
            return Err(failure(
                request,
                ModuleCallErrorCode::SandboxUnavailable,
                "saturated fuel usage evidence",
            ));
        }
        self.sink.consume_output(&output)?;
        observation::record_fuel(usage.fuel_used);
        Ok(())
    }
}

impl<A: CanonicalCborAllocator> BoundedWorkerSandboxV1<'_, A> {
    /// Explicit opt-in. No fixture-path or in-process fallback.
    /// A saturated successful Store measurement is a host evidence failure,
    /// not a VM trap, and is rejected before the sink is called.
    pub fn call_to_audited_usage_v1(
        &mut self,
        request: &ModuleCallRequest,
        sink: &mut dyn ModuleRawOutputSinkV1,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> MeteredWorkerOutcomeV1 {
        self.audited_usage(request, None, sink, cancelled, work)
    }

    /// Compare the original metered request before launching a replay worker.
    /// The digest covers the exact wire bytes, including any native descriptor.
    /// The host must independently authorize replay and verify the returned frame.
    pub fn call_to_replayed_usage_v1(
        &mut self,
        request: &ModuleCallRequest,
        expected_request: [u8; 32],
        sink: &mut dyn ModuleRawOutputSinkV1,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> MeteredWorkerOutcomeV1 {
        self.audited_usage(request, Some(expected_request), sink, cancelled, work)
    }

    fn audited_usage(
        &mut self,
        request: &ModuleCallRequest,
        expected_request: Option<[u8; 32]>,
        sink: &mut dyn ModuleRawOutputSinkV1,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> MeteredWorkerOutcomeV1 {
        let mut receiver = UsageReceiver {
            expected_request,
            request,
            sink,
            verified: None,
            trap_fuel: None,
        };
        let cause = match self.run_usage_worker(request, &mut receiver, cancelled, work) {
            Ok(frame) => return MeteredWorkerOutcomeV1::Delivered(frame),
            Err(cause) => cause,
        };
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

    fn run_usage_worker(
        &mut self,
        request: &ModuleCallRequest,
        receiver: &mut UsageReceiver<'_>,
        cancelled: &mut impl FnMut() -> bool,
        work: &mut impl FnMut(u64, u64) -> bool,
    ) -> Result<VerifiedUsageFrameV1, WorkerExecutionErrorV1> {
        if !work(
            4,
            (4096 + request.module_id.len().min(256) + request.trace_id.len().min(256)) as u64,
        ) {
            return Err(host_failure(failure(
                request,
                ModuleCallErrorCode::Interrupted,
                "usage admission",
            )));
        }
        if request.limits.max_gas == 0 {
            return Err(host_failure(failure(
                request,
                ModuleCallErrorCode::SandboxUnavailable,
                "usage requires explicit fuel",
            )));
        }
        if !matches!(
            self.executable,
            WorkerExecutableV1::SealedFd(_) | WorkerExecutableV1::NativeBoundSealedFd { .. }
        ) {
            return Err(host_failure(failure(
                request,
                ModuleCallErrorCode::SandboxUnavailable,
                "usage requires sealed executable",
            )));
        }
        let _charge = self
            .admit_component(request, USAGE_PREFIX_BYTES_V1 as u64, cancelled, work)
            .map_err(host_failure)?;
        let protocol = |mode| WorkerProtocolV1 {
            mode: Some(mode),
            request_max: self.limits.max_request_bytes,
            output_max: self.limits.max_output_bytes,
        };
        let outcome = match &self.executable {
            WorkerExecutableV1::NativeBoundSealedFd { descriptor, .. } => {
                if descriptor.is_empty() || descriptor.len() > 1 << 20 {
                    return Err(host_failure(failure(
                        request,
                        ModuleCallErrorCode::SandboxUnavailable,
                        "native-bound descriptor limit",
                    )));
                }
                run_shared_response(
                    self,
                    request,
                    &native_bound::NativeBoundRequestV1 {
                        request,
                        descriptor,
                    },
                    WorkerResponseTarget::Usage(receiver),
                    protocol("--oasis7-native-bound-usage-worker-v1"),
                    cancelled,
                    work,
                )
            }
            WorkerExecutableV1::SealedFd(_) => run_shared_response(
                self,
                request,
                request,
                WorkerResponseTarget::Usage(receiver),
                protocol("usage-v1"),
                cancelled,
                work,
            ),
            WorkerExecutableV1::FixturePath(_) => unreachable!("sealed executable checked above"),
        };
        match outcome {
            Ok(None) => receiver.verified.ok_or_else(|| {
                host_failure(failure(
                    request,
                    ModuleCallErrorCode::InvalidOutput,
                    "missing usage",
                ))
            }),
            Ok(Some(vm)) => Err(WorkerExecutionErrorV1::Vm(vm)),
            Err(error) => Err(host_failure(error)),
        }
    }
}

pub(super) fn child_unbound_usage(
    bytes: &[u8],
    request_max: u64,
    output_max: u64,
) -> Result<(), &'static str> {
    crate::worker_bench::mark(crate::worker_bench::READ);
    let mut request: ModuleCallRequest =
        serde_cbor::from_slice(bytes).map_err(|_| "usage request decode")?;
    if request.module_id.len() > 256
        || request.trace_id.len() > 256
        || request.entrypoint.len() > 256
        || request.wasm_hash.len() != 64
        || request.limits.max_output_bytes > output_max
    {
        return Err("usage request limits");
    }
    let restored = crate::prepared_worker::benchmark::catalog::reference::logical_request(
        &mut request,
        output_max,
        request_max,
    )?;
    let bytes = restored.as_deref().unwrap_or(bytes);
    crate::worker_bench::mark(crate::worker_bench::DECODE);
    let executor = match crate::prepared_worker::benchmark::load(&request, output_max)? {
        Some(prepared) => prepared,
        None => crate::WasmExecutor::new_for_bounded_worker_v1(crate::WasmExecutorConfig {
            max_fuel: request.limits.max_gas,
            max_mem_bytes: request.limits.max_mem_bytes,
            max_output_bytes: output_max,
            max_call_ms: 60_000,
            max_cache_entries: 1,
            compiled_cache_dir: None,
            ..crate::WasmExecutorConfig::default()
        })
        .map_err(|_| "usage worker engine init")?,
    };
    crate::worker_bench::mark(crate::worker_bench::ENGINE);
    child_measured_call(&executor, &request, bytes, output_max, || Ok(()))
}

/// Native-bound callers provide their mandatory post-execution verifier.
/// No result frame is written before that verifier succeeds.
pub(super) fn child_measured_call(
    executor: &crate::WasmExecutor,
    request: &ModuleCallRequest,
    request_bytes: &[u8],
    output_max: u64,
    after: impl FnOnce() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let mut output = Vec::new();
    let mut trap_fuel = None;
    let result = executor.call_with_observed_usage_v1(request, &mut trap_fuel, |bytes| {
        if bytes.len() as u64 > output_max {
            return Err(failure(
                request,
                ModuleCallErrorCode::OutputTooLarge,
                "usage output bound",
            ));
        }
        output.try_reserve_exact(bytes.len()).map_err(|_| {
            failure(
                request,
                ModuleCallErrorCode::SandboxUnavailable,
                "usage child output allocation",
            )
        })?;
        output.extend_from_slice(bytes);
        Ok(())
    });
    after()?;
    crate::worker_bench::mark(crate::worker_bench::VM);
    match result {
        Ok(((), usage)) => {
            let hash = Sha256::digest(request_bytes).into();
            let length = usage_body_len_v1(usage.output_bytes).map_err(|_| "usage length")?;
            let mut writer = std::io::stdout().lock();
            writer.write_all(&[0]).map_err(|_| "usage output header")?;
            writer
                .write_all(&length.to_be_bytes())
                .map_err(|_| "usage output length")?;
            write_usage_body_v1(&mut writer, hash, &output, usage).map_err(|_| "usage output")?;
            writer.flush().map_err(|_| "usage output flush")?;
            crate::worker_bench::finish();
            Ok(())
        }
        Err(WorkerExecutionErrorV1::Host(_)) => Err("usage worker host failure"),
        Err(WorkerExecutionErrorV1::Vm(error)) => {
            if !output.is_empty() {
                return Err("usage worker partial output failure");
            }
            if let Some(used) = trap_fuel
                && error.code == ModuleCallErrorCode::Trap
                && error.detail.len() <= trap::MAX_DETAIL
            {
                return trap::write(
                    Sha256::digest(request_bytes).into(),
                    request.limits.max_gas,
                    used,
                    error.detail.as_bytes(),
                );
            }
            let mut length = error.detail.len().min(4096);
            while !error.detail.is_char_boundary(length) {
                length -= 1;
            }
            native_bound::write_native_response(
                encode_failure(&error.code),
                &error.detail.as_bytes()[..length],
            )
        }
    }
}

#[test]
fn metered_native_rejection_precedes_success_and_trap_frames() {
    // This is a rejection-only probe. Authorization belongs to the binary.
    struct Reject {
        deny_before: bool,
        calls: Vec<&'static str>,
    }
    impl NativeEnvironmentVerifierV1 for Reject {
        type Guard = u8;
        fn before(&mut self, descriptor: &[u8]) -> Result<u8, &'static str> {
            assert_eq!(descriptor, &[19]);
            self.calls.push("before");
            if self.deny_before {
                return Err("preflight refused");
            }
            Ok(descriptor[0])
        }
        fn after(&mut self, descriptor: &[u8], guard: &u8) -> Result<(), &'static str> {
            assert_eq!(descriptor, &[*guard]);
            self.calls.push("after");
            Err("postflight refused")
        }
    }

    for body in ["i32.const 16 i32.const 1", "unreachable"] {
        let wasm = wat::parse_str(format!(
            r#"(module (memory (export "memory") 1) (data (i32.const 16) "\a0")
            (func (export "alloc") (param i32) (result i32) i32.const 1024)
            (func (export "call") (param i32 i32) (result i32 i32) {body}))"#
        ))
        .unwrap();
        let request = ModuleCallRequest {
            module_id: "native-check".into(),
            wasm_hash: Sha256::digest(&wasm)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            trace_id: "native-check-1".into(),
            entrypoint: "call".into(),
            input: vec![0xa0],
            wasm_bytes: wasm.into(),
            limits: oasis7_wasm_abi::ModuleLimits {
                max_mem_bytes: 1 << 20,
                max_gas: 1024,
                max_output_bytes: 4096,
                ..Default::default()
            },
        };
        let bytes = serde_cbor::to_vec(&native_bound::NativeBoundRequestV1 {
            request: &request,
            descriptor: &[19],
        })
        .unwrap();
        let mut probe = Reject {
            deny_before: true,
            calls: Vec::new(),
        };
        let run = |probe: &mut Reject| native_bound::child_call(&bytes, 4096, probe, true);
        assert_eq!(run(&mut probe), Err("preflight refused"));
        assert_eq!(probe.calls, ["before"]);
        probe.calls.clear();
        probe.deny_before = false;
        assert_eq!(run(&mut probe), Err("postflight refused"));
        assert_eq!(probe.calls, ["before", "after"]);
    }
}
