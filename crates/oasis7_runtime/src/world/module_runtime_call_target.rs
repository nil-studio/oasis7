use super::*;

impl World {
    pub(in crate::world) fn execute_module_command_for_target_inner(
        &self,
        staged: &mut TrustedCommandStage<'_>,
        target: ResolvedModuleCommandTarget<'_>,
        trace_id: impl Into<String>,
        envelope: ModuleCommandEnvelope,
        provenance: ModuleInvocationProvenance,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ModuleOutput, WorldError> {
        let manifest = target.manifest.clone();
        let module_id = target.module_id;
        self.validate_required_module_capabilities(&manifest)?;
        validate_module_command_declarations(&manifest.abi_contract.declarations).map_err(
            |error| WorldError::ModuleChangeInvalid {
                reason: format!(
                    "module command declarations invalid for {}: {error}",
                    manifest.module_id
                ),
            },
        )?;
        validate_module_command_envelope(&envelope, &manifest.abi_contract.declarations).map_err(
            |error| WorldError::ModuleChangeInvalid {
                reason: format!("module command envelope invalid for {module_id}: {error}"),
            },
        )?;
        let canonical_input =
            envelope
                .encode_canonical()
                .map_err(|error| WorldError::ModuleChangeInvalid {
                    reason: format!("module command envelope canonical encoding failed: {error}"),
                })?;

        let trace_id = trace_id.into();
        let world_config_hash = self.current_manifest_hash()?;
        let module_manifest_hash = hash_json(&manifest)?;
        let state = match manifest.kind {
            ModuleKind::Reducer => Some(staged.module_state(target.state_key)),
            ModuleKind::Pure => None,
        };
        let input = ModuleCallInput {
            ctx: ModuleContext {
                v: "wasm-1".to_string(),
                module_id: module_id.to_string(),
                trace_id: trace_id.clone(),
                time: self.state.time,
                origin: provenance.origin,
                caller: provenance.caller,
                limits: manifest.limits.clone(),
                stage: Some("module_command".to_string()),
                world_config_hash: Some(world_config_hash),
                manifest_hash: Some(module_manifest_hash),
                journal_height: Some(self.journal.events.len() as u64),
                module_version: Some(manifest.version.clone()),
                module_kind: Some(module_kind_label(&manifest.kind).to_string()),
                module_role: Some(module_role_label(&manifest.role).to_string()),
            },
            event: None,
            action: Some(canonical_input),
            state,
        };
        let input_bytes = to_canonical_cbor(&input)?;

        execute_module_call_for_target(
            staged,
            module_id,
            target.state_key,
            &manifest,
            trace_id,
            input_bytes,
            sandbox,
        )
    }
}

pub(in crate::world) struct PreparedModuleArtifactRegistration(
    pub(in crate::world) crate::domains::module_lifecycle::ModuleArtifactRegistrationDelta,
);

impl PreparedModuleArtifactRegistration {
    pub(in crate::world) fn wasm_hash(&self) -> &str {
        self.0.wasm_hash()
    }

    pub(in crate::world) fn install(self, world: &mut World) {
        use crate::world::transition::{RootInstallContext, SubsystemDelta};
        let mut ctx = RootInstallContext::new(world);
        self.0.apply_infallible(&mut ctx);
    }
}

pub(in crate::world) fn build_module_state_updated_event_body(
    state_key: &str,
    trace_id: &str,
    state: &[u8],
) -> WorldEventBody {
    WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
        module_id: state_key.to_owned(),
        trace_id: trace_id.to_owned(),
        state: state.to_vec(),
    })
}

pub(in crate::world) fn build_module_emitted_event_body(
    module_id: &str,
    trace_id: &str,
    kind: &str,
    payload: &serde_json::Value,
) -> WorldEventBody {
    WorldEventBody::ModuleEmitted(ModuleEmitEvent {
        module_id: module_id.to_owned(),
        trace_id: trace_id.to_owned(),
        kind: kind.to_owned(),
        payload: payload.clone(),
    })
}

pub(in crate::world) fn build_module_call_rejected_failure(
    module_id: &str,
    trace_id: &str,
    code: ModuleCallErrorCode,
    detail: std::fmt::Arguments<'_>,
) -> ModuleCallFailure {
    ModuleCallFailure {
        module_id: module_id.to_owned(),
        trace_id: trace_id.to_owned(),
        code,
        detail: detail.to_string(),
    }
}

pub(in crate::world) fn build_module_effect_origin(module_id: &str) -> EffectOrigin {
    EffectOrigin::Module {
        module_id: module_id.to_owned(),
    }
}

impl ModuleCallTarget for World {
    type Output = ModuleOutput;
    type Backend<'backend> = dyn ModuleSandbox + 'backend;
    type Manifest = ModuleManifest;
    type Hash = String;
    type Intent = crate::EffectIntent;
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
        Ok(())
    }

    fn active_manifest_for_call(
        &self,
        module_id: &str,
    ) -> Result<ModuleManifest, ModulePreparationFaultOf<Self>> {
        self.active_module_manifest(module_id)
            .cloned()
            .map_err(ModulePreparationFailure::Business)
    }

    fn current_manifest_hash_for_call(&self) -> Result<Self::Hash, ModulePreparationFaultOf<Self>> {
        self.current_manifest_hash()
            .map_err(ModulePreparationFailure::Business)
    }

    fn state_time_for_call(&self) -> WorldTime {
        self.state.time
    }

    fn journal_height_for_call(&self) -> u64 {
        self.journal.events.len() as u64
    }

    fn call_module_raw_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        input: Vec<u8>,
        manifest: &ModuleManifest,
        sandbox: &mut Self::Backend<'_>,
    ) -> Result<ModuleOutput, ModuleCallFaultOf<Self>> {
        self.call_module_raw(module_id, trace_id, input, manifest, sandbox)
            .map_err(ModuleCallFailureForTarget::Vm)
    }

    fn module_call_failed_for_call(
        &mut self,
        failure: &ModuleCallFailure,
    ) -> Result<(), WorldError> {
        self.append_event(WorldEventBody::ModuleCallFailed(failure.clone()), None)
            .map(|_| ())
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
        prepare_legacy_policy_hook_input(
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
        self.append_event(
            build_module_state_updated_event_body(state_key, trace_id, state),
            None,
        )
    }

    fn append_module_emit_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        kind: &str,
        payload: &serde_json::Value,
    ) -> Result<u64, WorldError> {
        self.append_event(
            build_module_emitted_event_body(module_id, trace_id, kind, payload),
            None,
        )
    }

    fn append_module_effect_for_call(
        &mut self,
        intent: crate::EffectIntent,
    ) -> Result<u64, WorldError> {
        self.append_event(WorldEventBody::EffectQueued(intent), None)
    }

    fn module_call_rejected_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        code: ModuleCallErrorCode,
        detail: std::fmt::Arguments<'_>,
    ) -> Result<ModuleCallFailure, WorldError> {
        Ok(build_module_call_rejected_failure(
            module_id, trace_id, code, detail,
        ))
    }

    fn try_charge_module_runtime_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        manifest: &ModuleManifest,
        input_bytes: u64,
        output: &ModuleOutput,
    ) -> Result<(), ModuleCallFaultOf<Self>> {
        self.try_charge_module_runtime(module_id, trace_id, manifest, input_bytes, output)
            .map_err(ModuleCallFailureForTarget::Vm)
    }

    fn build_effect_intent_for_call(
        &mut self,
        kind: &str,
        params: &serde_json::Value,
        cap_ref: &str,
        module_id: &str,
    ) -> Result<crate::EffectIntent, ModulePreparationFaultOf<Self>> {
        self.build_effect_intent(
            kind.to_owned(),
            params.clone(),
            cap_ref.to_owned(),
            build_module_effect_origin(module_id),
        )
        .map_err(ModulePreparationFailure::Business)
    }
}
