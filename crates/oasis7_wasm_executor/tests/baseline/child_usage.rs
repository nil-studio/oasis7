//! One fresh test process per observation. RUSAGE_CHILDREN is cumulative
//! across waited children, so unrelated tests and even a handshake would
//! invalidate a per-worker high-water mark. Keep this off the latency path.
use super::*;
use std::process::Command;

const SAMPLE: &str = "OASIS7_BOUNDED_WORKER_CHILD_RUSAGE_SAMPLE";
const REPORT: &str = "bounded_worker_child_rusage_v1";

fn waited_usage() -> (u64, u64, u64) {
    // Linux x86_64/aarch64 LP64: two timevals, ru_maxrss and 13 other
    // long counters. Also provide space for musl's 16 reserved longs.
    #[repr(C)]
    #[derive(Default)]
    struct Usage {
        user: [i64; 2],
        system: [i64; 2],
        max_rss: i64,
        other: [i64; 13],
        reserved: [i64; 16],
    }
    unsafe extern "C" {
        fn getrusage(who: i32, usage: *mut Usage) -> i32;
    }
    const RUSAGE_CHILDREN: i32 = -1;
    let mut usage = Usage::default();
    // SAFETY: this module is restricted to the Linux LP64 ABIs above.
    // usage is aligned, writable, and large enough for the full result.
    assert_eq!(unsafe { getrusage(RUSAGE_CHILDREN, &mut usage) }, 0);
    let micros = |[seconds, fraction]: [i64; 2]| {
        assert!((0..1_000_000).contains(&fraction));
        u64::try_from(seconds)
            .unwrap()
            .checked_mul(1_000_000)
            .unwrap()
            .checked_add(fraction as u64)
            .unwrap()
    };
    (
        u64::try_from(usage.max_rss).unwrap(),
        micros(usage.user),
        micros(usage.system),
    )
}

const CGROUP_PEAK_ENV: &str = "OASIS7_WORKER_CGROUP_PEAK_PATH";

fn parse_status_kib(status: &str, field: &str) -> Option<u64> {
    for line in status.lines() {
        let Some(rest) = line.strip_prefix(field) else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let value = parts.next()?.parse::<u64>().ok()?;
        let unit = parts.next()?;
        if unit == "kB" {
            return Some(value);
        }
    }
    None
}

fn read_self_rss_and_hwm_kib() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/self/status").expect("read /proc/self/status");
    let rss = parse_status_kib(&status, "VmRSS:").expect("parse parent VmRSS");
    let hwm = parse_status_kib(&status, "VmHWM:").expect("parse parent VmHWM");
    (rss, hwm)
}

fn reset_self_hwm() {
    std::fs::write("/proc/self/clear_refs", b"5\n")
        .expect("reset parent VmHWM via /proc/self/clear_refs");
}

fn read_optional_cgroup_peak_bytes() -> Option<u64> {
    let path = std::env::var_os(CGROUP_PEAK_ENV)?;
    let raw = std::fs::read_to_string(&path).expect("read dedicated cgroup memory.peak");
    Some(
        raw.trim()
            .parse::<u64>()
            .expect("parse dedicated cgroup memory.peak bytes"),
    )
}

fn measure_child(input_bytes: usize, index: usize) {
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
    let mut request = request(false);
    request.limits.max_gas = 1024;
    request.input = vec![0; input_bytes];
    let mut sink = Sink {
        bytes: Vec::new(),
        calls: 0,
    };
    assert_eq!(waited_usage(), (0, 0, 0));
    reset_self_hwm();
    let (parent_pre_rss_kib, _) = read_self_rss_and_hwm_kib();
    worker.call_to_typed_v1(&request, &mut sink).unwrap();
    let (_, parent_call_hwm_kib) = read_self_rss_and_hwm_kib();
    let (peak_kib, user_us, system_us) = waited_usage();
    let cgroup_peak_bytes = read_optional_cgroup_peak_bytes();
    let tree_peak_upper_bound_kib = parent_call_hwm_kib.checked_add(peak_kib).unwrap();
    assert!(parent_pre_rss_kib > 0);
    assert!(parent_call_hwm_kib >= parent_pre_rss_kib);
    assert!(peak_kib > 0);
    assert_eq!(sink.calls, 1);
    assert_eq!(sink.bytes, [0xa0]);
    assert_eq!(pool.used.load(Ordering::Acquire), fee);
    drop(sealed);
    drop(charge);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);

    // parent_call_hwm_kib is scoped to this single call via /proc/self/clear_refs=5;
    // tree_peak_upper_bound_kib is a strict upper bound unless a dedicated per-call
    // cgroup v2 memory.peak file is supplied via OASIS7_WORKER_CGROUP_PEAK_PATH.
    let exact_tree_peak = cgroup_peak_bytes.is_some();
    eprintln!(
        "{REPORT} input_bytes={input_bytes} index={index} sealed_fixture=true executable_sha256={digest} wasm_hash={} debug_assertions={} child_maxrss_kib={peak_kib} child_user_us={user_us} child_system_us={system_us} parent_pre_rss_kib={parent_pre_rss_kib} parent_call_hwm_kib={parent_call_hwm_kib} tree_peak_upper_bound_kib={tree_peak_upper_bound_kib} cgroup_memory_peak_bytes={cgroup_peak_bytes:?} exact_tree_peak={exact_tree_peak}",
        request.wasm_hash,
        cfg!(debug_assertions),
    );
}

#[test]
fn status_kib_parser_and_tree_peak_upper_bound_are_exact() {
    let sample = "Name:\tworker\nVmHWM:\t   16384 kB\nVmRSS:\t   12288 kB\n";
    assert_eq!(parse_status_kib(sample, "VmHWM:"), Some(16384));
    assert_eq!(parse_status_kib(sample, "VmRSS:"), Some(12288));
    assert_eq!(parse_status_kib(sample, "VmPeak:"), None);
}

#[test]
fn isolated_sealed_worker_reports_waited_child_usage() {
    let sizes = [0, 1, 256, 4096];
    let repeats = if cfg!(debug_assertions) { 1 } else { 16 };
    if let Some(sample) = std::env::var_os(SAMPLE) {
        // An inherited sample selector must not shorten a normal matrix run.
        assert!(std::env::args_os().any(|arg| arg == "--exact"));
        let ordinal = sample.to_str().unwrap().parse::<usize>().unwrap();
        measure_child(sizes[ordinal / repeats], ordinal % repeats);
        return;
    }
    let binary = std::env::current_exe().unwrap();
    for ordinal in 0..sizes.len() * repeats {
        let output = Command::new(&binary)
            .args([
                "--exact",
                "baseline::child_usage::isolated_sealed_worker_reports_waited_child_usage",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(SAMPLE, ordinal.to_string())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        // Check the sample identity too. A stale --exact filter can exit
        // successfully with zero tests and must never count as evidence.
        let prefix = format!(
            "{REPORT} input_bytes={} index={} ",
            sizes[ordinal / repeats],
            ordinal % repeats,
        );
        let mut reports = stderr.lines().filter(|line| line.starts_with(REPORT));
        let line = reports.next().expect("missing worker rusage report");
        assert!(line.starts_with(&prefix));
        assert!(reports.next().is_none());
        eprintln!("{line}");
    }
}
