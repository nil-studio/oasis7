use super::*;

#[cfg(feature = "wasmtime")]
mod engine_contract;

mod metrics_and_cache;
#[cfg(feature = "wasmtime")]
use metrics_and_cache::unique_temp_cache_dir;

#[test]
fn deterministic_replay_requires_finite_budgets_and_preserves_mode_on_clone() {
    let config = WasmExecutorConfig {
        max_fuel: 0,
        ..Default::default()
    };
    assert_wasm_executor_err(
        &WasmExecutor::new_for_deterministic_replay(config),
        "WasmExecutor::new_for_deterministic_replay(config)",
    );
    let executor =
        WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap();
    assert!(!executor.wall_clock_timeout_enabled);
    assert!(!executor.clone().wall_clock_timeout_enabled);
    #[cfg(feature = "wasmtime")]
    {
        let legacy = WasmExecutor::new(WasmExecutorConfig::default()).unwrap();
        assert!(!executor.engine().get_memory_init_cow());
        assert!(legacy.engine().get_memory_init_cow());
        // A legacy compiled artifact cannot bypass the deterministic lowering.
        assert_ne!(
            compiled_engine_fingerprint(executor.engine(), executor.config()),
            compiled_engine_fingerprint(legacy.engine(), legacy.config())
        );
    }
    assert!(
        WasmExecutor::new(WasmExecutorConfig::default())
            .unwrap()
            .wall_clock_timeout_enabled
    );
}

#[test]
#[cfg(all(feature = "wasmtime", target_os = "linux"))]
fn deterministic_replay_keeps_derived_heap_out_of_native_backing_file_inventory() {
    const CHILD: &str = "OASIS7_DETERMINISTIC_MAPPING_TEST_CHILD";
    const RECEIPT: &str = "OASIS7_DETERMINISTIC_MAPPING_CHECK_PASSED";
    // /proc/self/maps belongs to the whole process. Other parallel tests use
    // legacy COW engines and may create deleted memfd mappings legitimately.
    // Keep this inventory assertion strict, but observe only this test process.
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::deterministic_replay_keeps_derived_heap_out_of_native_backing_file_inventory",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "isolated deterministic mapping test failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .any(|line| line == RECEIPT),
            "isolated deterministic mapping test did not execute its assertion"
        );
        return;
    }
    let before = std::fs::read_to_string("/proc/self/maps").unwrap();
    let executor = WasmExecutor::new_for_deterministic_replay(Default::default()).unwrap();
    let module = wasmtime::Module::new(
        executor.engine(),
        wat::parse_str(
            r#"
        (module
            (memory (export "memory") 2)
            (data (i32.const 0) "original-state")
            (func (export "read") (result i32) i32.const 0 i32.load8_u))
    "#,
        )
        .unwrap(),
    )
    .unwrap();
    let mut store = wasmtime::Store::new(executor.engine(), ());
    store.set_fuel(1024).unwrap();
    store.set_epoch_deadline(u64::MAX);
    let instance = wasmtime::Instance::new(&mut store, &module, &[]).unwrap();
    assert_eq!(
        instance
            .get_typed_func::<(), i32>(&mut store, "read")
            .unwrap()
            .call(&mut store, ())
            .unwrap(),
        b'o' as i32
    );
    let after = std::fs::read_to_string("/proc/self/maps").unwrap();
    for mapping in after
        .lines()
        .filter(|line| !before.lines().any(|old| old == *line))
    {
        // A missing pathname or deleted file with a nonzero inode would make
        // the strict original-native-file capturer correctly refuse this run.
        let fields = mapping.split_whitespace().collect::<Vec<_>>();
        if fields[4] != "0" {
            assert!(fields.len() >= 6 && fields[5].starts_with('/'), "{mapping}");
            assert!(!mapping.ends_with(" (deleted)"), "{mapping}");
        }
    }
    eprintln!("{RECEIPT}");
}

#[test]
#[cfg(feature = "wasmtime")]
fn deterministic_replay_canonicalizes_relaxed_simd_out_of_range_swizzle() {
    let executor = WasmExecutor::new_for_deterministic_replay(Default::default()).unwrap();
    let module = wasmtime::Module::new(
        executor.engine(),
        wat::parse_str(
            r#"
        (module (func (export "swizzle") (result i32)
            v128.const i8x16 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16
            v128.const i8x16 16 16 16 16 16 16 16 16 16 16 16 16 16 16 16 16
            i8x16.relaxed_swizzle
            i8x16.extract_lane_u 0))
    "#,
        )
        .unwrap(),
    )
    .unwrap();
    let mut store = wasmtime::Store::new(executor.engine(), ());
    store.set_fuel(1024).unwrap();
    store.set_epoch_deadline(u64::MAX);
    let instance = wasmtime::Instance::new(&mut store, &module, &[]).unwrap();
    let function = instance
        .get_typed_func::<(), i32>(&mut store, "swizzle")
        .unwrap();
    // The deterministic lowering follows strict swizzle: indices >= 16 yield 0.
    // Native relaxed implementations may instead wrap these indices.
    assert_eq!(function.call(&mut store, ()).unwrap(), 0);
}

#[test]
#[cfg(feature = "wasmtime")]
fn deterministic_replay_uses_fuel_without_committing_wall_clock_interruption() {
    let mut executor = WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig {
        max_fuel: 1024,
        max_call_ms: 0,
        ..Default::default()
    })
    .unwrap();
    let wasm = call_ref_fuel_exhaustion_wasm();
    let request = ModuleCallRequest {
        module_id: "frozen-fuel".into(),
        wasm_hash: sha256_hex_for_test(&wasm),
        trace_id: "frozen-fuel".into(),
        entrypoint: "call".into(),
        input: vec![],
        limits: ModuleLimits {
            max_mem_bytes: 64 * 1024,
            max_gas: 1024,
            max_call_rate: 0,
            max_output_bytes: 1024,
            max_effects: 0,
            max_emits: 0,
        },
        wasm_bytes: Arc::<[u8]>::from(wasm),
    };
    for _ in 0..2 {
        let failure = executor.call(&request).unwrap_err();
        assert_eq!(failure.code, ModuleCallErrorCode::OutOfFuel);
    }
}
use oasis7_wasm_abi::ModuleLimits;
#[cfg(feature = "wasmtime")]
use std::fs;
#[cfg(feature = "wasmtime")]
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(feature = "wasmtime")]
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn make_request(limits: ModuleLimits) -> ModuleCallRequest {
    ModuleCallRequest {
        module_id: "m.test".to_string(),
        wasm_hash: "hash".to_string(),
        trace_id: "trace-1".to_string(),
        entrypoint: "call".to_string(),
        input: vec![],
        limits,
        wasm_bytes: Arc::<[u8]>::from([]),
    }
}

fn default_limits(cfg: &WasmExecutorConfig, max_gas: u64) -> ModuleLimits {
    ModuleLimits {
        max_mem_bytes: cfg.max_mem_bytes,
        max_gas,
        max_call_rate: 0,
        max_output_bytes: cfg.max_output_bytes,
        max_effects: 0,
        max_emits: 0,
    }
}

#[cfg(feature = "wasmtime")]
fn wasm_call_request(
    module_id: &str,
    trace_id: &str,
    wasm: Vec<u8>,
    limits: ModuleLimits,
) -> ModuleCallRequest {
    let wasm_hash = sha256_hex_for_test(&wasm);
    ModuleCallRequest {
        module_id: module_id.to_string(),
        wasm_hash,
        trace_id: trace_id.to_string(),
        entrypoint: "call".to_string(),
        input: Vec::new(),
        limits,
        wasm_bytes: Arc::<[u8]>::from(wasm),
    }
}

fn test_executor(config: WasmExecutorConfig) -> WasmExecutor {
    WasmExecutor::new(config).expect("initialize wasm executor")
}

#[cfg(feature = "wasmtime")]
fn test_executor_with_metrics(
    config: WasmExecutorConfig,
    metrics: SharedWasmExecutorMetrics,
) -> WasmExecutor {
    WasmExecutor::new_with_metrics(config, metrics).expect("initialize wasm executor")
}

#[cfg(feature = "wasmtime")]
fn trivial_output_bytes() -> Vec<u8> {
    serde_cbor::to_vec(&ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: Vec::new(),
        tick_lifecycle: None,
        output_bytes: 0,
    })
    .expect("encode trivial module output")
}

#[cfg(feature = "wasmtime")]
fn trivial_success_wasm() -> Vec<u8> {
    let data = trivial_output_bytes();
    let escaped = data
        .iter()
        .map(|byte| format!("\\{:02x}", byte))
        .collect::<String>();
    let wat = format!(
        r#"(module
             (memory (export "memory") 1)
             (data (i32.const 16) "{escaped}")
             (func (export "alloc") (param i32) (result i32)
               i32.const 1024)
             (func (export "call") (param i32 i32) (result i32 i32)
               i32.const 16
               i32.const {len}))"#,
        len = data.len(),
    );
    wat::parse_str(wat).expect("compile trivial success wat")
}

#[cfg(feature = "wasmtime")]
fn invalid_cbor_output_wasm() -> Vec<u8> {
    let wat = r#"(module
         (memory (export "memory") 1)
         (data (i32.const 16) "\ff")
         (func (export "alloc") (param i32) (result i32)
           i32.const 1024)
         (func (export "call") (param i32 i32) (result i32 i32)
           i32.const 16
           i32.const 1))"#;
    wat::parse_str(wat).expect("compile invalid cbor wat")
}

#[cfg(feature = "wasmtime")]
fn call_ref_fuel_exhaustion_wasm() -> Vec<u8> {
    let data = trivial_output_bytes();
    let escaped = data
        .iter()
        .map(|byte| format!("\\{:02x}", byte))
        .collect::<String>();
    let wat = format!(
        r#"(module
             (type $burn_type (func (param i32) (result i32)))
             (memory (export "memory") 1)
             (data (i32.const 16) "{escaped}")
             (elem declare func $burn)
             (func $burn (type $burn_type) (param $iterations i32) (result i32)
               (local $i i32)
               (block $break
                 (loop $loop
                   local.get $i
                   local.get $iterations
                   i32.ge_u
                   br_if $break
                   local.get $i
                   i32.const 1
                   i32.add
                   local.set $i
                   br $loop))
               local.get $i)
             (func (export "alloc") (param i32) (result i32)
               i32.const 1024)
             (func (export "call") (param i32 i32) (result i32 i32)
               i32.const 10000
               ref.func $burn
               call_ref $burn_type
               drop
               i32.const 16
               i32.const {len}))"#,
        len = data.len(),
    );
    wat::parse_str(wat).expect("compile call_ref fuel exhaustion wat")
}

#[cfg(feature = "wasmtime")]
fn fuel_limited_start_wasm() -> Vec<u8> {
    wat::parse_str(
        r#"(module
             (memory (export "memory") 1)
             (func $start
               (loop $forever
                 br $forever))
             (start $start)
             (func (export "alloc") (param i32) (result i32)
               i32.const 0)
             (func (export "call") (param i32 i32) (result i32 i32)
               i32.const 0
               i32.const 0))"#,
    )
    .expect("compile fuel-limited start wat")
}

#[cfg(feature = "wasmtime")]
fn fuel_limited_bulk_fill_wasm() -> Vec<u8> {
    wat::parse_str(
        r#"(module
             (memory (export "memory") 64)
             (func (export "alloc") (param i32) (result i32)
               i32.const 0)
             (func (export "call") (param i32 i32) (result i32 i32)
               i32.const 0
               i32.const 0
               i32.const 262144
               memory.fill
               i32.const 0
               i32.const 0))"#,
    )
    .expect("compile fuel-limited bulk fill wat")
}

#[cfg(feature = "wasmtime")]
fn sha256_hex_for_test(bytes: &[u8]) -> String {
    let digest = <sha2::Sha256 as sha2::Digest>::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

#[test]
fn fixed_sandbox_succeed_returns_cloned_output() {
    let output = ModuleOutput {
        new_state: Some(vec![1, 2, 3]),
        effects: Vec::new(),
        emits: Vec::new(),
        tick_lifecycle: None,
        output_bytes: 3,
    };
    let mut sandbox = FixedSandbox::succeed(output.clone());
    let request = make_request(ModuleLimits::default());

    let first = sandbox.call(&request).unwrap();
    assert_eq!(first, output);

    let second = sandbox.call(&request).unwrap();
    assert_eq!(second, output);
}

#[test]
fn fixed_sandbox_fail_returns_cloned_failure() {
    let failure = ModuleCallFailure {
        module_id: "m.test".to_string(),
        trace_id: "trace-err".to_string(),
        code: ModuleCallErrorCode::Trap,
        detail: "boom".to_string(),
    };
    let mut sandbox = FixedSandbox::fail(failure.clone());
    let request = make_request(ModuleLimits::default());

    let first = sandbox.call(&request).unwrap_err();
    assert_eq!(first, failure);

    let second = sandbox.call(&request).unwrap_err();
    assert_eq!(second, failure);
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_returns_disk_cache_init_error() {
    static TEMP_FILE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TEMP_FILE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let cache_root = std::env::temp_dir().join(format!(
        "oasis7-wasm-init-error-file-{}-{seq}",
        std::process::id()
    ));
    fs::write(&cache_root, b"not-a-directory").expect("create temp cache file");

    let err = WasmExecutor::new(WasmExecutorConfig {
        compiled_cache_dir: Some(cache_root.clone()),
        ..WasmExecutorConfig::default()
    })
    .expect_err("file path should fail cache dir initialization");

    assert!(matches!(err, WasmExecutorInitError::DiskCacheInit(_)));

    let _ = fs::remove_file(cache_root);
}

#[test]
fn wasm_executor_rejects_output_limit_overflow() {
    let executor = test_executor(WasmExecutorConfig::default());
    let request = make_request(ModuleLimits {
        max_mem_bytes: executor.config().max_mem_bytes,
        max_gas: executor.config().max_fuel,
        max_call_rate: 0,
        max_output_bytes: 4,
        max_effects: 0,
        max_emits: 0,
    });
    let output = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: Vec::new(),
        tick_lifecycle: None,
        output_bytes: 8,
    };

    let err = executor
        .validate_output_limits(&request, &output)
        .unwrap_err();
    assert_eq!(err.code, ModuleCallErrorCode::OutputTooLarge);
}

#[test]
fn wasm_executor_rejects_fuel_limit_as_timeout() {
    let executor = test_executor(WasmExecutorConfig {
        max_fuel: 10,
        ..WasmExecutorConfig::default()
    });
    let request = make_request(default_limits(executor.config(), 11));

    let err = executor.validate_request_limits(&request).unwrap_err();
    assert_eq!(err.code, ModuleCallErrorCode::Timeout);
}

#[test]
fn wasm_executor_uses_executor_max_fuel_when_request_limit_is_zero() {
    let executor = test_executor(WasmExecutorConfig {
        max_fuel: 123,
        ..WasmExecutorConfig::default()
    });
    let request = make_request(default_limits(executor.config(), 0));

    assert_eq!(executor.requested_fuel(&request), 123);
}

#[test]
fn wasm_executor_rejects_memory_limit_overflow_as_trap() {
    let executor = test_executor(WasmExecutorConfig {
        max_mem_bytes: 64,
        ..WasmExecutorConfig::default()
    });
    let request = make_request(ModuleLimits {
        max_mem_bytes: 65,
        max_gas: executor.config().max_fuel,
        max_call_rate: 0,
        max_output_bytes: executor.config().max_output_bytes,
        max_effects: 0,
        max_emits: 0,
    });

    let err = executor.validate_request_limits(&request).unwrap_err();
    assert_eq!(err.code, ModuleCallErrorCode::Trap);
}

#[test]
fn wasm_executor_rejects_requested_output_limit_over_executor_max() {
    let executor = test_executor(WasmExecutorConfig {
        max_output_bytes: 16,
        ..WasmExecutorConfig::default()
    });
    let request = make_request(ModuleLimits {
        max_mem_bytes: executor.config().max_mem_bytes,
        max_gas: executor.config().max_fuel,
        max_call_rate: 0,
        max_output_bytes: 17,
        max_effects: 0,
        max_emits: 0,
    });

    let err = executor.validate_request_limits(&request).unwrap_err();
    assert_eq!(err.code, ModuleCallErrorCode::OutputTooLarge);
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_maps_interrupt_and_out_of_fuel_traps() {
    let executor = test_executor(WasmExecutorConfig::default());
    let request = make_request(default_limits(
        executor.config(),
        executor.config().max_fuel,
    ));
    for (trap, expected) in [
        (wasmtime::Trap::Interrupt, ModuleCallErrorCode::Interrupted),
        (wasmtime::Trap::OutOfFuel, ModuleCallErrorCode::OutOfFuel),
    ] {
        assert_eq!(
            executor.map_wasmtime_error(&request, trap.into()).code,
            expected
        );
    }
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_charges_fuel_for_call_ref_start_and_bulk_memory_fill() {
    for (label, max_fuel, max_mem_bytes, wasm) in [
        (
            "call-ref-fuel",
            1_024u64,
            None,
            call_ref_fuel_exhaustion_wasm(),
        ),
        ("start-fuel", 100u64, None, fuel_limited_start_wasm()),
        (
            "bulk-fill-fuel",
            100u64,
            Some(4 * 1024 * 1024),
            fuel_limited_bulk_fill_wasm(),
        ),
    ] {
        let default_cfg = WasmExecutorConfig::default();
        let mut executor = test_executor(WasmExecutorConfig {
            max_fuel,
            max_call_ms: 2_000,
            max_mem_bytes: max_mem_bytes.unwrap_or(default_cfg.max_mem_bytes),
            ..default_cfg
        });
        let limits = default_limits(executor.config(), executor.config().max_fuel);
        let request = wasm_call_request(
            &format!("m.{label}"),
            &format!("trace-{label}"),
            wasm,
            limits,
        );
        let err = executor
            .call(&request)
            .expect_err("guest work must consume fuel budget");
        assert_eq!(err.code, ModuleCallErrorCode::OutOfFuel, "{label}: {err:?}");
    }
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_only_charges_guest_const_ops_not_module_initializers() {
    let executor = test_executor(WasmExecutorConfig::default());
    let wasm = wat::parse_str(
        r#"(module
             (global $value i32 (i32.const 7))
             (func (export "read") (result i32)
               i32.const 123))"#,
    )
    .expect("compile constant-expression fuel wat");
    let module = wasmtime::Module::new(executor.engine(), &wasm)
        .expect("compile constant-expression fuel module");
    let mut store = wasmtime::Store::new(executor.engine(), ());
    store.set_epoch_deadline(u64::MAX);
    let initial_fuel = 100;
    store
        .set_fuel(initial_fuel)
        .expect("set constant-expression fuel");
    let instance = wasmtime::Linker::new(executor.engine())
        .instantiate(&mut store, &module)
        .expect("instantiate constant-expression fuel module");
    assert_eq!(
        store.get_fuel().expect("read remaining fuel"),
        initial_fuel,
        "module constant initializers are not guest execution"
    );
    let read = instance
        .get_typed_func::<(), i32>(&mut store, "read")
        .expect("read export");

    assert_eq!(read.call(&mut store, ()).expect("read constant"), 123);
    assert!(
        store.get_fuel().expect("read remaining fuel") < initial_fuel,
        "guest const instructions must consume fuel"
    );
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_disables_wide_arithmetic_proposal() {
    let executor = test_executor(WasmExecutorConfig::default());
    let wasm = wat::parse_str(
        r#"(module
             (func (result i64 i64)
               i64.const 1
               i64.const 0
               i64.const 2
               i64.const 0
               i64.add128))"#,
    )
    .expect("parse wide arithmetic proposal wat");

    assert_wasm_executor_err(
        &wasmtime::Module::new(executor.engine(), &wasm),
        "wide arithmetic must remain disabled for module validation",
    );
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_store_limits_enforce_requested_memory_cap() {
    let executor = test_executor(WasmExecutorConfig::default());
    let request = make_request(ModuleLimits {
        max_mem_bytes: 64,
        max_gas: executor.config().max_fuel,
        max_call_rate: 0,
        max_output_bytes: executor.config().max_output_bytes,
        max_effects: 0,
        max_emits: 0,
    });
    let mut limits = executor.build_store_limits(&request);

    let allow = <wasmtime::StoreLimits as wasmtime::ResourceLimiter>::memory_growing(
        &mut limits,
        32,
        64,
        Some(128),
    )
    .expect("memory growth decision");
    assert!(allow);

    let deny = <wasmtime::StoreLimits as wasmtime::ResourceLimiter>::memory_growing(
        &mut limits,
        64,
        65,
        Some(128),
    );
    assert_wasm_executor_err(&deny, "deny");
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_epoch_watchdog_preempts_infinite_loop() {
    let mut executor = test_executor(WasmExecutorConfig {
        max_call_ms: 20,
        max_fuel: u64::MAX,
        ..WasmExecutorConfig::default()
    });
    let wasm = wat::parse_str(
        r#"(module
             (memory (export "memory") 1)
             (func (export "alloc") (param i32) (result i32)
               i32.const 0)
             (func (export "call") (param i32 i32) (result i64)
               (loop $l
                 br $l)
               i64.const 0))"#,
    )
    .expect("compile test wat");
    let request = wasm_call_request(
        "m.loop",
        "trace-loop",
        wasm,
        ModuleLimits {
            max_mem_bytes: 64 * 1024,
            max_gas: 0,
            max_call_rate: 0,
            max_output_bytes: 1024,
            max_effects: 0,
            max_emits: 0,
        },
    );

    let started = std::time::Instant::now();
    let err = executor
        .call(&request)
        .expect_err("infinite loop should be interrupted by watchdog");
    assert_eq!(err.code, ModuleCallErrorCode::Interrupted);
    assert!(
        started.elapsed().as_millis() < 3_000,
        "watchdog timeout should preempt quickly"
    );
}

#[cfg(feature = "wasmtime")]
#[path = "tests/raw_output.rs"]
mod raw_output;

#[cfg(feature = "wasmtime")]
#[path = "tests/trusted_usage.rs"]
mod trusted_usage;

fn assert_wasm_executor_err<T, E: std::fmt::Debug>(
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
