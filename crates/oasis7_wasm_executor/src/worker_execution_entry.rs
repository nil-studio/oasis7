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
            self.call_with_raw_output_context(request, consume, Some(&context), None)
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
        let context = Arc::new(WorkerExecutionContextV1::new());
        let mut usage = None;
        let result = self
            .call_with_raw_output_context(request, consume, Some(&context), Some(&mut usage))
            .map_err(|failure| context.classify(failure))?;
        let usage = usage.ok_or_else(|| {
            bounded_worker::host_failure(self.failure(
                request,
                ModuleCallErrorCode::SandboxUnavailable,
                "missing trusted usage",
            ))
        })?;
        Ok((result, usage))
    }
}
