//! Authenticated World Service gateway entrypoint.
use oasis7_hosted_access::viewer_build::ViewerBuild;

mod application;
mod error;
mod world_service_bootstrap;

const VIEWER_BUILD: ViewerBuild =
    ViewerBuild::current(cfg!(any(test, feature = "test_tier_required")));

pub fn run(args: &[String]) {
    let mode = args.first().map(String::as_str);
    let command = match mode {
        Some("connect") => "oasis7_service_gateway connect",
        _ => {
            if VIEWER_BUILD.hosted_only() {
                eprintln!("ECS hosted Viewer cannot start a local world");
            }
            eprintln!("Usage: oasis7_service_gateway connect [options]");
            std::process::exit(64);
        }
    };
    application::run_cli(&args[1..], command);
}
