// Dynamic guest WAT builder, disk-cache persistence checks, and Linux sealed-worker
// replay precheck helpers for `#8371` non-empty business equivalence tests.

use super::model::{BusinessLedgerStateV1, make_effect_and_emit};
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallFailure, ModuleCallRequest, ModuleOutput};
use oasis7_wasm_executor::{
    WasmExecutionUsageV1, WasmExecutor, WasmExecutorConfig, bounded_worker::WorkerExecutionErrorV1,
    init_shared_wasm_executor_metrics,
};

pub(crate) fn execute_with_usage(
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

pub(crate) fn verify_disk_cache_persistence_and_fingerprint_isolation(
    cache_dir: &std::path::Path,
    request: &ModuleCallRequest,
    expected_out: &ModuleOutput,
    expected_replay_usage: WasmExecutionUsageV1,
    expected_cow_usage: WasmExecutionUsageV1,
) {
    let _ = std::fs::remove_dir_all(cache_dir);
    let replay_cfg = WasmExecutorConfig {
        max_cache_entries: 0,
        compiled_cache_dir: Some(cache_dir.to_path_buf()),
        ..WasmExecutorConfig::default()
    };

    // 1. Cold executor compiles and writes persistent artifact to disk.
    let cold = WasmExecutor::new_for_deterministic_replay(replay_cfg.clone()).unwrap();
    let before_cold = cold.metrics_snapshot();
    let (out1, u1) = execute_with_usage(&cold, request).unwrap();
    let after_cold = cold.metrics_snapshot();
    assert_eq!(&out1, expected_out);
    assert_eq!(u1, expected_replay_usage);
    assert!(after_cold.compile_misses > before_cold.compile_misses);

    // 2. Restarted deterministic-replay executor loads persisted artifact via DiskHit.
    let restarted = WasmExecutor::new_for_deterministic_replay(replay_cfg.clone()).unwrap();
    let before_hit = restarted.metrics_snapshot();
    let (out2, u2) = execute_with_usage(&restarted, request).unwrap();
    let after_hit = restarted.metrics_snapshot();
    assert_eq!(&out2, expected_out);
    assert_eq!(u2, expected_replay_usage);
    assert!(after_hit.disk_cache_hits > before_hit.disk_cache_hits);

    // 3. Executor with a distinct fingerprinted configuration sharing the same root
    // directory isolates its `compiled_engine_fingerprint` subdirectory and never
    // loads an artifact compiled under different execution budgets/mode.
    let isolated_cfg = WasmExecutorConfig {
        max_call_ms: replay_cfg.max_call_ms + 500,
        ..replay_cfg.clone()
    };
    let live_metrics = init_shared_wasm_executor_metrics();
    let isolated_exec = WasmExecutor::new_with_metrics(isolated_cfg, live_metrics).unwrap();
    let (out_live, u_live) = execute_with_usage(&isolated_exec, request).unwrap();
    let snap_live = isolated_exec.metrics_snapshot();
    assert_eq!(&out_live, expected_out);
    assert_eq!(u_live, expected_cow_usage);
    assert_eq!(snap_live.disk_cache_hits, 0);
    assert_eq!(snap_live.compile_misses, 1);

    // 4. Corrupting persisted `<fingerprint>/<hash>.cwasm` entries on disk safely
    // evicts the bad file and falls back to a clean deterministic recompile.
    let mut corrupted = 0usize;
    for entry in std::fs::read_dir(cache_dir).unwrap() {
        let sub = entry.unwrap().path();
        if sub.is_dir() {
            for artifact in std::fs::read_dir(&sub).unwrap() {
                let path = artifact.unwrap().path();
                if path.is_file() {
                    std::fs::write(&path, b"corrupt-compiled-artifact").unwrap();
                    corrupted += 1;
                }
            }
        }
    }
    assert!(
        corrupted >= 2,
        "expected fingerprinted .cwasm files on disk"
    );
    let recovered = WasmExecutor::new_for_deterministic_replay(replay_cfg).unwrap();
    let before_corrupt = recovered.metrics_snapshot();
    let (out3, u3) = execute_with_usage(&recovered, request).unwrap();
    let after_corrupt = recovered.metrics_snapshot();
    assert_eq!(&out3, expected_out);
    assert_eq!(u3, expected_replay_usage);
    assert_eq!(
        after_corrupt.disk_cache_hits,
        before_corrupt.disk_cache_hits
    );
    assert!(after_corrupt.compile_misses > before_corrupt.compile_misses);
    let _ = std::fs::remove_dir_all(cache_dir);
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(crate) fn verify_linux_sealed_worker_and_replay_precheck(
    req: &ModuleCallRequest,
    expected_out: &ModuleOutput,
    expected_usage: WasmExecutionUsageV1,
) {
    use oasis7_wasm_executor::bounded_worker::{
        BoundedWorkerSandboxV1, MeteredWorkerOutcomeV1, NativeReplayRequestErrorV1,
        WorkerExecutableV1, WorkerLimitsV1,
    };
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicBool, Ordering};

    let exe_fee = usize::try_from(
        std::fs::metadata(super::worker_exe_fixture::executable())
            .unwrap()
            .len(),
    )
    .unwrap()
    .checked_add(4096)
    .unwrap();
    let pool = super::fixture::Pool::new(exe_fee + (600 << 20));
    let allocator = super::fixture::Allocator(&pool);
    let (sealed_fd, charge) = super::worker_exe_fixture::charged_sealed_fixture(&allocator);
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
    let mut sink = super::fixture::Sink::default();
    let outcome = worker.call_to_audited_usage_v1(req, &mut sink, &mut || false, &mut |_, _| true);
    let MeteredWorkerOutcomeV1::Delivered(frame) = outcome else {
        panic!("expected verified worker usage frame");
    };
    let mut worker_out: ModuleOutput = serde_cbor::from_slice(&sink.bytes).unwrap();
    worker_out.output_bytes = sink.bytes.len() as u64;
    assert_eq!(&worker_out, expected_out);
    assert_eq!(frame.usage, expected_usage);
    let expected_req_sha: [u8; 32] = Sha256::digest(serde_cbor::to_vec(req).unwrap()).into();
    let expected_out_sha: [u8; 32] = Sha256::digest(&sink.bytes).into();
    assert_eq!(frame.request_sha256, expected_req_sha);
    assert_eq!(frame.output_sha256, expected_out_sha);

    #[derive(serde::Serialize)]
    struct BoundPayload<'a> {
        request: &'a ModuleCallRequest,
        descriptor: &'a [u8],
    }
    let descriptor = b"wasmtime-48.0.12-linux";
    let expected_bound: [u8; 32] = Sha256::digest(
        serde_cbor::to_vec(&BoundPayload {
            request: req,
            descriptor,
        })
        .unwrap(),
    )
    .into();
    let replay_worker = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::NativeBoundSealedFd {
            file: &sealed_fd,
            descriptor,
        },
        allocator: &allocator,
        limits: WorkerLimitsV1 {
            address_space_bytes: 512 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 4096,
            wall_time_ms: 10_000,
        },
        cancelled: &stop,
    };
    replay_worker
        .check_native_replay_request_v1(req, expected_bound, &mut || false, &mut |_, _| true)
        .unwrap();
    let mut drifted_req = req.clone();
    drifted_req.trace_id.push_str("-drift");
    assert_eq!(
        replay_worker.check_native_replay_request_v1(
            &drifted_req,
            expected_bound,
            &mut || false,
            &mut |_, _| true,
        ),
        Err(NativeReplayRequestErrorV1::DigestMismatch)
    );

    drop(charge);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

pub(crate) fn build_dynamic_business_guest_wasm() -> (Vec<u8>, usize) {
    let placeholder_state = BusinessLedgerStateV1 {
        epoch: 0x0123_4567_89ab_cdef,
        sender_balance: 0xfedc_ba98_7654_3210,
        receiver_balance: 0x1020_3040_5060_7080,
        fee_pool: 0x8070_6050_4030_2010,
        nonce: 0x1357_9bdf_2468_ace0,
    };
    let nonce_marker = "NONCE_HEX_SLOT16".to_owned();
    let sender_marker = "SENDR_HEX_SLOT16".to_owned();
    let (effect, emit) = make_effect_and_emit(nonce_marker.clone(), sender_marker.clone());
    let template_output = ModuleOutput {
        new_state: Some(placeholder_state.to_nibble_vec()),
        effects: vec![effect],
        emits: vec![emit],
        tick_lifecycle: None,
        output_bytes: 0,
    };
    let template_bytes = serde_cbor::to_vec(&template_output).unwrap();
    let state_nibbles = placeholder_state.to_nibble_vec();
    let state_offset = template_bytes
        .windows(state_nibbles.len())
        .position(|w| w == state_nibbles.as_slice())
        .expect("80-nibble state slice must appear verbatim in CBOR template");
    let nonce_offset = template_bytes
        .windows(16)
        .position(|w| w == nonce_marker.as_bytes())
        .expect("16-byte nonce hex slot must appear verbatim in CBOR template");
    let sender_offset = template_bytes
        .windows(16)
        .position(|w| w == sender_marker.as_bytes())
        .expect("16-byte sender hex slot must appear verbatim in CBOR template");

    let base = 64usize;
    let hex_table = base + template_bytes.len() + 16;
    let escaped = template_bytes
        .iter()
        .map(|b| format!("\\{b:02x}"))
        .collect::<String>();

    let wat_src = format!(
        r#"(module
            (memory (export "memory") 1)
            (data (i32.const {base}) "{escaped}")
            (data (i32.const {hex_table}) "0123456789abcdef")
            (global $heap (mut i32) (i32.const 4096))
            (func (export "alloc") (param $len i32) (result i32)
                (local $ptr i32)
                global.get $heap local.set $ptr
                global.get $heap local.get $len i32.add global.set $heap
                local.get $ptr)
            (func $read_u64_be (param $p i32) (result i64)
                (local $i i32) (local $acc i64)
                (block $done (loop $next
                    local.get $i i32.const 8 i32.ge_u br_if $done
                    local.get $acc i64.const 8 i64.shl
                    local.get $p local.get $i i32.add i64.load8_u i64.or local.set $acc
                    local.get $i i32.const 1 i32.add local.set $i
                    br $next))
                local.get $acc)
            (func $write_nibbles (param $dst i32) (param $val i64)
                (local $i i32)
                (block $done (loop $next
                    local.get $i i32.const 16 i32.ge_u br_if $done
                    local.get $dst local.get $i i32.add
                    local.get $val
                    i64.const 60 local.get $i i32.const 4 i32.mul i64.extend_i32_u i64.sub
                    i64.shr_u i64.const 15 i64.and i32.wrap_i64
                    i32.store8
                    local.get $i i32.const 1 i32.add local.set $i
                    br $next)))
            (func $write_hex_ascii (param $dst i32) (param $val i64)
                (local $i i32) (local $nib i32)
                (block $done (loop $next
                    local.get $i i32.const 16 i32.ge_u br_if $done
                    local.get $val
                    i64.const 60 local.get $i i32.const 4 i32.mul i64.extend_i32_u i64.sub
                    i64.shr_u i64.const 15 i64.and i32.wrap_i64 local.set $nib
                    local.get $dst local.get $i i32.add
                    i32.const {hex_table} local.get $nib i32.add i32.load8_u
                    i32.store8
                    local.get $i i32.const 1 i32.add local.set $i
                    br $next)))
            (func $run_business (param $ptr i32) (param $len i32)
                (local $epoch i64) (local $sender i64) (local $receiver i64)
                (local $fees i64) (local $nonce i64) (local $exp_epoch i64)
                (local $exp_nonce i64) (local $amount i64) (local $fee i64) (local $debit i64)
                local.get $len i32.const 72 i32.ne if unreachable end
                local.get $ptr call $read_u64_be local.set $epoch
                local.get $ptr i32.const 8 i32.add call $read_u64_be local.set $sender
                local.get $ptr i32.const 16 i32.add call $read_u64_be local.set $receiver
                local.get $ptr i32.const 24 i32.add call $read_u64_be local.set $fees
                local.get $ptr i32.const 32 i32.add call $read_u64_be local.set $nonce
                local.get $ptr i32.const 40 i32.add call $read_u64_be local.set $exp_epoch
                local.get $ptr i32.const 48 i32.add call $read_u64_be local.set $exp_nonce
                local.get $ptr i32.const 56 i32.add call $read_u64_be local.set $amount
                local.get $ptr i32.const 64 i32.add call $read_u64_be local.set $fee
                local.get $epoch local.get $exp_epoch i64.ne if unreachable end
                local.get $nonce local.get $exp_nonce i64.ne if unreachable end
                local.get $amount local.get $fee i64.add local.tee $debit
                local.get $amount i64.lt_u if unreachable end
                local.get $sender local.get $debit i64.lt_u if unreachable end
                local.get $sender local.get $debit i64.sub local.set $sender
                local.get $receiver local.get $amount i64.add local.set $receiver
                local.get $fees local.get $fee i64.add local.set $fees
                local.get $nonce i64.const 1 i64.add local.set $nonce
                i32.const {s_epoch} local.get $epoch call $write_nibbles
                i32.const {s_sender} local.get $sender call $write_nibbles
                i32.const {s_receiver} local.get $receiver call $write_nibbles
                i32.const {s_fees} local.get $fees call $write_nibbles
                i32.const {s_nonce} local.get $nonce call $write_nibbles
                i32.const {eff_nonce} local.get $nonce call $write_hex_ascii
                i32.const {emit_sender} local.get $sender call $write_hex_ascii)
            (func (export "multi") (param $ptr i32) (param $len i32) (result i32 i32)
                local.get $ptr local.get $len call $run_business
                i32.const {base} i32.const {out_len})
            (func (export "packed") (param $ptr i32) (param $len i32) (result i64)
                local.get $ptr local.get $len call $run_business
                i64.const {packed})
            (func (export "sret") (param $out i32) (param $ptr i32) (param $len i32)
                local.get $ptr local.get $len call $run_business
                local.get $out i32.const {base} i32.store
                local.get $out i32.const {out_len} i32.store offset=4))"#,
        s_epoch = base + state_offset,
        s_sender = base + state_offset + 16,
        s_receiver = base + state_offset + 32,
        s_fees = base + state_offset + 48,
        s_nonce = base + state_offset + 64,
        eff_nonce = base + nonce_offset,
        emit_sender = base + sender_offset,
        out_len = template_bytes.len(),
        packed = ((template_bytes.len() as u64) << 32) | (base as u64),
    );
    (wat::parse_str(wat_src).unwrap(), template_bytes.len())
}
