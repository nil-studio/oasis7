//! Private shared wrappers; legacy passes no worker classification context.
use super::*;

#[cfg(feature = "wasmtime")]
#[path = "worker_usage_frame.rs"]
pub mod worker_usage_frame;

/// Measurements from a single successful Store invocation, not a durable receipt.
#[cfg(feature = "wasmtime")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WasmExecutionUsageV1 {
    pub fuel_limit: u64,
    pub fuel_used: u64,
    pub output_bytes: u64,
}
impl WasmExecutor {
    #[cfg_attr(not(feature = "wasmtime"), allow(dead_code))]
    pub(super) fn requested_fuel(&self, request: &ModuleCallRequest) -> u64 {
        if request.limits.max_gas == 0 {
            self.config.max_fuel
        } else {
            request.limits.max_gas
        }
    }

    #[cfg(feature = "wasmtime")]
    pub(super) fn build_store_limits(&self, request: &ModuleCallRequest) -> wasmtime::StoreLimits {
        let memory_limit = usize::try_from(request.limits.max_mem_bytes).unwrap_or(usize::MAX);
        wasmtime::StoreLimitsBuilder::new()
            .memory_size(memory_limit)
            .trap_on_grow_failure(true)
            .build()
    }

    pub(super) fn call_with_raw_output<T>(
        &self,
        request: &ModuleCallRequest,
        consume: impl FnOnce(&[u8]) -> Result<T, ModuleCallFailure>,
    ) -> Result<T, ModuleCallFailure> {
        self.call_with_raw_output_context(
            request,
            consume,
            #[cfg(feature = "wasmtime")]
            None,
            #[cfg(feature = "wasmtime")]
            None,
            #[cfg(feature = "wasmtime")]
            None,
        )
    }
    /// The worker runs the same VM kernel as ordinary call(), but retains a
    /// sticky host-resource classification across actual execution and sink.
    pub(crate) fn call_for_bounded_worker_v1<T>(
        &self,
        request: &ModuleCallRequest,
        consume: impl FnOnce(&[u8]) -> Result<T, ModuleCallFailure>,
    ) -> Result<T, bounded_worker::WorkerExecutionErrorV1> {
        #[cfg(feature = "wasmtime")]
        {
            let context = Arc::new(WorkerExecutionContextV1::new());
            self.call_with_raw_output_context(request, consume, Some(&context), None, None)
                .map_err(|failure| context.classify(failure))
        }
        #[cfg(not(feature = "wasmtime"))]
        self.call_with_raw_output_context(request, consume)
            .map_err(bounded_worker::host_failure)
    }
    /// Opt-in measurement of the actual VM call. This does not change the
    /// existing worker wire protocol or claim bounded-process evidence.
    /// Only a successful sink receives a usage result.
    #[cfg(feature = "wasmtime")]
    pub fn call_with_trusted_usage_v1<T>(
        &self,
        request: &ModuleCallRequest,
        consume: impl FnOnce(&[u8]) -> Result<T, ModuleCallFailure>,
    ) -> Result<(T, WasmExecutionUsageV1), bounded_worker::WorkerExecutionErrorV1> {
        self.call_with_observed_usage_v1(request, &mut None, consume)
    }

    /// The optional observation is audit-only and only meaningful on a
    /// classified VM trap. A missing or saturated reading stays absent.
    #[cfg(feature = "wasmtime")]
    pub(crate) fn call_with_observed_usage_v1<T>(
        &self,
        request: &ModuleCallRequest,
        trap_fuel: &mut Option<u64>,
        consume: impl FnOnce(&[u8]) -> Result<T, ModuleCallFailure>,
    ) -> Result<(T, WasmExecutionUsageV1), bounded_worker::WorkerExecutionErrorV1> {
        *trap_fuel = None;
        let context = Arc::new(WorkerExecutionContextV1::new());
        let mut usage = None;
        let result = self
            .call_with_raw_output_context(
                request,
                consume,
                Some(&context),
                Some(&mut usage),
                Some(&mut *trap_fuel),
            )
            .map_err(|failure| {
                let classified = context.classify(failure);
                if matches!(classified, bounded_worker::WorkerExecutionErrorV1::Host(_)) {
                    *trap_fuel = None;
                }
                classified
            })?;
        let usage = usage.ok_or_else(|| {
            bounded_worker::host_failure(self.failure(
                request,
                ModuleCallErrorCode::SandboxUnavailable,
                "missing trusted usage",
            ))
        })?;
        Ok((result, usage))
    }

    #[cfg(feature = "wasmtime")]
    pub(super) fn consume_with_usage<T>(
        &self,
        request: &ModuleCallRequest,
        store: &wasmtime::Store<WasmStoreState>,
        output: &[u8],
        usage: Option<&mut Option<WasmExecutionUsageV1>>,
        consume: impl FnOnce(&[u8]) -> Result<T, ModuleCallFailure>,
    ) -> Result<T, ModuleCallFailure> {
        // Dark: #9169. Capture from this exact Store, not the guest output.
        let measured = if usage.is_some() {
            let fuel_limit = self.requested_fuel(request);
            let remaining = store.get_fuel().map_err(|err| {
                self.failure(
                    request,
                    ModuleCallErrorCode::SandboxUnavailable,
                    err.to_string(),
                )
            })?;
            let fuel_used = fuel_limit.checked_sub(remaining).ok_or_else(|| {
                self.failure(
                    request,
                    ModuleCallErrorCode::SandboxUnavailable,
                    "invalid fuel accounting",
                )
            })?;
            Some(WasmExecutionUsageV1 {
                fuel_limit,
                fuel_used,
                output_bytes: output.len() as u64,
            })
        } else {
            None
        };
        let result = consume(output)?;
        if let (Some(slot), Some(measured)) = (usage, measured) {
            *slot = Some(measured);
        }
        Ok(result)
    }
}
