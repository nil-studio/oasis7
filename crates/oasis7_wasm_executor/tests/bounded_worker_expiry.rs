//! Process-level evidence for the unpublished contract expiry guest.
//! The test owns the inputs and worker image. No registry or Tick is changed.
#![cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]

use oasis7_wasm_abi::CanonicalCborAllocator;
use oasis7_wasm_abi::{
    ModuleCallCaller, ModuleCallErrorCode, ModuleCallInput, ModuleCallOrigin, ModuleCallRequest,
    ModuleContext, ModuleLimits, ModuleOutput, encode_canonical_cbor,
    module_raw_output::validate_module_output_limits_v1,
};
use oasis7_wasm_executor::bounded_worker::{
    BoundedWorkerSandboxV1, MeteredWorkerOutcomeV1, WorkerExecutableV1, WorkerExecutionErrorV1,
    WorkerLimitsV1,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

#[path = "baseline/fixture.rs"]
mod fixture;
#[path = "baseline/worker_exe_fixture.rs"]
mod worker_exe_fixture;
use fixture::{Allocator, Pool, Sink};
use worker_exe_fixture::{charged_sealed_fixture, executable};

const TARGET: &str = "wasm32-unknown-unknown";
const ID: &str = "economic.contract_expiry";
const VERSION: &str = "0.1.0";

fn build_guest() -> Vec<u8> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../oasis7_builtin_wasm_modules/economic_contract_expiry/Cargo.toml");
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("worker-expiry-{}-{nonce}", std::process::id());
    // keep(raw_temp_dir): exclusive target removed before checking build results.
    let target = std::env::temp_dir().join(name);
    fs::create_dir(&target).unwrap();
    let mut cargo = Command::new(env!("CARGO"));
    if let Some(toolchain) = std::env::var_os("RUST_TOOLCHAIN") {
        cargo.env("RUSTUP_TOOLCHAIN", toolchain);
    }
    let status = cargo
        .args(["build", "--locked", "--release", "--target", TARGET])
        .arg("--manifest-path")
        .arg(manifest)
        .env("RUSTUP_AUTO_INSTALL", "0")
        .env("CARGO_TARGET_DIR", &target)
        .status();
    let file = target
        .join(TARGET)
        .join("release/oasis7_builtin_wasm_economic_contract_expiry.wasm");
    let bytes = fs::read(file);
    fs::remove_dir_all(target).unwrap();
    assert!(status.unwrap().success());
    bytes.unwrap()
}

#[derive(Serialize)]
struct Row<'a> {
    now: u64,
    expires_at: u64,
    fulfillment_kind: &'a str,
    status: &'a str,
    reputation_stake: i64,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Decision {
    Skip {},
    Expire {
        creator_reputation_delta: i64,
        counterparty_reputation_delta: i64,
    },
}

fn input(req: &ModuleCallRequest, status: &str, version: &str) -> Vec<u8> {
    let row = Row {
        now: 9,
        expires_at: 9,
        fulfillment_kind: "atomic_exchange",
        status,
        reputation_stake: 5,
    };
    let ctx = ModuleContext {
        v: "wasm-1".into(),
        module_id: req.module_id.clone(),
        trace_id: req.trace_id.clone(),
        time: row.now,
        origin: ModuleCallOrigin {
            kind: "system".into(),
            id: "contract-expiry".into(),
        },
        caller: ModuleCallCaller::System {
            system_id: "contract-expiry".into(),
        },
        limits: req.limits.clone(),
        stage: Some("decision_v1".into()),
        module_version: Some(version.into()),
        module_kind: Some("pure".into()),
        module_role: Some("domain".into()),
        journal_height: None,
        world_config_hash: None,
        manifest_hash: None,
    };
    encode_canonical_cbor(&ModuleCallInput {
        ctx,
        action: Some(encode_canonical_cbor(&row).unwrap()),
        event: None,
        state: None,
    })
    .unwrap()
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn decision(req: &ModuleCallRequest, bytes: &[u8]) -> Decision {
    let mut out: ModuleOutput = serde_cbor::from_slice(bytes).unwrap();
    out.output_bytes = bytes.len() as u64;
    validate_module_output_limits_v1(req, &out).unwrap();
    assert!(out.new_state.is_none() && out.tick_lifecycle.is_none());
    assert_eq!(out.emits.len(), 1);
    let emit = &out.emits[0];
    assert_eq!(emit.kind, "economic.contract_expiry.decision.v1");
    Decision::deserialize(&emit.payload).unwrap()
}

#[test]
fn sealed_worker_binds_contract_expiry_to_version_and_usage() {
    if std::env::var_os("CI").is_none() {
        let installed = Command::new("rustup")
            .args(["target", "list", "--installed"])
            .output();
        if let Ok(output) = installed {
            let list = String::from_utf8_lossy(&output.stdout);
            if output.status.success() && !list.lines().any(|line| line.trim() == TARGET) {
                eprintln!("skipping expiry worker test without {TARGET}");
                return;
            }
        }
    }
    let wasm = build_guest();
    let mut req = ModuleCallRequest {
        module_id: ID.into(),
        wasm_hash: digest(&wasm).iter().map(|b| format!("{b:02x}")).collect(),
        wasm_bytes: wasm.into(),
        entrypoint: "call".into(),
        trace_id: "expiry-worker".into(),
        input: vec![],
        limits: ModuleLimits {
            max_mem_bytes: 64 << 20,
            max_gas: 2_000_000,
            max_output_bytes: 4096,
            max_emits: 1,
            max_effects: 0,
            max_call_rate: 0,
        },
    };
    let size = usize::try_from(fs::metadata(executable()).unwrap().len()).unwrap();
    let pool = Pool::new(size.checked_add(600 << 20).unwrap());
    let allocator = Allocator(&pool);
    let (file, fee) = charged_sealed_fixture(&allocator);
    let baseline = pool.used.load(Ordering::Acquire);
    let stop = AtomicBool::new(false);
    let mut worker = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::SealedFd(&file),
        allocator: &allocator,
        limits: WorkerLimitsV1 {
            address_space_bytes: 512 << 20,
            max_request_bytes: 2 << 20,
            max_output_bytes: 4096,
            wall_time_ms: 30_000,
        },
        cancelled: &stop,
    };

    let mut run = |req: &ModuleCallRequest, prior: Option<[u8; 32]>| {
        let mut sink = Sink::default();
        let before = pool.used.load(Ordering::Acquire);
        let mut visits = 0u64;
        let mut bytes = 0u64;
        let mut work = |v, b| {
            visits += v;
            bytes += b;
            true
        };
        let result = if let Some(hash) = prior {
            worker.call_to_replayed_usage_v1(req, hash, &mut sink, &mut || false, &mut work)
        } else {
            worker.call_to_audited_usage_v1(req, &mut sink, &mut || false, &mut work)
        };
        assert!(visits > 0 && bytes > 0);
        assert_eq!(pool.used.load(Ordering::Acquire), before);
        match result {
            MeteredWorkerOutcomeV1::Delivered(frame) => {
                assert_eq!(sink.calls, 1);
                let wire = serde_cbor::to_vec(req).unwrap();
                assert_eq!(frame.request_sha256, digest(&wire));
                assert_eq!(frame.output_sha256, digest(&sink.bytes));
                assert_eq!(frame.usage.fuel_limit, req.limits.max_gas);
                let used = frame.usage.fuel_used;
                assert!((1..req.limits.max_gas).contains(&used));
                assert_eq!(frame.usage.output_bytes, sink.bytes.len() as u64);
                Ok((decision(req, &sink.bytes), frame))
            }
            MeteredWorkerOutcomeV1::Failed(failure) => {
                assert_eq!(sink.calls, 0);
                assert!(failure.undelivered.is_none());
                Err(Box::new(failure))
            }
        }
    };

    req.input = input(&req, "accepted", VERSION);
    // Keep the sealed image paid while leaving less than the worker's
    // address-space reservation. The exact same request succeeds after release.
    let pressure = allocator.reserve(100 << 20).unwrap();
    let failed = run(&req, None).unwrap_err();
    let WorkerExecutionErrorV1::Host(host) = failed.cause else {
        panic!("expected worker admission refusal");
    };
    let error = host.legacy_failure();
    assert_eq!(error.code, ModuleCallErrorCode::SandboxUnavailable);
    assert_eq!(error.detail, "worker pool admission");
    drop(pressure);
    assert_eq!(pool.used.load(Ordering::Acquire), baseline);
    let (actual, accepted) = run(&req, None).unwrap();
    let expected = Decision::Expire {
        creator_reputation_delta: -5,
        counterparty_reputation_delta: -2,
    };
    assert_eq!(actual, expected);
    req.input = input(&req, "settled", VERSION);
    let (actual, settled) = run(&req, None).unwrap();
    assert_eq!(actual, Decision::Skip {});
    assert_ne!(accepted.request_sha256, settled.request_sha256);

    // Only the version changes. Replay must reject the old digest before
    // launch, whereas a fresh call reaches the guest's own version check.
    req.input = input(&req, "accepted", "0.1.1");
    let failed = run(&req, Some(accepted.request_sha256)).unwrap_err();
    let WorkerExecutionErrorV1::Host(host) = failed.cause else {
        panic!("expected a replay binding failure");
    };
    let error = host.legacy_failure();
    assert_eq!(error.code, ModuleCallErrorCode::SandboxUnavailable);
    assert_eq!(error.detail, "worker replay request mismatch");
    let failed = run(&req, None).unwrap_err();
    let WorkerExecutionErrorV1::Vm(vm) = failed.cause else {
        panic!("expected guest version rejection");
    };
    assert_eq!(vm.code, ModuleCallErrorCode::Trap);
    let trap = failed.trap_fuel.unwrap();
    let wire = serde_cbor::to_vec(&req).unwrap();
    assert_eq!(trap.request_sha256, digest(&wire));
    assert_eq!(trap.fuel_limit, req.limits.max_gas);
    assert!((1..req.limits.max_gas).contains(&trap.fuel_used));

    req.limits.max_output_bytes = accepted.usage.output_bytes - 1;
    req.input = input(&req, "accepted", VERSION);
    let failed = run(&req, None).unwrap_err();
    let WorkerExecutionErrorV1::Vm(vm) = failed.cause else {
        panic!("expected output limit refusal");
    };
    assert_eq!(vm.code, ModuleCallErrorCode::OutputTooLarge);

    req.limits.max_output_bytes = 4096;
    req.limits.max_gas = 100;
    req.input = input(&req, "accepted", VERSION);
    let failed = run(&req, None).unwrap_err();
    let WorkerExecutionErrorV1::Vm(vm) = failed.cause else {
        panic!("expected exhausted guest fuel");
    };
    assert_eq!(vm.code, ModuleCallErrorCode::OutOfFuel);
    assert!(failed.trap_fuel.is_none());

    req.limits.max_gas = 2_000_000;
    req.input = input(&req, "accepted", VERSION);
    stop.store(true, Ordering::Release);
    let failed = run(&req, None).unwrap_err();
    let WorkerExecutionErrorV1::Host(host) = failed.cause else {
        panic!("expected host cancellation");
    };
    let error = host.legacy_failure();
    assert_eq!(error.code, ModuleCallErrorCode::Interrupted);
    drop(file);
    drop(fee);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}
