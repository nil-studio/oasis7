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
fn real_legacy_workload_64_ticks() -> support::Result<()> {
    const SMOKE_TICKS: u64 = 64;
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::var_os("RUNNER_TEMP")
        .map(std::path::PathBuf::from)
        .and_then(|p| p.canonicalize().ok())
        .filter(|p| p.is_absolute() && p.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    let root = base.join(format!("oasis7-legacy-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&root)?;
    let scratch = Scratch(root);
    let bundle = scratch.0.join("bundle");
    let source =
        std::env::var("GITHUB_SHA").or_else(|_| std::env::var("OASIS7_LEGACY_SOURCE_SHA"))?;
    // Preparation and execution use this harness ELF. This is a 64-tick debug
    // correctness smoke; the 1,024-tick benchmark remains in
    // `--release --example iws_legacy_workload`.
    support::prepare(&repo, &bundle, &source, SMOKE_TICKS)?;
    assert_iws_legacy_workload_err(
        &support::prepare(&repo, &bundle, &source, SMOKE_TICKS),
        "support::prepare(&repo, &bundle, &source, SMOKE_TICKS)",
    );
    let (input, wasm) = support::load(&bundle)?;
    let identity = std::fs::read(bundle.join("published.identity.json"))?;
    std::fs::write(
        bundle.join("published.identity.json"),
        b"invalid provenance",
    )?;
    assert_iws_legacy_workload_err(&support::load(&bundle), "support::load(&bundle)");
    std::fs::write(bundle.join("published.identity.json"), identity)?;
    let mut bad = input.clone();
    bad.max_journal_events = 1;
    assert_iws_legacy_workload_err(
        &support::validate(&bad, &wasm),
        "support::validate(&bad, &wasm)",
    );
    assert_iws_legacy_workload_err(
        &support::validate(&input, b"invalid wasm"),
        "support::validate(&input, b\"invalid wasm\")",
    );
    bad = input.clone();
    bad.amount = 0;
    assert_iws_legacy_workload_err(
        &support::validate(&bad, &wasm),
        "support::validate(&bad, &wasm)",
    );
    assert_eq!(input.horizon, SMOKE_TICKS);
    assert_eq!(support::digest(&wasm), input.wasm_sha256);
    let mut workload = workload::Workload::bootstrap(&input, wasm)?;
    assert_iws_legacy_workload_err(&workload.report(), "workload.report()");
    for _ in 0..SMOKE_TICKS {
        workload.tick()?;
    }
    let report = workload.report()?;
    assert_eq!(report.transfers, SMOKE_TICKS);
    assert_eq!(report.journal_events_evicted, 0);
    assert_eq!(report.runtime_charges, SMOKE_TICKS);
    assert!(report.compute_fees > 0 && report.electricity_fees > 0);
    assert!(report.module_input_bytes_sum > 0);
    assert!(report.events_per_tick_min > 0);
    assert!(report.events_per_tick_min <= report.events_per_tick_max);
    assert_eq!(
        report.events_per_tick_sum,
        u64::try_from(report.final_events - report.bootstrap_events)?
    );
    assert_iws_legacy_workload_err(&workload.tick(), "workload.tick()");
    Ok(())
}

fn assert_iws_legacy_workload_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
