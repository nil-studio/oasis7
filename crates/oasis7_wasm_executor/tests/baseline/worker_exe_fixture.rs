// keep(dead_code): shared across bounded_worker integration test targets
#![allow(dead_code)]

use super::fixture::{Allocator, Charge, Pool, Sink, limits};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, ModuleCallFailure, ModuleCallRequest,
    module_raw_output::ModuleSandboxRawOutputV1,
};
use oasis7_wasm_executor::bounded_worker::{BoundedWorkerSandboxV1, WorkerExecutableV1};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub(crate) fn executable() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_oasis7-wasm-worker"))
}

pub(crate) fn call_fixture_worker(
    pool_limit: usize,
    addr_limit: u64,
    req: &ModuleCallRequest,
) -> (Result<(), ModuleCallFailure>, Sink) {
    let pool = Pool::new(pool_limit);
    let allocator = Allocator(&pool);
    let stop = AtomicBool::new(false);
    let mut sandbox = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::FixturePath(executable()),
        allocator: &allocator,
        limits: limits(addr_limit),
        cancelled: &stop,
    };
    let mut sink = Sink::default();
    let res = sandbox.call_to(req, &mut sink);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
    (res, sink)
}

#[cfg(target_os = "linux")]
pub(crate) fn sealed_worker_memfd() -> (std::fs::File, u64) {
    use std::{
        fs::File,
        io::Write,
        os::fd::{AsRawFd, FromRawFd},
    };
    unsafe extern "C" {
        fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    let mut source = File::open(executable()).unwrap();
    let length = source.metadata().unwrap().len();
    // SAFETY: constant NUL-terminated name and Linux memfd flags with sealing enabled.
    let fd = unsafe { memfd_create(c"oasis7-worker-fixture".as_ptr(), 3) };
    assert!(fd >= 0);
    // SAFETY: successful memfd_create transfers ownership of `fd`.
    let mut file = unsafe { File::from_raw_fd(fd) };
    assert_eq!(std::io::copy(&mut source, &mut file).unwrap(), length);
    // SAFETY: apply all four memfd seals on the owned descriptor before returning.
    assert_eq!(unsafe { fcntl(file.as_raw_fd(), 1033, 15) }, 0);
    assert!(file.write_all(b"cannot mutate").is_err());
    (file, length)
}

#[cfg(target_os = "linux")]
pub(crate) fn charged_sealed_fixture<'a>(allocator: &Allocator<'a>) -> (std::fs::File, Charge<'a>) {
    let length = std::fs::metadata(executable()).unwrap().len();
    let charge = allocator
        .reserve(usize::try_from(length).unwrap().checked_add(4096).unwrap())
        .unwrap();
    let (file, copied) = sealed_worker_memfd();
    assert_eq!(copied, length);
    (file, charge)
}
