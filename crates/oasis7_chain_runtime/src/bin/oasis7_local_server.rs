//! Launcher-owned local world service; stdin EOF requests an orderly shutdown.
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
fn main() {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "--profile=local") {
        args.remove(0);
    }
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
            "usage: oasis7_local_server --world-dir <directory> --world-id <id> --node-id <id> --node-config <private-config> [--operator-public-key <key> --origin-root <directory> --policy-file <signed-policy>]"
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
        std::process::exit(
            if error.starts_with("local world writer lock unavailable: ") {
                75
            } else {
                1
            },
        );
    }
}
#[cfg(not(all(not(target_arch = "wasm32"), feature = "node-libp2p")))]
fn main() {
    eprintln!("local server requires native node-libp2p build support");
    std::process::exit(64);
}
