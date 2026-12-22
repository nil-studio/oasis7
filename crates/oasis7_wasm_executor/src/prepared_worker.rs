//! Local compilation for a single-use bounded worker. No active caller (#10363).
//!
//! A prepared module is derived state. It cannot admit a request, select a
//! module, replace the original WASM or change the worker's OS limits.
//! Both preparation and loading belong inside a resource-limited process.
//! The owner supplies a trusted isolation domain, never a guest-provided key.
use super::{
    ModuleCallRequest, WasmExecutor, WasmExecutorConfig, compiled_engine_fingerprint, sha256_hex,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;

const KEY_BYTES: usize = 32;
const MAX_WASM_BYTES: usize = 4 << 20;
const MAX_IMAGE_BYTES: usize = 32 << 20;

#[cfg(target_os = "linux")]
#[path = "prepared_worker_bench.rs"]
pub mod benchmark;

/// An explicit miss or refusal. The caller chooses whether to prepare afresh;
/// none of these errors authorize a different module or unbounded execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreparationError {
    Cancelled,
    Request,
    Engine,
    Compilation,
    ImageLimit,
    Corrupt,
    Incompatible,
    Load,
}

/// Only this module constructs the image. The dedicated benchmark uses
/// an independent build pin over its own offline compiler output. Never
/// accept a native image from a request, disk cache or replay log.
pub struct PreparedWorkerModuleV1 {
    image: Box<[u8]>,
    digest: [u8; 32],
}

fn checkpoint(cancelled: &mut impl FnMut() -> bool) -> Result<(), PreparationError> {
    if cancelled() {
        return Err(PreparationError::Cancelled);
    }
    Ok(())
}

fn bounded_executor(
    request: &ModuleCallRequest,
    output_max: u64,
) -> Result<WasmExecutor, PreparationError> {
    let limits = &request.limits;
    if request.module_id.is_empty()
        || request.module_id.len() > 256
        || request.trace_id.len() > 256
        || request.entrypoint.len() > 256
        || request.wasm_bytes.is_empty()
        || request.wasm_bytes.len() > MAX_WASM_BYTES
        || limits.max_output_bytes > output_max
        || limits.max_gas == 0
        || limits.max_mem_bytes == 0
        || output_max == 0
        || request.wasm_hash.len() != 64
        || request.wasm_hash != sha256_hex(&request.wasm_bytes)
    {
        return Err(PreparationError::Request);
    }
    WasmExecutor::new_for_bounded_worker_v1(WasmExecutorConfig {
        max_fuel: limits.max_gas,
        max_mem_bytes: limits.max_mem_bytes,
        max_output_bytes: output_max,
        max_call_ms: 60_000,
        ..WasmExecutorConfig::default()
    })
    .map_err(|_| PreparationError::Engine)
}

// The executor fingerprint incorporates Wasmtime's precompile compatibility
// hash, target, OS and execution limits. Separate fixed-width fields from
// variable-length identifiers. Input, trace and Store state are never cached.
fn key(executor: &WasmExecutor, request: &ModuleCallRequest, domain: &[u8; 32]) -> [u8; KEY_BYTES] {
    let mut h = Sha256::new();
    h.update(b"oasis7.bounded-worker.usage-v1.aot.v1");
    h.update(domain);
    h.update(request.wasm_hash.as_bytes());
    h.update(request.limits.max_output_bytes.to_le_bytes());
    h.update((request.module_id.len() as u64).to_le_bytes());
    h.update(request.module_id.as_bytes());
    h.update(compiled_engine_fingerprint(&executor.engine, &executor.config).as_bytes());
    h.finalize().into()
}

impl PreparedWorkerModuleV1 {
    /// Compile verified original WASM without executing a guest or consulting
    /// a disk cache. Poll before and after blocking Wasmtime operations. A
    /// hard deadline still requires the parent to terminate the worker.
    pub fn prepare(
        request: &ModuleCallRequest,
        output_max: u64,
        domain: &[u8; 32],
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Self, PreparationError> {
        checkpoint(&mut cancelled)?;
        let executor = bounded_executor(request, output_max)?;
        checkpoint(&mut cancelled)?;
        let module = wasmtime::Module::new(&executor.engine, &request.wasm_bytes)
            .map_err(|_| PreparationError::Compilation)?;
        checkpoint(&mut cancelled)?;
        let code = module
            .serialize()
            .map_err(|_| PreparationError::Compilation)?;
        checkpoint(&mut cancelled)?;
        if code.is_empty() || code.len() > MAX_IMAGE_BYTES - KEY_BYTES {
            return Err(PreparationError::ImageLimit);
        }
        let mut image = Vec::new();
        image
            .try_reserve_exact(KEY_BYTES + code.len())
            .map_err(|_| PreparationError::ImageLimit)?;
        image.extend_from_slice(&key(&executor, request, domain));
        image.extend_from_slice(&code);
        let digest = Sha256::digest(&image).into();
        checkpoint(&mut cancelled)?;
        Ok(Self {
            image: image.into_boxed_slice(),
            digest,
        })
    }

    /// Includes the binding key. The caller accounts for retained bytes.
    pub fn image_bytes(&self) -> usize {
        self.image.len()
    }

    /// Warm only the new bounded executor. Its normal call path still checks
    /// the original bytes, limits and fuel, and creates a fresh Store/instance.
    pub fn fresh_executor(
        &self,
        request: &ModuleCallRequest,
        output_max: u64,
        domain: &[u8; 32],
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<WasmExecutor, PreparationError> {
        checkpoint(&mut cancelled)?;
        let executor = bounded_executor(request, output_max)?;
        checkpoint(&mut cancelled)?;
        if self.image.len() <= KEY_BYTES
            || self.image.len() > MAX_IMAGE_BYTES
            || <[u8; 32]>::from(Sha256::digest(&self.image)) != self.digest
        {
            return Err(PreparationError::Corrupt);
        }
        let (identity, code) = self.image.split_at(KEY_BYTES);
        if identity != key(&executor, request, domain) {
            return Err(PreparationError::Incompatible);
        }
        checkpoint(&mut cancelled)?;
        // SAFETY: the only producer is Module::serialize above, including
        // the benchmark build's pinned copy of that output. The owned
        // allocation is private, immutable and borrowed throughout this call.
        // The digest detects corruption; it does not confer provenance.
        // Wasmtime also performs its own engine compatibility check.
        let module = unsafe { wasmtime::Module::deserialize(&executor.engine, code) }
            .map_err(|_| PreparationError::Load)?;
        checkpoint(&mut cancelled)?;
        executor
            .compiled_cache
            .lock()
            .map_err(|_| PreparationError::Load)?
            .insert(request.wasm_hash.clone(), Arc::new(module));
        Ok(executor)
    }
}

#[cfg(test)]
#[path = "prepared_worker_tests.rs"]
mod tests;
