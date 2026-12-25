//! Real-process tests for non-blocking `SpawnedMeteredWorkerV1` (#9174).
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
    BoundedWorkerSandboxV1, MeteredWorkerFailureV1, MeteredWorkerOutcomeV1,
    SpawnedMeteredWorkerStartV1, SpawnedMeteredWorkerV1, WorkerExecutableV1,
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
    time::Duration,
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
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("spawned worker pool"))?;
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
    // SAFETY: fixed C string and Linux memfd flags with seal support.
    let fd = unsafe { memfd_create(c"oasis7-spawned-fixture".as_ptr(), 3) };
    assert!(fd >= 0);
    // SAFETY: successful memfd_create transfers ownership of `fd`.
    let mut file = unsafe { File::from_raw_fd(fd) };
    assert_eq!(std::io::copy(&mut source, &mut file).unwrap(), length);
    // SAFETY: apply all four memfd seals before executing.
    assert_eq!(unsafe { fcntl(file.as_raw_fd(), 1033, 15) }, 0);
    assert_bounded_worker_spawned_err(
        &file.write_all(b"cannot mutate"),
        "file.write_all(b\"cannot mutate\")",
    );
    (file, charge)
}

fn build_request(trace: &str, out_byte: u8, loops: u32, max_gas: u64) -> ModuleCallRequest {
    let body = if loops == 0 {
        "i32.const 16 i32.const 1".to_owned()
    } else {
        format!(
            "(local $i i32) (local.set $i (i32.const {loops})) \
             (block $done (loop $spin \
               (br_if $done (i32.eqz (local.get $i))) \
               (local.set $i (i32.sub (local.get $i) (i32.const 1))) \
               (br $spin))) \
             i32.const 16 i32.const 1"
        )
    };
    let wasm = wat::parse_str(format!(
        r#"(module (memory (export "memory") 1) (data (i32.const 16) "\{out_byte:02x}")
        (func (export "alloc") (param i32) (result i32) i32.const 1024)
        (func (export "call") (param i32 i32) (result i32 i32) {body}))"#
    ))
    .unwrap();
    ModuleCallRequest {
        module_id: format!("mod.{trace}"),
        wasm_hash: Sha256::digest(&wasm)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        trace_id: trace.into(),
        entrypoint: "call".into(),
        input: vec![0xa0],
        wasm_bytes: Arc::from(wasm),
        limits: ModuleLimits {
            max_mem_bytes: 1 << 20,
            max_gas,
            max_output_bytes: 4096,
            max_effects: 1,
            max_emits: 1,
            max_call_rate: 1,
        },
    }
}

fn limits(wall_time_ms: u64) -> WorkerLimitsV1 {
    WorkerLimitsV1 {
        address_space_bytes: 512 << 20,
        max_request_bytes: 1 << 20,
        max_output_bytes: 4096,
        wall_time_ms,
    }
}

fn pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

fn expect_spawned<C>(start: SpawnedMeteredWorkerStartV1<C>) -> SpawnedMeteredWorkerV1<C> {
    match start {
        SpawnedMeteredWorkerStartV1::Spawned(worker) => worker,
        SpawnedMeteredWorkerStartV1::Failed(err) => panic!("unexpected spawn failure: {err:?}"),
    }
}

#[test]
fn concurrent_spawned_workers_match_serial_usage_and_release_pool_in_order() {
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 2 << 30,
    };
    let alloc = Allocator(&pool);
    let (file, _bin_charge) = sealed_fixture(&alloc);
    let baseline = pool.used.load(Ordering::Acquire);
    let stop = AtomicBool::new(false);

    let req_slow = build_request("node-a-slow", 0xa1, 40_000, 1_000_000);
    let req_fast = build_request("node-b-fast", 0xa2, 0, 4_096);

    // Reference serial calls for exact byte-for-byte frame comparison.
    let mut serial_sandbox = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::SealedFd(&file),
        allocator: &alloc,
        limits: limits(10_000),
        cancelled: &stop,
    };
    let mut serial_sink_a = Sink::default();
    let serial_frame_a = match serial_sandbox.call_to_audited_usage_v1(
        &req_slow,
        &mut serial_sink_a,
        &mut || false,
        &mut |_, _| true,
    ) {
        MeteredWorkerOutcomeV1::Delivered(frame) => frame,
        other => panic!("unexpected serial outcome A: {other:?}"),
    };
    let mut serial_sink_b = Sink::default();
    let serial_frame_b = match serial_sandbox.call_to_audited_usage_v1(
        &req_fast,
        &mut serial_sink_b,
        &mut || false,
        &mut |_, _| true,
    ) {
        MeteredWorkerOutcomeV1::Delivered(frame) => frame,
        other => panic!("unexpected serial outcome B: {other:?}"),
    };
    assert_eq!(pool.used.load(Ordering::Acquire), baseline);

    // Spawn A and B concurrently; verify both hold distinct pool reservations simultaneously.
    let mut worker_a = expect_spawned(serial_sandbox.spawn_audited_usage_v1(
        &req_slow,
        &mut || false,
        &mut |_, _| true,
    ));
    let after_a = pool.used.load(Ordering::Acquire);
    assert!(after_a > baseline);

    let mut worker_b = expect_spawned(serial_sandbox.spawn_replayed_usage_v1(
        &req_fast,
        serial_frame_b.request_sha256,
        &mut || false,
        &mut |_, _| true,
    ));
    let after_ab = pool.used.load(Ordering::Acquire);
    assert!(after_ab > after_a);

    let pid_a = worker_a.pid().unwrap();
    let pid_b = worker_b.pid().unwrap();
    assert_ne!(pid_a, pid_b);

    // Poll B and A until both finish, regardless of OS completion order.
    let mut sink_a = Sink::default();
    let mut sink_b = Sink::default();
    let mut out_a = None;
    let mut out_b = None;
    while out_a.is_none() || out_b.is_none() {
        if out_b.is_none()
            && let Some(res) =
                worker_b.try_poll_v1(&stop, &mut sink_b, &mut || false, &mut |_, _| true)
        {
            out_b = Some(res);
        }
        if out_a.is_none()
            && let Some(res) =
                worker_a.try_poll_v1(&stop, &mut sink_a, &mut || false, &mut |_, _| true)
        {
            out_a = Some(res);
        }
        if out_a.is_none() || out_b.is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    assert!(!pid_alive(pid_a));
    assert!(!pid_alive(pid_b));
    // Pool reservation remains held until each handle itself drops.
    assert_eq!(pool.used.load(Ordering::Acquire), after_ab);
    drop(worker_b);
    assert_eq!(pool.used.load(Ordering::Acquire), after_a);
    drop(worker_a);
    assert_eq!(pool.used.load(Ordering::Acquire), baseline);

    let frame_a = match out_a.unwrap() {
        MeteredWorkerOutcomeV1::Delivered(f) => f,
        other => panic!("unexpected parallel outcome A: {other:?}"),
    };
    let frame_b = match out_b.unwrap() {
        MeteredWorkerOutcomeV1::Delivered(f) => f,
        other => panic!("unexpected parallel outcome B: {other:?}"),
    };
    assert_eq!(frame_a, serial_frame_a);
    assert_eq!(frame_b, serial_frame_b);
    assert_eq!(sink_a.bytes, vec![0xa1]);
    assert_eq!(sink_b.bytes, vec![0xa2]);
}

#[test]
fn abort_drop_timeout_and_fixture_rejection_reap_children_and_free_reservations() {
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 2 << 30,
    };
    let alloc = Allocator(&pool);
    let (file, _bin_charge) = sealed_fixture(&alloc);
    let baseline = pool.used.load(Ordering::Acquire);
    let stop = AtomicBool::new(false);

    // 1. FixturePath executable is refused fail-closed before spawn.
    {
        let mut unsealed = BoundedWorkerSandboxV1 {
            executable: WorkerExecutableV1::FixturePath(executable()),
            allocator: &alloc,
            limits: limits(5_000),
            cancelled: &stop,
        };
        let req = build_request("unsealed", 0xa0, 0, 1024);
        let err = match unsealed.spawn_audited_usage_v1(&req, &mut || false, &mut |_, _| true) {
            SpawnedMeteredWorkerStartV1::Failed(err) => err,
            SpawnedMeteredWorkerStartV1::Spawned(_) => panic!("FixturePath must not spawn"),
        };
        match err.cause {
            WorkerExecutionErrorV1::Host(h) => {
                assert_eq!(
                    h.legacy_failure().code,
                    ModuleCallErrorCode::SandboxUnavailable
                );
            }
            other => panic!("expected Host failure, got {other:?}"),
        }
        assert_eq!(pool.used.load(Ordering::Acquire), baseline);
    }

    // 2. Infinite-loop guest under short wall_time_ms times out and reaps child;
    //    concurrent sibling dropped without polling is killed + reaped on Drop.
    let infinite_wasm = wat::parse_str(
        r#"(module (memory (export "memory") 1)
        (func (export "alloc") (param i32) (result i32) i32.const 1024)
        (func (export "call") (param i32 i32) (result i32 i32)
          (loop $spin (br $spin)) i32.const 0 i32.const 0))"#,
    )
    .unwrap();
    let mk_spin = |trace: &str| ModuleCallRequest {
        module_id: "mod.spin".into(),
        wasm_hash: Sha256::digest(&infinite_wasm)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        trace_id: trace.into(),
        entrypoint: "call".into(),
        input: vec![0xa0],
        wasm_bytes: Arc::from(infinite_wasm.as_slice()),
        limits: ModuleLimits {
            max_mem_bytes: 1 << 20,
            max_gas: u64::MAX,
            max_output_bytes: 4096,
            max_effects: 0,
            max_emits: 0,
            max_call_rate: 1,
        },
    };
    let mut sandbox = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::SealedFd(&file),
        allocator: &alloc,
        limits: limits(60),
        cancelled: &stop,
    };
    let timed_out = expect_spawned(sandbox.spawn_audited_usage_v1(
        &mk_spin("timeout-a"),
        &mut || false,
        &mut |_, _| true,
    ));
    let dropped_sibling = expect_spawned(sandbox.spawn_audited_usage_v1(
        &mk_spin("dropped-b"),
        &mut || false,
        &mut |_, _| true,
    ));
    let pid_timeout = timed_out.pid().unwrap();
    let pid_dropped = dropped_sibling.pid().unwrap();

    let mut sink = Sink::default();
    let outcome = timed_out.wait_v1(&stop, &mut sink, &mut || false, &mut |_, _| true);
    assert_eq!(sink.calls, 0);
    match outcome {
        MeteredWorkerOutcomeV1::Failed(err) => match err.cause {
            WorkerExecutionErrorV1::Host(h) => {
                assert_eq!(h.legacy_failure().code, ModuleCallErrorCode::Timeout);
            }
            other => panic!("expected Host Timeout, got {other:?}"),
        },
        other => panic!("expected Timeout failure, got {other:?}"),
    }
    assert!(!pid_alive(pid_timeout));

    // Dropping the untouched in-flight sibling kills & reaps its OS child before releasing charge.
    drop(dropped_sibling);
    assert!(!pid_alive(pid_dropped));
    assert_eq!(pool.used.load(Ordering::Acquire), baseline);
}

#[test]
fn replay_mismatch_trap_long_vm_detail_saturation_and_tempdir_cleanup() {
    let pool = Pool {
        used: AtomicUsize::new(0),
        limit: 2 << 30,
    };
    let alloc = Allocator(&pool);
    let (file, _bin_charge) = sealed_fixture(&alloc);
    let baseline = pool.used.load(Ordering::Acquire);
    let stop = AtomicBool::new(false);
    let mut sandbox = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::SealedFd(&file),
        allocator: &alloc,
        limits: limits(10_000),
        cancelled: &stop,
    };

    // 1. Replay digest mismatch fails closed before spawning any OS child.
    {
        let req = build_request("replay-mismatch", 0xa0, 0, 1024);
        let err = match sandbox.spawn_replayed_usage_v1(
            &req,
            [0xff; 32],
            &mut || false,
            &mut |_, _| true,
        ) {
            SpawnedMeteredWorkerStartV1::Failed(err) => err,
            SpawnedMeteredWorkerStartV1::Spawned(_) => panic!("wrong replay digest must fail"),
        };
        match err.cause {
            WorkerExecutionErrorV1::Host(h) => {
                assert_eq!(
                    h.legacy_failure().code,
                    ModuleCallErrorCode::SandboxUnavailable
                );
            }
            other => panic!("expected Host failure, got {other:?}"),
        }
        assert_eq!(pool.used.load(Ordering::Acquire), baseline);
    }

    // 2. TRAP_TAG (`unreachable`) preserves exact `trap_fuel` and `Vm` failure parity with serial.
    {
        let trap_wasm = wat::parse_str(
            r#"(module (memory (export "memory") 1)
            (func (export "alloc") (param i32) (result i32) i32.const 1024)
            (func (export "call") (param i32 i32) (result i32 i32)
              unreachable))"#,
        )
        .unwrap();
        let req = ModuleCallRequest {
            module_id: "mod.trap".into(),
            wasm_hash: Sha256::digest(&trap_wasm)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            trace_id: "trap-parity".into(),
            entrypoint: "call".into(),
            input: vec![0xa0],
            wasm_bytes: Arc::from(trap_wasm),
            limits: ModuleLimits {
                max_mem_bytes: 1 << 20,
                max_gas: 4096,
                max_output_bytes: 4096,
                max_effects: 0,
                max_emits: 0,
                max_call_rate: 1,
            },
        };
        let mut s1 = Sink::default();
        let serial =
            sandbox.call_to_audited_usage_v1(&req, &mut s1, &mut || false, &mut |_, _| true);
        let mut s2 = Sink::default();
        let spawned =
            expect_spawned(sandbox.spawn_audited_usage_v1(&req, &mut || false, &mut |_, _| true))
                .wait_v1(&stop, &mut s2, &mut || false, &mut |_, _| true);
        let (
            MeteredWorkerOutcomeV1::Failed(serial_err),
            MeteredWorkerOutcomeV1::Failed(spawned_err),
        ) = (serial, spawned)
        else {
            panic!("expected trap failure on both paths");
        };
        assert!(serial_err.trap_fuel.is_some());
        assert_eq!(spawned_err.trap_fuel, serial_err.trap_fuel);
        match (serial_err.cause, spawned_err.cause) {
            (WorkerExecutionErrorV1::Vm(a), WorkerExecutionErrorV1::Vm(b)) => {
                assert_eq!(a, b);
            }
            other => panic!("expected matching Vm failures, got {other:?}"),
        }
    }

    // 3. Non-TRAP_TAG VM failure (OutOfFuel) preserves exact Vm error classification and detail
    // byte-for-byte with serial `call_to_audited_usage_v1` (with `trap_fuel == None`).
    {
        let req = build_request("out-of-fuel-parity", 0xa0, 10_000, 32);
        let mut s1 = Sink::default();
        let serial =
            sandbox.call_to_audited_usage_v1(&req, &mut s1, &mut || false, &mut |_, _| true);
        let mut s2 = Sink::default();
        let spawned =
            expect_spawned(sandbox.spawn_audited_usage_v1(&req, &mut || false, &mut |_, _| true))
                .wait_v1(&stop, &mut s2, &mut || false, &mut |_, _| true);
        match (serial, spawned) {
            (
                MeteredWorkerOutcomeV1::Failed(MeteredWorkerFailureV1 {
                    cause: WorkerExecutionErrorV1::Vm(a),
                    trap_fuel: None,
                    undelivered: None,
                }),
                MeteredWorkerOutcomeV1::Failed(MeteredWorkerFailureV1 {
                    cause: WorkerExecutionErrorV1::Vm(b),
                    trap_fuel: None,
                    undelivered: None,
                }),
            ) => {
                assert_eq!(a.code, ModuleCallErrorCode::OutOfFuel);
                assert_eq!(a, b);
            }
            other => panic!("expected matching OutOfFuel Vm failures, got {other:?}"),
        }
    }

    // 4. Exact fuel saturation (`fuel_used == fuel_limit`) is rejected before calling `sink`.
    {
        let probe_req = build_request("sat-probe", 0xa5, 4, 4096);
        let mut probe_sink = Sink::default();
        let exact_fuel = match expect_spawned(sandbox.spawn_audited_usage_v1(
            &probe_req,
            &mut || false,
            &mut |_, _| true,
        ))
        .wait_v1(&stop, &mut probe_sink, &mut || false, &mut |_, _| true)
        {
            MeteredWorkerOutcomeV1::Delivered(f) => f.usage.fuel_used,
            other => panic!("probe failed: {other:?}"),
        };
        assert!(exact_fuel > 0);
        let sat_req = build_request("sat-probe", 0xa5, 4, exact_fuel);
        let mut sat_sink = Sink::default();
        let sat_outcome =
            expect_spawned(
                sandbox.spawn_audited_usage_v1(&sat_req, &mut || false, &mut |_, _| true),
            )
            .wait_v1(&stop, &mut sat_sink, &mut || false, &mut |_, _| true);
        assert_eq!(sat_sink.calls, 0);
        match sat_outcome {
            MeteredWorkerOutcomeV1::Failed(err) => {
                assert!(err.undelivered.is_none());
                match err.cause {
                    WorkerExecutionErrorV1::Host(h) => {
                        assert_eq!(
                            h.legacy_failure().code,
                            ModuleCallErrorCode::SandboxUnavailable
                        );
                    }
                    other => panic!("expected Host SandboxUnavailable, got {other:?}"),
                }
            }
            other => panic!("saturated fuel must fail closed, got {other:?}"),
        }
    }

    // 5. Verify zero `/tmp/oasis7-spawned-worker-<pid>-*` directories remain leaked.
    let prefix = format!("oasis7-spawned-worker-{}-", std::process::id());
    let leaked: Vec<_> = std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .collect();
    assert!(leaked.is_empty(), "leaked worker tempdirs: {leaked:?}");
    assert_eq!(pool.used.load(Ordering::Acquire), baseline);
}

fn assert_bounded_worker_spawned_err<T, E: std::fmt::Debug>(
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
