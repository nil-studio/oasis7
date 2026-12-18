//! Bounded, zero-unbudgeted-allocation `module_changes` validation and
//! structural equivalence checks between signed proposal JSON and historical
//! `World` registries / `ModuleEvent` publications.
use super::*;
use crate::{ModuleEvent, ModuleEventKind};
use oasis7_wasm_abi::{ModuleRecord, ModuleRole};
use serde_json::Value;
use std::io::Write;
use std::mem::size_of;

const MAX_BOUNDED_MODULE_CHANGES: usize = 64;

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

#[path = "activation_manifest_equivalence.rs"]
mod equivalence;
pub(in crate::world) use equivalence::manifest_json_matches_typed;
use equivalence::parse_role_str;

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
    remaining: &mut u64,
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
    let fields = match map.get("module_changes") {
        None | Some(Value::Null) => return Ok(empty()),
        Some(Value::Object(fields)) => fields,
        _ => {
            return Err(Invalid(
                "module changes require a bounded publication projection",
            ));
        }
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
    verify_registry_transitions(before, after, &changes, remaining, ctx)?;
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

fn verify_tick_schedule_transition<C: FnMut() -> bool>(
    before: &World,
    after: &World,
    module_id: &str,
    changes: &BoundedModuleChanges<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let mut key_buf = [0u8; 513];
    lookup(ctx, before.module_registry.active.len(), module_id.len())?;
    lookup(ctx, after.module_tick_schedule.len(), module_id.len())?;
    let prior_active = before
        .module_registry
        .active
        .get(module_id)
        .map(String::as_str);
    match changes.expected_active(module_id, prior_active) {
        None => {
            if after.module_tick_schedule.contains_key(module_id) {
                return Err(Invalid("module tick schedule changed without approval"));
            }
        }
        Some(active_ver) => {
            let key = record_key_in(module_id, active_ver, &mut key_buf)?;
            lookup(ctx, after.module_registry.records.len(), key.len())?;
            let record = after
                .module_registry
                .records
                .get(key)
                .ok_or(Invalid("historical module unavailable"))?;
            ctx.charge_work(
                1 + record.manifest.subscriptions.len() as u64,
                16 * (1 + record.manifest.subscriptions.len() as u64),
            )?;
            let has_tick = record
                .manifest
                .subscriptions
                .iter()
                .any(|s| s.resolved_stage() == oasis7_wasm_abi::ModuleSubscriptionStage::Tick);
            let expected_schedule = has_tick.then_some(before.state.time);
            if after.module_tick_schedule.get(module_id).copied() != expected_schedule {
                return Err(Invalid("module tick schedule changed without approval"));
            }
        }
    }
    Ok(())
}

fn verify_registry_transitions<C: FnMut() -> bool>(
    before: &World,
    after: &World,
    changes: &BoundedModuleChanges<'_>,
    remaining: &mut u64,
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
        let prior_from = before
            .module_registry
            .records
            .get(from_key)
            .ok_or(Invalid("upgrade source module missing before proposal"))?;
        lookup(ctx, after.module_registry.records.len(), from_key.len())?;
        let current_from = after
            .module_registry
            .records
            .get(from_key)
            .ok_or(Invalid("historical module unavailable"))?;
        check_record_continuity(prior_from, current_from, ctx)?;
        if manifest_hash(&prior_from.manifest, remaining, ctx)?
            != manifest_hash(&current_from.manifest, remaining, ctx)?
        {
            return Err(Invalid("module changed without approval"));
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
            ctx.charge_work(2, (act.module_id.len() + act.version.len() + 64) as u64)?;
            if prior.manifest.module_id != act.module_id
                || prior.manifest.version != act.version
                || Hash32::hex(&prior.manifest.wasm_hash).is_err()
            {
                return Err(Invalid("incorrect module or artifact bytes"));
            }
            if prior.manifest.role == ModuleRole::Gameplay
                || prior.manifest.abi_contract.gameplay.is_some()
            {
                return Err(Invalid(
                    "module changes require a bounded publication projection",
                ));
            }
            ensure_not_admission_frozen(
                before,
                act.module_id,
                act.version,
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
            if manifest_hash(&prior.manifest, remaining, ctx)?
                != manifest_hash(&current.manifest, remaining, ctx)?
            {
                return Err(Invalid("module changed without approval"));
            }
        }
        check_active_transition(before, after, act.module_id, changes, ctx)?;
        verify_tick_schedule_transition(before, after, act.module_id, changes, ctx)?;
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
        verify_tick_schedule_transition(before, after, deact.module_id, changes, ctx)?;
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
