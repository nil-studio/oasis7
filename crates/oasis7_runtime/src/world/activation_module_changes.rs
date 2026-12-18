//! Bounded, zero-unbudgeted-allocation `module_changes` validation and
//! structural equivalence checks between signed proposal JSON and historical
//! `World` registries / `ModuleEvent` publications.
use super::*;
use crate::{ModuleEvent, ModuleEventKind};
use oasis7_wasm_abi::{
    ModuleAbiContract, ModuleArtifactIdentity, ModuleCommandDeclaration, ModuleKind, ModuleLimits,
    ModuleManifest, ModuleRecord, ModuleRole, ModuleSubscription, ModuleSubscriptionStage,
};
use serde_json::Value;
use std::io::Write;
use std::mem::size_of;

const MAX_BOUNDED_MODULE_CHANGES: usize = 64;
const MAX_FILTER_JSON_DEPTH: usize = 16;

#[derive(Clone, Copy)]
pub(in crate::world) struct BorrowedRegister<'a> {
    pub module_id: &'a str,
    pub version: &'a str,
    pub wasm_hash: &'a str,
    pub manifest_json: &'a Value,
}

#[derive(Clone, Copy)]
pub(in crate::world) struct BorrowedUpgrade<'a> {
    pub module_id: &'a str,
    pub from_version: &'a str,
    pub to_version: &'a str,
    pub wasm_hash: &'a str,
    pub manifest_json: &'a Value,
}

#[derive(Clone, Copy)]
pub(in crate::world) struct BorrowedActivate<'a> {
    pub module_id: &'a str,
    pub version: &'a str,
}

#[derive(Clone, Copy)]
pub(in crate::world) struct BorrowedDeactivate<'a> {
    pub module_id: &'a str,
    pub reason: &'a str,
}

pub(in crate::world) struct BoundedModuleChanges<'a> {
    pub author: &'a str,
    pub register: Vec<BorrowedRegister<'a>>,
    pub upgrade: Vec<BorrowedUpgrade<'a>>,
    pub activate: Vec<BorrowedActivate<'a>>,
    pub deactivate: Vec<BorrowedDeactivate<'a>>,
    _fee: Option<oasis7_proto::memory_budget::OrdinaryReservation>,
}

impl<'a> BoundedModuleChanges<'a> {
    pub(in crate::world) fn introduced_manifest(
        &self,
        module_id: &str,
        version: &str,
    ) -> Option<&'a Value> {
        if let Ok(idx) = self
            .register
            .binary_search_by_key(&module_id, |entry| entry.module_id)
            && self.register[idx].version == version
        {
            return Some(self.register[idx].manifest_json);
        }
        if let Ok(idx) = self
            .upgrade
            .binary_search_by_key(&module_id, |entry| entry.module_id)
            && self.upgrade[idx].to_version == version
        {
            return Some(self.upgrade[idx].manifest_json);
        }
        None
    }

    pub(in crate::world) fn expected_active<'b>(
        &'b self,
        module_id: &str,
        before: Option<&'b str>,
    ) -> Option<&'b str> {
        if self
            .deactivate
            .binary_search_by_key(&module_id, |entry| entry.module_id)
            .is_ok()
        {
            return None;
        }
        if let Ok(idx) = self
            .activate
            .binary_search_by_key(&module_id, |entry| entry.module_id)
        {
            return Some(self.activate[idx].version);
        }
        before
    }

    pub(super) fn event_count(&self) -> usize {
        self.register.len() + self.upgrade.len() + self.activate.len() + self.deactivate.len()
    }
}

pub(in crate::world) fn same_str<C: FnMut() -> bool>(
    left: &str,
    right: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    ctx.charge_work(1, 0)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for (a, b) in left
        .as_bytes()
        .chunks(8192)
        .zip(right.as_bytes().chunks(8192))
    {
        ctx.charge_work(1, 2 * a.len() as u64)?;
        if a != b {
            return Ok(false);
        }
    }
    Ok(true)
}

fn same_opt_str<C: FnMut() -> bool>(
    left: Option<&str>,
    right: Option<&str>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    match (left, right) {
        (Some(a), Some(b)) => same_str(a, b, ctx),
        (None, None) => {
            ctx.charge_work(1, 0)?;
            Ok(true)
        }
        _ => {
            ctx.charge_work(1, 0)?;
            Ok(false)
        }
    }
}

fn non_storage_scanning_module_id(module_id: &str) -> bool {
    id(module_id) && module_id != crate::M1_STORAGE_POWER_MODULE_ID
}

fn record_key_in<'a>(module_id: &str, version: &str, buf: &'a mut [u8; 513]) -> Result<&'a str> {
    if !id(module_id) || !id(version) {
        return Err(Invalid("activation module identifier"));
    }
    let split = module_id.len();
    let size = split + 1 + version.len();
    buf[..split].copy_from_slice(module_id.as_bytes());
    buf[split] = b'@';
    buf[split + 1..size].copy_from_slice(version.as_bytes());
    std::str::from_utf8(&buf[..size]).map_err(|_| Invalid("activation module key"))
}

struct StackBufWriter<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl Write for StackBufWriter<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let end = self
            .len
            .checked_add(data.len())
            .filter(|&end| end <= self.buf.len())
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::WriteZero, "freeze key bound")
            })?;
        self.buf[self.len..end].copy_from_slice(data);
        self.len = end;
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn ensure_not_admission_frozen<C: FnMut() -> bool>(
    before: &World,
    module_id: &str,
    version: &str,
    wasm_hash: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    // Worst-case JSON escaping (`\u00xx`) for (<=256, <=256, 64) fits inside 4096 bytes.
    let mut raw = [0u8; 4096];
    let mut writer = StackBufWriter {
        buf: &mut raw,
        len: 0,
    };
    serde_json::to_writer(&mut writer, &(module_id, version, wasm_hash))
        .map_err(|_| Invalid("module admission freeze key"))?;
    let freeze_len = writer.len;
    ctx.charge_work(2, freeze_len as u64)?;
    let freeze_key = std::str::from_utf8(&raw[..freeze_len])
        .map_err(|_| Invalid("module admission freeze key"))?;
    lookup(
        ctx,
        before.state.module_admission_freezes.len(),
        freeze_key.len(),
    )?;
    if before
        .state
        .module_admission_freezes
        .contains_key(freeze_key)
    {
        return Err(Invalid("module admission frozen"));
    }
    Ok(())
}

fn check_active_transition<C: FnMut() -> bool>(
    before: &World,
    after: &World,
    module_id: &str,
    changes: &BoundedModuleChanges<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let prior = &before.module_registry.active;
    let next = &after.module_registry.active;
    lookup(ctx, prior.len(), module_id.len())?;
    lookup(ctx, next.len(), module_id.len())?;
    let expected = changes.expected_active(module_id, prior.get(module_id).map(String::as_str));
    if !same_opt_str(next.get(module_id).map(String::as_str), expected, ctx)? {
        return Err(Invalid("active version changed without approval"));
    }
    Ok(())
}

fn check_record_continuity<C: FnMut() -> bool>(
    prior: &ModuleRecord,
    current: &ModuleRecord,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    ctx.charge_work(3, 64)?;
    if prior.registered_at != current.registered_at
        || prior.audit_event_id != current.audit_event_id
        || !same_str(&prior.registered_by, &current.registered_by, ctx)?
    {
        return Err(Invalid("registration changed without approval"));
    }
    Ok(())
}

fn parse_role_str(role: &str) -> Option<ModuleRole> {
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

pub(super) fn inspect_manifest_entry(value: &Value) -> Option<(&str, &str, &str)> {
    let obj = value.as_object()?;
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
            return None;
        }
    }
    let module_id = obj.get("module_id")?.as_str()?;
    let name = obj.get("name")?.as_str()?;
    let version = obj.get("version")?.as_str()?;
    let kind = obj.get("kind")?.as_str()?;
    let wasm_hash = obj.get("wasm_hash")?.as_str()?;
    let interface_version = obj.get("interface_version")?.as_str()?;
    if !non_storage_scanning_module_id(module_id)
        || !(1..=256).contains(&name.len())
        || !id(version)
        || !matches!(kind, "reducer" | "pure")
        || Hash32::hex(wasm_hash).is_err()
        || !id(interface_version)
    {
        return None;
    }
    if let Some(role_val) = obj.get("role") {
        let role = role_val.as_str()?;
        parse_role_str(role)?;
    }
    if let Some(abi_val) = obj.get("abi_contract") {
        let abi_obj = abi_val.as_object()?;
        if !matches!(abi_obj.get("gameplay"), None | Some(Value::Null)) {
            return None;
        }
    }
    Some((module_id, version, wasm_hash))
}

fn inspect_upgrade_entry(value: &Value) -> Option<(&str, &str, &str, &str, &Value)> {
    let obj = value.as_object()?;
    if obj.len() != 5 {
        return None;
    }
    let module_id = obj.get("module_id")?.as_str()?;
    let from_version = obj.get("from_version")?.as_str()?;
    let to_version = obj.get("to_version")?.as_str()?;
    let wasm_hash = obj.get("wasm_hash")?.as_str()?;
    let manifest_json = obj.get("manifest")?;
    let (m_id, m_ver, m_hash) = inspect_manifest_entry(manifest_json)?;
    if !non_storage_scanning_module_id(module_id)
        || !id(from_version)
        || !id(to_version)
        || m_id != module_id
        || m_ver != to_version
        || m_hash != wasm_hash
    {
        return None;
    }
    Some((
        module_id,
        from_version,
        to_version,
        wasm_hash,
        manifest_json,
    ))
}

fn inspect_activate_entry(value: &Value) -> Option<(&str, &str)> {
    let obj = value.as_object()?;
    if obj.len() != 2 {
        return None;
    }
    let module_id = obj.get("module_id")?.as_str()?;
    let version = obj.get("version")?.as_str()?;
    if !non_storage_scanning_module_id(module_id) || !id(version) {
        return None;
    }
    Some((module_id, version))
}

fn inspect_deactivate_entry(value: &Value) -> Option<(&str, &str)> {
    let obj = value.as_object()?;
    if obj.len() != 2 {
        return None;
    }
    let module_id = obj.get("module_id")?.as_str()?;
    let reason = obj.get("reason")?.as_str()?;
    if !non_storage_scanning_module_id(module_id) || reason.len() > 1024 {
        return None;
    }
    Some((module_id, reason))
}

pub(super) fn validate_module_changes_fields(
    fields: &serde_json::Map<String, Value>,
) -> Option<(usize, usize, usize, usize)> {
    if fields.len() > 4 {
        return None;
    }
    let mut counts = (0usize, 0usize, 0usize, 0usize);
    let mut total = 0usize;
    for (key, value) in fields {
        let items = value.as_array()?;
        total = total.checked_add(items.len())?;
        if total > MAX_BOUNDED_MODULE_CHANGES {
            return None;
        }
        match key.as_str() {
            "register" => {
                for item in items {
                    inspect_manifest_entry(item)?;
                }
                counts.0 = items.len();
            }
            "upgrade" => {
                for item in items {
                    inspect_upgrade_entry(item)?;
                }
                counts.1 = items.len();
            }
            "activate" => {
                for item in items {
                    inspect_activate_entry(item)?;
                }
                counts.2 = items.len();
            }
            "deactivate" => {
                for item in items {
                    inspect_deactivate_entry(item)?;
                }
                counts.3 = items.len();
            }
            _ => return None,
        }
    }
    Some(counts)
}

pub(in crate::world) fn parse_and_verify_bounded_module_changes<'a, C: FnMut() -> bool>(
    manifest: &'a crate::Manifest,
    author: &'a str,
    before: &World,
    after: &World,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<BoundedModuleChanges<'a>> {
    let empty = || BoundedModuleChanges {
        author,
        register: Vec::new(),
        upgrade: Vec::new(),
        activate: Vec::new(),
        deactivate: Vec::new(),
        _fee: None,
    };
    let Some(map) = manifest.content.as_object() else {
        return Ok(empty());
    };
    let Some(Value::Object(fields)) = map.get("module_changes") else {
        return Ok(empty());
    };
    let (r_len, u_len, a_len, d_len) = validate_module_changes_fields(fields).ok_or(Invalid(
        "module changes require a bounded publication projection",
    ))?;
    let total = r_len + u_len + a_len + d_len;
    if total == 0 {
        return Ok(empty());
    }
    ctx.qualify_owned_control_allocations()?;
    let bytes = r_len * size_of::<BorrowedRegister<'a>>()
        + u_len * size_of::<BorrowedUpgrade<'a>>()
        + a_len * size_of::<BorrowedActivate<'a>>()
        + d_len * size_of::<BorrowedDeactivate<'a>>();
    ctx.charge_work(total as u64 + 4, bytes as u64 + 256)?;
    let fee = ctx.memory_budget().reserve_ordinary(bytes)?;

    let mut register = Vec::new();
    let mut upgrade = Vec::new();
    let mut activate = Vec::new();
    let mut deactivate = Vec::new();
    if r_len > 0 {
        register
            .try_reserve_exact(r_len)
            .map_err(|_| Invalid("module changes index allocation"))?;
        if register.capacity() != r_len {
            return Err(Invalid("module changes index capacity"));
        }
    }
    if u_len > 0 {
        upgrade
            .try_reserve_exact(u_len)
            .map_err(|_| Invalid("module changes index allocation"))?;
        if upgrade.capacity() != u_len {
            return Err(Invalid("module changes index capacity"));
        }
    }
    if a_len > 0 {
        activate
            .try_reserve_exact(a_len)
            .map_err(|_| Invalid("module changes index allocation"))?;
        if activate.capacity() != a_len {
            return Err(Invalid("module changes index capacity"));
        }
    }
    if d_len > 0 {
        deactivate
            .try_reserve_exact(d_len)
            .map_err(|_| Invalid("module changes index allocation"))?;
        if deactivate.capacity() != d_len {
            return Err(Invalid("module changes index capacity"));
        }
    }

    if let Some(items) = fields.get("register").and_then(Value::as_array) {
        for item in items {
            let (module_id, version, wasm_hash) = inspect_manifest_entry(item).ok_or(Invalid(
                "module changes require a bounded publication projection",
            ))?;
            register.push(BorrowedRegister {
                module_id,
                version,
                wasm_hash,
                manifest_json: item,
            });
        }
        register.sort_by_key(|e| e.module_id);
        if register
            .windows(2)
            .any(|w| w[0].module_id == w[1].module_id)
        {
            return Err(Invalid("duplicate module change entry"));
        }
    }

    if let Some(items) = fields.get("upgrade").and_then(Value::as_array) {
        for item in items {
            let (module_id, from_version, to_version, wasm_hash, manifest_json) =
                inspect_upgrade_entry(item).ok_or(Invalid(
                    "module changes require a bounded publication projection",
                ))?;
            upgrade.push(BorrowedUpgrade {
                module_id,
                from_version,
                to_version,
                wasm_hash,
                manifest_json,
            });
        }
        upgrade.sort_by_key(|e| e.module_id);
        if upgrade.windows(2).any(|w| w[0].module_id == w[1].module_id) {
            return Err(Invalid("duplicate module change entry"));
        }
    }

    // Disallow cross-category register + upgrade on the same module_id.
    if upgrade.iter().any(|u| {
        register
            .binary_search_by_key(&u.module_id, |r| r.module_id)
            .is_ok()
    }) {
        return Err(Invalid("conflicting register and upgrade module change"));
    }

    if let Some(items) = fields.get("activate").and_then(Value::as_array) {
        for item in items {
            let (module_id, version) = inspect_activate_entry(item).ok_or(Invalid(
                "module changes require a bounded publication projection",
            ))?;
            activate.push(BorrowedActivate { module_id, version });
        }
        activate.sort_by_key(|e| e.module_id);
        if activate
            .windows(2)
            .any(|w| w[0].module_id == w[1].module_id)
        {
            return Err(Invalid("duplicate module change entry"));
        }
    }

    if let Some(items) = fields.get("deactivate").and_then(Value::as_array) {
        for item in items {
            let (module_id, reason) = inspect_deactivate_entry(item).ok_or(Invalid(
                "module changes require a bounded publication projection",
            ))?;
            deactivate.push(BorrowedDeactivate { module_id, reason });
        }
        deactivate.sort_by_key(|e| e.module_id);
        if deactivate
            .windows(2)
            .any(|w| w[0].module_id == w[1].module_id)
        {
            return Err(Invalid("duplicate module change entry"));
        }
    }

    let changes = BoundedModuleChanges {
        author,
        register,
        upgrade,
        activate,
        deactivate,
        _fee: Some(fee),
    };
    verify_registry_transitions(before, after, &changes, ctx)?;
    Ok(changes)
}

fn verify_introduced_record<C: FnMut() -> bool>(
    before: &World,
    after: &World,
    key: &str,
    wasm_hash: &str,
    manifest_json: &Value,
    author: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    lookup(ctx, before.module_registry.records.len(), key.len())?;
    if before.module_registry.records.contains_key(key) {
        return Err(Invalid("module version already registered before proposal"));
    }
    lookup(ctx, before.module_artifacts.len(), wasm_hash.len())?;
    lookup(ctx, before.module_artifact_bytes.len(), wasm_hash.len())?;
    if !before.module_artifacts.contains(wasm_hash)
        || !before.module_artifact_bytes.contains_key(wasm_hash)
    {
        return Err(Invalid("historical artifact unavailable"));
    }
    lookup(ctx, after.module_registry.records.len(), key.len())?;
    let current = after
        .module_registry
        .records
        .get(key)
        .ok_or(Invalid("historical module unavailable"))?;
    lookup(ctx, after.module_artifacts.len(), wasm_hash.len())?;
    lookup(ctx, after.module_artifact_bytes.len(), wasm_hash.len())?;
    if !after.module_artifacts.contains(wasm_hash)
        || !after.module_artifact_bytes.contains_key(wasm_hash)
    {
        return Err(Invalid("historical artifact unavailable"));
    }
    ctx.charge_work(3, 64)?;
    if current.registered_at != before.state.time
        || current.audit_event_id.is_some()
        || !same_str(&current.registered_by, author, ctx)?
    {
        return Err(Invalid("registration changed without approval"));
    }
    if !manifest_json_matches_typed(manifest_json, &current.manifest, ctx)? {
        return Err(Invalid("module changed without approval"));
    }
    Ok(())
}

fn verify_registry_transitions<C: FnMut() -> bool>(
    before: &World,
    after: &World,
    changes: &BoundedModuleChanges<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let mut key_buf = [0u8; 513];

    for reg in &changes.register {
        ensure_not_admission_frozen(before, reg.module_id, reg.version, reg.wasm_hash, ctx)?;
        let key = record_key_in(reg.module_id, reg.version, &mut key_buf)?;
        verify_introduced_record(
            before,
            after,
            key,
            reg.wasm_hash,
            reg.manifest_json,
            changes.author,
            ctx,
        )?;
        check_active_transition(before, after, reg.module_id, changes, ctx)?;
    }

    for upg in &changes.upgrade {
        ensure_not_admission_frozen(before, upg.module_id, upg.to_version, upg.wasm_hash, ctx)?;
        let from_key = record_key_in(upg.module_id, upg.from_version, &mut key_buf)?;
        lookup(ctx, before.module_registry.records.len(), from_key.len())?;
        if !before.module_registry.records.contains_key(from_key) {
            return Err(Invalid("upgrade source module missing before proposal"));
        }
        lookup(
            ctx,
            before.module_registry.active.len(),
            upg.module_id.len(),
        )?;
        if let Some(active_version) = before.module_registry.active.get(upg.module_id)
            && !same_str(active_version, upg.from_version, ctx)?
        {
            return Err(Invalid("upgrade source version mismatch before proposal"));
        }
        let to_key = record_key_in(upg.module_id, upg.to_version, &mut key_buf)?;
        verify_introduced_record(
            before,
            after,
            to_key,
            upg.wasm_hash,
            upg.manifest_json,
            changes.author,
            ctx,
        )?;
        check_active_transition(before, after, upg.module_id, changes, ctx)?;
    }

    for act in &changes.activate {
        if changes
            .introduced_manifest(act.module_id, act.version)
            .is_none()
        {
            let key = record_key_in(act.module_id, act.version, &mut key_buf)?;
            lookup(ctx, before.module_registry.records.len(), key.len())?;
            let prior = before
                .module_registry
                .records
                .get(key)
                .ok_or(Invalid("historical module unavailable"))?;
            if prior.manifest.role == ModuleRole::Gameplay
                || prior.manifest.abi_contract.gameplay.is_some()
            {
                return Err(Invalid(
                    "module changes require a bounded publication projection",
                ));
            }
            ensure_not_admission_frozen(
                before,
                &prior.manifest.module_id,
                &prior.manifest.version,
                &prior.manifest.wasm_hash,
                ctx,
            )?;
            lookup(ctx, after.module_registry.records.len(), key.len())?;
            let current = after
                .module_registry
                .records
                .get(key)
                .ok_or(Invalid("historical module unavailable"))?;
            check_record_continuity(prior, current, ctx)?;
        }
        check_active_transition(before, after, act.module_id, changes, ctx)?;
    }

    for deact in &changes.deactivate {
        lookup(
            ctx,
            before.module_registry.active.len(),
            deact.module_id.len(),
        )?;
        let was_active = before.module_registry.active.contains_key(deact.module_id);
        let will_activate = changes
            .activate
            .binary_search_by_key(&deact.module_id, |a| a.module_id)
            .is_ok();
        if !was_active && !will_activate {
            return Err(Invalid("deactivate target not active before proposal"));
        }
        check_active_transition(before, after, deact.module_id, changes, ctx)?;
    }

    Ok(())
}

pub(super) fn verify_published_module_events<C: FnMut() -> bool>(
    events: &[crate::WorldEvent],
    proposal_id: crate::ProposalId,
    changes: &BoundedModuleChanges<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    use crate::WorldEventBody;
    let mut iter = events.iter();
    let mut next_module_event = || -> Result<&ModuleEvent> {
        let event = iter.next().ok_or(Invalid("missing publication events"))?;
        let WorldEventBody::ModuleEvent(module_event) = &event.body else {
            return Err(Invalid("unexpected publication events"));
        };
        if module_event.proposal_id != proposal_id {
            return Err(Invalid("module publication mismatch"));
        }
        Ok(module_event)
    };

    for reg in &changes.register {
        let ModuleEventKind::RegisterModule {
            module,
            registered_by,
        } = &next_module_event()?.kind
        else {
            return Err(Invalid("unexpected publication events"));
        };
        if module.module_id != reg.module_id
            || module.version != reg.version
            || module.wasm_hash != reg.wasm_hash
            || !same_str(registered_by, changes.author, ctx)?
            || !manifest_json_matches_typed(reg.manifest_json, module, ctx)?
        {
            return Err(Invalid("module publication mismatch"));
        }
    }

    for upg in &changes.upgrade {
        let ModuleEventKind::UpgradeModule {
            module_id,
            from_version,
            to_version,
            wasm_hash,
            manifest,
            upgraded_by,
        } = &next_module_event()?.kind
        else {
            return Err(Invalid("unexpected publication events"));
        };
        if module_id != upg.module_id
            || from_version != upg.from_version
            || to_version != upg.to_version
            || wasm_hash != upg.wasm_hash
            || !same_str(upgraded_by, changes.author, ctx)?
            || !manifest_json_matches_typed(upg.manifest_json, manifest, ctx)?
        {
            return Err(Invalid("module publication mismatch"));
        }
    }

    for act in &changes.activate {
        let ModuleEventKind::ActivateModule {
            module_id,
            version,
            activated_by,
        } = &next_module_event()?.kind
        else {
            return Err(Invalid("unexpected publication events"));
        };
        if module_id != act.module_id
            || version != act.version
            || !same_str(activated_by, changes.author, ctx)?
        {
            return Err(Invalid("module publication mismatch"));
        }
    }

    for deact in &changes.deactivate {
        let ModuleEventKind::DeactivateModule {
            module_id,
            reason,
            deactivated_by,
        } = &next_module_event()?.kind
        else {
            return Err(Invalid("unexpected publication events"));
        };
        if module_id != deact.module_id
            || !same_str(reason, deact.reason, ctx)?
            || !same_str(deactivated_by, changes.author, ctx)?
        {
            return Err(Invalid("module publication mismatch"));
        }
    }

    if iter.next().is_some() {
        return Err(Invalid("unexpected publication events"));
    }
    Ok(())
}
