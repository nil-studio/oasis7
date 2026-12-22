//! The default local service owns one Stage S1 writer and HTTPS origin.
#[cfg(target_os = "linux")]
#[path = "oasis7_local_server/gateway.rs"]
mod gateway;
#[cfg(all(not(target_arch = "wasm32"), feature = "legacy-viewer-host"))]
#[path = "oasis7_local_server/world_service_bootstrap.rs"]
mod world_service_bootstrap;

#[cfg(not(target_arch = "wasm32"))]
use oasis7_hosted_access::viewer_build::ViewerBuild;
#[cfg(all(not(target_arch = "wasm32"), feature = "legacy-viewer-host"))]
use oasis7_observability::resolve_trace_session_id;
#[cfg(all(not(target_arch = "wasm32"), feature = "legacy-viewer-host"))]
use oasis7_runtime::MajorWorldEventVisibilityPermission;

#[cfg(all(not(target_arch = "wasm32"), feature = "legacy-viewer-host"))]
#[path = "oasis7_local_server/application.rs"]
mod viewer;

#[cfg(not(target_arch = "wasm32"))]
const VIEWER_BUILD: ViewerBuild =
    ViewerBuild::current(cfg!(any(test, feature = "test_tier_required")));

fn main() {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    let node = args.first().is_some_and(|arg| arg == "--profile=node");
    match args.first().map(String::as_str) {
        Some("--profile=viewer") => {
            return run_viewer(&args[1..], "oasis7_local_server --profile=viewer");
        }
        Some("--profile=local") => {
            args.remove(0);
        }
        _ => {}
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Err(error) = VIEWER_BUILD.validate_local_start() {
        eprintln!("{error}");
        std::process::exit(64);
    }
    if node {
        args.remove(0);
        return run_local_world(args);
    }
    #[cfg(target_os = "linux")]
    if let Err(error) = gateway::run(&args) {
        eprintln!("local gateway failed: {error}");
        std::process::exit(error.exit_code());
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("the managed Stage S1 gateway requires Linux");
        std::process::exit(64);
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "legacy-viewer-host"))]
fn run_viewer(args: &[String], command: &str) {
    viewer::run_cli(args, command);
}

#[cfg(not(all(not(target_arch = "wasm32"), feature = "legacy-viewer-host")))]
fn run_viewer(_args: &[String], _command: &str) {
    eprintln!("viewer requires native legacy-viewer-host build support");
    std::process::exit(64);
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
fn run_local_world(args: Vec<String>) {
    if !matches!(args.len(), 8 | 14)
        || args[0] != "--world-dir"
        || args[2] != "--world-id"
        || args[4] != "--node-id"
        || args[6] != "--node-config"
        || (args.len() == 14
            && (args[8] != "--operator-public-key"
                || args[10] != "--origin-root"
                || args[12] != "--policy-file"))
    {
        eprintln!(
            "usage: oasis7_local_server --profile=node --world-dir <directory> --world-id <id> --node-id <id> --node-config <private-config> [--operator-public-key <key> --origin-root <directory> --policy-file <signed-policy>]\n       oasis7_local_server --profile=viewer [viewer options]"
        );
        std::process::exit(64);
    }
    if let Err(error) = oasis7_chain_runtime::run_local_server(
        std::path::Path::new(&args[1]),
        &args[3],
        &args[5],
        std::path::Path::new(&args[7]),
        args.get(9).cloned(),
        args.get(11).map(std::path::PathBuf::from),
        args.get(13).map(std::path::PathBuf::from),
    ) {
        eprintln!("local world service failed: {error}");
        std::process::exit(error.exit_code());
    }
}
#[cfg(not(all(not(target_arch = "wasm32"), feature = "node-libp2p")))]
fn run_local_world(_args: Vec<String>) {
    eprintln!("local server requires native node-libp2p build support");
    std::process::exit(64);
}
