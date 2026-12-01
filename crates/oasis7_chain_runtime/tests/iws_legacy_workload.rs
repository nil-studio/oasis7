#![cfg(not(target_arch = "wasm32"))]
#[path = "../examples/iws_legacy_workload/support.rs"]
mod support;
#[path = "../examples/iws_legacy_workload/workload.rs"]
mod workload;

struct Scratch(std::path::PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn real_legacy_workload_1024_ticks() -> support::Result<()> {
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
    // Preparation and execution use this harness ELF. This is a correctness
    // smoke, not a measurement of the separate release example process.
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
    let mut workload = workload::Workload::bootstrap(&input, wasm)?;
    assert!(workload.report().is_err());
    for _ in 0..1024 {
        workload.tick()?;
    }
    let report = workload.report()?;
    assert_eq!(report.transfers, 1024);
    assert_eq!(report.journal_events_evicted, 0);
    assert_eq!(report.runtime_charges, 1024);
    assert!(report.compute_fees > 0 && report.electricity_fees > 0);
    assert!(report.module_input_bytes_sum > 0);
    assert!(report.events_per_tick_min > 0);
    assert!(report.events_per_tick_min <= report.events_per_tick_max);
    assert_eq!(
        report.events_per_tick_sum,
        u64::try_from(report.final_events - report.bootstrap_events)?
    );
    assert!(workload.tick().is_err());
    Ok(())
}

// Execute the shipped CLI, not this harness: observe must launch its own ELF.
#[cfg(target_os = "linux")]
#[test]
fn real_legacy_cli_observation() -> support::Result<()> {
    let cli = std::path::Path::new(env!("CARGO_BIN_EXE_iws_legacy_workload_cli"));
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("oasis7-cli-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&root)?;
    let scratch = Scratch(root);
    let bundle = scratch.0.join("bundle");
    let output = scratch.0.join("observation");
    let source =
        std::env::var("GITHUB_SHA").or_else(|_| std::env::var("OASIS7_LEGACY_SOURCE_SHA"))?;
    let prepared = std::process::Command::new(cli)
        .arg("prepare")
        .arg(&repo)
        .arg(&bundle)
        .arg(&source)
        .arg("1")
        .status()?;
    assert!(prepared.success());
    let observed = std::process::Command::new(cli)
        .arg("observe")
        .arg(&bundle)
        .arg(&output)
        .arg("120")
        .status()?;
    assert!(observed.success());
    let read = |path| -> support::Result<serde_json::Value> {
        Ok(serde_json::from_slice(&std::fs::read(path)?)?)
    };
    let input = read(bundle.join("input.json"))?;
    let report = read(output.join("run/report.json"))?;
    let observation = read(output.join("observation.json"))?;
    assert_eq!(
        observation["schema"],
        "oasis7.iws_legacy_process_observation.v1"
    );
    assert_eq!(observation["input"], input);
    assert_eq!(observation["workload_report"], report);
    assert_eq!(report["completed_ticks"], 1);
    assert_eq!(report["transfers"], 1);
    assert_eq!(report["runtime_charges"], 1);
    assert_eq!(report["journal_events_evicted"], 0);
    assert!(observation["process"]["samples"].as_u64().unwrap() > 0);
    assert!(observation["process"]["sampled_rss_kib"].as_u64().unwrap() > 0);
    assert!(observation["process"]["live_heap_bytes"].is_null());
    assert_eq!(
        observation["elf_sha256"],
        support::file_digest(cli)?
    );
    for (key, path) in [
        ("input_json_sha256", bundle.join("input.json")),
        ("report_json_sha256", output.join("run/report.json")),
    ] {
        assert_eq!(observation[key], support::digest(&std::fs::read(path)?));
    }
    assert!(output.join("run/initial").is_dir());
    assert!(output.join("run/final").is_dir());
    Ok(())
