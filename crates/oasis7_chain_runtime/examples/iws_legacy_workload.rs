//! Prepare fixed inputs and run the real legacy baseline in a separate process.
#[path = "iws_legacy_workload/observation.rs"]
mod observation;
#[path = "iws_legacy_workload/support.rs"]
mod support;
#[path = "iws_legacy_workload/workload.rs"]
mod workload;

fn main() -> support::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("prepare") if args.len() == 6 => {
            support::prepare(
                std::path::Path::new(&args[2]),
                std::path::Path::new(&args[3]),
                &args[4],
                args[5].parse()?,
            )?;
        }
        Some("validate") if args.len() == 3 => {
            let bundle = std::path::Path::new(&args[2]);
            let (input, _) = support::load(bundle)?;
            println!(
                "validated input bundle: source={} wasm={} horizon={}",
                input.source_sha, input.wasm_sha256, input.horizon
            );
        }
        Some("run") if args.len() == 4 => {
            let output = std::path::Path::new(&args[3]);
            std::fs::create_dir(output)?;
            let (input, wasm) = support::load(std::path::Path::new(&args[2]))?;
            std::fs::write(
                output.join("input.json"),
                serde_json::to_vec_pretty(&input)?,
            )?;
            let mut workload = workload::Workload::bootstrap(&input, wasm)?;
            workload
                .world
                .save_to_dir_with_modules(output.join("initial"))?;
            for _ in 0..input.horizon {
                workload.tick()?;
            }
            let report = workload.report()?;
            workload
                .world
                .save_to_dir_with_modules(output.join("final"))?;
            std::fs::write(
                output.join("report.json"),
                serde_json::to_vec_pretty(&report)?,
            )?;
            println!("{}", serde_json::to_string(&report)?);
        }
        Some("observe") if args.len() == 5 => {
            if !cfg!(target_os = "linux") {
                return Err("legacy process memory observation requires Linux /proc".into());
            }
            let timeout = std::time::Duration::from_secs(args[4].parse()?);
            let bundle = std::path::Path::new(&args[2]);
            let (input, _) = support::load(bundle)?;
            observation::observe_legacy(
                bundle,
                std::path::Path::new(&args[3]),
                timeout,
                &serde_json::to_value(input)?,
            )?;
        }
        _ => {
            return Err(
                "usage: iws_legacy_workload prepare REPO BUNDLE SOURCE_SHA H | validate BUNDLE | run BUNDLE OUTPUT | observe BUNDLE OUTPUT TIMEOUT_SECONDS"
                    .into(),
            );
        }
    }
    Ok(())
}
