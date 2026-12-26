#[cfg(not(target_arch = "wasm32"))]
fn main() {
    oasis7_runtime_host::session_worker::run(&std::env::args().skip(1).collect::<Vec<_>>());
}

#[cfg(target_arch = "wasm32")]
fn main() {
    std::process::exit(64);
}
