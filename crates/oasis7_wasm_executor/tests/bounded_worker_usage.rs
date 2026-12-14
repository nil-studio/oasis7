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
    BoundedWorkerSandboxV1, WorkerExecutableV1, WorkerExecutionErrorV1, WorkerLimitsV1,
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
    assert!(file.write_all(b"cannot mutate").is_err());
    (file, charge)
}

fn request(infinite: bool) -> ModuleCallRequest {
    let body = if infinite {
        "(loop $again br $again) i32.const 16 i32.const 1"
    } else {
        "i32.const 16 i32.const 1"
    };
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
        limits: WorkerLimitsV1 {
            address_space_bytes: 512 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 4096,
            wall_time_ms: 10_000,
        },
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
    let mut second = Sink::default();
    assert_eq!(
        worker
            .call_to_typed_with_usage_v1(&req, &mut second, &mut || false, &mut |_, _| true)
            .unwrap(),
        actual
    );
    assert_eq!(second.bytes, first.bytes);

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
    // A high-headroom measurement is not a proven minimum executable
    // budget. Wasmtime's Store accounting can saturate at a lower limit
    // while this finite guest still returns. Keep that observation distinct
    // from an actual VM fuel failure; never extrapolate the larger receipt.
    let mut boundary = req.clone();
    boundary.trace_id = "usage-process-boundary".into();
    boundary.limits.max_gas = actual.fuel_used;
    let mut exact = Sink::default();
    let exact_usage = worker
        .call_to_typed_with_usage_v1(&boundary, &mut exact, &mut || false, &mut |_, _| true)
        .unwrap();
    assert_eq!(exact_usage.fuel_used, actual.fuel_used);
    assert_eq!(exact_usage.fuel_limit, boundary.limits.max_gas);
    assert_eq!(exact_usage.output_bytes, actual.output_bytes);
    assert_eq!(exact.calls, 1);
    assert_eq!(exact.bytes, first.bytes);
    assert_eq!(pool.used.load(Ordering::Acquire), reserved);

    // Probe the adjacent budget separately from a guaranteed VM failure.
    // CI 49238468195 observed limit=7, used=7 on this probe after an
    // 8-unit high-headroom measurement. Do not require a false trap or
    // treat a saturated receipt as proof of an invariant instruction cost.
    assert!(actual.fuel_used > 1);
    boundary.limits.max_gas -= 1;
    boundary.trace_id = "usage-process-boundary-short".into();
    let mut short = Sink::default();
    match worker.call_to_typed_with_usage_v1(
        &boundary,
        &mut short,
        &mut || false,
        &mut |_, _| true,
    ) {
        Ok(usage) => {
            assert_eq!(usage.fuel_limit, boundary.limits.max_gas);
            assert_eq!(usage.fuel_used, usage.fuel_limit);
            assert_eq!(usage.output_bytes, actual.output_bytes);
            assert_eq!(short.calls, 1);
            assert_eq!(short.bytes, first.bytes);
        }
        Err(WorkerExecutionErrorV1::Vm(error)) => {
            assert_eq!(error.code, ModuleCallErrorCode::OutOfFuel);
            assert_eq!(error.module_id, boundary.module_id);
            assert_eq!(error.trace_id, boundary.trace_id);
            assert_eq!(short.calls, 0);
            assert!(short.bytes.is_empty());
        }
        Err(other) => panic!("unexpected host failure: {other:?}"),
    }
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
