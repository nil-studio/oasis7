use super::*;

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_metrics_track_compile_call_and_failure_paths() {
    let metrics = init_shared_wasm_executor_metrics();
    let mut executor = test_executor_with_metrics(WasmExecutorConfig::default(), metrics.clone());
    let wasm = trivial_success_wasm();
    let request = wasm_call_request(
        "m.metrics",
        "trace-metrics",
        wasm,
        ModuleLimits {
            max_mem_bytes: 64 * 1024,
            max_gas: 10_000_000,
            max_call_rate: 0,
            max_output_bytes: 1024,
            max_effects: 0,
            max_emits: 0,
        },
    );

    executor.call(&request).expect("first call should succeed");
    executor
        .call(&request)
        .expect("second call should hit memory cache");
    let missing_wasm = ModuleCallRequest {
        trace_id: "trace-missing".to_string(),
        wasm_hash: "hash-missing".to_string(),
        wasm_bytes: Arc::<[u8]>::from([]),
        ..request.clone()
    };
    let failure = executor
        .call(&missing_wasm)
        .expect_err("missing wasm bytes should fail");
    assert_eq!(failure.code, ModuleCallErrorCode::Trap);

    let snapshot = snapshot_wasm_executor_metrics(&metrics);
    assert_eq!(snapshot.calls_total, 3);
    assert_eq!(snapshot.compile_misses, 1);
    assert_eq!(snapshot.memory_cache_hits, 1);
    assert_eq!(
        snapshot.failure_by_code.get("trap").copied().unwrap_or(0),
        1
    );
    assert_eq!(
        snapshot.calls_total - snapshot.failure_by_code.get("trap").copied().unwrap_or(0),
        2
    );
    assert_eq!(
        snapshot.call_wall_ms_buckets.values().copied().sum::<u64>(),
        snapshot.calls_total
    );
    assert_eq!(snapshot.module_hotspots.len(), 1);
    assert_eq!(snapshot.module_hotspots[0].module_id, "m.metrics");
    assert_eq!(snapshot.module_hotspots[0].calls_total, 3);
    assert_eq!(snapshot.module_hotspots[0].failure_count, 1);
    assert!(snapshot.module_hotspots[0].wall_ms_total > 0);
}

#[test]
fn wasm_executor_module_hotspot_labels_are_byte_budgeted() {
    let metrics = init_shared_wasm_executor_metrics();
    let long_module_id = format!("m.{}", "模块".repeat(100));

    super::metrics::observe_wasm_executor_call_result(&metrics, &long_module_id, 42, None);

    let snapshot = snapshot_wasm_executor_metrics(&metrics);
    assert_eq!(snapshot.module_hotspots.len(), 1);
    assert!(snapshot.module_hotspots[0].module_id.ends_with("..."));
    assert!(snapshot.module_hotspots[0].module_id.len() <= 120);
    assert!(
        snapshot.module_hotspots[0]
            .module_id
            .is_char_boundary(snapshot.module_hotspots[0].module_id.len() - "...".len())
    );
}

#[test]
fn wasm_executor_module_hotspots_are_top_n_with_overflow_bucket() {
    let metrics = init_shared_wasm_executor_metrics();

    for index in 0..270 {
        let module_id = format!("m.hotspot.{index:03}");
        super::metrics::observe_wasm_executor_call_result(
            &metrics,
            &module_id,
            index as u64 + 1,
            None,
        );
    }

    let snapshot = snapshot_wasm_executor_metrics(&metrics);
    assert_eq!(snapshot.calls_total, 270);
    assert_eq!(snapshot.module_hotspots.len(), 10);
    assert!(
        snapshot
            .module_hotspots
            .iter()
            .any(|hotspot| hotspot.module_id == "__overflow__")
    );
    assert!(snapshot.module_hotspots.iter().all(|hotspot| {
        hotspot.module_id == "__overflow__" || hotspot.module_id.starts_with("m.hotspot.")
    }));
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_metrics_track_decode_timing_for_invalid_output() {
    let metrics = init_shared_wasm_executor_metrics();
    let mut executor = test_executor_with_metrics(WasmExecutorConfig::default(), metrics.clone());
    let wasm = invalid_cbor_output_wasm();
    let request = wasm_call_request(
        "m.invalid-output",
        "trace-invalid-output",
        wasm,
        ModuleLimits {
            max_mem_bytes: 64 * 1024,
            max_gas: 10_000_000,
            max_call_rate: 0,
            max_output_bytes: 1024,
            max_effects: 0,
            max_emits: 0,
        },
    );

    let failure = executor
        .call(&request)
        .expect_err("invalid cbor output should fail");
    assert_eq!(failure.code, ModuleCallErrorCode::InvalidOutput);

    let snapshot = snapshot_wasm_executor_metrics(&metrics);
    assert_eq!(snapshot.calls_total, 1);
    assert_eq!(snapshot.compile_misses, 1);
    assert_eq!(
        snapshot
            .failure_by_code
            .get("invalid_output")
            .copied()
            .unwrap_or(0),
        1
    );
    assert_eq!(
        snapshot.call_wall_ms_buckets.values().copied().sum::<u64>(),
        snapshot.calls_total
    );
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_compiled_cache_evicts_old_entries() {
    let executor = test_executor(WasmExecutorConfig {
        max_cache_entries: 1,
        ..WasmExecutorConfig::default()
    });
    let wasm_a = [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    let wasm_b = trivial_success_wasm();
    let wasm_a_hash = sha256_hex_for_test(&wasm_a);
    let wasm_b_hash = sha256_hex_for_test(&wasm_b);

    executor
        .compile_module_cached(wasm_a_hash.as_str(), &wasm_a)
        .unwrap();
    assert_eq!(executor.compiled_cache_len(), 1);

    executor
        .compile_module_cached(wasm_b_hash.as_str(), &wasm_b)
        .unwrap();
    assert_eq!(executor.compiled_cache_len(), 1);
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_compiled_cache_zero_capacity_stays_empty() {
    let executor = test_executor(WasmExecutorConfig {
        max_cache_entries: 0,
        ..WasmExecutorConfig::default()
    });
    let wasm = [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    let wasm_hash = sha256_hex_for_test(&wasm);

    executor
        .compile_module_cached(wasm_hash.as_str(), &wasm)
        .unwrap();
    assert_eq!(executor.compiled_cache_len(), 0);

    executor
        .compile_module_cached(wasm_hash.as_str(), &wasm)
        .unwrap();
    assert_eq!(executor.compiled_cache_len(), 0);
}

#[cfg(feature = "wasmtime")]
pub(super) fn unique_temp_cache_dir(suffix: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock drift")
        .as_nanos();
    let pid = std::process::id();
    // keep(raw_temp_dir): each cache test owns and removes its exclusive on-disk fixture.
    let dir = std::env::temp_dir().join(format!("oasis7-wasm-cache-{suffix}-{pid}-{nonce}"));
    fs::create_dir(&dir).expect("create temp cache dir");
    dir
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_disk_cache_hits_when_memory_cache_disabled() {
    let cache_dir = unique_temp_cache_dir("hit");
    let executor = test_executor(WasmExecutorConfig {
        max_cache_entries: 0,
        compiled_cache_dir: Some(cache_dir.clone()),
        ..WasmExecutorConfig::default()
    });
    let wasm = [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    let wasm_hash = sha256_hex_for_test(&wasm);

    let first = executor
        .compile_module_cached_with_metrics(wasm_hash.as_str(), &wasm)
        .expect("initial compile miss");
    assert_eq!(first.cache_path, CompileCachePathKind::CompileMiss);
    assert_eq!(executor.compiled_cache_len(), 0);
    let cache_file = executor
        .compiled_disk_cache_path_for_test(wasm_hash.as_str())
        .expect("disk cache path");
    assert!(
        cache_file.is_file(),
        "compiled artifact must be persisted on disk"
    );

    let second = executor
        .compile_module_cached_with_metrics(wasm_hash.as_str(), &wasm)
        .expect("load compiled module from disk cache");
    assert_eq!(second.cache_path, CompileCachePathKind::DiskHit);
    assert_eq!(executor.compiled_cache_len(), 0);

    let _ = fs::remove_dir_all(cache_dir);
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_rejects_wasm_hash_bytes_mismatch_before_cache_hit() {
    let cache_dir = unique_temp_cache_dir("hash-mismatch");
    let executor = test_executor_with_metrics(
        WasmExecutorConfig {
            compiled_cache_dir: Some(cache_dir.clone()),
            ..WasmExecutorConfig::default()
        },
        init_shared_wasm_executor_metrics(),
    );
    let wasm = trivial_success_wasm();
    let wasm_hash = sha256_hex_for_test(&wasm);
    let calls_before = executor.metrics_snapshot().calls_total;
    executor
        .prepare_module(wasm_hash.as_str(), &wasm)
        .expect("populate compiled cache without calling guest");
    assert_eq!(executor.compiled_cache_len(), 1);
    assert_eq!(executor.metrics_snapshot().calls_total, calls_before);

    let err = executor
        .prepare_module(wasm_hash.as_str(), &[0x01, 0x02, 0x03])
        .expect_err("mismatched bytes must not hit compiled cache");
    assert_eq!(err.code, ModuleCallErrorCode::Trap);
    assert!(
        err.detail.contains("wasm hash mismatch"),
        "unexpected error detail: {}",
        err.detail
    );

    assert_eq!(executor.compiled_cache_len(), 1);
    assert_eq!(executor.metrics_snapshot().calls_total, calls_before);
    let _ = fs::remove_dir_all(cache_dir);
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_disk_cache_persists_serialized_compiled_artifact() {
    let cache_dir = unique_temp_cache_dir("serialized");
    let executor = test_executor(WasmExecutorConfig {
        max_cache_entries: 0,
        compiled_cache_dir: Some(cache_dir.clone()),
        ..WasmExecutorConfig::default()
    });
    let wasm = trivial_success_wasm();
    let wasm_hash = sha256_hex_for_test(&wasm);

    executor
        .compile_module_cached(wasm_hash.as_str(), &wasm)
        .unwrap();

    let cache_file = executor
        .compiled_disk_cache_path_for_test(wasm_hash.as_str())
        .expect("cache path");
    let cache_namespace = cache_file
        .parent()
        .and_then(|path| path.file_name())
        .and_then(|name| name.to_str())
        .expect("cache namespace");
    assert!(
        cache_namespace.starts_with("wasmtime-cf-v3-key"),
        "compiled cache namespace must include the engine compatibility key: {cache_namespace}"
    );
    let cached_bytes = fs::read(&cache_file).expect("read serialized cache");
    assert_ne!(cached_bytes, wasm);
    assert!(
        !cached_bytes.starts_with(&[0x00, 0x61, 0x73, 0x6d]),
        "serialized compiled artifact should not start with the raw wasm magic header"
    );

    let _ = fs::remove_dir_all(cache_dir);
}

#[cfg(feature = "wasmtime")]
#[test]
fn wasm_executor_disk_cache_recovers_from_corruption() {
    let cache_dir = unique_temp_cache_dir("corrupt");
    let executor = test_executor(WasmExecutorConfig {
        max_cache_entries: 0,
        compiled_cache_dir: Some(cache_dir.clone()),
        ..WasmExecutorConfig::default()
    });
    let wasm = [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    let wasm_hash = sha256_hex_for_test(&wasm);

    executor
        .compile_module_cached(wasm_hash.as_str(), &wasm)
        .unwrap();
    let cache_file = executor
        .compiled_disk_cache_path_for_test(wasm_hash.as_str())
        .expect("cache path");
    fs::write(&cache_file, b"corrupt-bytes").expect("write corrupt cache");

    executor
        .compile_module_cached(wasm_hash.as_str(), &wasm)
        .expect("recompile after corrupt cache");

    let repaired = fs::read(&cache_file).expect("read repaired cache");
    assert_ne!(repaired, b"corrupt-bytes");

    let _ = fs::remove_dir_all(cache_dir);
}

#[cfg(feature = "wasmtime")]
#[test]
#[ignore = "local perf probe"]
fn perf_probe_executor_call_and_watchdog_overhead() {
    let mut executor = test_executor(WasmExecutorConfig {
        max_call_ms: 2_000,
        ..WasmExecutorConfig::default()
    });
    let wasm = trivial_success_wasm();
    let wasm_hash = sha256_hex_for_test(&wasm);
    let expected_output_bytes = trivial_output_bytes().len() as u64;
    let request = ModuleCallRequest {
        module_id: "m.perf".to_string(),
        wasm_hash,
        trace_id: "trace-perf".to_string(),
        entrypoint: "call".to_string(),
        input: Vec::new(),
        limits: ModuleLimits {
            max_mem_bytes: 64 * 1024,
            max_gas: 100_000,
            max_call_rate: 0,
            max_output_bytes: 4 * 1024,
            max_effects: 4,
            max_emits: 4,
        },
        wasm_bytes: Arc::<[u8]>::from(wasm),
    };

    executor.call(&request).expect("warm trivial wasm call");

    let iterations = 2_000u32;
    let started = Instant::now();
    for _ in 0..iterations {
        let output = executor.call(&request).expect("perf trivial wasm call");
        assert_eq!(output.output_bytes, expected_output_bytes);
    }
    let call_elapsed = started.elapsed();

    let started = Instant::now();
    for _ in 0..iterations {
        let _watchdog = executor.watchdog.arm(executor.config().max_call_ms);
    }
    let watchdog_elapsed = started.elapsed();

    let call_per_op_us = call_elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iterations);
    let watchdog_per_op_us = watchdog_elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iterations);
    eprintln!(
        "perf_probe_executor_call_and_watchdog_overhead: iterations={iterations} warm_call_total_ms={:.3} warm_call_us_per_op={:.3} watchdog_total_ms={:.3} watchdog_us_per_op={:.3} watchdog_share_of_call={:.2}%",
        call_elapsed.as_secs_f64() * 1_000.0,
        call_per_op_us,
        watchdog_elapsed.as_secs_f64() * 1_000.0,
        watchdog_per_op_us,
        if call_per_op_us == 0.0 {
            0.0
        } else {
            (watchdog_per_op_us / call_per_op_us) * 100.0
        }
    );
}
