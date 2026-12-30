//! Actual process backend: no callback stands in for VM execution.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
use oasis7_wasm_abi::module_raw_output::ModuleSandboxRawOutputV1;
use oasis7_wasm_abi::*;
use oasis7_wasm_executor::bounded_worker::*;
use std::sync::atomic::{AtomicBool, Ordering};
#[path = "baseline/fixture.rs"]
mod fixture;
#[path = "baseline/worker_exe_fixture.rs"]
mod worker_exe_fixture;
use fixture::*;
use worker_exe_fixture::*;

#[test]
fn real_worker_is_bounded_or_explicitly_unsupported() {
    let (result, sink) = call_fixture_worker(600 << 20, 512 << 20, &request(false));
    if cfg!(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64"),
        feature = "wasmtime"
    )) {
        result.unwrap();
        assert_eq!(sink.calls, 1);
        assert_eq!(sink.bytes, vec![0xa0]);
    } else {
        assert_bounded_worker_err(&result, "result");
        assert_eq!(sink.calls, 0);
    }
}
#[test]
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
fn kernel_exhaustion_never_falls_back_or_leaks_worker_charge() {
    let (result, sink) = call_fixture_worker(16 << 20, 1 << 20, &request(false));
    assert_bounded_worker_err(&result, "sandbox.call_to(&request(false), &mut sink)");
    assert_eq!(sink.calls, 0);
}
#[test]
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
fn cancellation_joins_worker_before_releasing_shared_concurrent_admission() {
    let pool = Pool::new(600 << 20);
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
        assert_bounded_worker_err(
            &second.call_to(&request(false), &mut sink),
            "second.call_to(&request(false), &mut sink)",
        );
        assert_eq!(sink.calls, 0);
        stop.store(true, Ordering::Release);
        let (result, calls) = handle.join().unwrap();
        assert_bounded_worker_err(&result, "result");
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
    let pool = Pool::new(fee.checked_add(600 << 20).unwrap());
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
    assert_bounded_worker_err(
        &sealed.write_all(b"cannot change executable"),
        "sealed.write_all(b\"cannot change executable\")",
    );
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
    // CONFIG_PROC_CHILDREN is optional. Probe only this test thread, leaving
    // the actual wait/reap to the sandbox even on kernels without that file.
    #[derive(Debug, PartialEq, Eq)]
    enum ChildState {
        Absent,
        Running,
        Exited,
    }
    fn child_state() -> ChildState {
        use std::io::{Error, ErrorKind};
        unsafe extern "C" {
            fn gettid() -> i32;
            fn waitid(kind: i32, id: u32, info: *mut std::ffi::c_void, options: i32) -> i32;
        }
        const P_ALL: i32 = 0;
        const WNOHANG: i32 = 1;
        const WEXITED: i32 = 4;
        const WNOWAIT: i32 = 0x0100_0000;
        const WNOTHREAD: i32 = 0x2000_0000;
        const ECHILD: i32 = 10;
        #[repr(C, align(8))]
        struct SigInfo([u32; 32]);
        let options = WEXITED | WNOHANG | WNOWAIT | WNOTHREAD;
        let state = loop {
            // Linux x86_64/aarch64 siginfo_t is 128 bytes, aligned to 8.
            // SAFETY: the writable buffer covers the entire result. Only
            // si_signo (the leading int) is inspected, never the payload.
            let mut info = SigInfo([0; 32]);
            if unsafe { waitid(P_ALL, 0, info.0.as_mut_ptr().cast(), options) } == 0 {
                // WNOHANG clears si_signo for a live child. A pending exit
                // must never count as either live execution or cleanup.
                break if info.0[0] == 0 {
                    ChildState::Running
                } else {
                    ChildState::Exited
                };
            }
            let error = Error::last_os_error();
            if error.kind() == ErrorKind::Interrupted {
                continue;
            }
            assert_eq!(error.raw_os_error(), Some(ECHILD), "waitid: {error}");
            break ChildState::Absent;
        };
        let tid = unsafe { gettid() };
        match std::fs::read_to_string(format!("/proc/self/task/{tid}/children")) {
            Ok(ids) => assert_eq!(ids.trim().is_empty(), state == ChildState::Absent),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => panic!("reading task children: {e}"),
        }
        state
    }
    assert_eq!(child_state(), ChildState::Absent);
    let mut running_sink = Sink {
        bytes: vec![],
        calls: 0,
    };
    let mut observed_child = false;
    assert!(matches!(
        sandbox.call_to_typed_with_cancel_v1(&request(true), &mut running_sink, &mut || {
            observed_child |= child_state() == ChildState::Running;
            observed_child
        }),
        Err(WorkerExecutionErrorV1::Host(_))
    ));
    assert!(
        observed_child,
        "cancellation never observed a live worker process"
    );
    assert_eq!(running_sink.calls, 0);
    assert_eq!(child_state(), ChildState::Absent);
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
    assert_eq!(child_state(), ChildState::Absent);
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
                // This short request may have finished before the first poll.
                seen_child.set(seen_child.get() || child_state() != ChildState::Absent);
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
    assert_eq!(child_state(), ChildState::Absent);
    assert_eq!(pool.used.load(Ordering::Acquire), before);
    drop(sealed);
    drop(charge);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[test]
fn fixture_path_is_not_a_typed_native_execution_input() {
    let pool = Pool::new(600 << 20);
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
    let pool = Pool::new(600 << 20);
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
    let pool = Pool::new(600 << 20);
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
    let pool = Pool::new(600 << 20);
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
    let pool = Pool::new(0);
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
    mod child_probe;
    use child_probe::ChildProbe;
    #[cfg(all(
        target_pointer_width = "64",
        any(target_env = "gnu", target_env = "musl")
    ))]
    mod child_usage;
    mod pure_ipc;
    mod transport;
    use super::*;
    use std::{fs::File, time::Instant};

    mod fixture_files;
    use fixture_files::*;

    #[path = "latency_smoke.rs"]
    mod latency_smoke;
}

fn assert_bounded_worker_err<T, E: std::fmt::Debug>(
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
