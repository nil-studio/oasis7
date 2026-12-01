//! Prepare and validate fixed inputs for a subsequent legacy baseline runner.
#[path = "iws_legacy_workload/support.rs"]
mod support;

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
        _ => {
            return Err(
                "usage: iws_legacy_workload prepare REPO BUNDLE SOURCE_SHA H | validate BUNDLE"
                    .into(),
            );
        }
    }
    Ok(())
}
