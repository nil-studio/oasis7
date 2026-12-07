//! Legacy Hot module-call target over the existing trusted stage.
//! The paid target has its own concrete owner-bearing implementation.
use super::*;

impl ModuleCallTarget for TrustedCommandStage<'_> {
    type Output = ModuleOutput;
    type Backend<'backend> = dyn ModuleSandbox + 'backend;
    type Manifest = ModuleManifest;
    type Hash = String;
    type Intent = EffectIntent;
    type Scratch = ();
    type Input = Vec<u8>;
    type VmFailure = ModuleCallFailure;
    type BusinessFailure = WorldError;
    type FatalError = WorldError;

    fn reserve_module_call_scratch(
        &mut self,
        _count: usize,
        _element_bytes: usize,
    ) -> Result<(), WorldError> {
        self.control.require_hot()
    }

    fn active_manifest_for_call(
        &self,
        module_id: &str,
    ) -> Result<ModuleManifest, ModulePreparationFaultOf<Self>> {
        self.base
            .active_module_manifest(module_id)
            .cloned()
            .map_err(ModulePreparationFailure::Business)
    }

    fn current_manifest_hash_for_call(&self) -> Result<Self::Hash, ModulePreparationFaultOf<Self>> {
        self.base
            .current_manifest_hash()
            .map_err(ModulePreparationFailure::Business)
    }

    fn state_time_for_call(&self) -> WorldTime {
        self.now
    }

    fn journal_height_for_call(&self) -> u64 {
        self.base.journal.events.len() as u64 + self.events.len() as u64
    }

    fn call_module_raw_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        input: Vec<u8>,
        manifest: &ModuleManifest,
        sandbox: &mut Self::Backend<'_>,
    ) -> Result<ModuleOutput, ModuleCallFaultOf<Self>> {
        self.control
            .require_hot()
            .map_err(ModuleCallFailureForTarget::Fatal)?;
        self.call_module_raw(module_id, trace_id, input, manifest, sandbox)
            .map_err(ModuleCallFailureForTarget::Vm)
    }

    fn module_call_failed_for_call(
        &mut self,
        _failure: &ModuleCallFailure,
    ) -> Result<(), WorldError> {
        // The original staged Hot call publishes no failure event here; its
        // real outer publication boundary records a failed attempt once.
        self.control.require_hot()
    }

    fn prepare_policy_hook_input_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        policy_module_id: &str,
        manifest: &ModuleManifest,
        effect: &oasis7_wasm_abi::ModuleEffectIntent,
        resolved_cap_ref: &str,
    ) -> Result<PreparedPolicyCall<Vec<u8>>, ModuleCallFaultOf<Self>> {
        self.control
            .require_hot()
            .map_err(ModuleCallFailureForTarget::Fatal)?;
        crate::world::module_runtime::prepare_legacy_policy_hook_input(
            self,
            module_id,
            trace_id,
            policy_module_id,
            manifest,
            effect,
            resolved_cap_ref,
        )
    }
    fn append_module_state_for_call(
        &mut self,
        state_key: &str,
        trace_id: &str,
        state: &[u8],
    ) -> Result<u64, WorldError> {
        self.append_event(WorldEventBody::ModuleStateUpdated(
            oasis7_wasm_abi::ModuleStateUpdate {
                module_id: state_key.to_owned(),
                trace_id: trace_id.to_owned(),
                state: state.to_vec(),
            },
        ))
    }

    fn append_module_emit_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        kind: &str,
        payload: &JsonValue,
    ) -> Result<u64, WorldError> {
        self.append_event(WorldEventBody::ModuleEmitted(
            oasis7_wasm_abi::ModuleEmitEvent {
                module_id: module_id.to_owned(),
                trace_id: trace_id.to_owned(),
                kind: kind.to_owned(),
                payload: payload.clone(),
            },
        ))
    }

    fn append_module_effect_for_call(&mut self, intent: EffectIntent) -> Result<u64, WorldError> {
        self.append_event(WorldEventBody::EffectQueued(intent))
    }

    fn module_call_rejected_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        code: ModuleCallErrorCode,
        detail: std::fmt::Arguments<'_>,
    ) -> Result<ModuleCallFailure, WorldError> {
        self.control.require_hot()?;
        Ok(ModuleCallFailure {
            module_id: module_id.to_owned(),
            trace_id: trace_id.to_owned(),
            code,
            detail: detail.to_string(),
        })
    }

    fn try_charge_module_runtime_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        manifest: &ModuleManifest,
        input_bytes: u64,
        output: &ModuleOutput,
    ) -> Result<(), ModuleCallFaultOf<Self>> {
        self.control
            .require_hot()
            .map_err(ModuleCallFailureForTarget::Fatal)?;
        self.try_charge_module_runtime(module_id, trace_id, manifest, input_bytes, output)
            .map_err(ModuleCallFailureForTarget::Vm)
    }

    fn build_effect_intent_for_call(
        &mut self,
        kind: &str,
        params: &JsonValue,
        cap_ref: &str,
        module_id: &str,
    ) -> Result<EffectIntent, ModulePreparationFaultOf<Self>> {
        self.control
            .require_hot()
            .map_err(ModulePreparationFailure::Fatal)?;
        self.build_effect_intent(
            kind.to_owned(),
            params.clone(),
            cap_ref.to_owned(),
            EffectOrigin::Module {
                module_id: module_id.to_owned(),
            },
        )
        .map_err(ModulePreparationFailure::Business)
    }
}
