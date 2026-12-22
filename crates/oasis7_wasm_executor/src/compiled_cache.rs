//! In-memory bounded LRU and fingerprinted on-disk precompiled WASM module cache.

use super::{CompileCachePathKind, WasmExecutor, WasmExecutorConfig, elapsed_ms};
use oasis7_wasm_abi::{
    BoundedLruCache, ModuleCallErrorCode, ModuleCallFailure, ModuleCallRequest, ModuleLimits,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

const COMPILED_CACHE_MAGIC: &[u8; 8] = b"O7CWASM1";
const COMPILED_CACHE_VERSION: u32 = 1;

pub(crate) struct CompileModuleOutcome {
    pub(crate) module: Arc<wasmtime::Module>,
    pub(crate) cache_path: CompileCachePathKind,
    pub(crate) compile_ms: u64,
    pub(crate) deserialize_ms: u64,
}

impl WasmExecutor {
    #[cfg(test)]
    pub(crate) fn compiled_cache_len(&self) -> usize {
        self.compiled_cache
            .lock()
            .expect("compiled cache poisoned")
            .len()
    }

    pub(crate) fn compile_module_cached_with_metrics(
        &self,
        wasm_hash: &str,
        wasm_bytes: &[u8],
    ) -> Result<CompileModuleOutcome, ModuleCallFailure> {
        let actual_hash = sha256_hex(wasm_bytes);
        if actual_hash != wasm_hash {
            return Err(self.failure(
                &ModuleCallRequest {
                    module_id: wasm_hash.to_string(),
                    wasm_hash: wasm_hash.to_string(),
                    trace_id: "compile".to_string(),
                    entrypoint: "call".to_string(),
                    input: Vec::new(),
                    limits: ModuleLimits::default(),
                    wasm_bytes: Arc::<[u8]>::from([]),
                },
                ModuleCallErrorCode::Trap,
                format!("wasm hash mismatch expected {wasm_hash} found {actual_hash}"),
            ));
        }
        let mut cache = self.compiled_cache.lock().expect("compiled cache poisoned");
        if let Some(module) = cache.get(wasm_hash) {
            return Ok(CompileModuleOutcome {
                module,
                cache_path: CompileCachePathKind::MemoryHit,
                compile_ms: 0,
                deserialize_ms: 0,
            });
        }
        drop(cache);

        let deserialize_started = Instant::now();
        if let Some(module) = self.load_compiled_module_from_disk(wasm_hash) {
            let mut cache = self.compiled_cache.lock().expect("compiled cache poisoned");
            cache.insert(wasm_hash.to_string(), module.clone());
            return Ok(CompileModuleOutcome {
                module,
                cache_path: CompileCachePathKind::DiskHit,
                compile_ms: 0,
                deserialize_ms: elapsed_ms(deserialize_started),
            });
        }

        let compile_started = Instant::now();
        let module = wasmtime::Module::new(&self.engine, wasm_bytes).map_err(|err| {
            self.failure(
                &ModuleCallRequest {
                    module_id: wasm_hash.to_string(),
                    wasm_hash: wasm_hash.to_string(),
                    trace_id: "compile".to_string(),
                    entrypoint: "call".to_string(),
                    input: Vec::new(),
                    limits: ModuleLimits::default(),
                    wasm_bytes: Arc::<[u8]>::from([]),
                },
                ModuleCallErrorCode::Trap,
                format!("compile failed: {err}"),
            )
        })?;
        #[cfg(target_os = "linux")]
        crate::worker_bench::interval(crate::worker_bench::COMPILE, compile_started);
        let module = Arc::new(module);
        self.store_compiled_module_to_disk(wasm_hash, module.as_ref());
        let mut cache = self.compiled_cache.lock().expect("compiled cache poisoned");
        cache.insert(wasm_hash.to_string(), module.clone());
        Ok(CompileModuleOutcome {
            module,
            cache_path: CompileCachePathKind::CompileMiss,
            compile_ms: elapsed_ms(compile_started),
            deserialize_ms: 0,
        })
    }

    fn load_compiled_module_from_disk(&self, wasm_hash: &str) -> Option<Arc<wasmtime::Module>> {
        let disk_cache = self.compiled_disk_cache.as_ref()?;
        let path = disk_cache.module_path(wasm_hash);
        if !path.exists() {
            return None;
        }
        let wrapped = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(_) => {
                let _ = fs::remove_file(&path);
                return None;
            }
        };
        let serialized = match unwrap_compiled_cache_artifact(&wrapped) {
            Some(bytes) => bytes,
            None => {
                let _ = fs::remove_file(&path);
                return None;
            }
        };
        if wasmtime::Engine::detect_precompiled(&serialized).is_none() {
            let _ = fs::remove_file(&path);
            return None;
        }
        match unsafe { wasmtime::Module::deserialize(&self.engine, &serialized) } {
            Ok(module) => Some(Arc::new(module)),
            Err(_) => {
                let _ = fs::remove_file(&path);
                None
            }
        }
    }

    fn store_compiled_module_to_disk(&self, wasm_hash: &str, module: &wasmtime::Module) {
        let Some(disk_cache) = self.compiled_disk_cache.as_ref() else {
            return;
        };
        let path = disk_cache.module_path(wasm_hash);
        let Some(parent) = path.parent() else {
            return;
        };
        if fs::create_dir_all(parent).is_err() {
            return;
        }
        let serialized = match module.serialize() {
            Ok(serialized) => serialized,
            Err(_) => return,
        };
        let wrapped = wrap_compiled_cache_artifact(&serialized);
        let temp_path = path.with_extension("tmp");
        if fs::write(&temp_path, wrapped).is_err() {
            let _ = fs::remove_file(&temp_path);
            return;
        }
        if fs::rename(&temp_path, &path).is_err() {
            let _ = fs::remove_file(&temp_path);
        }
    }

    #[cfg(test)]
    pub(crate) fn compiled_disk_cache_path_for_test(&self, wasm_hash: &str) -> Option<PathBuf> {
        self.compiled_disk_cache
            .as_ref()
            .map(|cache| cache.module_path(wasm_hash))
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub(crate) fn compiled_engine_fingerprint(
    engine: &wasmtime::Engine,
    config: &WasmExecutorConfig,
) -> String {
    let mut hasher = DefaultHasher::new();
    engine.precompile_compatibility_hash().hash(&mut hasher);
    let precompile_key = hasher.finish();
    format!(
        "wasmtime-cf-v3-key{:016x}-{}-{}-fuel{}-mem{}-out{}-call{}",
        precompile_key,
        std::env::consts::ARCH,
        std::env::consts::OS,
        config.max_fuel,
        config.max_mem_bytes,
        config.max_output_bytes,
        config.max_call_ms
    )
}

fn wrap_compiled_cache_artifact(serialized: &[u8]) -> Vec<u8> {
    let checksum = Sha256::digest(serialized);
    let mut wrapped =
        Vec::with_capacity(COMPILED_CACHE_MAGIC.len() + 4 + 8 + checksum.len() + serialized.len());
    wrapped.extend_from_slice(COMPILED_CACHE_MAGIC);
    wrapped.extend_from_slice(&COMPILED_CACHE_VERSION.to_le_bytes());
    wrapped.extend_from_slice(&(serialized.len() as u64).to_le_bytes());
    wrapped.extend_from_slice(checksum.as_slice());
    wrapped.extend_from_slice(serialized);
    wrapped
}

fn unwrap_compiled_cache_artifact(wrapped: &[u8]) -> Option<Vec<u8>> {
    let header_len = COMPILED_CACHE_MAGIC.len() + 4 + 8 + 32;
    if wrapped.len() < header_len {
        return None;
    }
    if &wrapped[..COMPILED_CACHE_MAGIC.len()] != COMPILED_CACHE_MAGIC {
        return None;
    }
    let version_offset = COMPILED_CACHE_MAGIC.len();
    let version = u32::from_le_bytes(
        wrapped[version_offset..version_offset + 4]
            .try_into()
            .ok()?,
    );
    if version != COMPILED_CACHE_VERSION {
        return None;
    }
    let len_offset = version_offset + 4;
    let payload_len = u64::from_le_bytes(wrapped[len_offset..len_offset + 8].try_into().ok()?);
    let checksum_offset = len_offset + 8;
    let payload_offset = checksum_offset + 32;
    let payload_len = usize::try_from(payload_len).ok()?;
    let payload_end = payload_offset.checked_add(payload_len)?;
    if payload_end != wrapped.len() {
        return None;
    }
    let payload = wrapped.get(payload_offset..payload_end)?;
    let expected_checksum = wrapped.get(checksum_offset..checksum_offset + 32)?;
    let actual_checksum = Sha256::digest(payload);
    if actual_checksum.as_slice() != expected_checksum {
        return None;
    }
    Some(payload.to_vec())
}

fn sanitize_cache_key(raw: &str) -> String {
    let mut key = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            key.push(ch);
        } else {
            key.push('_');
        }
    }
    if key.is_empty() {
        key.push_str("module");
    }
    key
}

#[derive(Debug, Clone)]
pub(crate) struct DiskCompiledModuleCache {
    root: PathBuf,
    engine_fingerprint: String,
}

impl DiskCompiledModuleCache {
    pub(crate) fn new(root: PathBuf, engine_fingerprint: String) -> std::io::Result<Self> {
        let cache = Self {
            root,
            engine_fingerprint,
        };
        fs::create_dir_all(cache.cache_dir())?;
        Ok(cache)
    }

    fn cache_dir(&self) -> PathBuf {
        self.root.join(&self.engine_fingerprint)
    }

    pub(crate) fn module_path(&self, wasm_hash: &str) -> PathBuf {
        let key = sanitize_cache_key(wasm_hash);
        self.cache_dir().join(format!("{key}.cwasm"))
    }
}

#[derive(Debug)]
pub(crate) struct CompiledModuleCache {
    modules: BoundedLruCache<Arc<wasmtime::Module>>,
}

impl CompiledModuleCache {
    pub(crate) fn new(max_entries: usize) -> Self {
        Self {
            modules: BoundedLruCache::new(max_entries),
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.modules.len()
    }

    pub(crate) fn get(&mut self, wasm_hash: &str) -> Option<Arc<wasmtime::Module>> {
        self.modules.get_cloned(wasm_hash)
    }

    pub(crate) fn insert(&mut self, wasm_hash: String, module: Arc<wasmtime::Module>) {
        self.modules.insert(wasm_hash, module);
    }
}

#[cfg(test)]
mod compiled_cache_bounds_tests {
    use super::{COMPILED_CACHE_MAGIC, COMPILED_CACHE_VERSION, unwrap_compiled_cache_artifact};

    #[test]
    fn unwrap_compiled_cache_artifact_rejects_usize_max_payload_len_without_overflow() {
        let mut header = Vec::with_capacity(52);
        header.extend_from_slice(COMPILED_CACHE_MAGIC);
        header.extend_from_slice(&COMPILED_CACHE_VERSION.to_le_bytes());
        header.extend_from_slice(&(usize::MAX as u64).to_le_bytes());
        header.extend_from_slice(&[0u8; 32]);
        assert!(unwrap_compiled_cache_artifact(&header).is_none());
    }
}
