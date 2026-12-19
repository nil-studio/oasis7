#[cfg(unix)]
fn main() {
    if let Err(error) = oasis7_wasm_materializer::builtin_identity_sync::run_from_env() {
        eprintln!("error: {error}");
        eprintln!(
            "{}",
            oasis7_wasm_materializer::builtin_identity_sync::usage()
        );
        std::process::exit(2);
    }
}

#[cfg(not(unix))]
fn main() {
    panic!("oasis7_wasm_identity_sync is only supported on unix host targets");
}
