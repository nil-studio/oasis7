//! Zero-allocation, `ControlPageContext`-metered structural equivalence checks
//! between signed proposal JSON entries and typed `ModuleManifest` values.
use super::*;
use oasis7_wasm_abi::{
    ModuleAbiContract, ModuleArtifactIdentity, ModuleCommandDeclaration, ModuleKind, ModuleLimits,
    ModuleManifest, ModuleRole, ModuleSubscription, ModuleSubscriptionStage,
};
use serde_json::Value;

const MAX_FILTER_JSON_DEPTH: usize = 16;

pub(super) fn parse_role_str(role: &str) -> Option<ModuleRole> {
    match role {
        "rule" => Some(ModuleRole::Rule),
        "domain" => Some(ModuleRole::Domain),
        "body" => Some(ModuleRole::Body),
        "agent_internal" => Some(ModuleRole::AgentInternal),
        // Gameplay slot conflict validation requires an unbounded active-registry scan.
        _ => None,
    }
}

fn same_string_slice<C: FnMut() -> bool>(
    json: Option<&Value>,
    typed: &[String],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    ctx.charge_work(1, 8)?;
    let Some(val) = json else {
        return Ok(typed.is_empty());
    };
    let Some(arr) = val.as_array() else {
        return Ok(false);
    };
    if arr.len() != typed.len() {
        return Ok(false);
    }
    for (item, expected) in arr.iter().zip(typed) {
        let Some(s) = item.as_str() else {
            return Ok(false);
        };
        if !same_str(s, expected, ctx)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_json_value<C: FnMut() -> bool>(
    left: &Value,
    right: &Value,
    depth: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    ctx.charge_work(1, 16)?;
    if depth > MAX_FILTER_JSON_DEPTH {
        return Ok(false);
    }
    match (left, right) {
        (Value::Null, Value::Null) => Ok(true),
        (Value::Bool(a), Value::Bool(b)) => Ok(a == b),
        (Value::Number(a), Value::Number(b)) => Ok(a == b),
        (Value::String(a), Value::String(b)) => same_str(a, b, ctx),
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return Ok(false);
            }
            for (x, y) in a.iter().zip(b) {
                if !same_json_value(x, y, depth + 1, ctx)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (Value::Object(a), Value::Object(b)) => {
            if a.len() != b.len() {
                return Ok(false);
            }
            // serde_json without preserve_order stores Object maps as BTreeMap in sorted key order.
            for ((ka, va), (kb, vb)) in a.iter().zip(b.iter()) {
                if !same_str(ka, kb, ctx)? || !same_json_value(va, vb, depth + 1, ctx)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn subscription_json_matches_typed<C: FnMut() -> bool>(
    json: &Value,
    typed: &ModuleSubscription,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    ctx.charge_work(2, 32)?;
    let Some(obj) = json.as_object() else {
        return Ok(false);
    };
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "event_kinds" | "action_kinds" | "stage" | "filters"
        ) {
            return Ok(false);
        }
    }
    if !same_string_slice(obj.get("event_kinds"), &typed.event_kinds, ctx)?
        || !same_string_slice(obj.get("action_kinds"), &typed.action_kinds, ctx)?
    {
        return Ok(false);
    }
    let stage_matches = match obj.get("stage") {
        None | Some(Value::Null) => typed.stage.is_none(),
        Some(Value::String(s)) => match s.as_str() {
            "pre_action" => typed.stage == Some(ModuleSubscriptionStage::PreAction),
            "post_action" => typed.stage == Some(ModuleSubscriptionStage::PostAction),
            "post_event" => typed.stage == Some(ModuleSubscriptionStage::PostEvent),
            "tick" => typed.stage == Some(ModuleSubscriptionStage::Tick),
            _ => false,
        },
        _ => false,
    };
    if !stage_matches {
        return Ok(false);
    }
    match (obj.get("filters"), typed.filters.as_ref()) {
        (None | Some(Value::Null), None) => Ok(true),
        (Some(v), Some(expected)) if !v.is_null() => same_json_value(v, expected, 0, ctx),
        _ => Ok(false),
    }
}

fn command_decl_json_matches_typed<C: FnMut() -> bool>(
    json: &Value,
    typed: &ModuleCommandDeclaration,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    ctx.charge_work(2, 48)?;
    let Some(obj) = json.as_object() else {
        return Ok(false);
    };
    if obj.len() != 5 {
        return Ok(false);
    }
    let (
        Some(Value::String(ns)),
        Some(Value::String(name)),
        Some(sv),
        Some(Value::String(sh)),
        Some(mpb),
    ) = (
        obj.get("namespace"),
        obj.get("name"),
        obj.get("schema_version").and_then(Value::as_u64),
        obj.get("schema_hash"),
        obj.get("max_payload_bytes").and_then(Value::as_u64),
    )
    else {
        return Ok(false);
    };
    if sv != u64::from(typed.schema_version) || mpb != typed.max_payload_bytes {
        return Ok(false);
    }
    Ok(same_str(ns, &typed.namespace, ctx)?
        && same_str(name, &typed.name, ctx)?
        && same_str(sh, &typed.schema_hash, ctx)?)
}

fn abi_contract_json_matches_typed<C: FnMut() -> bool>(
    json: Option<&Value>,
    typed: &ModuleAbiContract,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    ctx.charge_work(2, 48)?;
    if typed.gameplay.is_some() {
        return Ok(false);
    }
    let Some(val) = json else {
        return Ok(*typed == ModuleAbiContract::default());
    };
    let Some(obj) = val.as_object() else {
        return Ok(false);
    };
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "abi_version"
                | "input_schema"
                | "output_schema"
                | "cap_slots"
                | "policy_hooks"
                | "gameplay"
                | "declarations"
        ) {
            return Ok(false);
        }
    }
    match (obj.get("abi_version"), typed.abi_version) {
        (None | Some(Value::Null), None) => {}
        (Some(v), Some(expected)) if v.as_u64() == Some(u64::from(expected)) => {}
        _ => return Ok(false),
    }
    for (field, expected) in [
        ("input_schema", typed.input_schema.as_deref()),
        ("output_schema", typed.output_schema.as_deref()),
    ] {
        match (obj.get(field), expected) {
            (None | Some(Value::Null), None) => {}
            (Some(Value::String(s)), Some(exp)) if same_str(s, exp, ctx)? => {}
            _ => return Ok(false),
        }
    }
    if !matches!(obj.get("gameplay"), None | Some(Value::Null)) {
        return Ok(false);
    }
    if !same_string_slice(obj.get("policy_hooks"), &typed.policy_hooks, ctx)? {
        return Ok(false);
    }
    match obj.get("cap_slots") {
        None => {
            if !typed.cap_slots.is_empty() {
                return Ok(false);
            }
        }
        Some(Value::Object(map)) => {
            if map.len() != typed.cap_slots.len() {
                return Ok(false);
            }
            for ((jk, jv), (tk, tv)) in map.iter().zip(typed.cap_slots.iter()) {
                let Some(jv_str) = jv.as_str() else {
                    return Ok(false);
                };
                if !same_str(jk, tk, ctx)? || !same_str(jv_str, tv, ctx)? {
                    return Ok(false);
                }
            }
        }
        _ => return Ok(false),
    }
    match obj.get("declarations") {
        None => {
            if !typed.declarations.commands.is_empty() {
                return Ok(false);
            }
        }
        Some(Value::Object(decl_obj)) => {
            for key in decl_obj.keys() {
                if key != "commands" {
                    return Ok(false);
                }
            }
            match decl_obj.get("commands") {
                None => {
                    if !typed.declarations.commands.is_empty() {
                        return Ok(false);
                    }
                }
                Some(Value::Array(cmds)) => {
                    if cmds.len() != typed.declarations.commands.len() {
                        return Ok(false);
                    }
                    for (jcmd, tcmd) in cmds.iter().zip(&typed.declarations.commands) {
                        if !command_decl_json_matches_typed(jcmd, tcmd, ctx)? {
                            return Ok(false);
                        }
                    }
                }
                _ => return Ok(false),
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn artifact_identity_json_matches_typed<C: FnMut() -> bool>(
    json: Option<&Value>,
    typed: Option<&ModuleArtifactIdentity>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    ctx.charge_work(2, 64)?;
    match (json, typed) {
        (None | Some(Value::Null), None) => Ok(true),
        (Some(Value::Object(obj)), Some(id)) => {
            if obj.len() != 5 {
                return Ok(false);
            }
            let (
                Some(Value::String(sh)),
                Some(Value::String(bmh)),
                Some(Value::String(sni)),
                Some(Value::String(ss)),
                Some(Value::String(sig)),
            ) = (
                obj.get("source_hash"),
                obj.get("build_manifest_hash"),
                obj.get("signer_node_id"),
                obj.get("signature_scheme"),
                obj.get("artifact_signature"),
            )
            else {
                return Ok(false);
            };
            Ok(same_str(sh, &id.source_hash, ctx)?
                && same_str(bmh, &id.build_manifest_hash, ctx)?
                && same_str(sni, &id.signer_node_id, ctx)?
                && same_str(ss, &id.signature_scheme, ctx)?
                && same_str(sig, &id.artifact_signature, ctx)?)
        }
        _ => Ok(false),
    }
}

fn limits_json_matches_typed<C: FnMut() -> bool>(
    json: Option<&Value>,
    typed: &ModuleLimits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    ctx.charge_work(2, 48)?;
    let Some(val) = json else {
        return Ok(*typed == ModuleLimits::default());
    };
    let Some(obj) = val.as_object() else {
        return Ok(false);
    };
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "max_mem_bytes"
                | "max_gas"
                | "max_call_rate"
                | "max_output_bytes"
                | "max_effects"
                | "max_emits"
        ) {
            return Ok(false);
        }
    }
    let read_u64 = |name: &str| -> Option<u64> {
        match obj.get(name) {
            None => Some(0),
            Some(v) => v.as_u64(),
        }
    };
    let read_u32 = |name: &str| -> Option<u32> {
        let raw = read_u64(name)?;
        u32::try_from(raw).ok()
    };
    Ok(read_u64("max_mem_bytes") == Some(typed.max_mem_bytes)
        && read_u64("max_gas") == Some(typed.max_gas)
        && read_u32("max_call_rate") == Some(typed.max_call_rate)
        && read_u64("max_output_bytes") == Some(typed.max_output_bytes)
        && read_u32("max_effects") == Some(typed.max_effects)
        && read_u32("max_emits") == Some(typed.max_emits))
}

/// Zero-allocation, `ControlPageContext`-metered structural equivalence check
/// between a `serde_json::Value` entry in `proposal.manifest.content["module_changes"]`
/// and a typed `ModuleManifest` in `ModuleEvent` / `World.module_registry.records`.
///
/// Accounts for `serde_json`'s sorted `BTreeMap` key order versus struct field
/// declaration order as well as `#[serde(default)]` / `skip_serializing_if` fields.
pub(in crate::world) fn manifest_json_matches_typed<C: FnMut() -> bool>(
    json: &Value,
    typed: &ModuleManifest,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    ctx.charge_work(4, 128)?;
    if typed.role == ModuleRole::Gameplay || typed.abi_contract.gameplay.is_some() {
        return Ok(false);
    }
    let Some(obj) = json.as_object() else {
        return Ok(false);
    };
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "module_id"
                | "name"
                | "version"
                | "kind"
                | "role"
                | "wasm_hash"
                | "interface_version"
                | "exports"
                | "subscriptions"
                | "required_caps"
                | "abi_contract"
                | "artifact_identity"
                | "limits"
        ) {
            return Ok(false);
        }
    }
    let (
        Some(Value::String(module_id)),
        Some(Value::String(name)),
        Some(Value::String(version)),
        Some(Value::String(kind_str)),
        Some(Value::String(wasm_hash)),
        Some(Value::String(interface_version)),
    ) = (
        obj.get("module_id"),
        obj.get("name"),
        obj.get("version"),
        obj.get("kind"),
        obj.get("wasm_hash"),
        obj.get("interface_version"),
    )
    else {
        return Ok(false);
    };
    let expected_kind = match kind_str.as_str() {
        "reducer" => ModuleKind::Reducer,
        "pure" => ModuleKind::Pure,
        _ => return Ok(false),
    };
    let expected_role = match obj.get("role") {
        None => ModuleRole::Domain,
        Some(Value::String(r)) => match parse_role_str(r) {
            Some(role) => role,
            None => return Ok(false),
        },
        _ => return Ok(false),
    };
    if expected_kind != typed.kind
        || expected_role != typed.role
        || !same_str(module_id, &typed.module_id, ctx)?
        || !same_str(name, &typed.name, ctx)?
        || !same_str(version, &typed.version, ctx)?
        || !same_str(wasm_hash, &typed.wasm_hash, ctx)?
        || !same_str(interface_version, &typed.interface_version, ctx)?
        || !same_string_slice(obj.get("exports"), &typed.exports, ctx)?
        || !same_string_slice(obj.get("required_caps"), &typed.required_caps, ctx)?
        || !abi_contract_json_matches_typed(obj.get("abi_contract"), &typed.abi_contract, ctx)?
        || !artifact_identity_json_matches_typed(
            obj.get("artifact_identity"),
            typed.artifact_identity.as_ref(),
            ctx,
        )?
        || !limits_json_matches_typed(obj.get("limits"), &typed.limits, ctx)?
    {
        return Ok(false);
    }
    match obj.get("subscriptions") {
        None => Ok(typed.subscriptions.is_empty()),
        Some(Value::Array(subs)) => {
            if subs.len() != typed.subscriptions.len() {
                return Ok(false);
            }
            for (jsub, tsub) in subs.iter().zip(&typed.subscriptions) {
                if !subscription_json_matches_typed(jsub, tsub, ctx)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}
