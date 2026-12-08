//! Shared module invocation ports. VM business owners never share the fatal latch.
use super::*;

/// A route borrows the complete output while its original owner remains live.
/// In the indexed backend that owner also retains the raw decode reservation.
pub(in crate::world) trait ModuleCallOutput {
    fn module_output(&self) -> &ModuleOutput;
}

/// A VM verdict owns its diagnostic independently of fatal control failure.
pub(in crate::world) trait ModuleVmFailureView {
    fn failure(&self) -> &ModuleCallFailure;
}
impl ModuleVmFailureView for ModuleCallFailure {
    fn failure(&self) -> &ModuleCallFailure {
        self
    }
}
pub(in crate::world) trait ModuleBusinessFailureView {
    fn world_error(&self) -> &WorldError;
}
impl ModuleBusinessFailureView for WorldError {
    fn world_error(&self) -> &WorldError {
        self
    }
}
pub(in crate::world) enum ModuleCallFailureForTarget<V, F> {
    Vm(V),
    Fatal(F),
}
#[derive(Debug)]
pub(in crate::world) enum ModulePreparationFailure<B, F> {
    Business(B),
    Fatal(F),
}
pub(in crate::world) type ModuleCallFaultOf<T> = ModuleCallFailureForTarget<
    <T as ModuleCallTarget>::VmFailure,
    <T as ModuleCallTarget>::FatalError,
>;
pub(in crate::world) type ModulePreparationFaultOf<T> = ModulePreparationFailure<
    <T as ModuleCallTarget>::BusinessFailure,
    <T as ModuleCallTarget>::FatalError,
>;
/// The caller borrows metadata only while its actual source owner is live.
pub(in crate::world) trait ModuleManifestView {
    fn manifest(&self) -> &ModuleManifest;
}
impl ModuleManifestView for ModuleManifest {
    fn manifest(&self) -> &ModuleManifest {
        self
    }
}
impl ModuleManifestView for oasis7_proto::memory_budget::ReservedValue<ModuleManifest> {
    fn manifest(&self) -> &ModuleManifest {
        self
    }
}
impl ModuleManifestView for oasis7_world_state::control_page_cbor::OwnedTickModuleManifest {
    fn manifest(&self) -> &ModuleManifest {
        self.manifest()
    }
}
/// Hash text is borrowed without detaching a paid reservation.
pub(in crate::world) trait ModuleHashView {
    fn text(&self) -> &str;
}
impl ModuleHashView for String {
    fn text(&self) -> &str {
        self.as_str()
    }
}
impl ModuleHashView for oasis7_proto::memory_budget::ReservedValue<String> {
    fn text(&self) -> &str {
        self.as_str()
    }
}
pub(in crate::world) trait ModuleInputOwner {
    fn bytes(&self) -> &[u8];
}
impl ModuleInputOwner for Vec<u8> {
    fn bytes(&self) -> &[u8] {
        self
    }
}
impl ModuleInputOwner for oasis7_proto::memory_budget::ReservedValue<Vec<u8>> {
    fn bytes(&self) -> &[u8] {
        self.as_slice()
    }
}
/// Trace and bytes retain their own owners throughout the policy invocation.
/// The Legacy variant is only constructed by the two genuine Hot adapters.
pub(in crate::world) enum ModuleTraceOwner {
    Legacy(String),
    Paid(oasis7_proto::memory_budget::ReservedValue<String>),
}
impl ModuleTraceOwner {
    pub(in crate::world) fn text(&self) -> &str {
        match self {
            Self::Legacy(text) => text,
            Self::Paid(text) => text.as_str(),
        }
    }
}
pub(in crate::world) struct PreparedPolicyCall<I> {
    pub(in crate::world) trace: ModuleTraceOwner,
    pub(in crate::world) input: I,
}
impl ModuleCallOutput for ModuleOutput {
    fn module_output(&self) -> &ModuleOutput {
        self
    }
}
impl ModuleCallOutput for oasis7_world_state::control_page_cbor::PaidModuleOutput {
    fn module_output(&self) -> &ModuleOutput {
        self.output()
    }
}
/// Only genuine Hot endpoints may consume this concrete legacy fault. Paid
/// carriers have no conversion that detaches their diagnostic reservation.
pub(in crate::world) fn legacy_module_call_error(
    failure: ModuleCallFailureForTarget<ModuleCallFailure, WorldError>,
) -> WorldError {
    match failure {
        ModuleCallFailureForTarget::Vm(failure) => WorldError::ModuleCallFailed {
            module_id: failure.module_id,
            trace_id: failure.trace_id,
            code: failure.code,
            detail: failure.detail,
        },
        ModuleCallFailureForTarget::Fatal(error) => error,
    }
}
pub(in crate::world) trait ModuleCallTarget {
    type Output: ModuleCallOutput;
    type Backend<'backend>: ?Sized;
    type Manifest: ModuleManifestView;
    type Hash: ModuleHashView;
    /// The complete intent keeps its allocation owner until publication.
    type Intent;
    /// Retains the backing of a shared interpreter scratch vector.
    type Scratch;
    type Input: ModuleInputOwner;
    type VmFailure: ModuleVmFailureView;
    type BusinessFailure: ModuleBusinessFailureView;
    type FatalError;
    fn reserve_module_call_scratch(
        &mut self,
        count: usize,
        element_bytes: usize,
    ) -> Result<Self::Scratch, Self::FatalError>;
    fn active_manifest_for_call(
        &self,
        module_id: &str,
    ) -> Result<Self::Manifest, ModulePreparationFaultOf<Self>>;
    fn current_manifest_hash_for_call(&self) -> Result<Self::Hash, ModulePreparationFaultOf<Self>>;
    fn state_time_for_call(&self) -> WorldTime;
    fn journal_height_for_call(&self) -> u64;
    fn call_module_raw_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        input: Self::Input,
        manifest: &ModuleManifest,
        sandbox: &mut Self::Backend<'_>,
    ) -> Result<Self::Output, ModuleCallFaultOf<Self>>;
    // Record exactly once at the original publication boundary. A business
    // fault is not returned through a context contribution's fatal Err path.
    fn module_call_failed_for_call(
        &mut self,
        failure: &Self::VmFailure,
    ) -> Result<(), Self::FatalError>;
    // This constructor never records an event or poisons a context.
    fn module_call_rejected_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        code: ModuleCallErrorCode,
        detail: std::fmt::Arguments<'_>,
    ) -> Result<Self::VmFailure, Self::FatalError>;
    fn prepare_policy_hook_input_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        policy_module_id: &str,
        manifest: &ModuleManifest,
        effect: &oasis7_wasm_abi::ModuleEffectIntent,
        resolved_cap_ref: &str,
    ) -> Result<PreparedPolicyCall<Self::Input>, ModuleCallFaultOf<Self>>;
    fn append_module_state_for_call(
        &mut self,
        state_key: &str,
        trace_id: &str,
        state: &[u8],
    ) -> Result<u64, Self::FatalError>;
    fn append_module_emit_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        kind: &str,
        payload: &JsonValue,
    ) -> Result<u64, Self::FatalError>;
    fn append_module_effect_for_call(
        &mut self,
        intent: Self::Intent,
    ) -> Result<u64, Self::FatalError>;
    fn try_charge_module_runtime_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        manifest: &ModuleManifest,
        input_bytes: u64,
        output: &ModuleOutput,
    ) -> Result<(), ModuleCallFaultOf<Self>>;
    fn build_effect_intent_for_call(
        &mut self,
        kind: &str,
        params: &JsonValue,
        cap_ref: &str,
        module_id: &str,
    ) -> Result<Self::Intent, ModulePreparationFaultOf<Self>>;
}
pub(in crate::world) fn execute_module_call_for_target<T>(
    target: &mut T,
    module_id: &str,
    state_key: &str,
    manifest: &ModuleManifest,
    trace_id: String,
    input: Vec<u8>,
    sandbox: &mut dyn ModuleSandbox,
) -> Result<ModuleOutput, WorldError>
where
    T: ModuleCallTarget<
            Output = ModuleOutput,
            Input = Vec<u8>,
            VmFailure = ModuleCallFailure,
            FatalError = WorldError,
        > + ?Sized,
    for<'worker> T: ModuleCallTarget<Backend<'worker> = dyn ModuleSandbox + 'worker>,
{
    execute_module_call_for_target_with_trace(
        target,
        module_id,
        state_key,
        manifest,
        ModuleTraceOwner::Legacy(trace_id),
        input,
        sandbox,
    )
    .map(|(_, output)| output)
    .map_err(legacy_module_call_error)
}

/// Preserve the actual trace and output owners for a route's later batch read.
/// Failure publication and suffix processing remain the original single kernel;
/// no output/trace copy or raw-call observation is introduced here. Successful
/// pure-policy hooks only emit policy.allow (or nothing), so their internal raw
/// outputs cannot contribute rule.decision to a successful Rule route. Revisit
/// capture semantics if that closed hook contract is ever expanded.
pub(in crate::world) fn execute_module_call_for_target_with_trace<T: ModuleCallTarget + ?Sized>(
    target: &mut T,
    module_id: &str,
    state_key: &str,
    manifest: &ModuleManifest,
    trace_id: ModuleTraceOwner,
    input: T::Input,
    sandbox: &mut T::Backend<'_>,
) -> Result<(ModuleTraceOwner, T::Output), ModuleCallFaultOf<T>> {
    let input_bytes = input.bytes().len() as u64;
    let output =
        match target.call_module_raw_for_call(module_id, trace_id.text(), input, manifest, sandbox)
        {
            Ok(output) => output,
            Err(ModuleCallFailureForTarget::Vm(failure)) => {
                target
                    .module_call_failed_for_call(&failure)
                    .map_err(ModuleCallFailureForTarget::Fatal)?;
                return Err(ModuleCallFailureForTarget::Vm(failure));
            }
            Err(ModuleCallFailureForTarget::Fatal(error)) => {
                return Err(ModuleCallFailureForTarget::Fatal(error));
            }
        };
    crate::world::module_runtime::process_module_output_for_target(
        target,
        module_id,
        state_key,
        trace_id.text(),
        manifest,
        input_bytes,
        output.module_output(),
        sandbox,
    )?;
    Ok((trace_id, output))
}
