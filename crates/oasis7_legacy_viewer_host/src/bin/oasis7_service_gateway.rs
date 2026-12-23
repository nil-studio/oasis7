#[cfg(not(target_arch = "wasm32"))]
fn main() {
    oasis7_legacy_viewer_host::service_gateway::run(&std::env::args().skip(1).collect::<Vec<_>>());
}

#[cfg(target_arch = "wasm32")]
fn main() {
    std::process::exit(64);
}
