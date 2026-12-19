fn main() {
    let _ = oasis7_wasm_build::DEFAULT_WASM_TARGET;
    #[cfg(unix)]
    if let Err(error) = oasis7_wasm_materializer::builtin_identity_sync::run_from_env() {
        eprintln!("error: {error}");
        eprintln!(
            "{}",
            oasis7_wasm_materializer::builtin_identity_sync::usage()
        );
        std::process::exit(2);
    }
    #[cfg(not(unix))]
    panic!("sync_builtin_wasm_identity is only supported on unix host targets");
}
