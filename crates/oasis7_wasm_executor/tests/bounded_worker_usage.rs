//! Real-process checks for the opt-in usage protocol (not production native authority).
#![cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]

use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamError, ModuleCallErrorCode, ModuleCallFailure,
    ModuleCallRequest, ModuleLimits, module_raw_output::ModuleRawOutputSinkV1,
};
use oasis7_wasm_executor::bounded_worker::{
    BoundedWorkerSandboxV1, MeteredWorkerFailureV1, MeteredWorkerOutcomeV1, WorkerExecutableV1,
    WorkerExecutionErrorV1, WorkerLimitsV1,
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    os::fd::{AsRawFd, FromRawFd},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

fn expect_failure(outcome: MeteredWorkerOutcomeV1) -> MeteredWorkerFailureV1 {
    match outcome {
        MeteredWorkerOutcomeV1::Failed(failure) => failure,
        MeteredWorkerOutcomeV1::Delivered(_) => panic!("unexpected success receipt"),
    }
}

struct Pool {
    used: AtomicUsize,
    limit: usize,
}
struct Charge<'a>(&'a Pool, usize);
impl Drop for Charge<'_> {
    fn drop(&mut self) {
        self.0.used.fetch_sub(self.1, Ordering::AcqRel);
    }
}
struct Allocator<'a>(&'a Pool);
impl<'a> CanonicalCborAllocator for Allocator<'a> {
    type Charge = Charge<'a>;
    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        self.0
            .used
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                n.checked_add(bytes).filter(|n| *n <= self.0.limit)
            })
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("usage fixture pool"))?;
        Ok(Charge(self.0, bytes))
    }
}

#[derive(Default)]
struct Sink {
    bytes: Vec<u8>,
    calls: usize,
}
impl ModuleRawOutputSinkV1 for Sink {
    fn consume_output(&mut self, bytes: &[u8]) -> Result<(), ModuleCallFailure> {
        self.calls += 1;
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
}

struct RejectSink {
    calls: usize,
    failure: ModuleCallFailure,
}

impl ModuleRawOutputSinkV1 for RejectSink {
    fn consume_output(&mut self, _bytes: &[u8]) -> Result<(), ModuleCallFailure> {
        self.calls += 1;
        Err(self.failure.clone())
    }
}

fn executable() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_oasis7-wasm-worker"))
}

fn sealed_fixture<'a>(allocator: &Allocator<'a>) -> (File, Charge<'a>) {
    use std::io::Write;
    unsafe extern "C" {
        fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    let mut source = File::open(executable()).unwrap();
    let length = source.metadata().unwrap().len();
    let charge = allocator
        .reserve(usize::try_from(length).unwrap().checked_add(4096).unwrap())
        .unwrap();
    // SAFETY: fixed C string and Linux memfd flags, identical to the existing worker fixture.
    let fd = unsafe { memfd_create(c"oasis7-usage-fixture".as_ptr(), 3) };
    assert!(fd >= 0);
    // SAFETY: successful memfd_create transfers ownership.
    let mut file = unsafe { File::from_raw_fd(fd) };
    assert_eq!(std::io::copy(&mut source, &mut file).unwrap(), length);
    // SAFETY: owned FD; require all four seals.
    assert_eq!(unsafe { fcntl(file.as_raw_fd(), 1033, 15) }, 0);
    assert_bounded_worker_usage_err(
        &file.write_all(b"cannot mutate"),
        "file.write_all(b\"cannot mutate\")",
    );
    (file, charge)
}

fn request(infinite: bool) -> ModuleCallRequest {
    let body = if infinite {
        "(loop $again br $again) i32.const 16 i32.const 1"
    } else {
        "i32.const 16 i32.const 1"
    };
    request_with_body(body)
}

fn request_with_body(body: &str) -> ModuleCallRequest {
    let wasm = wat::parse_str(format!(
        r#"(module (memory (export "memory") 1) (data (i32.const 16) "\a0")
        (func (export "alloc") (param i32) (result i32) i32.const 1024)
        (func (export "call") (param i32 i32) (result i32 i32) {body}))"#
    ))
    .unwrap();
    ModuleCallRequest {
        module_id: "usage-fixture".into(),
        wasm_hash: Sha256::digest(&wasm)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        trace_id: "usage-process".into(),
        entrypoint: "call".into(),
        input: vec![0xa0],
        wasm_bytes: Arc::from(wasm),
        limits: ModuleLimits {
            max_mem_bytes: 1 << 20,
            max_gas: 1024,
            max_output_bytes: 4096,
            max_effects: 1,
            max_emits: 1,
            max_call_rate: 1,
        },
    }
}

#[test]
fn actual_sealed_worker_binds_usage_and_preserves_rejection_paths() {
    let executable_fee = usize::try_from(std::fs::metadata(executable()).unwrap().len())
        .unwrap()
        .checked_add(4096)
        .unwrap();
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: executable_fee.checked_add(600 << 20).unwrap(),
    };
    let allocator = Allocator(&pool);
    let (file, charge) = sealed_fixture(&allocator);
    let reserved = pool.used.load(Ordering::Acquire);
    let stop = AtomicBool::new(false);
    let mut worker = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::SealedFd(&file),
        allocator: &allocator,
        limits: replay_limits(),
        cancelled: &stop,
    };
    let req = request(false);
    let mut first = Sink::default();
    let actual = worker
        .call_to_typed_with_usage_v1(&req, &mut first, &mut || false, &mut |_, _| true)
        .unwrap();
    assert_eq!(first.calls, 1);
    assert_eq!(first.bytes, [0xa0]);
    assert_eq!(actual.fuel_limit, 1024);
    assert!(actual.fuel_used > 0 && actual.fuel_used < actual.fuel_limit);
    assert_eq!(actual.output_bytes, 1);
    assert_eq!(pool.used.load(Ordering::Acquire), reserved);
    // Replay must compare the actual request and raw result, even when
    // two invocations have identical fuel and byte counts.
    let mut observe = |request: &ModuleCallRequest| {
        let mut sink = Sink::default();
        let outcome =
            worker.call_to_audited_usage_v1(request, &mut sink, &mut || false, &mut |_, _| true);
        let MeteredWorkerOutcomeV1::Delivered(frame) = outcome else {
            panic!("expected verified usage");
        };
        let expected: [u8; 32] = Sha256::digest(serde_cbor::to_vec(request).unwrap()).into();
        let digest: [u8; 32] = Sha256::digest(&sink.bytes).into();
        assert_eq!(sink.calls, 1);
        assert_eq!(frame.request_sha256, expected);
        assert_eq!(frame.output_sha256, digest);
        assert_eq!(frame.usage, actual);
        assert_eq!(pool.used.load(Ordering::Acquire), reserved);
        (frame, sink.bytes)
    };
    let (delivered, bytes) = observe(&req);
    assert_eq!(bytes, first.bytes);
    assert_eq!(observe(&req).0, delivered);
    let mut retraced = req.clone();
    retraced.trace_id = "usage-replay".into();
    let (changed, _) = observe(&retraced);
    assert_ne!(changed.request_sha256, delivered.request_sha256);
    assert_eq!(changed.output_sha256, delivered.output_sha256);
    let (other, bytes) = observe(&request_with_body("i32.const 17 i32.const 1"));
    assert_eq!(bytes, [0]);
    assert_ne!(other.request_sha256, delivered.request_sha256);
    assert_ne!(other.output_sha256, delivered.output_sha256);

    // The measured Store usage must not be replaced with the fuel limit.
    // The fixture ignores its input; a larger explicit limit and a distinct
    // request trace must not change the execution's actual instruction cost.
    let mut higher_limit = req.clone();
    higher_limit.limits.max_gas = req.limits.max_gas * 2;
    higher_limit.trace_id = "usage-process-higher-limit".into();
    let mut higher_sink = Sink::default();
    let higher = worker
        .call_to_typed_with_usage_v1(
            &higher_limit,
            &mut higher_sink,
            &mut || false,
            &mut |_, _| true,
        )
        .unwrap();
    assert_eq!(higher.fuel_limit, higher_limit.limits.max_gas);
    assert_eq!(higher.fuel_used, actual.fuel_used);
    assert_eq!(higher.output_bytes, actual.output_bytes);
    assert_eq!(higher_sink.calls, 1);
    assert_eq!(higher_sink.bytes, first.bytes);
    assert_eq!(pool.used.load(Ordering::Acquire), reserved);
    // #9410: do not admit saturated Store measurements as exact usage.
    // CI 49238468195 observed successful execution at both 8 and 7 fuel
    // after an 8-unit high-headroom measurement of this finite guest.
    assert!(actual.fuel_used > 1);
    for gas in [actual.fuel_used, actual.fuel_used - 1] {
        let mut boundary = req.clone();
        boundary.trace_id = format!("usage-process-boundary-{gas}");
        boundary.limits.max_gas = gas;
        let mut output = Sink::default();
        let result =
            worker
                .call_to_audited_usage_v1(&boundary, &mut output, &mut || false, &mut |_, _| true);
        let failure = expect_failure(result);
        assert!(failure.undelivered.is_none());
        assert!(failure.trap_fuel.is_none());
        match failure.cause {
            WorkerExecutionErrorV1::Host(error) => {
                let error = error.legacy_failure();
                assert_eq!(error.code, ModuleCallErrorCode::SandboxUnavailable);
                assert_eq!(error.detail, "saturated fuel usage evidence");
                assert_eq!(error.module_id, boundary.module_id);
                assert_eq!(error.trace_id, boundary.trace_id);
            }
            WorkerExecutionErrorV1::Vm(error) => {
                assert!(gas < actual.fuel_used);
                assert_eq!(error.code, ModuleCallErrorCode::OutOfFuel);
                assert_eq!(error.module_id, boundary.module_id);
                assert_eq!(error.trace_id, boundary.trace_id);
            }
        }
        assert_eq!(output.calls, 0);
        assert!(output.bytes.is_empty());
        assert_eq!(pool.used.load(Ordering::Acquire), reserved);
    }

    // Request cancellation inside the final admission callback, after the
    // usage prefix, single output byte and validation pass. Neither a typed
    // receipt nor raw bytes may escape, even when admission itself succeeds.
    let expected_audit = oasis7_wasm_executor::bounded_worker::UndeliveredUsageV1 {
        request_sha256: delivered.request_sha256,
        output_sha256: delivered.output_sha256,
        fuel_limit: actual.fuel_limit,
        fuel_used: actual.fuel_used,
        output_bytes: actual.output_bytes,
    };
    // A saturated successful frame can also reach this final callback.
    // Cancellation must still win, without an exact usage observation.
    let mut saturated = req.clone();
    saturated.limits.max_gas = actual.fuel_used;
    for (request, atomic_stop, audit) in [
        (&req, false, Some(expected_audit)),
        (&req, true, Some(expected_audit)),
        (&saturated, false, None),
        (&saturated, true, None),
    ] {
        let mut output = Sink::default();
        let local_stop = std::cell::Cell::new(false);
        let mut final_polls = 0;
        let mut recent = [0_u64; 4];
        let result = worker.call_to_audited_usage_v1(
            request,
            &mut output,
            &mut || local_stop.get(),
            &mut |visits, bytes| {
                recent.rotate_left(1);
                recent[3] = bytes;
                // V1 usage prefix, payload read, digest pass, final admission.
                if visits == 1 && recent == [89, 1, 1, 0] {
                    final_polls += 1;
                    if atomic_stop {
                        stop.store(true, Ordering::Release);
                    } else {
                        local_stop.set(true);
                    }
                }
                true
            },
        );
        assert_eq!(final_polls, 1);
        assert_eq!(stop.swap(false, Ordering::AcqRel), atomic_stop);
        assert_eq!(local_stop.get(), !atomic_stop);
        let failure = expect_failure(result);
        assert_eq!(failure.undelivered, audit);
        assert!(failure.trap_fuel.is_none());
        let WorkerExecutionErrorV1::Host(error) = failure.cause else {
            panic!("expected host cancellation before usage publication");
        };
        let error = error.legacy_failure();
        assert_eq!(error.code, ModuleCallErrorCode::Interrupted);
        assert_eq!(error.detail, "usage final cancellation");
        assert_eq!(output.calls, 0);
        assert!(output.bytes.is_empty());
        assert_eq!(pool.used.load(Ordering::Acquire), reserved);
    }

    // A refusal at the last work poll occurs after frame verification.
    // Earlier refusals must never yield the same audit observation.
    for final_poll in [false, true] {
        let mut output = Sink::default();
        let mut recent = [0_u64; 4];
        let mut refused_work = false;
        let result =
            worker.call_to_audited_usage_v1(&req, &mut output, &mut || false, &mut |_, bytes| {
                recent.rotate_left(1);
                recent[3] = bytes;
                refused_work = if final_poll {
                    recent == [89, 1, 1, 0]
                } else {
                    recent[1..] == [89, 1, 1]
                };
                !refused_work
            });
        let failure = expect_failure(result);
        assert!(refused_work);
        assert_eq!(failure.undelivered, final_poll.then_some(expected_audit));
        let WorkerExecutionErrorV1::Host(error) = failure.cause else {
            panic!("expected a work admission refusal");
        };
        assert_eq!(
            error.legacy_failure().code,
            ModuleCallErrorCode::Interrupted
        );
        assert_eq!(output.calls, 0);
        assert!(output.bytes.is_empty());
        assert_eq!(pool.used.load(Ordering::Acquire), reserved);
    }

    // The ordinary path does not consume the new metering evidence.
    let mut boundary = req.clone();
    boundary.limits.max_gas = actual.fuel_used;
    let mut ordinary = Sink::default();
    worker.call_to_typed_v1(&boundary, &mut ordinary).unwrap();
    assert_eq!(ordinary.calls, 1);
    assert_eq!(ordinary.bytes, first.bytes);
    assert_eq!(pool.used.load(Ordering::Acquire), reserved);

    let mut legacy = Sink::default();
    worker.call_to_typed_v1(&req, &mut legacy).unwrap();
    assert_eq!(legacy.bytes, first.bytes);

    let mut refused = Sink::default();
    assert!(matches!(
        worker.call_to_typed_with_usage_v1(
            &request(true),
            &mut refused,
            &mut || false,
            &mut |_, _| true
        ),
        Err(WorkerExecutionErrorV1::Vm(ModuleCallFailure {
            code: ModuleCallErrorCode::OutOfFuel,
            ..
        }))
    ));
    assert_eq!(refused.calls, 0);
    assert!(matches!(
        worker.call_to_typed_with_usage_v1(&req, &mut refused, &mut || true, &mut |_, _| true),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert!(matches!(
        worker.call_to_typed_with_usage_v1(&req, &mut refused, &mut || false, &mut |_, _| false),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert_eq!(pool.used.load(Ordering::Acquire), reserved);

    // Host sink refusal must not be returned as a successful usage receipt.
    // Subsequent calls still start with fresh invocation resources.
    let mut rejected = RejectSink {
        calls: 0,
        failure: ModuleCallFailure {
            module_id: req.module_id.clone(),
            trace_id: req.trace_id.clone(),
            code: ModuleCallErrorCode::Interrupted,
            detail: "fixture sink refusal".into(),
        },
    };
    assert!(matches!(
        worker.call_to_typed_with_usage_v1(&req, &mut rejected, &mut || false, &mut |_, _| true),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert_eq!(rejected.calls, 1);
    let result =
        worker.call_to_audited_usage_v1(&req, &mut rejected, &mut || false, &mut |_, _| true);
    let rejected_audit = expect_failure(result);
    assert_eq!(rejected_audit.undelivered, Some(expected_audit));
    assert!(matches!(
        rejected_audit.cause,
        WorkerExecutionErrorV1::Host(_)
    ));
    assert_eq!(rejected.calls, 2);

    // Observe a real VM trap with headroom in fresh children. Replay once
    // and then change only the invocation identity.
    let mut trapped = request_with_body("unreachable");
    let mut previous: Option<oasis7_wasm_executor::bounded_worker::TrapFuelObservationV1> = None;
    for index in 0..3 {
        if index == 2 {
            trapped.trace_id = "new-attempt".into();
        }
        let result =
            worker
                .call_to_audited_usage_v1(&trapped, &mut refused, &mut || false, &mut |_, _| true);
        let failure = expect_failure(result);
        let WorkerExecutionErrorV1::Vm(error) = failure.cause else {
            panic!("expected an actual VM trap");
        };
        assert_eq!(error.code, ModuleCallErrorCode::Trap);
        assert_eq!(error.trace_id, trapped.trace_id);
        assert!(failure.undelivered.is_none());
        let observation = failure.trap_fuel.unwrap();
        let hash: [u8; 32] = Sha256::digest(serde_cbor::to_vec(&trapped).unwrap()).into();
        assert_eq!(observation.request_sha256, hash);
        assert_eq!(observation.fuel_limit, trapped.limits.max_gas);
        assert!((1..observation.fuel_limit).contains(&observation.fuel_used));
        if index == 1 {
            assert_eq!(previous, Some(observation));
        } else if index == 2 {
            assert_ne!(previous, Some(observation));
            assert_eq!(previous.unwrap().fuel_used, observation.fuel_used);
        }
        previous = Some(observation);
        assert_eq!(refused.calls, 0);
        assert_eq!(pool.used.load(Ordering::Acquire), reserved);
    }

    // An implicit trap can leave buffered costs invisible to the Store.
    // Audit the observed delta only. Never infer a precise instruction cost.
    let implicit = request_with_body("i32.const 1 i32.const 0 i32.div_u i32.const 1");
    let result =
        worker.call_to_audited_usage_v1(&implicit, &mut refused, &mut || false, &mut |_, _| true);
    let failure = expect_failure(result);
    let WorkerExecutionErrorV1::Vm(error) = failure.cause else {
        panic!("expected an integer division trap");
    };
    assert_eq!(error.code, ModuleCallErrorCode::Trap);
    let observed = failure.trap_fuel.unwrap();
    let hash: [u8; 32] = Sha256::digest(serde_cbor::to_vec(&implicit).unwrap()).into();
    assert_eq!(observed.request_sha256, hash);
    assert_eq!(observed.fuel_limit, implicit.limits.max_gas);
    assert!(observed.fuel_used < observed.fuel_limit);
    assert!(failure.undelivered.is_none());
    assert_eq!(refused.calls, 0);
    assert_eq!(pool.used.load(Ordering::Acquire), reserved);

    // Cancellation at the final trap verification callback must supersede
    // the VM classification and withhold the observation.
    let mut trap_passes = 0;
    let mut on_trap = |visits, _| {
        if visits == 2 {
            trap_passes += 1;
            if trap_passes == 2 {
                stop.store(true, Ordering::Release);
            }
        }
        true
    };
    let result =
        worker.call_to_audited_usage_v1(&trapped, &mut refused, &mut || false, &mut on_trap);
    assert!(stop.swap(false, Ordering::AcqRel));
    assert_eq!(trap_passes, 2);
    let cancelled = expect_failure(result);
    let WorkerExecutionErrorV1::Host(error) = cancelled.cause else {
        panic!("expected host interruption");
    };
    assert_eq!(
        error.legacy_failure().code,
        ModuleCallErrorCode::Interrupted
    );
    assert!(cancelled.trap_fuel.is_none());
    assert!(cancelled.undelivered.is_none());
    assert_eq!(refused.calls, 0);
    assert_eq!(pool.used.load(Ordering::Acquire), reserved);

    // A different attempt cannot inherit the previous verified frame.
    let result = worker.call_to_audited_usage_v1(
        &request(true),
        &mut refused,
        &mut || false,
        &mut |_, _| true,
    );
    let failed_vm = expect_failure(result);
    assert!(matches!(failed_vm.cause, WorkerExecutionErrorV1::Vm(_)));
    assert!(failed_vm.undelivered.is_none());
    assert!(failed_vm.trap_fuel.is_none());
    let result =
        worker.call_to_audited_usage_v1(&req, &mut refused, &mut || false, &mut |_, _| false);
    let denied = expect_failure(result);
    assert!(matches!(denied.cause, WorkerExecutionErrorV1::Host(_)));
    assert!(denied.undelivered.is_none());
    assert!(denied.trap_fuel.is_none());
    assert_eq!(refused.calls, 0);
    assert_eq!(pool.used.load(Ordering::Acquire), reserved);

    let mut no_fuel = req.clone();
    no_fuel.limits.max_gas = 0;
    assert!(matches!(
        worker.call_to_typed_with_usage_v1(&no_fuel, &mut refused, &mut || false, &mut |_, _| true),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert_eq!(refused.calls, 0);
    assert_eq!(pool.used.load(Ordering::Acquire), reserved);

    let mut recovered = Sink::default();
    let receipt = worker
        .call_to_typed_with_usage_v1(&req, &mut recovered, &mut || false, &mut |_, _| true)
        .unwrap();
    assert_eq!(receipt, actual);
    assert_eq!(recovered.calls, 1);
    assert_eq!(recovered.bytes, first.bytes);
    assert_eq!(pool.used.load(Ordering::Acquire), reserved);

    // The fixture executable lacks the production native verifier. Its
    // native-bound mode must fail closed, never substitute unbound execution.
    worker.executable = WorkerExecutableV1::NativeBoundSealedFd {
        file: &file,
        descriptor: b"invalid native descriptor",
    };
    assert!(matches!(
        worker.call_to_typed_with_usage_v1(&req, &mut refused, &mut || false, &mut |_, _| true),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    worker.executable = WorkerExecutableV1::FixturePath(executable());
    assert!(matches!(
        worker.call_to_typed_with_usage_v1(&req, &mut refused, &mut || false, &mut |_, _| true),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert_eq!(refused.calls, 0);
    assert_eq!(pool.used.load(Ordering::Acquire), reserved);
    drop(file);
    drop(charge);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

fn replay_limits() -> WorkerLimitsV1 {
    WorkerLimitsV1 {
        address_space_bytes: 512 << 20,
        max_request_bytes: 1 << 20,
        max_output_bytes: 4096,
        wall_time_ms: 10_000,
    }
}

#[test]
fn replay_request_checks_native_bytes_before_resolving_the_executable() {
    #[derive(serde::Serialize)]
    struct Bound<'a> {
        request: &'a ModuleCallRequest,
        descriptor: &'a [u8],
    }
    let req = request(false);
    let original = Bound {
        request: &req,
        descriptor: b"original",
    };
    let digest: [u8; 32] = Sha256::digest(serde_cbor::to_vec(&original).unwrap()).into();
    // This file cannot be executed as a sealed worker. Its refusal is reached
    // only if the request matches, independently of the child's implementation.
    let unsealed = File::open(executable()).unwrap();
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 600 << 20,
    };
    let allocator = Allocator(&pool);
    let stop = AtomicBool::new(false);
    let mut comparison = 0;
    for (case, descriptor, expected) in [
        ("mismatch", b"replaced", "worker replay request mismatch"),
        ("match", b"original", "worker executable kernel seals"),
        ("work", b"original", "worker replay request admission"),
        ("stop", b"original", "worker replay request admission"),
        ("callback", b"replaced", "worker replay request admission"),
    ] {
        stop.store(false, Ordering::Release);
        let armed = std::cell::Cell::new(false);
        let mut worker = BoundedWorkerSandboxV1 {
            executable: WorkerExecutableV1::NativeBoundSealedFd {
                file: &unsealed,
                descriptor,
            },
            allocator: &allocator,
            limits: replay_limits(),
            cancelled: &stop,
        };
        let mut sink = Sink::default();
        let mut charges = Vec::new();
        let failure = expect_failure(worker.call_to_replayed_usage_v1(
            &req,
            digest,
            &mut sink,
            &mut || {
                if armed.get() {
                    stop.store(true, Ordering::Release);
                }
                false
            },
            &mut |v, b| {
                charges.push((v, b));
                if charges.len() == comparison {
                    if case == "work" {
                        return false;
                    }
                    if case == "callback" {
                        armed.set(true);
                    }
                    if case == "stop" {
                        stop.store(true, Ordering::Release);
                    }
                }
                true
            },
        ));
        let WorkerExecutionErrorV1::Host(error) = failure.cause else {
            panic!("expected host refusal")
        };
        assert_eq!(error.legacy_failure().detail, expected);
        assert!(failure.undelivered.is_none() && failure.trap_fuel.is_none());
        assert_eq!(sink.calls, 0);
        assert_eq!(pool.used.load(Ordering::Acquire), 0);
        assert_eq!(charges.last(), Some(&(1, 32)));
        if case == "mismatch" {
            comparison = charges.len();
        }
        assert_eq!(charges.len(), comparison);
        if matches!(case, "work" | "stop" | "callback") {
            assert_eq!(
                error.legacy_failure().code,
                ModuleCallErrorCode::Interrupted
            );
        }
    }
}

#[test]
fn replay_request_requires_the_original_trace_before_guest_delivery() {
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 1024 << 20,
    };
    let allocator = Allocator(&pool);
    let (file, charge) = sealed_fixture(&allocator);
    let baseline = pool.used.load(Ordering::Acquire);
    let stop = AtomicBool::new(false);
    let mut worker = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::SealedFd(&file),
        allocator: &allocator,
        limits: replay_limits(),
        cancelled: &stop,
    };
    let mut req = request(false);
    let digest = Sha256::digest(serde_cbor::to_vec(&req).unwrap()).into();
    let mut sink = Sink::default();
    let MeteredWorkerOutcomeV1::Delivered(frame) =
        worker.call_to_replayed_usage_v1(&req, digest, &mut sink, &mut || false, &mut |_, _| true)
    else {
        panic!("matching replay refused")
    };
    assert_eq!(frame.request_sha256, digest);
    assert_eq!(sink.calls, 1);
    assert_eq!(sink.bytes, [0xa0]);
    req.trace_id.push('x');
    let error = expect_failure(worker.call_to_replayed_usage_v1(
        &req,
        digest,
        &mut sink,
        &mut || false,
        &mut |_, _| true,
    ));
    let WorkerExecutionErrorV1::Host(host) = error.cause else {
        panic!("request mismatch dispatched")
    };
    assert_eq!(
        host.legacy_failure().detail,
        "worker replay request mismatch"
    );
    assert_eq!(sink.calls, 1);
    assert!(error.undelivered.is_none() && error.trap_fuel.is_none());
    assert_eq!(pool.used.load(Ordering::Acquire), baseline);
    drop(file);
    drop(charge);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[test]
fn first_usage_rechecks_cancellation_after_the_last_request_charge() {
    use std::cell::Cell;

    let req = request(false);
    // An unsealed file makes executable resolution observable without spawning.
    let unsealed = File::open(executable()).unwrap();
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 600 << 20,
    };
    let allocator = Allocator(&pool);
    let mut baseline = Vec::new();
    for case in ["control", "stop", "callback", "callback_stop"] {
        let stop = AtomicBool::new(false);
        let mut worker = BoundedWorkerSandboxV1 {
            executable: WorkerExecutableV1::NativeBoundSealedFd {
                file: &unsealed,
                descriptor: b"original",
            },
            allocator: &allocator,
            limits: replay_limits(),
            cancelled: &stop,
        };
        let mut sink = Sink::default();
        let mut charges = Vec::new();
        let armed = Cell::new(false);
        let failure = expect_failure(worker.call_to_audited_usage_v1(
            &req,
            &mut sink,
            &mut || {
                if armed.get() && case == "callback_stop" {
                    stop.store(true, Ordering::Release);
                }
                armed.get() && case == "callback"
            },
            &mut |v, b| {
                charges.push((v, b));
                if charges.len() == baseline.len() {
                    armed.set(true);
                    if case == "stop" {
                        stop.store(true, Ordering::Release);
                    }
                }
                true
            },
        ));
        let WorkerExecutionErrorV1::Host(error) = failure.cause else {
            panic!("expected host refusal")
        };
        assert!(failure.undelivered.is_none() && failure.trap_fuel.is_none());
        assert_eq!(sink.calls, 0);
        assert_eq!(pool.used.load(Ordering::Acquire), 0);
        if case == "control" {
            assert_eq!(
                error.legacy_failure().detail,
                "worker executable kernel seals"
            );
            assert!(!charges.is_empty());
            baseline = charges;
        } else {
            assert_eq!(charges, baseline);
            assert!(armed.get());
            assert_eq!(
                error.legacy_failure().code,
                ModuleCallErrorCode::Interrupted,
                "{case}"
            );
            assert_eq!(error.legacy_failure().detail, "worker request cancelled");
        }
    }
}

mod native_replay_precheck {
    use super::*;
    use oasis7_wasm_executor::bounded_worker::NativeReplayRequestErrorV1 as Error;

    fn wire(req: &ModuleCallRequest, descriptor: &[u8]) -> (u64, [u8; 32]) {
        #[derive(serde::Serialize)]
        struct Bound<'a> {
            request: &'a ModuleCallRequest,
            descriptor: &'a [u8],
        }
        let bytes = serde_cbor::to_vec(&Bound {
            request: req,
            descriptor,
        })
        .unwrap();
        (bytes.len() as u64, Sha256::digest(&bytes).into())
    }

    #[test]
    fn native_precheck_matches_the_dispatch_writer_without_resolving_the_image() {
        let req = request(false);
        let (length, expected) = wire(&req, b"original");
        let file = File::open(executable()).unwrap();
        let pool = Pool {
            used: AtomicUsize::new(0),
            limit: 600 << 20,
        };
        let mut worker = BoundedWorkerSandboxV1 {
            executable: WorkerExecutableV1::NativeBoundSealedFd {
                file: &file,
                descriptor: b"original",
            },
            allocator: &Allocator(&pool),
            limits: replay_limits(),
            cancelled: &AtomicBool::new(false),
        };
        let mut checked = Vec::new();
        worker
            .check_native_replay_request_v1(&req, expected, &mut || false, &mut |v, b| {
                checked.push((v, b));
                true
            })
            .unwrap();
        assert_eq!(pool.used.load(Ordering::Acquire), 0);
        assert_eq!(checked.last(), Some(&(1, 32)));
        assert_eq!(
            checked.iter().map(|&(_, bytes)| bytes).sum::<u64>(),
            2 * length + 32
        );

        // An unsealed file reaches image resolution only after the real
        // writer has encoded, hashed and compared the same request.
        let mut charges = Vec::new();
        let mut sink = Sink::default();
        let failure = expect_failure(worker.call_to_replayed_usage_v1(
            &req,
            expected,
            &mut sink,
            &mut || false,
            &mut |v, b| {
                charges.push((v, b));
                true
            },
        ));
        let WorkerExecutionErrorV1::Host(error) = failure.cause else {
            panic!("expected host refusal")
        };
        assert_eq!(
            error.legacy_failure().detail,
            "worker executable kernel seals"
        );
        assert!(charges.ends_with(&checked));
        assert_eq!(sink.calls, 0);
        assert_eq!(pool.used.load(Ordering::Acquire), 0);
    }

    #[test]
    fn native_precheck_distinguishes_wire_limits_and_substitutions() {
        let mut req = request(false);
        let (length, expected) = wire(&req, b"original");
        let file = File::open(executable()).unwrap();
        let mut worker = BoundedWorkerSandboxV1 {
            executable: WorkerExecutableV1::NativeBoundSealedFd {
                file: &file,
                descriptor: b"original",
            },
            allocator: &(),
            limits: WorkerLimitsV1 {
                max_request_bytes: length,
                ..replay_limits()
            },
            cancelled: &AtomicBool::new(false),
        };
        let check = |w: &BoundedWorkerSandboxV1<'_, ()>, r: &ModuleCallRequest, hash| {
            w.check_native_replay_request_v1(r, hash, &mut || false, &mut |_, _| true)
        };
        let logical = Sha256::digest(serde_cbor::to_vec(&req).unwrap()).into();
        assert_eq!(check(&worker, &req, expected), Ok(()));
        assert_eq!(check(&worker, &req, logical), Err(Error::DigestMismatch));
        req.input.push(0);
        let (second_length, second_hash) = wire(&req, b"original");
        assert_eq!(second_length, length + 1);
        assert_eq!(
            check(&worker, &req, second_hash),
            Err(Error::RequestTooLarge)
        );
        worker.limits.max_request_bytes = second_length;
        assert_eq!(check(&worker, &req, second_hash), Ok(()));
        assert_eq!(check(&worker, &req, expected), Err(Error::DigestMismatch));
        worker.executable = WorkerExecutableV1::NativeBoundSealedFd {
            file: &file,
            descriptor: b"replaced",
        };
        assert_eq!(
            check(&worker, &req, second_hash),
            Err(Error::DigestMismatch)
        );

        let oversized = vec![1; (1 << 20) + 1];
        for descriptor in [&[][..], oversized.as_slice()] {
            worker.executable = WorkerExecutableV1::NativeBoundSealedFd {
                file: &file,
                descriptor,
            };
            assert_eq!(
                check(&worker, &req, second_hash),
                Err(Error::InvalidDescriptorLength)
            );
        }
        for executable in [
            WorkerExecutableV1::SealedFd(&file),
            WorkerExecutableV1::FixturePath(executable()),
        ] {
            worker.executable = executable;
            assert_eq!(
                check(&worker, &req, second_hash),
                Err(Error::NotNativeBound)
            );
        }
    }

    #[test]
    fn native_precheck_stops_at_encoding_digest_and_final_comparison() {
        let req = request(false);
        let (_, expected) = wire(&req, b"original");
        let file = File::open(executable()).unwrap();
        let stop = AtomicBool::new(false);
        let worker = BoundedWorkerSandboxV1 {
            executable: WorkerExecutableV1::NativeBoundSealedFd {
                file: &file,
                descriptor: b"original",
            },
            allocator: &(),
            limits: replay_limits(),
            cancelled: &stop,
        };
        let mut total = 0;
        worker
            .check_native_replay_request_v1(&req, expected, &mut || false, &mut |_, _| {
                total += 1;
                true
            })
            .unwrap();
        assert!(total > 4);
        for at in [1, 2, total - 2, total - 1, total] {
            for mode in ["work", "stop", "cancel", "set_during_poll"] {
                stop.store(false, Ordering::Release);
                let armed = std::cell::Cell::new(false);
                let mut calls = 0;
                let result = worker.check_native_replay_request_v1(
                    &req,
                    [0; 32],
                    &mut || {
                        if armed.get() && mode == "set_during_poll" {
                            stop.store(true, Ordering::Release)
                        }
                        armed.get() && mode == "cancel"
                    },
                    &mut |_, _| {
                        calls += 1;
                        if calls == at {
                            armed.set(true);
                            if mode == "stop" {
                                stop.store(true, Ordering::Release)
                            }
                            return mode != "work";
                        }
                        true
                    },
                );
                assert_eq!(calls, at);
                let error = if mode == "work" {
                    Error::WorkRefused
                } else {
                    Error::Cancelled
                };
                assert_eq!(result, Err(error), "{mode} at {at}");
            }
        }
    }
}

fn assert_bounded_worker_usage_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
