#[allow(unused_imports)]
pub(crate) use oasis7_chain_live_services::native_environment_capture::*;

#[cfg(all(test, target_os = "linux", feature = "wasmtime"))]
mod wasmtime_capture_tests {
    use super::*;

    #[test]
    fn native_environment_accepts_actual_deterministic_wasm_instantiation() {
        use oasis7_wasm_abi::{ModuleCallRequest, ModuleLimits, ModuleSandbox};
        use sha2::{Digest, Sha256};
        // (module (memory (export "memory") 2) (data (i32.const 0) "x"))
        // A data segment exercises Wasmtime's heap-image construction. Missing
        // alloc is detected AFTER actual instantiation, not during compilation.
        let wasm =
            b"\0asm\x01\0\0\0\x05\x03\x01\0\x02\x07\x0a\x01\x06memory\x02\0\x0b\x07\x01\0\x41\0\x0b\x01x";
        let mut executor = crate::controlled_execution_policy::GuardedExecutionPolicy::current()
            .executor()
            .unwrap();
        let failure = executor
            .call(&ModuleCallRequest {
                module_id: "original-environment-proof".into(),
                wasm_hash: hex::encode(Sha256::digest(wasm)),
                trace_id: "original-environment-proof".into(),
                entrypoint: "call".into(),
                input: vec![],
                limits: ModuleLimits {
                    max_mem_bytes: 2 * 64 * 1024,
                    ..Default::default()
                },
                wasm_bytes: std::sync::Arc::from(wasm.as_slice()),
            })
            .unwrap_err();
        assert!(
            failure.detail.contains("missing alloc export"),
            "{failure:?}"
        );
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).unwrap();
        let root =
            std::env::temp_dir().join(format!("oasis-native-capture-{}", hex::encode(random)));
        std::fs::create_dir(&root).unwrap();
        let result = (|| {
            let descriptor = capture(|digest, bytes| {
                std::fs::write(root.join(digest), bytes).map_err(|error| error.to_string())
            })?;
            descriptor.verify(|digest| {
                std::fs::read(root.join(digest)).map_err(|error| error.to_string())
            })?;
            Ok::<_, String>(descriptor)
        })();
        std::fs::remove_dir_all(root).unwrap();
        result.unwrap();
        drop(executor);
    }
}
