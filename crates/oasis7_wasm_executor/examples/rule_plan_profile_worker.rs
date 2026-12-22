//! Single-use diagnostic entry point. Use the same limits, parser and VM
//! as the installed worker. Only benchmark examples opt into timing.
fn main() {
    #[cfg(all(feature = "wasmtime", target_os = "linux"))]
    {
        use oasis7_wasm_executor::prepared_worker::benchmark;
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        match args.as_slice() {
            [flag] if flag == "--verify-catalog" => {
                benchmark::catalog::verify().expect("verify catalog");
                return;
            }
            [flag, source, dest] if flag == "--prepare-wear" => {
                benchmark::prepare_fixture(source.as_ref(), dest.as_ref()).expect("prepare");
                return;
            }
            [flag, source] if flag == "--verify-wear" => {
                benchmark::verify_fixture(source.as_ref()).expect("verify");
                return;
            }
            _ => oasis7_wasm_executor::worker_bench::configure_benchmark_thread(),
        }
    }
    if oasis7_wasm_executor::bounded_worker::worker_main_v1().is_err() {
        std::process::exit(1);
    }
}
