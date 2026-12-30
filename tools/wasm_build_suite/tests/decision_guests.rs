//! Build each decision guest as its own locked package. This verifies the
//! canonical artifact, not release approval, activation or Tick execution.
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use wasm_build_suite::{BuildReceipt, DEFAULT_TARGET};
use wasmparser::{ExternalKind, Parser, Payload};

struct BuildDir(PathBuf);

impl Drop for BuildDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check_artifact(dir: &Path, id: &str) {
    let data = fs::read(dir.join(format!("{id}.wasm"))).unwrap();
    let receipt = fs::read(dir.join(format!("{id}.build-receipt.json"))).unwrap();
    let receipt: BuildReceipt = serde_json::from_slice(&receipt).unwrap();
    assert_eq!(receipt.module_id, id);
    assert_eq!(receipt.target, DEFAULT_TARGET);
    assert_eq!(receipt.wasm_size_bytes, data.len() as u64);
    assert_eq!(receipt.wasm_hash_sha256, hex::encode(Sha256::digest(&data)));

    let mut alloc = false;
    let mut call = false;
    let mut memory = false;
    for payload in Parser::new(0).parse_all(&data) {
        match payload.unwrap() {
            Payload::ImportSection(imports) => assert_eq!(imports.count(), 0, "{id}"),
            Payload::ExportSection(exports) => {
                for export in exports {
                    let export = export.unwrap();
                    match (export.kind, export.name) {
                        (ExternalKind::Func, "alloc") => alloc = true,
                        (ExternalKind::Func, "call") => call = true,
                        (ExternalKind::Memory, "memory") => memory = true,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    assert!(
        alloc && call && memory,
        "{id}: missing a decision ABI export"
    );
}

#[test]
fn locked_decision_guests_build_with_the_shared_template() {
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
    let tools = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = tools.join("../../crates/oasis7_builtin_wasm_modules");
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("oasis7-decisions-{}-{nonce}", std::process::id());
    let scratch = std::env::temp_dir().join(name);
    fs::create_dir(&scratch).unwrap();
    let scratch = BuildDir(scratch);
    // Isolate nested cargo from the parent workspace lock. Reuse the target
    // directory across guests so they compile the common SDK just once.
    let target = scratch.0.join("target");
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
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .unwrap();
        assert!(tests.success(), "{id}: guest tests failed");
        let build = Command::new(env!("CARGO_BIN_EXE_wasm_build_suite"))
            .args(["build", "--module-id", &id, "--manifest-path"])
            .arg(&manifest)
            .arg("--out-dir")
            .arg(&scratch.0)
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .unwrap();
        assert!(build.success(), "{id}: guest build failed");
        check_artifact(&scratch.0, &id);
    }
}
