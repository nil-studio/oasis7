//! Version-bound non-empty business execution, metering, failure-classification,
//! and persisted-journal recovery equivalence tests for `oasis7_wasm_executor` (#8371).
//!
//! Evidence layers kept distinct by this suite:
//! 1. Reproducible WASM artifact & engine baseline identity (`Cargo.toml` locked `wasmtime 48.0.12`).
//! 2. Non-empty business execution, synchronous ABI (`multi`/`packed`/`sret`), usage/charge,
//!    budget/memory/table/bulk-op failure classification, and persisted journal replay equivalence.
//! 3. Per-host production deployment readback and coordinated full-stop fleet cutover (NOT claimed here).

use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleCallFailure, ModuleCallRequest, ModuleLimits, ModuleSandbox,
    encode_canonical_cbor,
};
use oasis7_wasm_executor::FixedSandbox;
use std::sync::Arc;

#[path = "baseline/version_switch_model.rs"]
mod model;
use model::{
    BusinessLedgerStateV1, DeterministicUsageV1, PaidTransferOpV1, PanickingRecoverySandbox,
    commit_tick_outcome, domain_hash, encode_call_input, native_paid_transfer,
    replay_persisted_journal,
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
fn fixed_sandbox_and_persisted_journal_replay_preserve_business_and_failure_hash_boundaries() {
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
    assert_eq!(tick1.post_state.sender_balance, 50_000 - 12_345 - 255);
    assert_eq!(tick1.post_state.receiver_balance, 10_000 + 12_345);
    assert_eq!(tick1.post_state.fee_pool, 500 + 255);
    assert_eq!(tick1.post_state.nonce, 42);
    assert!(tick1.receipt_id.is_some());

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
    assert_ne!(tick2_48.events_hash, tick2_49.events_hash);
    assert_ne!(tick2_48.block_hash, tick2_49.block_hash);

    // Persisted journal recovery consumes durable records without re-running WASM or rewriting codes.
    let expected_journal = vec![tick1, tick2_48];
    let journal_bytes = encode_canonical_cbor(&expected_journal).unwrap();
    let mut forbidden = PanickingRecoverySandbox;
    let recovered =
        replay_persisted_journal(&genesis_hash, genesis_state, &journal_bytes, &mut forbidden)
            .unwrap();
    assert_eq!(recovered, expected_journal);
}

#[cfg(feature = "wasmtime")]
mod wasmtime_equivalence {
    use super::*;
    use crate::guest_wat::build_dynamic_business_guest_wasm;
    use crate::model::sha256_hex;
    use oasis7_wasm_abi::ModuleOutput;
    use oasis7_wasm_executor::{
        WasmExecutionUsageV1, WasmExecutor, WasmExecutorConfig,
        bounded_worker::WorkerExecutionErrorV1,
        prepared_worker::{PreparationError, PreparedWorkerModuleV1},
    };

    const PREPARED_DOMAIN: [u8; 32] = [0x48; 32];
    const PREPARED_OUTPUT_MAX: u64 = 65_536;

    fn execute_with_usage(
        executor: &WasmExecutor,
        request: &ModuleCallRequest,
    ) -> Result<(ModuleOutput, WasmExecutionUsageV1), WorkerExecutionErrorV1> {
        executor.call_with_trusted_usage_v1(request, |raw| {
            let mut decoded: ModuleOutput =
                serde_cbor::from_slice(raw).map_err(|err| ModuleCallFailure {
                    module_id: request.module_id.clone(),
                    trace_id: request.trace_id.clone(),
                    code: ModuleCallErrorCode::InvalidOutput,
                    detail: err.to_string(),
                })?;
            decoded.output_bytes = raw.len() as u64;
            Ok(decoded)
        })
    }

    #[test]
    fn wasmtime_48_0_12_non_empty_business_equivalence_across_abis_and_execution_modes() {
        let (wasm, expected_raw_len) = build_dynamic_business_guest_wasm();
        let wasm_hash = sha256_hex(&wasm);
        let wasm_bytes: Arc<[u8]> = Arc::from(wasm);

        let cache_dir = std::env::temp_dir().join(format!(
            "oasis7-wasm-equiv-8371-{}-{}",
            std::process::id(),
            wasm_hash.get(..12).unwrap()
        ));
        let _ = std::fs::remove_dir_all(&cache_dir);

        let mut live_exec = WasmExecutor::new(WasmExecutorConfig::default()).unwrap();
        let mut replay_exec = WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig {
            max_cache_entries: 0,
            compiled_cache_dir: Some(cache_dir.clone()),
            ..WasmExecutorConfig::default()
        })
        .unwrap();

        let genesis_hash = domain_hash("oasis7.wasm.genesis.v1", &"world-8371-wasmtime");
        let mut current_hash = genesis_hash.clone();
        let mut current_state = BusinessLedgerStateV1 {
            epoch: 11,
            sender_balance: 100_000,
            receiver_balance: 25_000,
            fee_pool: 1_000,
            nonce: 7,
        };
        let genesis_state = current_state;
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

        let mut committed_journal = Vec::new();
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
                assert_eq!(live_u, replay_u);
                assert!(live_u.fuel_used > 0 && live_u.fuel_used < live_u.fuel_limit);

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
                assert_eq!(prep_u, live_u);

                #[cfg(all(
                    target_os = "linux",
                    any(target_arch = "x86_64", target_arch = "aarch64")
                ))]
                {
                    use oasis7_wasm_executor::bounded_worker::{
                        BoundedWorkerSandboxV1, WorkerExecutableV1, WorkerLimitsV1,
                    };
                    use std::sync::atomic::{AtomicBool, Ordering};
                    let exe_fee = usize::try_from(
                        std::fs::metadata(worker_exe_fixture::executable())
                            .unwrap()
                            .len(),
                    )
                    .unwrap()
                    .checked_add(4096)
                    .unwrap();
                    let pool = fixture::Pool::new(exe_fee + (600 << 20));
                    let allocator = fixture::Allocator(&pool);
                    let (sealed_fd, charge) =
                        worker_exe_fixture::charged_sealed_fixture(&allocator);
                    let stop = AtomicBool::new(false);
                    let mut worker = BoundedWorkerSandboxV1 {
                        executable: WorkerExecutableV1::SealedFd(&sealed_fd),
                        allocator: &allocator,
                        limits: WorkerLimitsV1 {
                            address_space_bytes: 512 << 20,
                            max_request_bytes: 1 << 20,
                            max_output_bytes: 4096,
                            wall_time_ms: 10_000,
                        },
                        cancelled: &stop,
                    };
                    let mut sink = fixture::Sink::default();
                    let worker_u = worker
                        .call_to_typed_with_usage_v1(&req, &mut sink, &mut || false, &mut |_, _| {
                            true
                        })
                        .unwrap();
                    let mut worker_out: ModuleOutput = serde_cbor::from_slice(&sink.bytes).unwrap();
                    worker_out.output_bytes = sink.bytes.len() as u64;
                    assert_eq!(worker_out, native_out);
                    assert_eq!(worker_u, live_u);
                    drop(charge);
                    assert_eq!(pool.used.load(Ordering::Acquire), 0);
                }

                if entrypoint == "multi" {
                    multi_usage = Some(live_u);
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
            current_hash = wasm_tick.block_hash.clone();
            current_state = wasm_tick.post_state;
            committed_journal.push(wasm_tick);
        }

        let journal_bytes = encode_canonical_cbor(&committed_journal).unwrap();
        let mut forbidden = PanickingRecoverySandbox;
        let replayed =
            replay_persisted_journal(&genesis_hash, genesis_state, &journal_bytes, &mut forbidden)
                .unwrap();
        assert_eq!(replayed, committed_journal);
        let _ = std::fs::remove_dir_all(&cache_dir);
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
