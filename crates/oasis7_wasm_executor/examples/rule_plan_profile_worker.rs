//! Single-use diagnostic entry point. Use the same limits, parser and VM
//! as the installed worker. Only benchmark examples opt into timing.
fn main() {
    #[cfg(all(feature = "wasmtime", target_os = "linux"))]
    oasis7_wasm_executor::worker_bench::configure_benchmark_thread();
    if oasis7_wasm_executor::bounded_worker::worker_main_v1().is_err() {
        std::process::exit(1);
    }
}
