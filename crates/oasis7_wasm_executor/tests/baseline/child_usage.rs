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
    worker.call_to_typed_v1(&request, &mut sink).unwrap();
    let (peak_kib, user_us, system_us) = waited_usage();
    assert!(peak_kib > 0);
    assert_eq!(sink.calls, 1);
    assert_eq!(sink.bytes, [0xa0]);
    assert_eq!(pool.used.load(Ordering::Acquire), fee);
    drop(sealed);
    drop(charge);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);

    // This is the kernel's lifetime high-water mark for one waited
    // Worker. It must not be added to an independent parent peak.
    eprintln!(
        "{REPORT} input_bytes={input_bytes} index={index} sealed_fixture=true executable_sha256={digest} wasm_hash={} debug_assertions={} child_maxrss_kib={peak_kib} child_user_us={user_us} child_system_us={system_us} exact_tree_peak=false",
        request.wasm_hash,
        cfg!(debug_assertions),
    );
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
