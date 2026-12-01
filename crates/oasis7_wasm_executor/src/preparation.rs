//! Explicit compilation preparation using the executor cache and hash checks.
use super::*;

impl WasmExecutor {
    /// Validate the original WASM hash and warm this executor's compiled cache.
    /// This does not execute guest code or authorize a world module. Calls retain
    /// their normal validation and limits, including cold compilation on a miss.
    #[cfg(feature = "wasmtime")]
    pub fn prepare_module(
        &self,
        wasm_hash: &str,
        wasm_bytes: &[u8],
    ) -> Result<(), ModuleCallFailure> {
        self.compile_module_cached_with_metrics(wasm_hash, wasm_bytes)
            .map(|_| ())
    }

    #[cfg(test)]
    #[cfg(feature = "wasmtime")]
    pub(crate) fn compile_module_cached(
        &self,
        wasm_hash: &str,
        wasm_bytes: &[u8],
    ) -> Result<Arc<wasmtime::Module>, ModuleCallFailure> {
        self.compile_module_cached_with_metrics(wasm_hash, wasm_bytes)
            .map(|outcome| outcome.module)
    }
}
