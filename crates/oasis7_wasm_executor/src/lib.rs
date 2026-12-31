//! Sandbox execution scaffolding for WASM modules.

pub mod bounded_worker;
mod incremental_output;
#[cfg(all(feature = "wasmtime", target_os = "linux"))]
pub mod worker_bench;
#[cfg(feature = "wasmtime")]
mod worker_execution_context;
mod worker_execution_entry;
#[cfg(feature = "wasmtime")]
use worker_execution_context::WorkerExecutionContextV1;
#[cfg(feature = "wasmtime")]
pub use worker_execution_entry::{WasmExecutionUsageV1, worker_usage_frame};
#[cfg(feature = "wasmtime")]
mod compiled_cache;
mod metrics;
#[cfg(feature = "wasmtime")]
mod preparation;
#[cfg(feature = "wasmtime")]
pub mod prepared_worker;
#[cfg(feature = "wasmtime")]
mod watchdog;

#[cfg(feature = "wasmtime")]
pub(crate) use compiled_cache::{
    CompiledModuleCache, DiskCompiledModuleCache, compiled_engine_fingerprint, sha256_hex,
};
#[cfg(feature = "wasmtime")]
pub(crate) use metrics::CompileCachePathKind;

pub use metrics::{
    SharedWasmExecutorMetrics, WasmExecutorMetricsSnapshot, WasmExecutorModuleHotspot,
    init_shared_wasm_executor_metrics, snapshot_global_wasm_executor_metrics,
    snapshot_wasm_executor_metrics,
};

use metrics::global_wasm_executor_metrics;
#[cfg(feature = "wasmtime")]
use watchdog::EpochWatchdogController;

#[cfg(feature = "wasmtime")]
pub(crate) use oasis7_wasm_abi::ModuleLimits;
use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleCallFailure, ModuleCallRequest, ModuleOutput, ModuleSandbox,
};
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(feature = "wasmtime")]
use std::sync::Mutex;
use std::time::Instant;

/// A sandbox stub that always returns a fixed result.
#[derive(Debug, Clone)]
pub struct FixedSandbox {
    result: Result<ModuleOutput, ModuleCallFailure>,
}

impl FixedSandbox {
    pub fn succeed(output: ModuleOutput) -> Self {
        Self { result: Ok(output) }
    }

    pub fn fail(failure: ModuleCallFailure) -> Self {
        Self {
            result: Err(failure),
        }
    }
}

impl ModuleSandbox for FixedSandbox {
    fn call(&mut self, _request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        self.result.clone()
    }
}

/// Configuration for a real WASM executor backend.
#[derive(Debug, Clone, PartialEq)]
pub struct WasmExecutorConfig {
    pub engine: WasmEngineKind,
    pub max_fuel: u64,
    pub max_mem_bytes: u64,
    pub max_output_bytes: u64,
    pub max_call_ms: u64,
    pub max_cache_entries: usize,
    pub compiled_cache_dir: Option<PathBuf>,
}

/// Selected WASM engine backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WasmEngineKind {
    Wasmtime,
}

impl Default for WasmExecutorConfig {
    fn default() -> Self {
        Self {
            engine: WasmEngineKind::Wasmtime,
            max_fuel: 10_000_000,
            max_mem_bytes: 64 * 1024 * 1024,
            max_output_bytes: 4 * 1024 * 1024,
            max_call_ms: 2_000,
            max_cache_entries: 32,
            compiled_cache_dir: None,
        }
    }
}

/// Placeholder WASM executor implementation.
pub struct WasmExecutor {
    config: WasmExecutorConfig,
    wall_clock_timeout_enabled: bool,
    metrics: SharedWasmExecutorMetrics,
    #[cfg(feature = "wasmtime")]
    engine: wasmtime::Engine,
    #[cfg(feature = "wasmtime")]
    compiled_cache: Arc<Mutex<CompiledModuleCache>>,
    #[cfg(feature = "wasmtime")]
    compiled_disk_cache: Option<Arc<DiskCompiledModuleCache>>,
    #[cfg(feature = "wasmtime")]
    watchdog: Arc<EpochWatchdogController>,
}

#[cfg(feature = "wasmtime")]
struct WasmStoreState {
    limits: wasmtime::StoreLimits,
    worker: Option<Arc<WorkerExecutionContextV1>>,
}

#[cfg(feature = "wasmtime")]
impl Clone for WasmExecutor {
    fn clone(&self) -> Self {
        let engine = self.engine.clone();
        Self {
            config: self.config.clone(),
            wall_clock_timeout_enabled: self.wall_clock_timeout_enabled,
            metrics: Arc::clone(&self.metrics),
            compiled_cache: Arc::clone(&self.compiled_cache),
            compiled_disk_cache: self.compiled_disk_cache.clone(),
            watchdog: Arc::clone(&self.watchdog),
            engine,
        }
    }
}

#[cfg(not(feature = "wasmtime"))]
impl Clone for WasmExecutor {
    fn clone(&self) -> Self {
        Self {
            config: self.config.clone(),
            wall_clock_timeout_enabled: self.wall_clock_timeout_enabled,
            metrics: Arc::clone(&self.metrics),
        }
    }
}

impl fmt::Debug for WasmExecutor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WasmExecutor")
            .field("config", &self.config)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WasmExecutorInitError {
    EngineInit(String),
    DiskCacheInit(String),
}

impl fmt::Display for WasmExecutorInitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EngineInit(detail) => write!(f, "failed to initialize wasmtime engine: {detail}"),
            Self::DiskCacheInit(detail) => {
                write!(
                    f,
                    "failed to initialize wasmtime compiled disk cache: {detail}"
                )
            }
        }
    }
}

impl std::error::Error for WasmExecutorInitError {}

impl WasmExecutor {
    pub fn new(config: WasmExecutorConfig) -> Result<Self, WasmExecutorInitError> {
        Self::new_with_metrics(config, global_wasm_executor_metrics())
    }

    pub fn new_with_metrics(
        config: WasmExecutorConfig,
        metrics: SharedWasmExecutorMetrics,
    ) -> Result<Self, WasmExecutorInitError> {
        Self::new_with_execution_mode(config, metrics, true)
    }

    fn new_with_execution_mode(
        config: WasmExecutorConfig,
        metrics: SharedWasmExecutorMetrics,
        wall_clock_timeout_enabled: bool,
    ) -> Result<Self, WasmExecutorInitError> {
        Self::new_with_worker_mode(config, metrics, wall_clock_timeout_enabled, false)
    }

    /// Configure the engine used inside the OS-limited worker. This constructor
    /// alone does not install a process limit; the worker launcher owns that
    /// boundary before exec. Existing in-process constructors retain their
    /// original virtual-memory configuration.
    pub fn new_for_bounded_worker_v1(
        mut config: WasmExecutorConfig,
    ) -> Result<Self, WasmExecutorInitError> {
        if config.max_fuel == 0 || config.max_mem_bytes == 0 || config.max_output_bytes == 0 {
            return Err(WasmExecutorInitError::EngineInit(
                "bounded worker requires finite positive budgets".into(),
            ));
        }
        config.max_cache_entries = 1;
        config.compiled_cache_dir = None;
        Self::new_with_worker_mode(config, global_wasm_executor_metrics(), false, true)
    }

    fn new_with_worker_mode(
        config: WasmExecutorConfig,
        metrics: SharedWasmExecutorMetrics,
        wall_clock_timeout_enabled: bool,
        _bounded_worker: bool,
    ) -> Result<Self, WasmExecutorInitError> {
        #[cfg(feature = "wasmtime")]
        {
            let mut engine_config = wasmtime::Config::new();
            engine_config.consume_fuel(true);
            engine_config.epoch_interruption(true);
            engine_config.wasm_gc(false);
            engine_config.wasm_exceptions(false);
            engine_config.wasm_multi_value(true);
            engine_config.wasm_reference_types(true);
            engine_config.wasm_threads(false);
            engine_config.wasm_wide_arithmetic(false);
            engine_config.cranelift_nan_canonicalization(true);
            if _bounded_worker {
                engine_config.memory_reservation(config.max_mem_bytes);
                engine_config.memory_guard_size(0);
                engine_config.memory_reservation_for_growth(0);
            }
            if !wall_clock_timeout_enabled {
                // Relaxed SIMD otherwise permits architecture-dependent results.
                engine_config.relaxed_simd_deterministic(true);
                // The original WASM and engine are retained for formal replay.
                // Avoid anonymous file-backed CoW heap images: they are derived
                // state, not portable native loader dependencies to archive.
                engine_config.memory_init_cow(false);
            }
            engine_config.debug_info(false);
            let engine = wasmtime::Engine::new(&engine_config)
                .map_err(|err| WasmExecutorInitError::EngineInit(err.to_string()))?;
            let compiled_cache = Arc::new(Mutex::new(CompiledModuleCache::new(
                config.max_cache_entries,
            )));
            let compiled_disk_cache = config
                .compiled_cache_dir
                .clone()
                .map(|root| {
                    let fingerprint = compiled_engine_fingerprint(&engine, &config);
                    DiskCompiledModuleCache::new(root, fingerprint)
                })
                .transpose()
                .map_err(|err| WasmExecutorInitError::DiskCacheInit(err.to_string()))?;
            Ok(Self {
                config,
                wall_clock_timeout_enabled,
                metrics,
                watchdog: Arc::new(EpochWatchdogController::new(engine.clone())),
                engine,
                compiled_cache,
                compiled_disk_cache: compiled_disk_cache.map(Arc::new),
            })
        }

        #[cfg(not(feature = "wasmtime"))]
        {
            Ok(Self {
                config,
                wall_clock_timeout_enabled,
                metrics,
            })
        }
    }

    /// Frozen execution uses deterministic fuel/memory/output budgets. A wall
    /// clock interruption cannot be committed as a different replay outcome.
    pub fn new_for_deterministic_replay(
        config: WasmExecutorConfig,
    ) -> Result<Self, WasmExecutorInitError> {
        if config.max_fuel == 0 || config.max_mem_bytes == 0 || config.max_output_bytes == 0 {
            return Err(WasmExecutorInitError::EngineInit(
                "deterministic replay requires finite positive budgets".into(),
            ));
        }
        Self::new_with_execution_mode(config, global_wasm_executor_metrics(), false)
    }
    pub fn config(&self) -> &WasmExecutorConfig {
        &self.config
    }

    pub fn metrics_snapshot(&self) -> WasmExecutorMetricsSnapshot {
        snapshot_wasm_executor_metrics(&self.metrics)
    }

    #[cfg(feature = "wasmtime")]
    pub fn engine(&self) -> &wasmtime::Engine {
        &self.engine
    }

    fn failure(
        &self,
        request: &ModuleCallRequest,
        code: ModuleCallErrorCode,
        detail: impl Into<String>,
    ) -> ModuleCallFailure {
        ModuleCallFailure {
            module_id: request.module_id.clone(),
            trace_id: request.trace_id.clone(),
            code,
            detail: detail.into(),
        }
    }

    #[cfg(any(test, feature = "wasmtime"))]
    fn validate_request_limits(
        &self,
        request: &ModuleCallRequest,
    ) -> Result<(), ModuleCallFailure> {
        let limits = &request.limits;
        if limits.max_output_bytes > self.config.max_output_bytes {
            return Err(self.failure(
                request,
                ModuleCallErrorCode::OutputTooLarge,
                "requested output limit exceeds executor max",
            ));
        }
        if limits.max_gas > self.config.max_fuel {
            return Err(self.failure(
                request,
                ModuleCallErrorCode::Timeout,
                "requested fuel limit exceeds executor max",
            ));
        }
        if limits.max_mem_bytes > self.config.max_mem_bytes {
            return Err(self.failure(
                request,
                ModuleCallErrorCode::Trap,
                "requested memory limit exceeds executor max",
            ));
        }
        Ok(())
    }

    fn validate_output_limits(
        &self,
        request: &ModuleCallRequest,
        output: &ModuleOutput,
    ) -> Result<(), ModuleCallFailure> {
        oasis7_wasm_abi::module_raw_output::validate_module_output_limits_v1(request, output)
            .map_err(|(code, reason)| self.failure(request, code, reason))
    }

    #[cfg(feature = "wasmtime")]
    fn map_wasmtime_error(
        &self,
        request: &ModuleCallRequest,
        err: wasmtime::Error,
    ) -> ModuleCallFailure {
        if let Some(trap) = err.downcast_ref::<wasmtime::Trap>() {
            let code = match trap {
                wasmtime::Trap::OutOfFuel => ModuleCallErrorCode::OutOfFuel,
                wasmtime::Trap::Interrupt => ModuleCallErrorCode::Interrupted,
                _ => ModuleCallErrorCode::Trap,
            };
            return self.failure(request, code, trap.to_string());
        }
        self.failure(request, ModuleCallErrorCode::Trap, err.to_string())
    }
}

impl ModuleSandbox for WasmExecutor {
    fn call(&mut self, request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        self.call_with_raw_output(request, |output_buf| {
            #[cfg(feature = "wasmtime")]
            let decode_started = Instant::now();
            let mut output: ModuleOutput = serde_cbor::from_slice(output_buf).map_err(|err| {
                #[cfg(feature = "wasmtime")]
                metrics::observe_wasm_executor_decode(&self.metrics, elapsed_ms(decode_started));
                self.failure(
                    request,
                    ModuleCallErrorCode::InvalidOutput,
                    format!("output CBOR decode failed: {err}"),
                )
            })?;
            #[cfg(feature = "wasmtime")]
            metrics::observe_wasm_executor_decode(&self.metrics, elapsed_ms(decode_started));
            output.output_bytes = output_buf.len() as u64;
            self.validate_output_limits(request, &output)?;
            Ok(output)
        })
    }
}

impl WasmExecutor {
    fn call_with_raw_output_context<T>(
        &self,
        request: &ModuleCallRequest,
        consume: impl FnOnce(&[u8]) -> Result<T, ModuleCallFailure>,
        #[cfg(feature = "wasmtime")] context: Option<&Arc<WorkerExecutionContextV1>>,
        #[cfg(feature = "wasmtime")] usage: Option<&mut Option<WasmExecutionUsageV1>>,
        #[cfg(feature = "wasmtime")] mut trap_fuel: Option<&mut Option<u64>>,
    ) -> Result<T, ModuleCallFailure> {
        #[cfg(not(feature = "wasmtime"))]
        let _ = &consume;
        let total_started = Instant::now();
        #[cfg(feature = "wasmtime")]
        {
            let result = (|| {
                self.validate_request_limits(request)?;

                if request.wasm_bytes.is_empty() {
                    return Err(self.failure(
                        request,
                        ModuleCallErrorCode::Trap,
                        "missing wasm bytes",
                    ));
                }

                let compile_outcome = self.compile_module_cached_with_metrics(
                    &request.wasm_hash,
                    request.wasm_bytes.as_ref(),
                )?;
                metrics::observe_wasm_executor_compile(
                    &self.metrics,
                    compile_outcome.cache_path,
                    compile_outcome.compile_ms,
                    compile_outcome.deserialize_ms,
                );
                let mut store = wasmtime::Store::new(
                    &self.engine,
                    WasmStoreState {
                        limits: self.build_store_limits(request),
                        worker: context.cloned(),
                    },
                );
                if context.is_some() {
                    store.limiter(|state| state);
                } else {
                    store.limiter(|state| &mut state.limits);
                }
                store.epoch_deadline_trap();
                store.set_epoch_deadline(1);
                let _watchdog = self
                    .wall_clock_timeout_enabled
                    .then(|| self.watchdog.arm(self.config.max_call_ms));
                store
                    .set_fuel(self.requested_fuel(request))
                    .map_err(|err| {
                        self.failure(request, ModuleCallErrorCode::Trap, err.to_string())
                    })?;
                let mut record_failure =
                    |err: wasmtime::Error, store: &wasmtime::Store<WasmStoreState>| {
                        let trap =
                            trap_fuel.is_some() && err.downcast_ref::<wasmtime::Trap>().is_some();
                        let failure = self.map_worker_execution_error(request, err, context);
                        if let Some(slot) = trap_fuel.as_deref_mut()
                            && trap
                            && failure.code == ModuleCallErrorCode::Trap
                            && let Ok(remaining) = store.get_fuel()
                            && remaining > 0
                        {
                            *slot = self.requested_fuel(request).checked_sub(remaining);
                        }
                        failure
                    };
                let linker = wasmtime::Linker::new(&self.engine);
                let instantiate_started = Instant::now();
                let instance = linker.instantiate(&mut store, &compile_outcome.module);
                #[cfg(target_os = "linux")]
                worker_bench::interval(worker_bench::INSTANTIATE, instantiate_started);
                metrics::observe_wasm_executor_instantiate(
                    &self.metrics,
                    elapsed_ms(instantiate_started),
                );
                let instance = instance.map_err(|err| record_failure(err, &store))?;
                let memory = instance.get_memory(&mut store, "memory").ok_or_else(|| {
                    self.failure(
                        request,
                        ModuleCallErrorCode::InvalidOutput,
                        "missing memory export",
                    )
                })?;
                let alloc = instance
                    .get_typed_func::<i32, i32>(&mut store, "alloc")
                    .map_err(|err| {
                        self.failure(
                            request,
                            ModuleCallErrorCode::InvalidOutput,
                            format!("missing alloc export: {err}"),
                        )
                    })?;
                enum EntrypointAbi {
                    Multi(wasmtime::TypedFunc<(i32, i32), (i32, i32)>),
                    PackedI64(wasmtime::TypedFunc<(i32, i32), i64>),
                    SRet(wasmtime::TypedFunc<(i32, i32, i32), ()>),
                }
                let multi = instance.get_typed_func::<(i32, i32), (i32, i32)>(
                    &mut store,
                    request.entrypoint.as_str(),
                );
                let packed = if multi.is_err() {
                    instance
                        .get_typed_func::<(i32, i32), i64>(&mut store, request.entrypoint.as_str())
                        .ok()
                } else {
                    None
                };
                let sret = if multi.is_err() && packed.is_none() {
                    instance
                        .get_typed_func::<(i32, i32, i32), ()>(
                            &mut store,
                            request.entrypoint.as_str(),
                        )
                        .ok()
                } else {
                    None
                };
                let call = if let Ok(func) = multi {
                    EntrypointAbi::Multi(func)
                } else if let Some(func) = packed {
                    EntrypointAbi::PackedI64(func)
                } else if let Some(func) = sret {
                    EntrypointAbi::SRet(func)
                } else {
                    let multi_err = instance
                        .get_typed_func::<(i32, i32), (i32, i32)>(
                            &mut store,
                            request.entrypoint.as_str(),
                        )
                        .err()
                        .map(|err| err.to_string())
                        .unwrap_or_else(|| "unavailable".to_string());
                    let i64_err = instance
                        .get_typed_func::<(i32, i32), i64>(&mut store, request.entrypoint.as_str())
                        .err()
                        .map(|err| err.to_string())
                        .unwrap_or_else(|| "unavailable".to_string());
                    let sret_err = instance
                        .get_typed_func::<(i32, i32, i32), ()>(
                            &mut store,
                            request.entrypoint.as_str(),
                        )
                        .err()
                        .map(|err| err.to_string())
                        .unwrap_or_else(|| "unavailable".to_string());
                    return Err(self.failure(
                    request,
                    ModuleCallErrorCode::InvalidOutput,
                    format!(
                        "missing {} export: multi-value `{multi_err}`; i64 `{i64_err}`; sret `{sret_err}`",
                        request.entrypoint
                    ),
                ));
                };

                let input_len = i32::try_from(request.input.len()).map_err(|_| {
                    self.failure(
                        request,
                        ModuleCallErrorCode::Trap,
                        "input too large for wasm32",
                    )
                })?;
                let input_ptr = alloc
                    .call(&mut store, input_len)
                    .map_err(|err| record_failure(err, &store))?;
                if input_ptr < 0 {
                    return Err(self.failure(
                        request,
                        ModuleCallErrorCode::InvalidOutput,
                        "alloc returned negative pointer",
                    ));
                }
                if input_len > 0 {
                    const WASM_PAGE_SIZE: u64 = 65_536;
                    let current_pages = memory.size(&store);
                    let current_size = current_pages.saturating_mul(WASM_PAGE_SIZE);
                    let needed_size = (input_ptr as u64).saturating_add(input_len as u64);
                    if needed_size > current_size {
                        let required_pages = needed_size.div_ceil(WASM_PAGE_SIZE);
                        let delta = required_pages.saturating_sub(current_pages);
                        if delta > 0 {
                            memory.grow(&mut store, delta).map_err(|err| {
                                self.failure(
                                    request,
                                    ModuleCallErrorCode::Trap,
                                    format!("memory grow failed: {err}"),
                                )
                            })?;
                        }
                    }
                }
                if input_len > 0 {
                    memory
                        .write(&mut store, input_ptr as usize, &request.input)
                        .map_err(|err| {
                            self.failure(request, ModuleCallErrorCode::Trap, err.to_string())
                        })?;
                }
                let entrypoint_started = Instant::now();
                let output_pair = match call {
                    EntrypointAbi::Multi(func) => func
                        .call(&mut store, (input_ptr, input_len))
                        .map_err(|err| record_failure(err, &store))?,
                    EntrypointAbi::PackedI64(func) => {
                        let packed = func
                            .call(&mut store, (input_ptr, input_len))
                            .map_err(|err| record_failure(err, &store))?
                            as u64;
                        (
                            (packed & 0xffff_ffff) as u32 as i32,
                            ((packed >> 32) & 0xffff_ffff) as u32 as i32,
                        )
                    }
                    EntrypointAbi::SRet(func) => {
                        let out_pair_ptr = alloc
                            .call(&mut store, 8)
                            .map_err(|err| record_failure(err, &store))?;
                        if out_pair_ptr < 0 {
                            return Err(self.failure(
                                request,
                                ModuleCallErrorCode::InvalidOutput,
                                "alloc returned negative output pair pointer",
                            ));
                        }
                        func.call(&mut store, (out_pair_ptr, input_ptr, input_len))
                            .map_err(|err| record_failure(err, &store))?;
                        let mut pair = [0_u8; 8];
                        memory
                            .read(&mut store, out_pair_ptr as usize, &mut pair)
                            .map_err(|err| {
                                self.failure(request, ModuleCallErrorCode::Trap, err.to_string())
                            })?;
                        let output_ptr = i32::from_le_bytes([pair[0], pair[1], pair[2], pair[3]]);
                        let output_len = i32::from_le_bytes([pair[4], pair[5], pair[6], pair[7]]);
                        (output_ptr, output_len)
                    }
                };
                if let Some(context) = context {
                    context.returned();
                    if context.resource_failed() {
                        return Err(self.failure(
                            request,
                            ModuleCallErrorCode::SandboxUnavailable,
                            "worker resource limit failed",
                        ));
                    }
                }
                #[cfg(target_os = "linux")]
                worker_bench::interval(worker_bench::ENTRY, entrypoint_started);
                metrics::observe_wasm_executor_entrypoint_call(
                    &self.metrics,
                    elapsed_ms(entrypoint_started),
                );
                let (output_ptr, output_len) = output_pair;
                let memory_size = memory.data_size(&store) as u64;
                if memory_size > request.limits.max_mem_bytes {
                    return Err(self.failure(
                        request,
                        ModuleCallErrorCode::Trap,
                        "memory limit exceeded",
                    ));
                }
                let output_len = usize::try_from(output_len).map_err(|_| {
                    self.failure(request, ModuleCallErrorCode::Trap, "negative output length")
                })?;
                if output_len as u64 > request.limits.max_output_bytes {
                    return Err(self.failure(
                        request,
                        ModuleCallErrorCode::OutputTooLarge,
                        "output bytes exceeded",
                    ));
                }
                if output_ptr < 0 {
                    return Err(self.failure(
                        request,
                        ModuleCallErrorCode::InvalidOutput,
                        "output pointer negative",
                    ));
                }
                let memory_bytes = memory.data_size(&store) as u64;
                let output_end = (output_ptr as u64).saturating_add(output_len as u64);
                if output_end > memory_bytes {
                    return Err(self.failure(
                        request,
                        ModuleCallErrorCode::Trap,
                        "output exceeds memory bounds",
                    ));
                }
                let mut output_buf = vec![0u8; output_len];
                if output_len > 0 {
                    memory
                        .read(&mut store, output_ptr as usize, &mut output_buf)
                        .map_err(|err| {
                            self.failure(request, ModuleCallErrorCode::Trap, err.to_string())
                        })?;
                }
                if self.wall_clock_timeout_enabled
                    && total_started.elapsed().as_millis() as u64 > self.config.max_call_ms
                {
                    return Err(self.failure(
                        request,
                        ModuleCallErrorCode::Timeout,
                        "execution exceeded max_call_ms",
                    ));
                }
                if let Some(context) = context {
                    if context.resource_failed() {
                        return Err(self.failure(
                            request,
                            ModuleCallErrorCode::SandboxUnavailable,
                            "worker resource limit failed",
                        ));
                    }
                    context.consuming();
                }
                self.consume_with_usage(request, &store, &output_buf, usage, consume)
            })();
            metrics::observe_wasm_executor_call_result(
                &self.metrics,
                &request.module_id,
                elapsed_ms(total_started),
                result.as_ref().err().map(|failure| failure.code.clone()),
            );
            result
        }

        #[cfg(not(feature = "wasmtime"))]
        {
            let result = Err(ModuleCallFailure {
                module_id: request.module_id.clone(),
                trace_id: request.trace_id.clone(),
                code: ModuleCallErrorCode::SandboxUnavailable,
                detail: "wasmtime feature not enabled".to_string(),
            });
            metrics::observe_wasm_executor_call_result(
                &self.metrics,
                &request.module_id,
                elapsed_ms(total_started),
                result.as_ref().err().map(|failure| failure.code.clone()),
            );
            result
        }
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis().try_into().unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;

#[cfg(all(test, feature = "wasmtime"))]
#[path = "worker_execution_context_tests.rs"]
mod worker_execution_context_tests;
