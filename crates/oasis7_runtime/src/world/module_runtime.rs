use std::sync::Arc;

use oasis7_wasm_abi::{
    ModuleCallCaller, ModuleCallErrorCode, ModuleCallFailure, ModuleCallInput, ModuleCallOrigin,
    ModuleCallRequest, ModuleCommandEnvelope, ModuleContext, ModuleEmitEvent,
    ModuleInvocationProvenance, ModuleOutput, ModuleSandbox, ModuleStateUpdate,
    validate_module_command_declarations, validate_module_command_envelope,
};
#[cfg(all(test, feature = "test_tier_full"))]
use oasis7_wasm_router::{PreparedSubscription, prepare_subscriptions};

use super::super::util::{hash_json, to_canonical_cbor};
use super::super::{
    EffectOrigin, ModuleArtifact, ModuleEvent, ModuleEventKind, ModuleKind, ModuleLimits,
    ModuleManifest, ModuleRegistry, WorldError, WorldEventBody, WorldTime,
};
#[cfg(all(test, feature = "test_tier_full"))]
use super::PreparedSubscriptionCacheEntry;
use super::World;
use super::capability_authorization_command_stage::{
    ModuleBusinessFailureView, ModuleCallFailureForTarget, ModuleCallFaultOf, ModuleCallOutput,
    ModuleCallTarget, ModuleManifestView, ModulePreparationFailure, ModulePreparationFaultOf,
    ModuleTraceOwner, ModuleVmFailureView, PreparedPolicyCall, TrustedCommandStage,
    execute_module_call_for_target,
};
use super::module_runtime_labels::{module_kind_label, module_role_label};
use oasis7_agent_api::world_action::ModuleInstallTarget;

fn count_exceeds_limit(count: usize, limit: u32) -> bool {
    match u32::try_from(count) {
        Ok(value) => value > limit,
        Err(_) => true,
    }
}

/// The small operation surface shared by the canonical world and a borrowed
#[expect(
    clippy::too_many_arguments,
    reason = "Module execution context is passed explicitly to keep capability and sandbox boundaries visible."
)]
pub(super) fn process_module_output_for_target<T: ModuleCallTarget + ?Sized>(
    target: &mut T,
    module_id: &str,
    state_key: &str,
    trace_id: &str,
    manifest: &ModuleManifest,
    input_bytes: u64,
    output: &ModuleOutput,
    sandbox: &mut T::Backend<'_>,
) -> Result<(), ModuleCallFaultOf<T>> {
    if manifest.kind == ModuleKind::Pure && output.new_state.is_some() {
        return reject_module_output(
            target,
            module_id,
            trace_id,
            ModuleCallErrorCode::InvalidOutput,
            format_args!("pure module returned new_state"),
        );
    }
    if count_exceeds_limit(output.effects.len(), manifest.limits.max_effects) {
        return reject_module_output(
            target,
            module_id,
            trace_id,
            ModuleCallErrorCode::EffectLimitExceeded,
            format_args!("effects exceeded"),
        );
    }
    if count_exceeds_limit(output.emits.len(), manifest.limits.max_emits) {
        return reject_module_output(
            target,
            module_id,
            trace_id,
            ModuleCallErrorCode::EmitLimitExceeded,
            format_args!("emits exceeded"),
        );
    }
    if output.output_bytes > manifest.limits.max_output_bytes {
        return reject_module_output(
            target,
            module_id,
            trace_id,
            ModuleCallErrorCode::OutputTooLarge,
            format_args!("output bytes exceeded"),
        );
    }

    let _caps_backing = target
        .reserve_module_call_scratch(output.effects.len(), std::mem::size_of::<&str>())
        .map_err(ModuleCallFailureForTarget::Fatal)?;
    let mut resolved_caps = Vec::with_capacity(output.effects.len());
    for effect in &output.effects {
        let resolved_cap_ref = if let Some(slot) = effect.cap_slot.as_deref() {
            let Some(bound_cap_ref) = manifest.abi_contract.cap_slots.get(slot) else {
                return reject_module_output(
                    target,
                    module_id,
                    trace_id,
                    ModuleCallErrorCode::CapsDenied,
                    format_args!("cap_slot not bound {}", slot),
                );
            };
            if !effect.cap_ref.trim().is_empty() && effect.cap_ref != *bound_cap_ref {
                return reject_module_output(
                    target,
                    module_id,
                    trace_id,
                    ModuleCallErrorCode::CapsDenied,
                    format_args!(
                        "cap_slot {} conflicts with cap_ref {}",
                        slot, effect.cap_ref
                    ),
                );
            }
            bound_cap_ref.as_str()
        } else {
            if effect.cap_ref.trim().is_empty() {
                return reject_module_output(
                    target,
                    module_id,
                    trace_id,
                    ModuleCallErrorCode::CapsDenied,
                    format_args!("cap_ref is empty"),
                );
            }
            effect.cap_ref.as_str()
        };

        if !manifest
            .required_caps
            .iter()
            .any(|cap| cap == resolved_cap_ref)
        {
            return reject_module_output(
                target,
                module_id,
                trace_id,
                ModuleCallErrorCode::CapsDenied,
                format_args!("cap_ref not allowed {}", resolved_cap_ref),
            );
        }

        if let Err(failure) = enforce_pure_policy_hooks_for_target(
            target,
            module_id,
            trace_id,
            manifest,
            effect,
            resolved_cap_ref,
            sandbox,
        ) {
            return match failure {
                ModuleCallFailureForTarget::Vm(failure) => {
                    target
                        .module_call_failed_for_call(&failure)
                        .map_err(ModuleCallFailureForTarget::Fatal)?;
                    Err(ModuleCallFailureForTarget::Vm(failure))
                }
                ModuleCallFailureForTarget::Fatal(error) => {
                    Err(ModuleCallFailureForTarget::Fatal(error))
                }
            };
        }
        resolved_caps.push(resolved_cap_ref);
    }

    if let Err(failure) = target.try_charge_module_runtime_for_call(
        module_id,
        trace_id,
        manifest,
        input_bytes,
        output,
    ) {
        return match failure {
            ModuleCallFailureForTarget::Vm(failure) => {
                target
                    .module_call_failed_for_call(&failure)
                    .map_err(ModuleCallFailureForTarget::Fatal)?;
                Err(ModuleCallFailureForTarget::Vm(failure))
            }
            ModuleCallFailureForTarget::Fatal(error) => {
                Err(ModuleCallFailureForTarget::Fatal(error))
            }
        };
    }

    let _intent_backing = target
        .reserve_module_call_scratch(output.effects.len(), std::mem::size_of::<T::Intent>())
        .map_err(ModuleCallFailureForTarget::Fatal)?;
    let mut intents = Vec::with_capacity(output.effects.len());
    for (effect, resolved_cap_ref) in output.effects.iter().zip(resolved_caps) {
        let intent = match target.build_effect_intent_for_call(
            &effect.kind,
            &effect.params,
            resolved_cap_ref,
            module_id,
        ) {
            Ok(intent) => intent,
            Err(ModulePreparationFailure::Fatal(error)) => {
                return Err(ModuleCallFailureForTarget::Fatal(error));
            }
            Err(ModulePreparationFailure::Business(error)) => {
                return match error.world_error() {
                    WorldError::CapabilityMissing { cap_ref } => reject_module_output(
                        target,
                        module_id,
                        trace_id,
                        ModuleCallErrorCode::CapsDenied,
                        format_args!("cap missing {cap_ref}"),
                    ),
                    WorldError::CapabilityExpired { cap_ref } => reject_module_output(
                        target,
                        module_id,
                        trace_id,
                        ModuleCallErrorCode::CapsDenied,
                        format_args!("cap expired {cap_ref}"),
                    ),
                    WorldError::CapabilityNotAllowed { cap_ref, kind } => reject_module_output(
                        target,
                        module_id,
                        trace_id,
                        ModuleCallErrorCode::CapsDenied,
                        format_args!("cap not allowed {cap_ref} {kind}"),
                    ),
                    WorldError::PolicyDenied { reason, .. } => reject_module_output(
                        target,
                        module_id,
                        trace_id,
                        ModuleCallErrorCode::PolicyDenied,
                        format_args!("{reason}"),
                    ),
                    other => reject_module_output(
                        target,
                        module_id,
                        trace_id,
                        ModuleCallErrorCode::InvalidOutput,
                        format_args!("{other:?}"),
                    ),
                };
            }
        };
        intents.push(intent);
    }

    if let Some(state) = &output.new_state {
        target
            .append_module_state_for_call(state_key, trace_id, state)
            .map_err(ModuleCallFailureForTarget::Fatal)?;
    }

    for intent in intents {
        target
            .append_module_effect_for_call(intent)
            .map_err(ModuleCallFailureForTarget::Fatal)?;
    }

    for emit in &output.emits {
        target
            .append_module_emit_for_call(module_id, trace_id, &emit.kind, &emit.payload)
            .map_err(ModuleCallFailureForTarget::Fatal)?;
    }

    Ok(())
}

fn make_module_rejection<T: ModuleCallTarget + ?Sized>(
    target: &mut T,
    module_id: &str,
    trace_id: &str,
    code: ModuleCallErrorCode,
    detail: std::fmt::Arguments<'_>,
) -> ModuleCallFaultOf<T> {
    match target.module_call_rejected_for_call(module_id, trace_id, code, detail) {
        Ok(failure) => ModuleCallFailureForTarget::Vm(failure),
        Err(error) => ModuleCallFailureForTarget::Fatal(error),
    }
}
fn reject_module_output<T: ModuleCallTarget + ?Sized>(
    target: &mut T,
    module_id: &str,
    trace_id: &str,
    code: ModuleCallErrorCode,
    detail: std::fmt::Arguments<'_>,
) -> Result<(), ModuleCallFaultOf<T>> {
    let failure = target
        .module_call_rejected_for_call(module_id, trace_id, code, detail)
        .map_err(ModuleCallFailureForTarget::Fatal)?;
    target
        .module_call_failed_for_call(&failure)
        .map_err(ModuleCallFailureForTarget::Fatal)?;
    Err(ModuleCallFailureForTarget::Vm(failure))
}
fn enforce_pure_policy_hooks_for_target<T: ModuleCallTarget + ?Sized>(
    target: &mut T,
    module_id: &str,
    trace_id: &str,
    manifest: &ModuleManifest,
    effect: &oasis7_wasm_abi::ModuleEffectIntent,
    resolved_cap_ref: &str,
    sandbox: &mut T::Backend<'_>,
) -> Result<(), ModuleCallFaultOf<T>> {
    for policy_module_id in &manifest.abi_contract.policy_hooks {
        let policy_manifest_owner = match target.active_manifest_for_call(policy_module_id) {
            Ok(manifest) => manifest,
            Err(ModulePreparationFailure::Fatal(error)) => {
                return Err(ModuleCallFailureForTarget::Fatal(error));
            }
            Err(ModulePreparationFailure::Business(error)) => {
                return Err(make_module_rejection(
                    target,
                    module_id,
                    trace_id,
                    ModuleCallErrorCode::PolicyDenied,
                    format_args!(
                        "pure policy hook {} not available: {:?}",
                        policy_module_id,
                        error.world_error()
                    ),
                ));
            }
        };
        let policy_manifest = policy_manifest_owner.manifest();
        if policy_manifest.kind != ModuleKind::Pure {
            return Err(make_module_rejection(
                target,
                module_id,
                trace_id,
                ModuleCallErrorCode::PolicyDenied,
                format_args!("pure policy hook {} is not pure", policy_module_id),
            ));
        }
        let PreparedPolicyCall {
            trace: hook_trace,
            input,
        } = target.prepare_policy_hook_input_for_call(
            module_id,
            trace_id,
            policy_module_id,
            policy_manifest,
            effect,
            resolved_cap_ref,
        )?;
        let hook_output_owner = match target.call_module_raw_for_call(
            policy_module_id,
            hook_trace.text(),
            input,
            policy_manifest,
            sandbox,
        ) {
            Ok(output) => output,
            Err(ModuleCallFailureForTarget::Fatal(error)) => {
                return Err(ModuleCallFailureForTarget::Fatal(error));
            }
            Err(ModuleCallFailureForTarget::Vm(failure)) => {
                return Err(make_module_rejection(
                    target,
                    module_id,
                    trace_id,
                    ModuleCallErrorCode::PolicyDenied,
                    format_args!(
                        "pure policy hook {} call failed: {}",
                        policy_module_id,
                        failure.failure().detail
                    ),
                ));
            }
        };
        let hook_output = hook_output_owner.module_output();
        if hook_output.new_state.is_some() || !hook_output.effects.is_empty() {
            return Err(make_module_rejection(
                target,
                module_id,
                trace_id,
                ModuleCallErrorCode::PolicyDenied,
                format_args!(
                    "pure policy hook {} returned state/effects",
                    policy_module_id
                ),
            ));
        }
        if hook_output.emits.len() > 1 {
            return Err(make_module_rejection(
                target,
                module_id,
                trace_id,
                ModuleCallErrorCode::PolicyDenied,
                format_args!(
                    "pure policy hook {} returned multiple emits",
                    policy_module_id
                ),
            ));
        }
        if let Some(emit) = hook_output.emits.first() {
            match emit.kind.as_str() {
                "policy.allow" => {}
                "policy.deny" => {
                    let reason = emit
                        .payload
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("pure_policy_denied");
                    return Err(make_module_rejection(
                        target,
                        module_id,
                        trace_id,
                        ModuleCallErrorCode::PolicyDenied,
                        format_args!(
                            "pure policy hook {} denied effect: {}",
                            policy_module_id, reason
                        ),
                    ));
                }
                other => {
                    return Err(make_module_rejection(
                        target,
                        module_id,
                        trace_id,
                        ModuleCallErrorCode::PolicyDenied,
                        format_args!(
                            "pure policy hook {} returned unknown emit {}",
                            policy_module_id, other
                        ),
                    ));
                }
            }
        }
    }
    Ok(())
}

#[path = "module_policy_input.rs"]
pub(super) mod policy_input;
pub(super) use policy_input::prepare_legacy_policy_hook_input;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "module_runtime_tests.rs"]
mod tests;

#[cfg(all(test, feature = "test_tier_full"))]
fn prepared_subscription_cache_key(manifest: &ModuleManifest) -> Result<String, WorldError> {
    let record_key = ModuleRegistry::record_key(&manifest.module_id, &manifest.version);
    let subscription_hash = hash_json(&manifest.subscriptions)?;
    Ok(format!(
        "{record_key}|wasm={}|subs={subscription_hash}",
        manifest.wasm_hash
    ))
}

#[cfg(all(test, feature = "test_tier_full"))]
fn prepared_subscription_lookup_key(manifest: &ModuleManifest) -> String {
    format!(
        "{}|wasm={}",
        ModuleRegistry::record_key(&manifest.module_id, &manifest.version),
        manifest.wasm_hash
    )
}

#[derive(Debug, Clone)]
pub(super) struct ActiveModuleInvocation {
    pub(super) instance_id: String,
    pub(super) module_id: String,
    pub(super) install_target: ModuleInstallTarget,
    pub(super) manifest: ModuleManifest,
}

impl World {
    // ---------------------------------------------------------------------
    // Module artifact and limits
    // ---------------------------------------------------------------------

    fn remove_prepared_subscription_cache_entries(&mut self, module_id: &str, version: &str) {
        let prefix = format!("{}|", ModuleRegistry::record_key(module_id, version));
        self.prepared_subscription_cache
            .retain(|key, _| !key.starts_with(&prefix));
    }

    pub(super) fn prepare_module_artifact_registration(
        &self,
        wasm_hash: impl Into<String>,
        bytes: &[u8],
    ) -> Result<PreparedModuleArtifactRegistration, WorldError> {
        let wasm_hash = wasm_hash.into();
        let computed = super::super::util::sha256_hex(bytes);
        if computed != wasm_hash {
            return Err(WorldError::ModuleChangeInvalid {
                reason: format!("artifact hash mismatch expected {wasm_hash} found {computed}"),
            });
        }
        Ok(PreparedModuleArtifactRegistration(
            crate::domains::module_lifecycle::ModuleArtifactRegistrationDelta::new(
                wasm_hash,
                Arc::<[u8]>::from(bytes),
            ),
        ))
    }

    pub fn register_module_artifact(
        &mut self,
        wasm_hash: impl Into<String>,
        bytes: &[u8],
    ) -> Result<(), WorldError> {
        self.prepare_module_artifact_registration(wasm_hash, bytes)?
            .install(self);
        Ok(())
    }

    pub fn set_module_limits_max(&mut self, limits: ModuleLimits) {
        self.module_limits_max = limits;
    }

    pub fn set_module_cache_max(&mut self, max_cached_modules: usize) {
        self.module_cache.set_max_cached_modules(max_cached_modules);
    }

    pub fn load_module(&mut self, wasm_hash: &str) -> Result<ModuleArtifact, WorldError> {
        if let Some(artifact) = self.module_cache.get(wasm_hash) {
            return Ok(artifact);
        }
        let bytes = self
            .module_artifact_bytes
            .get(wasm_hash)
            .ok_or_else(|| WorldError::ModuleChangeInvalid {
                reason: format!("module artifact bytes missing {wasm_hash}"),
            })?
            .clone();
        let artifact = ModuleArtifact {
            wasm_hash: wasm_hash.to_string(),
            bytes,
        };
        self.module_cache.insert(artifact.clone());
        Ok(artifact)
    }

    pub fn validate_module_output_limits(
        &self,
        module_id: &str,
        limits: &ModuleLimits,
        effect_count: usize,
        emit_count: usize,
        output_bytes: u64,
    ) -> Result<(), WorldError> {
        if let Some(reason) =
            Self::module_output_limit_reason(limits, effect_count, emit_count, output_bytes)
        {
            return Err(WorldError::ModuleChangeInvalid {
                reason: format!("{reason}{module_id}"),
            });
        }
        Ok(())
    }
    pub(super) fn module_output_limit_reason(
        limits: &ModuleLimits,
        effect_count: usize,
        emit_count: usize,
        output_bytes: u64,
    ) -> Option<&'static str> {
        if count_exceeds_limit(effect_count, limits.max_effects) {
            return Some("module output effects exceeded ");
        }
        if count_exceeds_limit(emit_count, limits.max_emits) {
            return Some("module output emits exceeded ");
        }
        if output_bytes > limits.max_output_bytes {
            return Some("module output bytes exceeded ");
        }
        None
    }

    #[cfg(all(test, feature = "test_tier_full"))]
    fn prepared_subscriptions_for_manifest(
        &mut self,
        manifest: &ModuleManifest,
    ) -> Result<Arc<[PreparedSubscription]>, WorldError> {
        let key = prepared_subscription_lookup_key(manifest);
        if let Some(entry) = self.prepared_subscription_cache.get(&key)
            && entry.subscriptions == manifest.subscriptions
        {
            return Ok(entry.prepared.clone());
        }
        let subscription_fingerprint = prepared_subscription_cache_key(manifest)?;
        let prepared = prepare_subscriptions(&manifest.subscriptions, &manifest.module_id)
            .map_err(|reason| WorldError::ModuleChangeInvalid { reason })?;
        self.prepared_subscription_cache.insert(
            key,
            PreparedSubscriptionCacheEntry {
                subscriptions: manifest.subscriptions.clone(),
                _subscription_fingerprint: subscription_fingerprint,
                prepared: prepared.clone(),
            },
        );
        Ok(prepared)
    }
}

#[derive(Clone, Copy)]
pub(in crate::world) struct ResolvedModuleCommandTarget<'a> {
    pub(in crate::world) module_id: &'a str,
    pub(in crate::world) state_key: &'a str,
    pub(in crate::world) manifest: &'a ModuleManifest,
}

impl World {
    pub(in crate::world) fn resolve_explicit_module_instance_target(
        &self,
        instance_id: &str,
    ) -> Result<ResolvedModuleCommandTarget<'_>, WorldError> {
        if instance_id.trim().is_empty() {
            return Err(WorldError::ModuleChangeInvalid {
                reason: "module instance_id must not be empty".to_string(),
            });
        }
        let instance = self
            .state
            .module_instances
            .get(instance_id)
            .ok_or_else(|| WorldError::ModuleChangeInvalid {
                reason: format!("module instance not found: {instance_id}"),
            })?;
        if !instance.active || instance.instance_id != instance_id {
            return Err(WorldError::ModuleChangeInvalid {
                reason: format!("module instance not active: {instance_id}"),
            });
        }
        let key = ModuleRegistry::record_key(&instance.module_id, &instance.module_version);
        let record = self.module_registry.records.get(&key).ok_or_else(|| {
            WorldError::ModuleChangeInvalid {
                reason: format!("module record missing {key}"),
            }
        })?;
        if record.manifest.module_id != instance.module_id
            || record.manifest.version != instance.module_version
            || record.manifest.wasm_hash != instance.wasm_hash
        {
            return Err(WorldError::ModuleChangeInvalid {
                reason: format!(
                    "module instance {} manifest binding mismatch for {}",
                    instance_id, key
                ),
            });
        }
        Ok(ResolvedModuleCommandTarget {
            module_id: instance.module_id.as_str(),
            state_key: instance.instance_id.as_str(),
            manifest: &record.manifest,
        })
    }

    pub(in crate::world) fn resolve_legacy_module_command_target(
        &self,
        module_id: &str,
    ) -> Result<ResolvedModuleCommandTarget<'_>, WorldError> {
        let mut total_for_module = 0usize;
        let mut sole_active_instance_id: Option<&str> = None;
        for instance in self.state.module_instances.values() {
            if instance.module_id != module_id {
                continue;
            }
            total_for_module += 1;
            if instance.active {
                if sole_active_instance_id.is_some() {
                    return Err(WorldError::ModuleChangeInvalid {
                        reason: format!(
                            "ambiguous module target for {module_id}: multiple active instances require explicit instance_id"
                        ),
                    });
                }
                sole_active_instance_id = Some(instance.instance_id.as_str());
            }
        }
        if total_for_module > 0 {
            let instance_id =
                sole_active_instance_id.ok_or_else(|| WorldError::ModuleChangeInvalid {
                    reason: format!("no active module instance for {module_id}"),
                })?;
            return self.resolve_explicit_module_instance_target(instance_id);
        }
        let manifest = self.active_module_manifest(module_id)?;
        Ok(ResolvedModuleCommandTarget {
            module_id: manifest.module_id.as_str(),
            state_key: manifest.module_id.as_str(),
            manifest,
        })
    }
}

impl World {
    pub(super) fn execute_module_command_for_target_inner(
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

    fn validate_required_module_capabilities(
        &self,
        manifest: &ModuleManifest,
    ) -> Result<(), WorldError> {
        for cap in &manifest.required_caps {
            self.validate_module_required_capability(cap)?;
        }
        Ok(())
    }

    pub(crate) fn execute_module_call_with_manifest_and_state_key(
        &mut self,
        module_id: &str,
        state_key: &str,
        manifest: &ModuleManifest,
        trace_id: String,
        input: Vec<u8>,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ModuleOutput, WorldError> {
        execute_module_call_for_target(
            self, module_id, state_key, manifest, trace_id, input, sandbox,
        )
    }

    pub(super) fn collect_active_module_invocations(
        &self,
    ) -> Result<Vec<ActiveModuleInvocation>, WorldError> {
        use super::paged_actions::commands::authorization::tick::{
            module_read_view::ModuleReadView,
            module_selection::{ModuleSelectionSources, collect_hot_module_invocations},
        };
        collect_hot_module_invocations(ModuleSelectionSources {
            modules: ModuleReadView::base(self),
        })
    }

    pub(super) fn active_module_invocation_for_id(
        &self,
        invocation_id: &str,
    ) -> Result<Option<ActiveModuleInvocation>, WorldError> {
        if let Some(instance) = self.state.module_instances.get(invocation_id) {
            if !instance.active {
                return Ok(None);
            }
            let key = ModuleRegistry::record_key(&instance.module_id, &instance.module_version);
            let record = self.module_registry.records.get(&key).ok_or_else(|| {
                WorldError::ModuleChangeInvalid {
                    reason: format!("module record missing {key}"),
                }
            })?;
            return Ok(Some(ActiveModuleInvocation {
                instance_id: instance.instance_id.clone(),
                module_id: instance.module_id.clone(),
                install_target: instance.install_target.clone(),
                manifest: record.manifest.clone(),
            }));
        }

        if self
            .state
            .module_instances
            .values()
            .any(|instance| instance.module_id == invocation_id)
        {
            return Ok(None);
        }

        let Some(version) = self.module_registry.active.get(invocation_id) else {
            return Ok(None);
        };
        let key = ModuleRegistry::record_key(invocation_id, version);
        let record = self.module_registry.records.get(&key).ok_or_else(|| {
            WorldError::ModuleChangeInvalid {
                reason: format!("module record missing {key}"),
            }
        })?;
        Ok(Some(ActiveModuleInvocation {
            instance_id: invocation_id.to_string(),
            module_id: invocation_id.to_string(),
            install_target: self
                .state
                .installed_module_targets
                .get(invocation_id)
                .cloned()
                .unwrap_or(ModuleInstallTarget::SelfAgent),
            manifest: record.manifest.clone(),
        }))
    }

    #[cfg(any(test, feature = "test_tier_required", feature = "test-support"))]
    pub(super) fn apply_module_changes(
        &mut self,
        proposal_id: super::super::ProposalId,
        changes: &super::super::ModuleChangeSet,
        actor: &str,
    ) -> Result<(), WorldError> {
        self.apply_prepared_module_change_batch(proposal_id, changes, actor)
    }

    #[cfg(any(test, feature = "test_tier_required", feature = "test-support"))]
    pub(crate) fn apply_module_changes_for_test(
        &mut self,
        proposal_id: super::super::ProposalId,
        changes: &super::super::ModuleChangeSet,
        actor: &str,
    ) -> Result<(), WorldError> {
        self.apply_module_changes(proposal_id, changes, actor)
    }

    pub(super) fn apply_module_event(
        &mut self,
        event: &ModuleEvent,
        time: super::super::WorldTime,
    ) -> Result<(), WorldError> {
        match &event.kind {
            ModuleEventKind::RegisterModule {
                module,
                registered_by,
            } => {
                let key = ModuleRegistry::record_key(&module.module_id, &module.version);
                self.remove_prepared_subscription_cache_entries(&module.module_id, &module.version);
                self.module_registry.records.insert(
                    key,
                    super::super::ModuleRecord {
                        manifest: module.clone(),
                        registered_at: time,
                        registered_by: registered_by.clone(),
                        audit_event_id: None,
                    },
                );
                self.module_artifacts.insert(module.wasm_hash.clone());
            }
            ModuleEventKind::UpgradeModule {
                module_id,
                to_version,
                manifest,
                upgraded_by,
                ..
            } => {
                let key = ModuleRegistry::record_key(module_id, to_version);
                self.remove_prepared_subscription_cache_entries(module_id, to_version);
                self.module_registry.records.insert(
                    key,
                    super::super::ModuleRecord {
                        manifest: manifest.clone(),
                        registered_at: time,
                        registered_by: upgraded_by.clone(),
                        audit_event_id: None,
                    },
                );
                self.module_artifacts.insert(manifest.wasm_hash.clone());
            }
            ModuleEventKind::ActivateModule {
                module_id, version, ..
            } => {
                self.module_registry
                    .active
                    .insert(module_id.clone(), version.clone());
                self.sync_tick_schedule_for_activation(module_id, version, time)?;
            }
            ModuleEventKind::DeactivateModule { module_id, .. } => {
                self.module_registry.active.remove(module_id);
                self.remove_tick_schedule(module_id);
            }
        }
        Ok(())
    }

    pub(super) fn call_module_raw(
        &mut self,
        module_id: &str,
        trace_id: &str,
        input: Vec<u8>,
        manifest: &ModuleManifest,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ModuleOutput, ModuleCallFailure> {
        let wasm_hash = manifest.wasm_hash.clone();
        let artifact = self
            .load_module(&wasm_hash)
            .map_err(|err| ModuleCallFailure {
                module_id: module_id.to_string(),
                trace_id: trace_id.to_string(),
                code: ModuleCallErrorCode::SandboxUnavailable,
                detail: format!("load module failed: {err:?}"),
            })?;

        let request = ModuleCallRequest {
            module_id: module_id.to_string(),
            wasm_hash,
            trace_id: trace_id.to_string(),
            entrypoint: manifest.kind.entrypoint().to_string(),
            input,
            limits: manifest.limits.clone(),
            wasm_bytes: artifact.bytes.clone(),
        };
        sandbox.call(&request)
    }
}

pub(super) struct PreparedModuleArtifactRegistration(
    pub(super) crate::domains::module_lifecycle::ModuleArtifactRegistrationDelta,
);

impl PreparedModuleArtifactRegistration {
    pub(super) fn wasm_hash(&self) -> &str {
        self.0.wasm_hash()
    }

    pub(super) fn install(self, world: &mut World) {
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
    type Intent = super::super::EffectIntent;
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
        intent: super::super::EffectIntent,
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
    ) -> Result<super::super::EffectIntent, ModulePreparationFaultOf<Self>> {
        self.build_effect_intent(
            kind.to_owned(),
            params.clone(),
            cap_ref.to_owned(),
            build_module_effect_origin(module_id),
        )
        .map_err(ModulePreparationFailure::Business)
    }
}
