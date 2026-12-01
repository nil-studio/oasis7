#![cfg(not(target_arch = "wasm32"))]
#[path = "../examples/iws_legacy_workload/support.rs"]
mod support;

struct Scratch(std::path::PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn real_legacy_input_bundle_roundtrip() -> support::Result<()> {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("oasis7-legacy-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&root)?;
    let scratch = Scratch(root);
    let bundle = scratch.0.join("bundle");
    let source =
        std::env::var("GITHUB_SHA").or_else(|_| std::env::var("OASIS7_LEGACY_SOURCE_SHA"))?;
    // Both preparation and validation use this harness ELF. The horizon is input
    // metadata; this test does not execute ticks or measure the release runner.
    support::prepare(&repo, &bundle, &source, 1024)?;
    assert!(support::prepare(&repo, &bundle, &source, 1024).is_err());
    let (input, wasm) = support::load(&bundle)?;
    let identity = std::fs::read(bundle.join("published.identity.json"))?;
    std::fs::write(
        bundle.join("published.identity.json"),
        b"invalid provenance",
    )?;
    assert!(support::load(&bundle).is_err());
    std::fs::write(bundle.join("published.identity.json"), identity)?;
    let mut bad = input.clone();
    bad.max_journal_events = 1;
    assert!(support::validate(&bad, &wasm).is_err());
    assert!(support::validate(&input, b"invalid wasm").is_err());
    bad = input.clone();
    bad.amount = 0;
    assert!(support::validate(&bad, &wasm).is_err());
    assert_eq!(input.horizon, 1024);
    assert_eq!(support::digest(&wasm), input.wasm_sha256);
    Ok(())
}
