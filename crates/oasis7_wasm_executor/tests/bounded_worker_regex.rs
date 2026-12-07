use oasis7_wasm_abi::{CanonicalCborAllocator, CanonicalCborStreamError};
use oasis7_wasm_executor::bounded_worker::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
#[derive(Debug)]
struct Pool {
    used: AtomicUsize,
    max: usize,
}
#[derive(Debug)]
struct Charge<'a> {
    pool: &'a Pool,
    n: usize,
}
impl Drop for Charge<'_> {
    fn drop(&mut self) {
        self.pool.used.fetch_sub(self.n, Ordering::AcqRel);
    }
}
impl<'a> CanonicalCborAllocator for &'a Pool {
    type Charge = Charge<'a>;
    fn reserve(&self, n: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        self.used
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(n).filter(|used| *used <= self.max)
            })
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("regex test pool"))?;
        Ok(Charge { pool: self, n })
    }
}
fn limits() -> WorkerLimitsV1 {
    WorkerLimitsV1 {
        address_space_bytes: 256 << 20,
        max_request_bytes: 1 << 20,
        max_output_bytes: 8192,
        wall_time_ms: 5000,
    }
}
#[test]
fn cancelled_and_unsealed_are_not_false() {
    let pool = Pool {
        used: AtomicUsize::new(0),
        max: 300 << 20,
    };
    let allocator = &pool;
    let stop = AtomicBool::new(false);
    let mut host = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::FixturePath(std::path::Path::new(env!(
            "CARGO_BIN_EXE_oasis7-wasm-worker"
        ))),
        allocator: &allocator,
        limits: limits(),
        cancelled: &stop,
    };
    let probes = [RegexProbeV1 {
        pattern: "x",
        text: Some("x"),
    }];
    assert!(matches!(
        host.match_regex_batch_v1(&probes, &mut || true),
        Err(RegexWorkerErrorV1::Cancelled)
    ));
    assert!(matches!(
        host.match_regex_batch_v1(&probes, &mut || false),
        Err(RegexWorkerErrorV1::Unsupported)
    ));
    assert!(matches!(
        host.match_regex_batch_v2(&probes, &mut || true),
        Err(RegexWorkerErrorV2::Cancelled)
    ));
    assert!(matches!(
        host.match_regex_batch_v2(&probes, &mut || false),
        Err(RegexWorkerErrorV2::Unsupported)
    ));
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
fn sealed() -> std::fs::File {
    use std::os::fd::{AsRawFd, FromRawFd};
    unsafe extern "C" {
        fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    let fd = unsafe { memfd_create(c"regex-worker-fixture".as_ptr(), 3) };
    assert!(fd >= 0);
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    let mut source = std::fs::File::open(env!("CARGO_BIN_EXE_oasis7-wasm-worker")).unwrap();
    std::io::copy(&mut source, &mut file).unwrap();
    assert_eq!(unsafe { fcntl(file.as_raw_fd(), 1033, 15) }, 0);
    file
}
#[test]
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
fn sealed_regex_batch_holds_charge_and_preserves_semantics() {
    let file = sealed();
    let pool = Pool {
        used: AtomicUsize::new(0),
        max: 300 << 20,
    };
    let allocator = &pool;
    let stop = AtomicBool::new(false);
    let mut host = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::SealedFd(&file),
        allocator: &allocator,
        limits: limits(),
        cancelled: &stop,
    };
    let probes = [
        RegexProbeV1 {
            pattern: "^a+$",
            text: Some("aaa"),
        },
        RegexProbeV1 {
            pattern: "^a+$",
            text: Some("b"),
        },
        RegexProbeV1 {
            pattern: "[a-z]+",
            text: None,
        },
    ];
    let result = host.match_regex_batch_v1(&probes, &mut || false).unwrap();
    assert_eq!(result.values(), &[true, false, true]);
    assert!(pool.used.load(Ordering::Acquire) > 0);
    drop(result);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
    assert!(matches!(
        host.match_regex_batch_v1(
            &[RegexProbeV1 {
                pattern: "[",
                text: None
            }],
            &mut || false
        ),
        Err(RegexWorkerErrorV1::InvalidPattern { probe: 0 })
    ));
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
    // Admission failure and kernel exhaustion are errors, with no result owner or retained fee.
    host.limits.address_space_bytes = 400 << 20;
    assert!(matches!(
        host.match_regex_batch_v1(&probes, &mut || false),
        Err(RegexWorkerErrorV1::Admission(_))
    ));
    host.limits.address_space_bytes = 1 << 20;
    assert!(matches!(
        host.match_regex_batch_v1(&probes, &mut || false),
        Err(RegexWorkerErrorV1::Host(_))
    ));
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[test]
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
fn regex_wait_polls_callback_and_releases_after_join() {
    let file = sealed();
    let pool = Pool {
        used: AtomicUsize::new(0),
        max: 300 << 20,
    };
    let allocator = &pool;
    let stop = AtomicBool::new(false);
    let mut host = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::SealedFd(&file),
        allocator: &allocator,
        limits: limits(),
        cancelled: &stop,
    };
    let probes = [RegexProbeV1 {
        pattern: "(?:a|b){10000}",
        text: Some("a"),
    }];
    let start = std::time::Instant::now();
    let result = host.match_regex_batch_v1(&probes, &mut || {
        start.elapsed() >= std::time::Duration::from_millis(1)
    });
    assert!(matches!(result, Err(RegexWorkerErrorV1::Cancelled)));
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[test]
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
fn native_bound_regex_without_actual_verifier_never_falls_back() {
    let file = sealed();
    let pool = Pool {
        used: AtomicUsize::new(0),
        max: 300 << 20,
    };
    let allocator = &pool;
    let stop = AtomicBool::new(false);
    let mut host = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::NativeBoundSealedFd {
            file: &file,
            descriptor: &[0xa0],
        },
        allocator: &allocator,
        limits: limits(),
        cancelled: &stop,
    };
    let probes = [RegexProbeV1 {
        pattern: "x",
        text: Some("x"),
    }];
    // The actual generic fixture can execute regex, but lacks the binary
    // owner's native verifier. A bound request cannot use its generic lane.
    assert!(matches!(
        host.match_regex_batch_v1(&probes, &mut || false),
        Err(RegexWorkerErrorV1::Host(_))
    ));
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
    assert!(matches!(
        host.match_regex_batch_v1(&probes, &mut || true),
        Err(RegexWorkerErrorV1::Cancelled)
    ));
    assert!(matches!(
        host.match_regex_batch_v2(&probes, &mut || false),
        Err(RegexWorkerErrorV2::Host(_))
    ));
    assert!(matches!(
        host.match_regex_batch_v2(&probes, &mut || true),
        Err(RegexWorkerErrorV2::Cancelled)
    ));
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[test]
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
fn sealed_regex_v2_complete_original_diagnostic_and_v1_compatibility() {
    let file = sealed();
    let pool = Pool {
        used: AtomicUsize::new(0),
        max: 300 << 20,
    };
    let allocator = &pool;
    let stop = AtomicBool::new(false);
    let mut host = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::SealedFd(&file),
        allocator: &allocator,
        limits: limits(),
        cancelled: &stop,
    };
    host.limits.max_request_bytes = 8 << 20;
    host.limits.max_output_bytes = 4 << 20;
    // The original exact V1 handshake must accept this same new binary.
    let handshake = oasis7_wasm_abi::ModuleCallRequest {
        module_id: String::new(),
        trace_id: String::new(),
        entrypoint: String::new(),
        wasm_hash: String::new(),
        input: Vec::new(),
        limits: Default::default(),
        wasm_bytes: Default::default(),
    };
    host.verify_native_protocol_v1(&handshake).unwrap();
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
    let probes = [
        RegexProbeV1 {
            pattern: "^a+$",
            text: Some("aaa"),
        },
        RegexProbeV1 {
            pattern: "^a+$",
            text: Some("b"),
        },
    ];
    let expected = [true, false];
    let v1 = host.match_regex_batch_v1(&probes, &mut || false).unwrap();
    assert_eq!(v1.values(), expected);
    drop(v1);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
    let v2 = host.match_regex_batch_v2(&probes, &mut || false).unwrap();
    assert_eq!(v2.values(), expected);
    drop(v2);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
    // This valid, shallow comment pattern is admitted by Hot and exceeds V1's 64KiB cap.
    let long_valid = format!("(?x)#{}", "a".repeat((64 << 10) + 1));
    let text = "a".repeat((4 << 20) + 1);
    let wider = [
        RegexProbeV1 {
            pattern: &long_valid,
            text: None,
        },
        RegexProbeV1 {
            pattern: "never-match",
            text: Some(&text),
        },
    ];
    let expected_wider = wider
        .iter()
        .map(|p| {
            let regex = regex::Regex::new(p.pattern).unwrap();
            p.text.is_none_or(|text| regex.is_match(text))
        })
        .collect::<Vec<_>>();
    let actual_wider = host.match_regex_batch_v2(&wider, &mut || false).unwrap();
    assert_eq!(actual_wider.values(), expected_wider);
    drop(actual_wider);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
    // The comment costs very little AST space but the original diagnostic must reproduce it.
    let pattern = format!("(?x)#{}\n[", "字".repeat((1 << 20) / 3 + 1));
    let expected = regex::Regex::new(&pattern).unwrap_err().to_string();
    assert!(expected.len() > 1 << 20);
    let error = match host.match_regex_batch_v2(
        &[RegexProbeV1 {
            pattern: &pattern,
            text: None,
        }],
        &mut || false,
    ) {
        Err(RegexWorkerErrorV2::InvalidPattern(error)) => error,
        other => panic!(
            "unexpected diagnostic outcome: {}",
            match other {
                Ok(_) => "success",
                Err(_) => "fault",
            }
        ),
    };
    assert_eq!(error.probe(), 0);
    assert_eq!(error.detail(), expected);
    let retained = pool.used.load(Ordering::Acquire);
    assert_eq!(
        retained,
        std::mem::size_of::<RegexDiagnosticV2<Charge<'_>>>() + expected.len()
    );
    assert!(matches!(
        host.match_regex_batch_v1(
            &[RegexProbeV1 {
                pattern: "[",
                text: None
            }],
            &mut || false
        ),
        Err(RegexWorkerErrorV1::InvalidPattern { probe: 0 })
    ));
    assert_eq!(pool.used.load(Ordering::Acquire), retained);
    host.limits.max_output_bytes = (REGEX_RESPONSE_HEADER_BYTES_V2 + 1) as u64;
    assert!(matches!(
        host.match_regex_batch_v2(
            &[RegexProbeV1 {
                pattern: "[",
                text: None
            }],
            &mut || false
        ),
        Err(RegexWorkerErrorV2::Limit)
    ));
    assert_eq!(pool.used.load(Ordering::Acquire), retained);
    drop(host);
    drop(file);
    assert_eq!(error.detail(), expected);
    drop(error);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[test]
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
fn sealed_regex_v2_provider_cancel_keeps_its_cause_and_returns_charges() {
    let file = sealed();
    let pool = Pool {
        used: AtomicUsize::new(0),
        max: 300 << 20,
    };
    let allocator = &pool;
    let stop = AtomicBool::new(false);
    let mut host = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::SealedFd(&file),
        allocator: &allocator,
        limits: limits(),
        cancelled: &stop,
    };
    let mut provider_phase_seen = false;
    let result = host.match_regex_batch_v2(
        &[RegexProbeV1 {
            pattern: "^a+$",
            text: Some("aaa"),
        }],
        &mut || {
            // Initial pre-scan checks have no charge. Only cancel once the
            // real provider's process/result admission is held; this exercises
            // its error return, rather than the early cancellation fast path.
            if pool.used.load(Ordering::Acquire) != 0 {
                provider_phase_seen = true;
                true
            } else {
                false
            }
        },
    );
    assert!(provider_phase_seen);
    assert!(matches!(result, Err(RegexWorkerErrorV2::Cancelled)));
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}
