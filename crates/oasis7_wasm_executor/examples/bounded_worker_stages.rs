//! Independent stage diagnostic for #9170. The example executable doubles as
//! its own sealed fixture. It runs the real single-use worker and inspects
//! the process-local metrics *after* the worker has flushed its normal reply.
//! This binary and diagnostic pipe are never used in the latency population.

fn main() {
    if !cfg!(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64"),
        feature = "wasmtime"
    )) {
        eprintln!("bounded_worker_stages requires the Linux Wasmtime worker backend");
        std::process::exit(1);
    }
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64"),
        feature = "wasmtime"
    ))]
    linux::run();
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
#[path = "../tests/baseline/fixture.rs"]
mod fixture;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
#[path = "../tests/baseline/fixture_files.rs"]
mod fixture_files;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
mod linux {
    use oasis7_wasm_abi::{module_raw_output::ModuleRawOutputSinkV1, *};
    use oasis7_wasm_executor::{bounded_worker::*, snapshot_global_wasm_executor_metrics};
    use std::{
        fs::File,
        io::{Read, Write},
        os::fd::{AsRawFd, FromRawFd, OwnedFd},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        time::Instant,
    };

    use super::{fixture::*, fixture_files::*};

    // Only this single-threaded example process spawns a fixture with an
    // inherited diagnostic writer. A fresh anonymous pipe per invocation
    // separates the observation from the ordinary stdout wire protocol.
    const REPORT_FD: i32 = 42;

    fn report_pipe() -> (std::io::PipeReader, OwnedFd) {
        unsafe extern "C" {
            fn fcntl(fd: i32, command: i32, ...) -> i32;
        }
        let (reader, writer) = std::io::pipe().unwrap();
        // SAFETY: F_DUPFD duplicates the live writer into an unused slot.
        // Never overwrite another descriptor if the slot is occupied.
        let fd = unsafe { fcntl(writer.as_raw_fd(), 0, REPORT_FD) };
        assert!(fd >= 0);
        // SAFETY: the successful duplication transfers a newly owned FD.
        let inherited = unsafe { OwnedFd::from_raw_fd(fd) };
        assert_eq!(fd, REPORT_FD, "diagnostic descriptor already occupied");
        (reader, inherited)
    }

    pub(super) fn run() {
        if std::env::args().nth(1).as_deref() == Some("--oasis7-wasm-worker-v1") {
            observe_child();
        } else {
            assert_eq!(std::env::args().len(), 1);
            measure();
        }
    }

    fn observe_child() {
        let start = Instant::now();
        worker_main_v1().unwrap();
        publish_report(start);
    }

    fn publish_report(start: Instant) {
        let worker_ns = u64::try_from(start.elapsed().as_nanos()).unwrap();
        let metrics = snapshot_global_wasm_executor_metrics();
        assert!(metrics.metrics_available && metrics.failure_by_code.is_empty());
        assert_eq!(metrics.calls_total, 1);
        assert_eq!(metrics.compile_misses, 1);
        assert_eq!(metrics.memory_cache_hits, 0);
        assert_eq!(metrics.disk_cache_hits, 0);
        let path = format!("/proc/self/fd/{REPORT_FD}");
        use std::os::unix::fs::FileTypeExt;
        assert!(std::fs::metadata(&path).unwrap().file_type().is_fifo());
        let mut pipe = File::options().write(true).open(path).unwrap();
        for value in [
            worker_ns,
            metrics.compile_ms_total,
            metrics.instantiate_ms_total,
            metrics.entrypoint_call_ms_total,
        ] {
            pipe.write_all(&value.to_be_bytes()).unwrap();
        }
    }

    fn read_report(mut reader: std::io::PipeReader) -> [u64; 4] {
        let values = std::array::from_fn(|_| {
            let mut bytes = [0; 8];
            reader.read_exact(&mut bytes).unwrap();
            u64::from_be_bytes(bytes)
        });
        assert_eq!(reader.read(&mut [0]).unwrap(), 0);
        values
    }

    fn measure() {
        let source = File::open(std::env::current_exe().unwrap()).unwrap();
        let fee = usize::try_from(source.metadata().unwrap().len())
            .unwrap()
            .checked_add(4096)
            .unwrap();
        let pool = Pool {
            used: AtomicUsize::new(0),
            limit: fee.checked_add(600 << 20).unwrap(),
        };
        let allocator = Allocator(&pool);
        let charge = allocator.reserve(fee).unwrap();
        let sealed = sealed_fixture(&source);
        let digest = fixture_sha256(&sealed);
        let stop = AtomicBool::new(false);
        let mut worker = BoundedWorkerSandboxV1 {
            executable: WorkerExecutableV1::SealedFd(&sealed),
            allocator: &allocator,
            limits: limits(512 << 20),
            cancelled: &stop,
        };
        let repeats = if cfg!(debug_assertions) { 1 } else { 16 };
        for input_bytes in [0, 1, 256, 4096] {
            let mut request = request(false);
            request.input = vec![0; input_bytes];
            request.limits.max_gas = 1024;
            for index in 0..repeats {
                let (reader, writer) = report_pipe();
                let mut sink = Sink {
                    bytes: Vec::new(),
                    calls: 0,
                };
                let start = Instant::now();
                worker.call_to_typed_v1(&request, &mut sink).unwrap();
                let outer_ns = start.elapsed().as_nanos();
                drop(writer);
                assert_eq!(sink.calls, 1);
                assert_eq!(sink.bytes, [0xa0]);
                assert_eq!(pool.used.load(Ordering::Acquire), fee);
                let [worker_ns, compile_ms, instantiate_ms, entrypoint_ms] = read_report(reader);
                let stage_ms = compile_ms + instantiate_ms + entrypoint_ms;
                assert!(stage_ms <= worker_ns / 1_000_000);
                assert!(u128::from(worker_ns) <= outer_ns);
                // Stage counters are independently truncated to milliseconds.
                // The worker interval also includes request reading, engine
                // setup, output writing and teardown. Neither interval
                // isolates pure IPC or startup overhead by subtraction.
                eprintln!(
                    "bounded_worker_stages_v1 sealed_test_fixture=true executable_sha256={digest} wasm_hash={} debug_assertions={} input_bytes={input_bytes} index={index} compile_misses=1 compile_ms={compile_ms} instantiate_ms={instantiate_ms} entrypoint_ms={entrypoint_ms} resolution_ms=1 worker_main_ns={worker_ns} outer_ns={outer_ns}",
                    request.wasm_hash,
                    cfg!(debug_assertions),
                );
            }
        }
        drop(sealed);
        drop(charge);
        assert_eq!(pool.used.load(Ordering::Acquire), 0);
    }

    // Exercise the snapshot checks and report channel under Cargo's test
    // harness. Only running this example as a binary launches the sealed
    // diagnostic worker, so these in-process values are never reported.
    #[test]
    fn cold_store_reports_one_compile_and_a_complete_timing_record() {
        use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};

        let (reader, writer) = report_pipe();
        let mut request = request(false);
        request.limits.max_gas = 1024;
        let start = Instant::now();
        let executor = WasmExecutor::new_for_bounded_worker_v1(WasmExecutorConfig {
            max_fuel: request.limits.max_gas,
            max_mem_bytes: request.limits.max_mem_bytes,
            max_output_bytes: request.limits.max_output_bytes,
            ..WasmExecutorConfig::default()
        })
        .unwrap();
        let ((), usage) = executor
            .call_with_trusted_usage_v1(&request, |bytes| {
                assert_eq!(bytes, [0xa0]);
                Ok(())
            })
            .unwrap();
        assert_eq!(usage.output_bytes, 1);
        publish_report(start);
        drop(writer);
        let [elapsed, compile, instantiate, entrypoint] = read_report(reader);
        assert!(compile + instantiate + entrypoint <= elapsed / 1_000_000);
    }
}
