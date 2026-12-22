//! Standalone Linux Release full-tick `RulePlan` benchmark example (#9170).
//!
//! Doubles as its own kernel-sealed worker executable when invoked with
//! `--oasis7-wasm-worker-v1` (identical to `bounded_worker_stages`), ensuring
//! zero unauthenticated `FixturePath` fallback and zero `Cargo.toml` binary
//! target additions.

fn main() {
    #[cfg(not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64"),
        feature = "wasmtime",
        feature = "test-support"
    )))]
    {
        eprintln!(
            "rule_plan_full_tick_bench requires Linux x86_64/aarch64 with --features wasmtime,test-support"
        );
        std::process::exit(1);
    }

    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64"),
        feature = "wasmtime",
        feature = "test-support"
    ))]
    linux::run();
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime",
    feature = "test-support"
))]
mod linux {
    use oasis7_runtime::{RulePlanBenchRunConfig, run_full_tick_rule_plan_benchmark_to_json};
    use oasis7_wasm_executor::{
        bounded_worker::worker_main_v1, prepared_worker::benchmark::catalog,
    };
    use sha2::{Digest, Sha256};
    use std::{
        fs::File,
        os::fd::{AsRawFd, FromRawFd},
        os::unix::fs::FileExt,
        path::PathBuf,
        process::Command,
    };

    fn seal_worker_executable(source: &File) -> File {
        let fd = unsafe {
            libc::memfd_create(
                c"oasis7-rule-plan-bench-worker".as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        };
        assert!(fd >= 0, "memfd_create failed");
        let mut sealed = unsafe { File::from_raw_fd(fd) };
        let len = source.metadata().expect("worker metadata").len();
        assert_eq!(
            std::io::copy(&mut &*source, &mut sealed).expect("copy worker to memfd"),
            len
        );
        assert_eq!(
            unsafe { libc::fcntl(sealed.as_raw_fd(), libc::F_ADD_SEALS, 15) },
            0,
            "F_ADD_SEALS failed"
        );
        sealed
    }

    fn sha256_file(file: &File) -> String {
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 << 10];
        let mut offset = 0u64;
        let len = file.metadata().expect("file metadata").len();
        while offset < len {
            let n = file.read_at(&mut buf, offset).expect("pread sealed worker");
            assert!(n > 0, "unexpected EOF hashing sealed worker");
            hasher.update(&buf[..n]);
            offset += n as u64;
        }
        hex::encode(hasher.finalize())
    }

    fn detect_rustc_version() -> String {
        Command::new("rustc")
            .arg("--version")
            .output()
            .ok()
            .and_then(|o| {
                o.status
                    .success()
                    .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
            })
            .unwrap_or_else(|| "rustc (unknown)".to_string())
    }

    fn thread_ns() -> u64 {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: ts is a writable timespec for the duration of the call.
        let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
        assert_eq!(rc, 0, "thread CPU clock unavailable");
        ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
    }

    fn thread_usage() -> [u64; 5] {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
        // SAFETY: getrusage writes a complete rusage on success. No read on failure.
        let rc = unsafe { libc::getrusage(libc::RUSAGE_THREAD, usage.as_mut_ptr()) };
        assert_eq!(rc, 0, "thread resource usage unavailable");
        // SAFETY: the call above succeeded.
        let usage = unsafe { usage.assume_init() };
        [
            thread_ns(),
            usage.ru_nvcsw.try_into().expect("voluntary switches"),
            usage.ru_nivcsw.try_into().expect("involuntary switches"),
            usage.ru_minflt.try_into().expect("minor faults"),
            usage.ru_majflt.try_into().expect("major faults"),
        ]
    }

    pub(super) fn run() {
        oasis7_wasm_executor::worker_bench::configure_benchmark_thread();
        if std::env::args()
            .nth(1)
            .is_some_and(|a| a.starts_with("--oasis7-") && a.contains("worker"))
        {
            if worker_main_v1().is_err() {
                std::process::exit(1);
            }
            return;
        }

        let mut args = std::env::args().skip(1);
        let mut out_path: Option<PathBuf> = None;
        let mut native_order = None;
        let mut floor_tail = false;
        let mut catalog_dir = None;
        let mut cfg = RulePlanBenchRunConfig::default();

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--native-tail-order" | "--native-floor-order" => {
                    assert!(native_order.is_none(), "select a single native tail order");
                    floor_tail = arg == "--native-floor-order";
                    native_order = Some(
                        args.next()
                            .expect("missing order")
                            .parse::<usize>()
                            .expect("integer order"),
                    );
                }
                "--prepare-catalog" => {
                    catalog_dir = Some(PathBuf::from(
                        args.next().expect("missing catalog directory"),
                    ));
                }
                "--out" => {
                    out_path = Some(PathBuf::from(
                        args.next().expect("--out requires a file path"),
                    ));
                }
                "--steady-ticks" => {
                    cfg.steady_ticks_matrix = args
                        .next()
                        .expect("--steady-ticks requires an integer")
                        .parse()
                        .expect("valid u64 --steady-ticks");
                }
                "--long-steady-ticks" => {
                    cfg.long_steady_ticks = args
                        .next()
                        .expect("--long-steady-ticks requires an integer")
                        .parse()
                        .expect("valid u64 --long-steady-ticks");
                }
                "--max-in-flight" => {
                    cfg.parallel_max_in_flight = args
                        .next()
                        .expect("--max-in-flight requires an integer")
                        .parse()
                        .expect("valid usize --max-in-flight");
                }
                other => {
                    eprintln!("unknown argument '{other}'");
                    std::process::exit(2);
                }
            }
        }

        let out = out_path.expect("missing required --out <measurements.json>");
        let worker_src_path = std::env::var_os("OASIS7_WASM_WORKER_TEST_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let exe = std::env::current_exe().expect("current_exe");
                if let Some(release_dir) = exe.parent().and_then(|p| p.parent()) {
                    let sibling = release_dir.join("oasis7-wasm-worker");
                    if sibling.is_file() {
                        return sibling;
                    }
                }
                exe
            });
        let source = File::open(&worker_src_path).expect("open worker binary");
        let sealed = seal_worker_executable(&source);
        let worker_sha = sha256_file(&sealed);
        let rustc_ver = detect_rustc_version();

        if catalog_dir.is_some() {
            assert!(native_order.is_none());
            cfg.steady_ticks_matrix = 1;
            cfg.long_steady_ticks = 1;
            catalog::begin_discovery();
        }
        if let Some(order) = native_order {
            if floor_tail {
                cfg.run_native_floor_tail(&sealed, &worker_sha, &out, order, thread_usage)
            } else {
                cfg.run_native_tail(&sealed, &worker_sha, &out, order, thread_ns)
            }
            .expect("native tail diagnostic");
            return;
        }
        run_full_tick_rule_plan_benchmark_to_json(&sealed, &worker_sha, &rustc_ver, &out, cfg)
            .expect("run_full_tick_rule_plan_benchmark_to_json");
        if let Some(dir) = catalog_dir {
            catalog::finish_discovery(&dir).expect("catalog preparation");
        }
    }
}
