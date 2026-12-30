//! Exercise unpublished decision guests through the existing builder and
//! in-process Wasmtime executor. No registry, Tick or activation is involved.
use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleCallRequest, ModuleLimits, ModuleSandbox, encode_canonical_cbor,
};
use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tools_wasm_build_suite::{BuildReceipt, BuildRequest, DEFAULT_TARGET, run_build};

#[derive(Deserialize)]
struct Case {
    action: Value,
    expected: Value,
}

struct BuildDir(PathBuf);

impl Drop for BuildDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_artifact(id: &str, manifest: &Path, dir: &Path, case: &Case) {
    let mut build = BuildRequest::with_defaults(id, manifest);
    build.out_dir = dir.join("out");
    let result = run_build(&build).unwrap();
    let data = fs::read(result.packaged_wasm_path).unwrap();
    let receipt = fs::read(result.receipt_path).unwrap();
    let receipt: BuildReceipt = serde_json::from_slice(&receipt).unwrap();
    assert_eq!(receipt.module_id, id);
    assert_eq!(receipt.target, DEFAULT_TARGET);
    assert_eq!(receipt.wasm_size_bytes, data.len() as u64);
    let hash = result.wasm_hash_sha256.unwrap();
    assert_eq!(receipt.wasm_hash_sha256, hash);
    println!("decision guest {id} bytes={} sha256={hash}", data.len());

    let action = encode_canonical_cbor(&case.action).unwrap();
    let mut envelope = json!({
        "ctx": {
            "time": 9,
            "module_id": id,
            "module_version": "0.1.0",
            "module_kind": "pure",
            "module_role": "domain",
            "stage": "decision_v1"
        },
        "action": action
    });
    let mut request = ModuleCallRequest {
        module_id: id.into(),
        wasm_hash: hash,
        trace_id: "decision-guest".into(),
        entrypoint: "call".into(),
        input: encode_canonical_cbor(&envelope).unwrap(),
        limits: ModuleLimits {
            max_mem_bytes: 64 << 20,
            max_gas: 2_000_000,
            max_call_rate: 0,
            max_output_bytes: 65_536,
            max_effects: 0,
            max_emits: 1,
        },
        wasm_bytes: data.into(),
    };
    let config = WasmExecutorConfig::default();
    let mut executor = WasmExecutor::new_for_deterministic_replay(config).unwrap();
    let out = executor.call(&request).unwrap();
    assert!(out.new_state.is_none() && out.tick_lifecycle.is_none());
    assert!(out.effects.is_empty());
    assert_eq!(out.emits.len(), 1);
    assert_eq!(out.emits[0].kind, format!("{id}.decision.v1"));
    assert_eq!(out.emits[0].payload, case.expected, "{id}");

    envelope["ctx"]["module_version"] = json!("mismatch");
    request.input = encode_canonical_cbor(&envelope).unwrap();
    let fault = executor.call(&request).unwrap_err();
    assert_eq!(fault.code, ModuleCallErrorCode::Trap, "{id}");
}

// Isolate both nested Cargo and builder metadata from the workspace target.
// Setting process-wide environment variables in a test would race libtest.
#[test]
fn locked_decision_guests_build_and_execute() {
    const CHILD: &str = "OASIS7_DECISION_GUEST_TEST_CHILD";
    if let Some(dir) = std::env::var_os(CHILD) {
        run_guests(Path::new(&dir));
        return;
    }
    // Local Rust-only checkouts may not have the optional wasm target.
    if std::env::var_os("CI").is_none() {
        let installed = Command::new("rustup")
            .args(["target", "list", "--installed"])
            .output();
        if let Ok(output) = installed {
            let list = String::from_utf8_lossy(&output.stdout);
            let available = list.lines().any(|line| line.trim() == DEFAULT_TARGET);
            if output.status.success() && !available {
                eprintln!("skipping guest builds without {DEFAULT_TARGET}");
                return;
            }
        }
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("oasis7-decisions-{}-{nonce}", std::process::id());
    // keep(raw_temp_dir): exclusive creation and BuildDir cleanup without extra dependencies.
    let scratch = std::env::temp_dir().join(name);
    fs::create_dir(&scratch).unwrap();
    let scratch = BuildDir(scratch);
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "locked_decision_guests_build_and_execute",
            "--nocapture",
        ])
        .env(CHILD, &scratch.0)
        .env("CARGO_TARGET_DIR", scratch.0.join("target"))
        .env("OASIS7_WASM_BUILD_STD", "0")
        .status()
        .unwrap();
    assert!(status.success());
    assert!(scratch.0.join("complete").is_file());
}

fn run_guests(dir: &Path) {
    let tools = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = tools.parent().unwrap().parent().unwrap();
    let root = root.join("crates/oasis7_builtin_wasm_modules");
    let cases: BTreeMap<String, Case> =
        serde_json::from_str(include_str!("decision_cases.json")).unwrap();
    let mut ids = Vec::new();
    for entry in fs::read_dir(root).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.join("Cargo.toml").is_file() {
            continue;
        }
        let source = fs::read_to_string(dir.join("src/lib.rs")).unwrap();
        if !source.contains("../../_templates/business_decision_v1.rs") {
            continue;
        }
        let id = source
            .lines()
            .find_map(|s| s.strip_prefix("const MODULE_ID: &str = \""))
            .and_then(|s| s.strip_suffix("\";"))
            .expect("literal decision module ID");
        let name = dir.file_name().unwrap().to_str().unwrap();
        assert_eq!(name, id.replace('.', "_"));
        ids.push((id.to_owned(), dir.join("Cargo.toml")));
    }
    ids.sort();
    for required in [
        "agent.claim_due",
        "economic.contract_expiry",
        "emergency.supply_allocation",
        "industrial.production_priority",
        "market.matching",
        "power.redemption",
    ] {
        assert!(ids.iter().any(|(id, _)| id == required), "{required}");
    }
    for (id, manifest) in ids {
        let tests = Command::new(env!("CARGO"))
            .args(["test", "--locked", "--lib", "--manifest-path"])
            .arg(&manifest)
            .status()
            .unwrap();
        assert!(tests.success(), "{id}: guest tests failed");
        check_artifact(&id, &manifest, dir, &cases[&id]);
    }
    fs::write(dir.join("complete"), b"ok").unwrap();
}
