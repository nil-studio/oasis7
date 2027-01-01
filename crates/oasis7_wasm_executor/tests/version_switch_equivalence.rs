//! Version-bound non-empty business execution, metering, failure-classification,
//! disk-cache persistence, and native-replay precheck equivalence tests for
//! `oasis7_wasm_executor` (#8371).
//!
//! Evidence layers kept distinct by this suite:
//! 1. Reproducible WASM artifact & engine baseline identity (`Cargo.toml` locked `wasmtime 48.0.12`).
//! 2. L0 executor non-empty business execution, synchronous ABI (`multi`/`packed`/`sret`),
//!    usage/charge, `DiskCompiledModuleCache` restart/corruption/fingerprint-isolation persistence,
//!    `PreparedWorkerModuleV1`, `BoundedWorkerSandboxV1` audited usage & native-bound replay request
//!    precheck, and budget/memory/table/bulk-op failure classification equivalence.
//!    (`World::from_snapshot` runtime journal recovery is owned by `oasis7_runtime` tests.)
//! 3. Per-host production deployment readback and coordinated full-stop fleet cutover (NOT claimed here).

use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleCallFailure, ModuleCallRequest, ModuleLimits, ModuleSandbox,
};
use oasis7_wasm_executor::FixedSandbox;
use std::sync::Arc;

#[path = "baseline/version_switch_model.rs"]
mod model;
use model::{
    BusinessLedgerStateV1, DeterministicUsageV1, PaidTransferOpV1, ResourceChargesV1,
    commit_tick_outcome, domain_hash, encode_call_input, native_paid_transfer,
};

#[cfg(feature = "wasmtime")]
#[path = "baseline/version_switch_guest_wat.rs"]
mod guest_wat;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
#[path = "baseline/fixture.rs"]
mod fixture;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
#[path = "baseline/worker_exe_fixture.rs"]
mod worker_exe_fixture;

#[test]
fn fixed_sandbox_and_golden_oracle_preserve_business_and_failure_hash_boundaries() {
    let manifest = include_str!("../Cargo.toml");
    assert!(
        manifest.contains("wasmtime = { version = \"48.0.12\""),
        "Cargo.toml baseline changed; re-verify version-switch equivalence boundaries (#8371)"
    );

    let genesis_state = BusinessLedgerStateV1 {
        epoch: 7,
        sender_balance: 50_000,
        receiver_balance: 10_000,
        fee_pool: 500,
        nonce: 41,
    };
    let op = PaidTransferOpV1 {
        expected_epoch: 7,
        expected_nonce: 41,
        amount: 12_345,
        fee: 255,
    };
    let input = encode_call_input(genesis_state, op);
    assert_eq!(input.len(), 72);
    let request = ModuleCallRequest {
        module_id: "economy.paid_transfer.v1".into(),
        wasm_hash: "a".repeat(64),
        trace_id: "tick-1-transfer".into(),
        entrypoint: "multi".into(),
        input,
        limits: ModuleLimits {
            max_mem_bytes: 1 << 20,
            max_gas: 50_000,
            max_call_rate: 1,
            max_output_bytes: 4096,
            max_effects: 4,
            max_emits: 4,
        },
        wasm_bytes: Arc::default(),
    };

    let native_output = native_paid_transfer(&request, genesis_state, op).unwrap();
    let mut fixed = FixedSandbox::succeed(native_output.clone());
    let sandbox_output = fixed.call(&request).unwrap();
    assert_eq!(sandbox_output, native_output);
    assert_eq!(sandbox_output.effects.len(), 1);
    assert_eq!(sandbox_output.emits.len(), 1);

    let usage = DeterministicUsageV1 {
        fuel_limit: request.limits.max_gas,
        fuel_used: 1_500,
        input_bytes: request.input.len() as u64,
        output_bytes: sandbox_output.output_bytes,
    };
    let genesis_hash = domain_hash("oasis7.wasm.genesis.v1", &"world-8371");
    let tick1 = commit_tick_outcome(
        &genesis_hash,
        1,
        genesis_state,
        &request,
        Ok((sandbox_output, usage)),
    );
    assert_eq!(
        tick1.post_state,
        BusinessLedgerStateV1 {
            epoch: 7,
            sender_balance: 37_400,
            receiver_balance: 22_345,
            fee_pool: 755,
            nonce: 42,
        }
    );
    assert_eq!(
        tick1.charges,
        ResourceChargesV1 {
            compute_units: 2,
            electricity_units: 3,
        }
    );
    // Independently computed RFC-8949 canonical CBOR + SHA-256 golden digests:
    assert_eq!(
        tick1.state_root,
        "0d703bbac8b73fa3f9ec1748e4dd4297b8057d4dca812c313b4d183400c60429"
    );
    assert!(tick1.execution_id.is_some() && tick1.receipt_id.is_some());

    // Prove why identical state_root does NOT permit overlapping 48.x / 49.x+ live execution:
    // OutOfFuel vs Trap both preserve pre-call state_root, yet produce distinct events_hash & block_hash.
    let mut fail_48 = FixedSandbox::fail(ModuleCallFailure {
        module_id: request.module_id.clone(),
        trace_id: "tick-2-bulk-oob".into(),
        code: ModuleCallErrorCode::OutOfFuel,
        detail: "all fuel consumed by WebAssembly".into(),
    });
    let mut fail_49 = FixedSandbox::fail(ModuleCallFailure {
        module_id: request.module_id.clone(),
        trace_id: "tick-2-bulk-oob".into(),
        code: ModuleCallErrorCode::Trap,
        detail: "wasm trap: out of bounds memory access".into(),
    });
    let tick2_48 = commit_tick_outcome(
        &tick1.block_hash,
        2,
        tick1.post_state,
        &request,
        fail_48.call(&request).map(|o| (o, usage)),
    );
    let tick2_49 = commit_tick_outcome(
        &tick1.block_hash,
        2,
        tick1.post_state,
        &request,
        fail_49.call(&request).map(|o| (o, usage)),
    );
    assert_eq!(tick2_48.state_root, tick1.state_root);
    assert_eq!(tick2_48.state_root, tick2_49.state_root);
    assert_eq!(
        tick2_48.charges,
        ResourceChargesV1 {
            compute_units: 0,
            electricity_units: 0,
        }
    );
    assert!(tick2_48.receipt_id.is_none() && tick2_49.receipt_id.is_none());
    assert_eq!(
        tick2_48.events_hash,
        "4509ec1cfe563db768fc04f71a4c75dce7246a0441e15a97d21967e40762a6c1"
    );
    assert_eq!(
        tick2_49.events_hash,
        "8b9c646af2c9a77c45074724b6d55e355d776ec71edaad4b802c203820710154"
    );
    assert_ne!(tick2_48.events_hash, tick2_49.events_hash);
    assert_ne!(tick2_48.block_hash, tick2_49.block_hash);
}

#[cfg(feature = "wasmtime")]
mod wasmtime_equivalence {
    use super::*;
    use crate::guest_wat::{
        build_dynamic_business_guest_wasm, execute_with_usage,
        verify_disk_cache_persistence_and_fingerprint_isolation,
    };
    use crate::model::sha256_hex;
    use oasis7_wasm_executor::{
        WasmExecutor, WasmExecutorConfig,
        bounded_worker::WorkerExecutionErrorV1,
        prepared_worker::{PreparationError, PreparedWorkerModuleV1},
    };

    const PREPARED_DOMAIN: [u8; 32] = [0x48; 32];
    const PREPARED_OUTPUT_MAX: u64 = 65_536;

    struct TempCacheDirGuard(std::path::PathBuf);

    impl Drop for TempCacheDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn wasmtime_48_0_12_non_empty_business_equivalence_across_abis_and_execution_modes() {
        let (wasm, expected_raw_len) = build_dynamic_business_guest_wasm();
        let wasm_hash = sha256_hex(&wasm);
        let wasm_bytes: Arc<[u8]> = Arc::from(wasm);

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock drift")
            .as_nanos();
        // keep(raw_temp_dir): L0 oasis7_wasm_executor does not depend on oasis7_test_support; TempCacheDirGuard owns and removes its unique directory on drop.
        let cache_dir_guard = TempCacheDirGuard(std::env::temp_dir().join(format!(
            "oasis7-wasm-equiv-8371-{}-{nanos}-{}",
            std::process::id(),
            wasm_hash.get(..12).unwrap()
        )));
        let cache_dir = cache_dir_guard.0.clone();

        let mut live_exec = WasmExecutor::new(WasmExecutorConfig::default()).unwrap();
        let mut replay_exec =
            WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap();

        let mut current_hash = domain_hash("oasis7.wasm.genesis.v1", &"world-8371-wasmtime");
        let mut current_state = BusinessLedgerStateV1 {
            epoch: 11,
            sender_balance: 100_000,
            receiver_balance: 25_000,
            fee_pool: 1_000,
            nonce: 7,
        };
        let ops = [
            PaidTransferOpV1 {
                expected_epoch: 11,
                expected_nonce: 7,
                amount: 18_750,
                fee: 250,
            },
            PaidTransferOpV1 {
                expected_epoch: 11,
                expected_nonce: 8,
                amount: 31_000,
                fee: 500,
            },
        ];

        for (idx, op) in ops.into_iter().enumerate() {
            let tick = (idx as u64) + 1;
            let base_req = ModuleCallRequest {
                module_id: "economy.paid_transfer.v1".into(),
                wasm_hash: wasm_hash.clone(),
                trace_id: format!("tick-{tick}"),
                entrypoint: "multi".into(),
                input: encode_call_input(current_state, op),
                limits: ModuleLimits {
                    max_mem_bytes: 2 << 20,
                    max_gas: 100_000,
                    max_call_rate: 1,
                    max_output_bytes: 4096,
                    max_effects: 4,
                    max_emits: 4,
                },
                wasm_bytes: Arc::clone(&wasm_bytes),
            };
            let native_out = native_paid_transfer(&base_req, current_state, op).unwrap();
            assert_eq!(native_out.output_bytes, expected_raw_len as u64);

            let mut multi_usage = None;
            for entrypoint in ["multi", "packed", "sret"] {
                let mut req = base_req.clone();
                req.entrypoint = entrypoint.into();

                assert_eq!(live_exec.call(&req).unwrap(), native_out);
                assert_eq!(replay_exec.call(&req).unwrap(), native_out);

                let (live_metered, live_u) = execute_with_usage(&live_exec, &req).unwrap();
                let (replay_metered, replay_u) = execute_with_usage(&replay_exec, &req).unwrap();
                assert_eq!(live_metered, native_out);
                assert_eq!(replay_metered, native_out);
                assert_eq!(live_u.fuel_limit, replay_u.fuel_limit);
                assert_eq!(live_u.output_bytes, replay_u.output_bytes);
                assert_eq!(live_u.output_bytes, 342);
                assert_eq!(
                    replay_u.fuel_used.checked_sub(live_u.fuel_used),
                    Some(361),
                    "expected deterministic 361-fuel active-data memory_init_cow delta on {entrypoint}"
                );
                if entrypoint == "multi" {
                    assert_eq!(live_u.fuel_used, 4_351);
                    assert_eq!(replay_u.fuel_used, 4_712);
                }

                if tick == 1 && entrypoint == "multi" {
                    verify_disk_cache_persistence_and_fingerprint_isolation(
                        &cache_dir,
                        &req,
                        &native_out,
                        replay_u,
                        live_u,
                    );
                    let mut tight_req = req.clone();
                    tight_req.limits.max_gas = 4_500;
                    assert_eq!(live_exec.call(&tight_req).unwrap(), native_out);
                    assert_eq!(
                        replay_exec.call(&tight_req).unwrap_err().code,
                        ModuleCallErrorCode::OutOfFuel
                    );
                }

                let prepared = PreparedWorkerModuleV1::prepare(
                    &req,
                    PREPARED_OUTPUT_MAX,
                    &PREPARED_DOMAIN,
                    || false,
                )
                .unwrap();
                let mut wrong_domain = PREPARED_DOMAIN;
                wrong_domain[0] ^= 0xff;
                assert_eq!(
                    prepared
                        .fresh_executor(&req, PREPARED_OUTPUT_MAX, &wrong_domain, || false)
                        .err(),
                    Some(PreparationError::Incompatible)
                );
                let prepared_exec = prepared
                    .fresh_executor(&req, PREPARED_OUTPUT_MAX, &PREPARED_DOMAIN, || false)
                    .unwrap();
                let (prep_out, prep_u) = execute_with_usage(&prepared_exec, &req).unwrap();
                assert_eq!(prep_out, native_out);
                assert_eq!(prep_u, replay_u);

                #[cfg(all(
                    target_os = "linux",
                    any(target_arch = "x86_64", target_arch = "aarch64")
                ))]
                crate::guest_wat::verify_linux_sealed_worker_and_replay_precheck(
                    &req,
                    &native_out,
                    replay_u,
                );

                if entrypoint == "multi" {
                    multi_usage = Some(replay_u);
                }
            }

            let u = multi_usage.unwrap();
            let det_usage = DeterministicUsageV1 {
                fuel_limit: u.fuel_limit,
                fuel_used: u.fuel_used,
                input_bytes: base_req.input.len() as u64,
                output_bytes: u.output_bytes,
            };
            let native_tick = commit_tick_outcome(
                &current_hash,
                tick,
                current_state,
                &base_req,
                Ok((native_out, det_usage)),
            );
            let wasm_tick = commit_tick_outcome(
                &current_hash,
                tick,
                current_state,
                &base_req,
                Ok((replay_exec.call(&base_req).unwrap(), det_usage)),
            );
            assert_eq!(wasm_tick, native_tick);
            current_hash = wasm_tick.block_hash;
            current_state = wasm_tick.post_state;
        }
    }

    #[test]
    fn wasmtime_48_0_12_budget_memory_table_and_bulk_op_failure_boundaries() {
        let mut live = WasmExecutor::new(WasmExecutorConfig::default()).unwrap();
        let mut replay =
            WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig::default()).unwrap();

        let make_req = |wat_src: &str, max_gas: u64, max_mem_bytes: u64, max_output_bytes: u64| {
            let wasm = wat::parse_str(wat_src).unwrap();
            ModuleCallRequest {
                module_id: "boundary.probe.v1".into(),
                wasm_hash: sha256_hex(&wasm),
                trace_id: "boundary-check".into(),
                entrypoint: "call".into(),
                input: vec![0xa0],
                limits: ModuleLimits {
                    max_mem_bytes,
                    max_gas,
                    max_call_rate: 1,
                    max_output_bytes,
                    max_effects: 1,
                    max_emits: 1,
                },
                wasm_bytes: Arc::from(wasm),
            }
        };

        let fuel_req = make_req(
            r#"(module (memory (export "memory") 1)
                (func (export "alloc") (param i32) (result i32) i32.const 64)
                (func (export "call") (param i32 i32) (result i32 i32)
                    (loop $spin br $spin) i32.const 0 i32.const 0))"#,
            128,
            1 << 20,
            256,
        );
        let oversize_req = make_req(
            r#"(module (memory (export "memory") 1)
                (func (export "alloc") (param i32) (result i32) i32.const 64)
                (func (export "call") (param i32 i32) (result i32 i32)
                    i32.const 0 i32.const 512))"#,
            4_096,
            1 << 20,
            64,
        );
        let mem_grow_req = make_req(
            r#"(module (memory (export "memory") 1)
                (func (export "alloc") (param i32) (result i32) i32.const 64)
                (func (export "call") (param i32 i32) (result i32 i32)
                    i32.const 2 memory.grow drop i32.const 0 i32.const 0))"#,
            4_096,
            65_536,
            256,
        );
        let table_oob_req = make_req(
            r#"(module (memory (export "memory") 1)
                (type $t (func (result i32)))
                (table 1 funcref)
                (func (export "alloc") (param i32) (result i32) i32.const 64)
                (func (export "call") (param i32 i32) (result i32 i32)
                    i32.const 5 call_indirect (type $t) i32.const 0))"#,
            4_096,
            1 << 20,
            256,
        );
        let bulk_mem_fill_req = make_req(
            r#"(module (memory (export "memory") 1)
                (func (export "alloc") (param i32) (result i32) i32.const 64)
                (func (export "call") (param i32 i32) (result i32 i32)
                    i32.const 65520 i32.const 170 i32.const 65536 memory.fill
                    i32.const 0 i32.const 0))"#,
            128,
            65_536,
            256,
        );
        let bulk_table_init_req = make_req(
            r#"(module (memory (export "memory") 1)
                (table 2 funcref)
                (elem func $noop $noop)
                (func $noop)
                (func (export "alloc") (param i32) (result i32) i32.const 64)
                (func (export "call") (param i32 i32) (result i32 i32)
                    i32.const 1 i32.const 0 i32.const 65536 table.init 0 0
                    i32.const 0 i32.const 0))"#,
            128,
            65_536,
            256,
        );

        for (label, req, expected_code) in [
            ("fuel_exhaustion", &fuel_req, ModuleCallErrorCode::OutOfFuel),
            (
                "output_oversize",
                &oversize_req,
                ModuleCallErrorCode::OutputTooLarge,
            ),
            (
                "memory_grow_limit",
                &mem_grow_req,
                ModuleCallErrorCode::Trap,
            ),
            ("table_oob_call", &table_oob_req, ModuleCallErrorCode::Trap),
            (
                "bulk_memory_fill_oob_low_fuel",
                &bulk_mem_fill_req,
                ModuleCallErrorCode::OutOfFuel,
            ),
            (
                "bulk_table_init_oob_low_fuel",
                &bulk_table_init_req,
                ModuleCallErrorCode::OutOfFuel,
            ),
        ] {
            let live_err = live.call(req).unwrap_err();
            let replay_err = replay.call(req).unwrap_err();
            assert_eq!(live_err.code, expected_code, "{label}: live code mismatch");
            assert_eq!(
                replay_err.code, expected_code,
                "{label}: replay code mismatch"
            );

            let prepared =
                PreparedWorkerModuleV1::prepare(req, PREPARED_OUTPUT_MAX, &PREPARED_DOMAIN, || {
                    false
                })
                .unwrap();
            let prep_exec = prepared
                .fresh_executor(req, PREPARED_OUTPUT_MAX, &PREPARED_DOMAIN, || false)
                .unwrap();
            let WorkerExecutionErrorV1::Vm(vm_err) =
                execute_with_usage(&prep_exec, req).unwrap_err()
            else {
                panic!("{label}: expected guest VM failure classification, got Host failure");
            };
            assert_eq!(
                vm_err.code, expected_code,
                "{label}: prepared worker code mismatch"
            );
        }

        let state = BusinessLedgerStateV1 {
            epoch: 3,
            sender_balance: 9_000,
            receiver_balance: 1_000,
            fee_pool: 0,
            nonce: 1,
        };
        let actual_48_failure = replay.call(&bulk_mem_fill_req).unwrap_err();
        assert_eq!(actual_48_failure.code, ModuleCallErrorCode::OutOfFuel);
        let simulated_49_failure = ModuleCallFailure {
            code: ModuleCallErrorCode::Trap,
            ..actual_48_failure.clone()
        };
        let committed_48 = commit_tick_outcome(
            "prev-hash",
            5,
            state,
            &bulk_mem_fill_req,
            Err(actual_48_failure),
        );
        let committed_49 = commit_tick_outcome(
            "prev-hash",
            5,
            state,
            &bulk_mem_fill_req,
            Err(simulated_49_failure),
        );
        assert_eq!(committed_48.state_root, committed_49.state_root);
        assert_ne!(committed_48.events_hash, committed_49.events_hash);
        assert_ne!(committed_48.block_hash, committed_49.block_hash);
    }
}
