//! The one original Hot policy input construction kernel. No paid qualification.
use super::*;

/// One borrowed representation of the original policy payload. Canonical
/// encoding orders these same map keys; creating the view copies no JSON tree.
#[derive(serde::Serialize)]
pub(in crate::world) struct PolicyHookPayload<'a> {
    source_module_id: &'a str,
    trace_id: &'a str,
    effect_kind: &'a str,
    effect_params: &'a serde_json::Value,
    cap_ref: &'a str,
}

pub(in crate::world) fn policy_hook_payload<'a>(
    module_id: &'a str,
    trace_id: &'a str,
    effect: &'a oasis7_wasm_abi::ModuleEffectIntent,
    resolved_cap_ref: &'a str,
) -> PolicyHookPayload<'a> {
    PolicyHookPayload {
        source_module_id: module_id,
        trace_id,
        effect_kind: &effect.kind,
        effect_params: &effect.params,
        cap_ref: resolved_cap_ref,
    }
}

// Only the two Hot adapters use this original input-construction policy.
// A paid target must construct its own retained Input/trace before returning
// from its required producer port; there is no legacy default on the trait.
pub(in crate::world) fn prepare_legacy_policy_hook_input<T>(
    target: &mut T,
    module_id: &str,
    trace_id: &str,
    policy_module_id: &str,
    policy_manifest: &ModuleManifest,
    effect: &oasis7_wasm_abi::ModuleEffectIntent,
    resolved_cap_ref: &str,
) -> Result<PreparedPolicyCall<Vec<u8>>, ModuleCallFaultOf<T>>
where
    T: ModuleCallTarget<
            Input = Vec<u8>,
            Manifest = ModuleManifest,
            Hash = String,
            VmFailure = ModuleCallFailure,
            BusinessFailure = WorldError,
            FatalError = WorldError,
        > + ?Sized,
{
    let hook_trace_id = format!("policy-{trace_id}-{policy_module_id}");
    let world_config_hash = match target.current_manifest_hash_for_call() {
        Ok(hash) => hash,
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
                    "pure policy hook {} cannot read world config hash: {error:?}",
                    policy_module_id
                ),
            ));
        }
    };
    let policy_manifest_hash = hash_json(policy_manifest).map_err(|error| {
        make_module_rejection(
            target,
            module_id,
            trace_id,
            ModuleCallErrorCode::PolicyDenied,
            format_args!(
                "pure policy hook {} cannot hash module manifest: {error:?}",
                policy_module_id
            ),
        )
    })?;
    let ctx = ModuleContext {
        v: "wasm-1".to_owned(),
        module_id: policy_module_id.to_owned(),
        trace_id: hook_trace_id.clone(),
        time: target.state_time_for_call(),
        origin: ModuleCallOrigin {
            kind: "module_policy".to_owned(),
            id: trace_id.to_owned(),
        },
        caller: ModuleCallCaller::Module {
            module_id: module_id.to_owned(),
        },
        limits: policy_manifest.limits.clone(),
        stage: Some("module_policy".to_owned()),
        world_config_hash: Some(world_config_hash),
        manifest_hash: Some(policy_manifest_hash),
        journal_height: Some(target.journal_height_for_call()),
        module_version: Some(policy_manifest.version.clone()),
        module_kind: Some(module_kind_label(&policy_manifest.kind).to_owned()),
        module_role: Some(module_role_label(&policy_manifest.role).to_owned()),
    };
    let policy_payload = policy_hook_payload(module_id, trace_id, effect, resolved_cap_ref);
    let action = to_canonical_cbor(&policy_payload).map_err(|error| {
        make_module_rejection(
            target,
            module_id,
            trace_id,
            ModuleCallErrorCode::PolicyDenied,
            format_args!(
                "pure policy hook {} input encode failed: {error:?}",
                policy_module_id
            ),
        )
    })?;
    let input = ModuleCallInput {
        ctx,
        event: None,
        action: Some(action),
        state: None,
    };
    let bytes = to_canonical_cbor(&input).map_err(|error| {
        make_module_rejection(
            target,
            module_id,
            trace_id,
            ModuleCallErrorCode::PolicyDenied,
            format_args!(
                "pure policy hook {} input envelope encode failed: {error:?}",
                policy_module_id
            ),
        )
    })?;
    Ok(PreparedPolicyCall {
        trace: ModuleTraceOwner::Legacy(hook_trace_id),
        input: bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_policy_payload_matches_original_json_map_cbor() {
        for params in [
            serde_json::Value::Null,
            serde_json::json!({"unicode":"原始\n\"", "nested":[1,true,{"2":2,"10":10}]}),
            serde_json::json!({"large":"q".repeat(8193)}),
        ] {
            let effect = oasis7_wasm_abi::ModuleEffectIntent {
                kind: "effect-原始".into(),
                params,
                cap_ref: "unresolved".into(),
                cap_slot: None,
            };
            let original = serde_json::json!({
                "source_module_id":"source", "trace_id":"trace",
                "effect_kind":effect.kind, "effect_params":effect.params,
                "cap_ref":"resolved"
            });
            let view = policy_hook_payload("source", "trace", &effect, "resolved");
            assert_eq!(
                to_canonical_cbor(&view).unwrap(),
                to_canonical_cbor(&original).unwrap(),
            );
        }
    }
}
