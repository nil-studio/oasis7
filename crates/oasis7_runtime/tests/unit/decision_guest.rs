use oasis7_wasm_abi::{
    ModuleCallCaller, ModuleCallInput, ModuleCallOrigin, ModuleCallRequest, ModuleContext,
    ModuleLimits, encode_canonical_cbor,
};
use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

const TARGET: &str = "wasm32-unknown-unknown";

// Cargo may reuse dependencies across the sequential builds in one call.
// Never share the directory between tests, binaries or worker processes.
struct GuestTarget(PathBuf);

impl GuestTarget {
    fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let scratch = format!("decision-guests-{}-{nonce}", std::process::id());
        // keep(raw_temp_dir): exclusive target removed on scope exit.
        let target = std::env::temp_dir().join(scratch);
        std::fs::create_dir(&target).unwrap();
        Self(target)
    }
}

impl Drop for GuestTarget {
    fn drop(&mut self) {
        let result = std::fs::remove_dir_all(&self.0);
        if !std::thread::panicking() {
            result.unwrap();
        }
    }
}

fn build_guest(module_id: &str, target: &Path) -> Vec<u8> {
    let cwd = std::env::current_dir().unwrap();
    let local = Path::new(env!("CARGO_MANIFEST_DIR"));
    let name = module_id.replace('.', "_");
    let guest = format!("crates/oasis7_builtin_wasm_modules/{name}");
    let dir = cwd
        .ancestors()
        .chain(local.ancestors())
        .map(|root| root.join(&guest))
        .find(|dir| dir.join("Cargo.toml").is_file())
        .expect("checked out decision guest");
    // Test artifacts run outside Cargo. Pin the job's installed toolchain
    // for every rustc child so parallel build scripts never run rustup sync.
    // The test binary can move to a different runner than its build toolchain.
    let mut cargo = Command::new("cargo");
    if let Some(toolchain) = std::env::var_os("RUST_TOOLCHAIN") {
        cargo.env("RUSTUP_TOOLCHAIN", toolchain);
    }
    let status = cargo
        .args(["build", "--locked", "--release", "--target", TARGET])
        .arg("--manifest-path")
        .arg(dir.join("Cargo.toml"))
        .env("RUSTUP_AUTO_INSTALL", "0")
        .env("CARGO_TARGET_DIR", target)
        .status();
    let file = target
        .join(TARGET)
        .join(format!("release/oasis7_builtin_wasm_{name}.wasm"));
    assert!(status.expect("launch cargo from test PATH").success());
    std::fs::read(file).unwrap()
}

fn request(module_id: &str, bytes: Vec<u8>) -> ModuleCallRequest {
    ModuleCallRequest {
        module_id: module_id.into(),
        wasm_hash: hex::encode(Sha256::digest(&bytes)),
        wasm_bytes: bytes.into(),
        trace_id: format!("{module_id}-test"),
        entrypoint: "call".into(),
        limits: ModuleLimits {
            max_mem_bytes: 64 << 20,
            max_gas: 2_000_000,
            max_output_bytes: 4096,
            max_emits: 1,
            max_effects: 0,
            max_call_rate: 0,
        },
        input: vec![],
    }
}

pub(crate) fn encode(
    request: &ModuleCallRequest,
    version: &str,
    origin: &str,
    time: u64,
    action: &impl serde::Serialize,
) -> Vec<u8> {
    let ctx = ModuleContext {
        v: "wasm-1".into(),
        module_id: request.module_id.clone(),
        trace_id: request.trace_id.clone(),
        time,
        origin: ModuleCallOrigin {
            kind: "system".into(),
            id: origin.into(),
        },
        caller: ModuleCallCaller::System {
            system_id: origin.into(),
        },
        limits: request.limits.clone(),
        stage: Some("decision_v1".into()),
        module_version: Some(version.into()),
        module_kind: Some("pure".into()),
        module_role: Some("domain".into()),
        journal_height: None,
        world_config_hash: None,
        manifest_hash: None,
    };
    let input = ModuleCallInput {
        ctx,
        action: Some(encode_canonical_cbor(action).unwrap()),
        event: None,
        state: None,
    };
    encode_canonical_cbor(&input).unwrap()
}

pub(crate) fn guest(
    module_id: &str,
    cache: &OnceLock<ModuleCallRequest>,
) -> Option<(WasmExecutor, ModuleCallRequest)> {
    let [single] = guests([(module_id, cache)])?;
    Some(single)
}

pub(crate) fn guests<const N: usize>(
    modules: [(&str, &OnceLock<ModuleCallRequest>); N],
) -> Option<[(WasmExecutor, ModuleCallRequest); N]> {
    if std::env::var_os("CI").is_none() {
        let installed = Command::new("rustup")
            .args(["target", "list", "--installed"])
            .output();
        if let Ok(output) = installed {
            let list = String::from_utf8_lossy(&output.stdout);
            if output.status.success() && !list.lines().any(|line| line.trim() == TARGET) {
                eprintln!("skipping decision guest sandbox tests without {TARGET}");
                return None;
            }
        }
    }
    // Allocate only on the first cache miss. Release each cache lock
    // before entering the next one, including when a single test races us.
    let target = OnceLock::new();
    Some(modules.map(|(module_id, cache)| {
        let req = cache
            .get_or_init(|| {
                let dir = target.get_or_init(GuestTarget::new);
                request(module_id, build_guest(module_id, &dir.0))
            })
            .clone();
        assert_eq!(req.module_id, module_id);
        let config = WasmExecutorConfig::default();
        let executor = WasmExecutor::new_for_deterministic_replay(config).unwrap();
        (executor, req)
    }))
}
