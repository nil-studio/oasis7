//! Actual process backend: no callback stands in for VM execution.
use oasis7_wasm_abi::{
    module_raw_output::{ModuleRawOutputSinkV1, ModuleSandboxRawOutputV1},
    *,
};
use oasis7_wasm_executor::bounded_worker::*;
use std::{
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
struct Charge<'a> {
    pool: &'a Pool,
    bytes: usize,
}
impl Drop for Charge<'_> {
    fn drop(&mut self) {
        self.pool.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}
// This fixture pool uses the same atomic admission for every simultaneous call;
// production supplies the actual invocation's MemoryBudget adapter instead.
struct Allocator<'a>(&'a Pool);
impl<'a> CanonicalCborAllocator for Allocator<'a> {
    type Charge = Charge<'a>;
    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        self.0
            .used
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                n.checked_add(bytes).filter(|n| *n <= self.0.limit)
            })
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("worker test pool"))?;
        Ok(Charge {
            pool: self.0,
            bytes,
        })
    }
}
struct Sink {
    bytes: Vec<u8>,
    calls: usize,
}
impl ModuleRawOutputSinkV1 for Sink {
    fn consume_output(&mut self, b: &[u8]) -> Result<(), ModuleCallFailure> {
        self.calls += 1;
        self.bytes.extend_from_slice(b);
        Ok(())
    }
}
fn request(loop_forever: bool) -> ModuleCallRequest {
    use sha2::{Digest, Sha256};
    let body = if loop_forever {
        "(loop $forever br $forever) i32.const 16 i32.const 1"
    } else {
        "i32.const 16 i32.const 1"
    };
    let wasm=wat::parse_str(format!(r#"(module (memory (export "memory") 1) (data (i32.const 16) "\a0") (func (export "alloc") (param i32) (result i32) i32.const 1024) (func (export "call") (param i32 i32) (result i32 i32) {body}))"#)).unwrap();
    ModuleCallRequest {
        module_id: "worker-fixture".into(),
        wasm_hash: Sha256::digest(&wasm)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        trace_id: "actual-process".into(),
        entrypoint: "call".into(),
        input: vec![0xa0],
        wasm_bytes: Arc::from(wasm),
        limits: ModuleLimits {
            max_mem_bytes: 1 << 20,
            max_gas: u64::MAX,
            max_output_bytes: 4096,
            max_effects: 1,
            max_emits: 1,
            max_call_rate: 1,
        },
    }
}
fn limits(cap: u64) -> WorkerLimitsV1 {
    WorkerLimitsV1 {
        address_space_bytes: cap,
        max_request_bytes: 1 << 20,
        max_output_bytes: 4096,
        wall_time_ms: 10_000,
    }
}
fn executable() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_oasis7-wasm-worker"))
}
#[test]
fn real_worker_is_bounded_or_explicitly_unsupported() {
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 600 << 20,
    };
    let allocator = Allocator(&pool);
    let stop = AtomicBool::new(false);
    let mut sandbox = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::FixturePath(executable()),
        allocator: &allocator,
        limits: limits(512 << 20),
        cancelled: &stop,
    };
    let mut sink = Sink {
        bytes: vec![],
        calls: 0,
    };
    let result = sandbox.call_to(&request(false), &mut sink);
    if cfg!(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64"),
        feature = "wasmtime"
    )) {
        result.unwrap();
        assert_eq!(sink.calls, 1);
        assert_eq!(sink.bytes, vec![0xa0]);
    } else {
        assert!(result.is_err());
        assert_eq!(sink.calls, 0);
    }
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}
#[test]
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
fn kernel_exhaustion_never_falls_back_or_leaks_worker_charge() {
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 16 << 20,
    };
    let allocator = Allocator(&pool);
    let stop = AtomicBool::new(false);
    let mut sandbox = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::FixturePath(executable()),
        allocator: &allocator,
        limits: limits(1 << 20),
        cancelled: &stop,
    };
    let mut sink = Sink {
        bytes: vec![],
        calls: 0,
    };
    assert!(sandbox.call_to(&request(false), &mut sink).is_err());
    assert_eq!(sink.calls, 0);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}
#[test]
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
fn cancellation_joins_worker_before_releasing_shared_concurrent_admission() {
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 600 << 20,
    };
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let handle = scope.spawn(|| {
            let allocator = Allocator(&pool);
            let mut sandbox = BoundedWorkerSandboxV1 {
                executable: WorkerExecutableV1::FixturePath(executable()),
                allocator: &allocator,
                limits: limits(512 << 20),
                cancelled: &stop,
            };
            let mut sink = Sink {
                bytes: vec![],
                calls: 0,
            };
            let result = sandbox.call_to(&request(true), &mut sink);
            (result, sink.calls)
        });
        let start = std::time::Instant::now();
        while pool.used.load(Ordering::Acquire) == 0 {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::yield_now();
        }
        let allocator = Allocator(&pool);
        let second_stop = AtomicBool::new(false);
        let mut second = BoundedWorkerSandboxV1 {
            executable: WorkerExecutableV1::FixturePath(executable()),
            allocator: &allocator,
            limits: limits(512 << 20),
            cancelled: &second_stop,
        };
        let mut sink = Sink {
            bytes: vec![],
            calls: 0,
        };
        assert!(second.call_to(&request(false), &mut sink).is_err());
        assert_eq!(sink.calls, 0);
        stop.store(true, Ordering::Release);
        let (result, calls) = handle.join().unwrap();
        assert!(result.is_err());
        assert_eq!(calls, 0);
    });
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[test]
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
fn real_vm_executes_exact_kernel_sealed_fixture_fd() {
    use std::{
        fs::File,
        io::Write,
        os::fd::{AsRawFd, FromRawFd},
    };
    let source = File::open(executable()).unwrap();
    let length = source.metadata().unwrap().len();
    let fee = usize::try_from(length).unwrap().checked_add(4096).unwrap();
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: fee.checked_add(600 << 20).unwrap(),
    };
    let allocator = Allocator(&pool);
    let charge = allocator.reserve(fee).unwrap();
    unsafe extern "C" {
        fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    let fd = unsafe { memfd_create(c"oasis7-worker-fixture".as_ptr(), 3) };
    assert!(fd >= 0);
    let mut sealed = unsafe { File::from_raw_fd(fd) };
    assert_eq!(std::io::copy(&mut &source, &mut sealed).unwrap(), length);
    assert_eq!(unsafe { fcntl(sealed.as_raw_fd(), 1033, 15) }, 0);
    assert!(sealed.write_all(b"cannot change executable").is_err());
    let stop = AtomicBool::new(false);
    let mut sandbox = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::SealedFd(&sealed),
        allocator: &allocator,
        limits: limits(512 << 20),
        cancelled: &stop,
    };
    let mut sink = Sink {
        bytes: vec![],
        calls: 0,
    };
    sandbox.verify_native_protocol_v1(&request(false)).unwrap();
    sandbox
        .call_to_typed_v1(&request(false), &mut sink)
        .unwrap();
    assert_eq!(sink.bytes, vec![0xa0]);
    assert_eq!(sink.calls, 1);
    // The continuing caller poll, not a cloned atomic flag, stops this next
    // actual invocation before any raw output and returns its admission fee.
    let before = pool.used.load(Ordering::Acquire);
    let mut cancelled_sink = Sink {
        bytes: vec![],
        calls: 0,
    };
    let mut polls = 0;
    assert!(matches!(
        sandbox.call_to_typed_with_cancel_v1(&request(false), &mut cancelled_sink, &mut || {
            polls += 1;
            true
        }),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert_eq!(polls, 1);
    assert_eq!(cancelled_sink.calls, 0);
    assert_eq!(pool.used.load(Ordering::Acquire), before);
    // Linux reports children of this exact test thread. Stop only after a
    // real worker has been spawned, without timing guesses or a second loop.
    unsafe extern "C" {
        fn gettid() -> i32;
    }
    let tid = unsafe { gettid() };
    let children = format!("/proc/self/task/{tid}/children");
    assert!(
        std::fs::read_to_string(&children)
            .unwrap()
            .trim()
            .is_empty()
    );
    let mut running_sink = Sink {
        bytes: vec![],
        calls: 0,
    };
    let mut observed_child = false;
    assert!(matches!(
        sandbox.call_to_typed_with_cancel_v1(&request(true), &mut running_sink, &mut || {
            observed_child |= !std::fs::read_to_string(&children)
                .unwrap()
                .trim()
                .is_empty();
            observed_child
        }),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert!(
        observed_child,
        "cancellation never observed a live worker process"
    );
    assert_eq!(running_sink.calls, 0);
    assert!(
        std::fs::read_to_string(&children)
            .unwrap()
            .trim()
            .is_empty()
    );
    assert_eq!(pool.used.load(Ordering::Acquire), before);
    let mut write_sink = Sink {
        bytes: vec![],
        calls: 0,
    };
    let mut denied_write = false;
    assert!(matches!(
        sandbox.call_to_typed_with_work_v1(
            &request(false),
            &mut write_sink,
            &mut || false,
            &mut |visits, bytes| {
                if visits == 1 && bytes > 0 {
                    denied_write = true;
                    return false;
                }
                true
            }
        ),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert!(denied_write);
    assert_eq!(write_sink.calls, 0);
    assert!(
        std::fs::read_to_string(&children)
            .unwrap()
            .trim()
            .is_empty()
    );
    assert_eq!(pool.used.load(Ordering::Acquire), before);
    let seen_child = std::cell::Cell::new(false);
    let mut denied_header = false;
    let mut read_sink = Sink {
        bytes: vec![],
        calls: 0,
    };
    assert!(matches!(
        sandbox.call_to_typed_with_work_v1(
            &request(false),
            &mut read_sink,
            &mut || {
                seen_child.set(
                    seen_child.get()
                        || !std::fs::read_to_string(&children)
                            .unwrap()
                            .trim()
                            .is_empty(),
                );
                false
            },
            &mut |_, bytes| {
                if seen_child.get() && bytes == 9 {
                    denied_header = true;
                    return false;
                }
                true
            }
        ),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert!(seen_child.get() && denied_header);
    assert_eq!(read_sink.calls, 0);
    assert!(
        std::fs::read_to_string(&children)
            .unwrap()
            .trim()
            .is_empty()
    );
    assert_eq!(pool.used.load(Ordering::Acquire), before);
    drop(sealed);
    drop(charge);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[test]
fn fixture_path_is_not_a_typed_native_execution_input() {
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 600 << 20,
    };
    let allocator = Allocator(&pool);
    let stop = AtomicBool::new(false);
    let mut sandbox = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::FixturePath(executable()),
        allocator: &allocator,
        limits: limits(512 << 20),
        cancelled: &stop,
    };
    let mut sink = Sink {
        bytes: vec![],
        calls: 0,
    };
    assert!(matches!(
        sandbox.call_to_typed_v1(&request(false), &mut sink),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert_eq!(sink.calls, 0);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[test]
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn native_handshake_rejects_wrong_sealed_executable_and_cancellation() {
    use std::{
        fs::File,
        os::fd::{AsRawFd, FromRawFd},
    };
    unsafe extern "C" {
        fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    let fd = unsafe { memfd_create(c"wrong-worker-fixture".as_ptr(), 3) };
    assert!(fd >= 0);
    let mut sealed = unsafe { File::from_raw_fd(fd) };
    let mut wrong = File::open("/bin/true").unwrap();
    std::io::copy(&mut wrong, &mut sealed).unwrap();
    assert_eq!(unsafe { fcntl(sealed.as_raw_fd(), 1033, 15) }, 0);
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 600 << 20,
    };
    let allocator = Allocator(&pool);
    let stop = AtomicBool::new(false);
    let sandbox = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::SealedFd(&sealed),
        allocator: &allocator,
        limits: limits(512 << 20),
        cancelled: &stop,
    };
    // The wrong native image genuinely runs/exits but cannot return this ABI.
    assert!(matches!(
        sandbox.verify_native_protocol_v1(&request(false)),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
    stop.store(true, Ordering::Release);
    assert!(matches!(
        sandbox.verify_native_protocol_v1(&request(false)),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[test]
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn cloexec_regular_file_is_rejected_before_worker_spawn() {
    use std::{fs::File, os::fd::AsRawFd};
    unsafe extern "C" {
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    let regular = File::open(executable()).unwrap();
    assert!(regular.metadata().unwrap().is_file());
    // SAFETY: read-only queries of the live fixture descriptor.
    let flags = unsafe { fcntl(regular.as_raw_fd(), 1) };
    assert!(flags >= 0 && flags & 1 == 1);
    // SAFETY: an unsupported F_GET_SEALS is an expected negative result for
    // ordinary filesystem files, and must never count as all seals present.
    let seals = unsafe { fcntl(regular.as_raw_fd(), 1034) };
    assert!(seals < 0 || seals & 15 != 15);
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 600 << 20,
    };
    let allocator = Allocator(&pool);
    let stop = AtomicBool::new(false);
    let sandbox = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::SealedFd(&regular),
        allocator: &allocator,
        limits: limits(512 << 20),
        cancelled: &stop,
    };
    let error = sandbox
        .verify_native_protocol_v1(&request(false))
        .unwrap_err();
    let WorkerExecutionErrorV1::Host(error) = error else {
        panic!("expected host rejection before spawn")
    };
    assert_eq!(
        error.legacy_failure().code,
        ModuleCallErrorCode::SandboxUnavailable
    );
    // This exact error originates at executable::path before Command::new or
    // spawn; a child exit or absent handshake cannot satisfy this assertion.
    assert_eq!(
        error.legacy_failure().detail,
        "worker executable kernel seals"
    );
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[test]
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn native_bound_invocation_never_falls_back_without_actual_capture_hook() {
    use std::{
        fs::File,
        os::fd::{AsRawFd, FromRawFd},
    };
    unsafe extern "C" {
        fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    // This actual generic worker supports ordinary VM execution but has no
    // binary-owner native verifier. A bound request must fail before its sink.
    // SAFETY: static C string; success transfers one descriptor to File below.
    let fd = unsafe { memfd_create(c"native-bound-missing-hook".as_ptr(), 3) };
    assert!(fd >= 0);
    // SAFETY: fd is the new owned descriptor from memfd_create.
    let mut sealed = unsafe { File::from_raw_fd(fd) };
    std::io::copy(&mut File::open(executable()).unwrap(), &mut sealed).unwrap();
    // SAFETY: applies irreversible seals to the live owned memfd.
    assert_eq!(unsafe { fcntl(sealed.as_raw_fd(), 1033, 15) }, 0);
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 600 << 20,
    };
    let allocator = Allocator(&pool);
    let stop = AtomicBool::new(false);
    let mut sandbox = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::NativeBoundSealedFd {
            file: &sealed,
            descriptor: &[0xa0],
        },
        allocator: &allocator,
        limits: limits(512 << 20),
        cancelled: &stop,
    };
    let mut sink = Sink {
        bytes: Vec::new(),
        calls: 0,
    };
    assert!(matches!(
        sandbox.call_to_typed_v1(&request(false), &mut sink),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert_eq!(sink.calls, 0);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
    stop.store(true, Ordering::Release);
    assert!(matches!(
        sandbox.call_to_typed_v1(&request(false), &mut sink),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert_eq!(sink.calls, 0);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[test]
fn typed_work_rejection_does_not_construct_unadmitted_diagnostics() {
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 0,
    };
    let allocator = Allocator(&pool);
    let stop = AtomicBool::new(false);
    let mut host = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::FixturePath(executable()),
        allocator: &allocator,
        limits: limits(512 << 20),
        cancelled: &stop,
    };
    let mut sink = Sink {
        bytes: vec![],
        calls: 0,
    };
    let mut calls = 0;
    let result = host.call_to_typed_with_work_v1(
        &request(false),
        &mut sink,
        &mut || false,
        &mut |visits, bytes| {
            calls += 1;
            assert!(visits > 0 && bytes > 0);
            false
        },
    );
    let Err(WorkerExecutionErrorV1::Host(failure)) = result else {
        panic!("work rejection lost Host category")
    };
    assert_eq!(calls, 1);
    let failure = failure.legacy_failure();
    assert!(
        failure.module_id.is_empty() && failure.trace_id.is_empty() && failure.detail.is_empty()
    );
    assert_eq!(sink.calls, 0);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
mod baseline {
    mod transport;
    use super::*;
    use std::{
        fs::File,
        os::fd::{AsRawFd, FromRawFd},
        time::Instant,
    };

    fn sealed_fixture(source: &File) -> File {
        // Reuse the same sealed test executable contract as the existing
        // real_vm_executes_exact_kernel_sealed_fixture_fd test.
        unsafe extern "C" {
            fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
            fn fcntl(fd: i32, command: i32, ...) -> i32;
        }
        // SAFETY: constant NUL-terminated name and Linux memfd flags.
        let fd = unsafe { memfd_create(c"oasis7-worker-baseline".as_ptr(), 3) };
        assert!(fd >= 0);
        // SAFETY: successful memfd_create transfers ownership of this FD.
        let mut file = unsafe { File::from_raw_fd(fd) };
        let length = source.metadata().unwrap().len();
        assert_eq!(std::io::copy(&mut &*source, &mut file).unwrap(), length);
        // SAFETY: valid owned FD, F_ADD_SEALS with all four required seals.
        assert_eq!(unsafe { fcntl(file.as_raw_fd(), 1033, 15) }, 0);
        file
    }

    fn nearest_rank(sorted: &[u128], percentile: usize) -> u128 {
        assert!(!sorted.is_empty());
        assert!((1..=100).contains(&percentile));
        sorted[(sorted.len() * percentile).div_ceil(100) - 1]
    }

    #[derive(Debug, PartialEq, Eq)]
    struct LatencySummary {
        repeated_calls: usize,
        p50_ns: u128,
        p95_ns: u128,
        p99_ns: u128,
    }

    // Keep cold-start and repeat populations separate. Preserve the original
    // sample order in the raw report; percentile calculation uses a copy.
    fn summarize_repeated(samples: &[u128]) -> LatencySummary {
        let mut sorted = samples.to_vec();
        sorted.sort_unstable();
        LatencySummary {
            repeated_calls: sorted.len(),
            p50_ns: nearest_rank(&sorted, 50),
            p95_ns: nearest_rank(&sorted, 95),
            p99_ns: nearest_rank(&sorted, 99),
        }
    }

    // Hash an already-open fixture without changing its cursor. For a sealed
    // FD this is the exact executable supplied to the worker; for FixturePath
    // it identifies the observed source file, not an immutable execution proof.
    fn fixture_sha256(file: &File) -> String {
        use sha2::{Digest, Sha256};
        use std::os::unix::fs::FileExt;
        let mut digest = Sha256::new();
        let mut buffer = [0_u8; 64 << 10];
        let mut offset = 0_u64;
        let length = file.metadata().unwrap().len();
        while offset < length {
            let count = file.read_at(&mut buffer, offset).unwrap();
            assert!(count > 0, "fixture executable truncated");
            digest.update(&buffer[..count]);
            offset = offset.checked_add(count as u64).unwrap();
        }
        assert_eq!(offset, length);
        assert_eq!(file.metadata().unwrap().len(), length);
        digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn measure(input_bytes: usize, repeat: usize, sealed: bool) {
        let source = File::open(executable()).unwrap();
        let executable_fee = if sealed {
            usize::try_from(source.metadata().unwrap().len())
                .unwrap()
                .checked_add(4096)
                .unwrap()
        } else {
            0
        };
        let pool = Pool {
            used: AtomicUsize::new(0),
            limit: executable_fee.checked_add(600 << 20).unwrap(),
        };
        let allocator = Allocator(&pool);
        let stop = AtomicBool::new(false);
        let _executable_charge = allocator.reserve(executable_fee).unwrap();
        let setup_started = Instant::now();
        let sealed_file = sealed.then(|| sealed_fixture(&source));
        let sealed_setup_ns = setup_started.elapsed().as_nanos();
        let executable_digest = fixture_sha256(sealed_file.as_ref().unwrap_or(&source));
        let mut worker = BoundedWorkerSandboxV1 {
            executable: match &sealed_file {
                Some(file) => WorkerExecutableV1::SealedFd(file),
                None => WorkerExecutableV1::FixturePath(executable()),
            },
            allocator: &allocator,
            limits: limits(512 << 20),
            cancelled: &stop,
        };
        let mut request = request(false);
        request.input = vec![0; input_bytes];
        request.limits.max_gas = 1024;
        // Separate a diagnostic serialization probe from the actual Worker
        // call. It is not the measured IPC or the worker's internal encoding.
        let encode_started = Instant::now();
        let request_bytes = serde_cbor::to_vec(&request).unwrap().len();
        let encode_probe_ns = encode_started.elapsed().as_nanos();
        // The handshake is a separate setup cost, not a guest-call sample.
        let handshake_ns = if sealed {
            let started = Instant::now();
            worker.verify_native_protocol_v1(&request).unwrap();
            Some(started.elapsed().as_nanos())
        } else {
            None
        };
        let mut call_once = || {
            let mut sink = Sink {
                bytes: Vec::new(),
                calls: 0,
            };
            let started = Instant::now();
            if sealed {
                worker.call_to_typed_v1(&request, &mut sink).unwrap();
            } else {
                worker.call_to(&request, &mut sink).unwrap();
            }
            let elapsed_ns = started.elapsed().as_nanos();
            assert_eq!(sink.calls, 1);
            assert_eq!(sink.bytes, [0xa0]);
            assert_eq!(pool.used.load(Ordering::Acquire), executable_fee);
            elapsed_ns
        };
        let first_ns = call_once();
        let samples: Vec<_> = (0..repeat).map(|_| call_once()).collect();
        // Preserve the original sequence for independent aggregation.
        eprintln!(
            "bounded_worker_baseline_v1 sealed_fixture={} executable_sha256={} executable_identity={} wasm_hash={} os={} arch={} debug_assertions={} sealed_setup_ns={} handshake_ns={:?} encode_probe_ns={} input_bytes={} request_bytes={} artifact_bytes={} output_bytes=1 first_ns={} samples_ns={:?}",
            sealed,
            executable_digest,
            if sealed {
                "sealed_fd"
            } else {
                "observed_source"
            },
            request.wasm_hash,
            std::env::consts::OS,
            std::env::consts::ARCH,
            cfg!(debug_assertions),
            sealed_setup_ns,
            handshake_ns,
            encode_probe_ns,
            input_bytes,
            request_bytes,
            request.wasm_bytes.len(),
            first_ns,
            samples,
        );
        let summary = summarize_repeated(&samples);
        eprintln!(
            "bounded_worker_summary_v1 sealed_fixture={} input_bytes={} completed_calls={} repeated_calls={} first_ns={} p50_ns={} p95_ns={} p99_ns={} population=repeat_only debug_assertions={}",
            sealed,
            input_bytes,
            summary.repeated_calls + 1,
            summary.repeated_calls,
            first_ns,
            summary.p50_ns,
            summary.p95_ns,
            summary.p99_ns,
            cfg!(debug_assertions),
        );
        // Extra diagnostics must not enter either latency population.
        if sealed {
            let count = if cfg!(debug_assertions) { 1 } else { 16 };
            for index in 0..count {
                transport::observe(&mut worker, &request, request_bytes, index);
                assert_eq!(pool.used.load(Ordering::Acquire), executable_fee);
            }
        }
    }

    #[test]
    fn bounded_worker_baseline_smoke() {
        // Every test build executes real workers. The explicit Release run
        // expands the same test to the full measurement matrix; no ignored
        // test or wall-clock pass threshold is needed.
        if cfg!(debug_assertions) {
            measure(1, 2, false);
            measure(1, 2, true);
        } else {
            for bytes in [0, 1, 256, 4096] {
                measure(bytes, 128, false);
                measure(bytes, 128, true);
            }
        }
    }

    fn status_kib(status: &str, key: &str) -> Option<u64> {
        let value = status.lines().find_map(|line| line.strip_prefix(key))?;
        let mut fields = value.split_whitespace();
        let kib = fields.next()?.parse().ok()?;
        if fields.next()? != "kB" || fields.next().is_some() {
            return None;
        }
        Some(kib)
    }

    #[derive(Debug, Default)]
    struct ProcessSamples {
        polls: u64,
        samples: u64,
        missing_status: u64,
        child_pid: Option<u32>,
        first_child_ns: Option<u128>,
        last_child_ns: Option<u128>,
        max_parent_rss_kib: Option<u64>,
        max_child_rss_kib: Option<u64>,
        max_child_hwm_kib: Option<u64>,
        max_parent_hwm_kib: Option<u64>,
        missing_parent_hwm: u64,
        missing_child_hwm: u64,
        max_pair_rss_kib: Option<u64>,
    }

    fn retain_max(slot: &mut Option<u64>, value: u64) {
        *slot = Some(slot.map_or(value, |old| old.max(value)));
    }

    impl ProcessSamples {
        fn observe(&mut self, started: Instant) {
            self.polls += 1;
            // Only observe children of this exact test thread. This polling
            // probe is deliberately separate from the latency benchmark.
            let Ok(children) = std::fs::read_to_string("/proc/thread-self/children") else {
                return;
            };
            let mut pids = children.split_whitespace();
            let Some(pid) = pids.next().and_then(|pid| pid.parse::<u32>().ok()) else {
                return;
            };
            if pids.next().is_some() {
                return;
            }
            if self.child_pid.is_some_and(|previous| previous != pid) {
                self.missing_status += 1;
                return;
            }
            self.child_pid = Some(pid);
            let elapsed = started.elapsed().as_nanos();
            self.first_child_ns.get_or_insert(elapsed);
            self.last_child_ns = Some(elapsed);
            // An exited child can disappear between these reads; do not
            // fabricate a zero sample or claim a lifetime peak.
            let Ok(child) = std::fs::read_to_string(format!("/proc/{pid}/status")) else {
                self.missing_status += 1;
                return;
            };
            let Ok(parent) = std::fs::read_to_string("/proc/self/status") else {
                self.missing_status += 1;
                return;
            };
            self.record_status(&parent, &child);
        }

        fn record_status(&mut self, parent: &str, child: &str) {
            let (Some(child_rss), Some(parent_rss)) =
                (status_kib(child, "VmRSS:"), status_kib(parent, "VmRSS:"))
            else {
                self.missing_status += 1;
                return;
            };
            self.samples += 1;
            retain_max(&mut self.max_child_rss_kib, child_rss);
            retain_max(&mut self.max_parent_rss_kib, parent_rss);
            // VmHWM is a lifetime counter. In particular, the test parent
            // spans many calls. Never add two independent high-water marks.
            if let Some(hwm) = status_kib(parent, "VmHWM:") {
                retain_max(&mut self.max_parent_hwm_kib, hwm);
            } else {
                self.missing_parent_hwm += 1;
            }
            if let Some(hwm) = status_kib(child, "VmHWM:") {
                retain_max(&mut self.max_child_hwm_kib, hwm);
            } else {
                self.missing_child_hwm += 1;
            }
            if let Some(pair) = child_rss.checked_add(parent_rss) {
                retain_max(&mut self.max_pair_rss_kib, pair);
            }
        }
    }

    #[test]
    fn sampled_status_rejects_missing_or_wrong_units() {
        assert_eq!(
            status_kib("VmRSS: 123 kB\nVmHWM: 456 kB", "VmRSS:"),
            Some(123)
        );
        assert_eq!(status_kib("VmRSS: 123 bytes", "VmRSS:"), None);
        assert_eq!(status_kib("VmHWM: 456 kB", "VmRSS:"), None);
    }

    #[test]
    fn sampled_pair_keeps_lifetime_peaks_and_missing_values_separate() {
        let mut samples = ProcessSamples::default();
        samples.record_status("VmRSS: 11 kB\nVmHWM: 90 kB", "VmRSS: 3 kB");
        assert_eq!(samples.max_child_hwm_kib, None);
        samples.record_status("VmRSS: 4 kB", "VmRSS: 8 kB\nVmHWM: 70 kB");
        samples.record_status("VmRSS: 999 kB", "VmHWM: 999 kB");
        assert_eq!(samples.samples, 2);
        assert_eq!(samples.missing_status, 1);
        assert_eq!(samples.missing_parent_hwm, 1);
        assert_eq!(samples.missing_child_hwm, 1);
        assert_eq!(samples.max_parent_hwm_kib, Some(90));
        assert_eq!(samples.max_child_hwm_kib, Some(70));
        assert_eq!(samples.max_pair_rss_kib, Some(14));
    }

    #[test]
    fn sample_worker_process_costs() {
        let source = File::open(executable()).unwrap();
        let fee = usize::try_from(source.metadata().unwrap().len())
            .unwrap()
            .checked_add(4096)
            .unwrap();
        let pool = Pool {
            used: AtomicUsize::new(0),
            limit: fee.checked_add(600 << 20).unwrap(),
        };
        let allocator = Allocator(&pool);
        let _charge = allocator.reserve(fee).unwrap();
        let sealed = sealed_fixture(&source);
        let stop = AtomicBool::new(false);
        let mut worker = BoundedWorkerSandboxV1 {
            executable: WorkerExecutableV1::SealedFd(&sealed),
            allocator: &allocator,
            limits: limits(512 << 20),
            cancelled: &stop,
        };
        let mut request = request(false);
        request.limits.max_gas = 1024;
        request.input = vec![0; 4096];
        worker.verify_native_protocol_v1(&request).unwrap();
        let iterations = if cfg!(debug_assertions) { 2 } else { 16 };
        let executable_digest = fixture_sha256(&sealed);
        eprintln!(
            "bounded_worker_observation_environment_v1 os={} arch={} debug_assertions={} executable_sha256={} wasm_hash={} input_bytes={} fixture=true",
            std::env::consts::OS,
            std::env::consts::ARCH,
            cfg!(debug_assertions),
            executable_digest,
            request.wasm_hash,
            request.input.len(),
        );
        let input_sizes: &[usize] = if cfg!(debug_assertions) {
            &[4096]
        } else {
            &[0, 1, 256, 4096]
        };
        for &input_bytes in input_sizes {
            request.input = vec![0; input_bytes];
            let mut observed_calls = 0_u64;
            let mut missing_calls = 0_u64;
            let mut incomplete_calls = 0_u64;
            let mut observed_pair_max_kib = None;
            let mut paired_samples = 0_u64;
            let mut missing_parent_hwm = 0_u64;
            let mut missing_child_hwm = 0_u64;
            for index in 0..iterations {
                let mut sink = Sink {
                    bytes: Vec::new(),
                    calls: 0,
                };
                let mut samples = ProcessSamples::default();
                let mut diagnostic_work_visits = 0_u64;
                let mut diagnostic_work_bytes = 0_u64;
                let started = Instant::now();
                worker
                    .call_to_typed_with_work_v1(
                        &request,
                        &mut sink,
                        &mut || {
                            samples.observe(started);
                            false
                        },
                        &mut |visits, bytes| {
                            diagnostic_work_visits =
                                diagnostic_work_visits.checked_add(visits).unwrap();
                            diagnostic_work_bytes =
                                diagnostic_work_bytes.checked_add(bytes).unwrap();
                            true
                        },
                    )
                    .unwrap();
                assert_eq!(sink.calls, 1);
                assert_eq!(sink.bytes, [0xa0]);
                assert_eq!(pool.used.load(Ordering::Acquire), fee);
                if samples.samples > 0 {
                    observed_calls += 1;
                } else {
                    missing_calls += 1;
                }
                paired_samples += samples.samples;
                missing_parent_hwm += samples.missing_parent_hwm;
                missing_child_hwm += samples.missing_child_hwm;
                if samples.missing_status > 0 {
                    incomplete_calls += 1;
                }
                if let Some(value) = samples.max_pair_rss_kib {
                    retain_max(&mut observed_pair_max_kib, value);
                }
                eprintln!(
                    "bounded_worker_observation_v1 input_bytes={} index={} diagnostic_total_ns={} diagnostic_work_visits={} diagnostic_work_bytes={} samples={:?}",
                    request.input.len(),
                    index,
                    started.elapsed().as_nanos(),
                    diagnostic_work_visits,
                    diagnostic_work_bytes,
                    samples,
                );
            }
            assert_eq!(observed_calls + missing_calls, iterations as u64);
            eprintln!(
                "bounded_worker_observation_summary_v1 input_bytes={} calls={} observed_calls={} missing_calls={} incomplete_calls={} sampled_pair_rss_max_kib={:?} exact_peak=false paired_samples={paired_samples} missing_parent_hwm={missing_parent_hwm} missing_child_hwm={missing_child_hwm} hwm_scope=process_lifetime",
                input_bytes,
                iterations,
                observed_calls,
                missing_calls,
                incomplete_calls,
                observed_pair_max_kib,
            );
        }
        // Sampling can miss a short-lived child. A missing observation stays
        // None; this test proves execution, not a production RSS threshold.
    }

    #[test]
    fn latency_summary_preserves_raw_order_and_repeat_population() {
        let samples = [90, 10, 30, 20, 40];
        assert_eq!(
            summarize_repeated(&samples),
            LatencySummary {
                repeated_calls: 5,
                p50_ns: 30,
                p95_ns: 90,
                p99_ns: 90,
            }
        );
        assert_eq!(samples, [90, 10, 30, 20, 40]);
    }

    #[test]
    fn nearest_rank_preserves_tail() {
        let sorted: Vec<_> = (1..=100).collect();
        assert_eq!(nearest_rank(&sorted, 50), 50);
        assert_eq!(nearest_rank(&sorted, 95), 95);
        assert_eq!(nearest_rank(&sorted, 99), 99);
        assert_eq!(nearest_rank(&[12], 99), 12);
    }
}
