use super::*;

#[test]
fn opt_in_usage_measures_actual_store_and_raw_output() {
    let executor =
        WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap();
    let wasm = trivial_success_wasm();
    let request = ModuleCallRequest {
        module_id: "usage-fixture".into(),
        wasm_hash: sha256_hex_for_test(&wasm),
        trace_id: "usage-fixture".into(),
        entrypoint: "call".into(),
        input: vec![],
        limits: ModuleLimits {
            max_mem_bytes: 64 * 1024,
            max_gas: 1024,
            max_call_rate: 1,
            max_output_bytes: 4096,
            max_effects: 0,
            max_emits: 0,
        },
        wasm_bytes: Arc::from(wasm),
    };
    let (bytes, usage) = executor
        .call_with_trusted_usage_v1(&request, |raw| Ok(raw.to_vec()))
        .unwrap();
    assert_eq!(bytes, trivial_output_bytes());
    assert_eq!(usage.fuel_limit, 1024);
    assert!(usage.fuel_used > 0 && usage.fuel_used < usage.fuel_limit);
    assert_eq!(usage.output_bytes, bytes.len() as u64);
    let (_, repeated) = executor
        .call_with_trusted_usage_v1(&request, |_| Ok(()))
        .unwrap();
    assert_eq!(usage, repeated);
}

#[test]
fn opt_in_usage_rejects_failed_invocations() {
    let executor =
        WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap();
    let wasm = call_ref_fuel_exhaustion_wasm();
    let request = ModuleCallRequest {
        module_id: "usage-failure".into(),
        wasm_hash: sha256_hex_for_test(&wasm),
        trace_id: "usage-failure".into(),
        entrypoint: "call".into(),
        input: vec![],
        limits: ModuleLimits {
            max_mem_bytes: 64 * 1024,
            max_gas: 1024,
            max_call_rate: 1,
            max_output_bytes: 4096,
            max_effects: 0,
            max_emits: 0,
        },
        wasm_bytes: Arc::from(wasm),
    };
    let failed = executor.call_with_trusted_usage_v1::<()>(&request, |_| {
        panic!("fuel-exhausted invocation must not publish output")
    });
    assert!(matches!(
        failed,
        Err(bounded_worker::WorkerExecutionErrorV1::Vm(
            ModuleCallFailure {
                code: ModuleCallErrorCode::OutOfFuel,
                ..
            }
        ))
    ));

    let wasm = trivial_success_wasm();
    let request = ModuleCallRequest {
        wasm_hash: sha256_hex_for_test(&wasm),
        wasm_bytes: Arc::from(wasm),
        ..request
    };
    let refused = executor.call_with_trusted_usage_v1(&request, |_| {
        Err::<(), _>(ModuleCallFailure {
            module_id: request.module_id.clone(),
            trace_id: request.trace_id.clone(),
            code: ModuleCallErrorCode::Interrupted,
            detail: "fixture sink refused output".into(),
        })
    });
    assert!(matches!(
        refused,
        Err(bounded_worker::WorkerExecutionErrorV1::Host(_))
    ));
}
