//! Check the existing signed governance certificate against the historical
//! pre-application World. No certificate is built from Applied metadata.
use super::*;
use crate::{ModuleEvent, ModuleEventKind};
use oasis7_wasm_abi::ModuleRole;
use std::mem::size_of;

const MAX_BOUNDED_MODULE_CHANGES: usize = 64;

#[derive(Clone, Copy)]
pub(super) struct BorrowedRegister<'a> {
    pub module_id: &'a str,
    pub version: &'a str,
    pub wasm_hash: &'a str,
    pub manifest_json: &'a serde_json::Value,
}

#[derive(Clone, Copy)]
pub(super) struct BorrowedUpgrade<'a> {
    pub module_id: &'a str,
    pub from_version: &'a str,
    pub to_version: &'a str,
    pub wasm_hash: &'a str,
    pub manifest_json: &'a serde_json::Value,
}

#[derive(Clone, Copy)]
pub(super) struct BorrowedActivate<'a> {
    pub module_id: &'a str,
    pub version: &'a str,
}

#[derive(Clone, Copy)]
pub(super) struct BorrowedDeactivate<'a> {
    pub module_id: &'a str,
    pub reason: &'a str,
}

pub(super) struct BoundedModuleChanges<'a> {
    pub author: &'a str,
    pub register: Vec<BorrowedRegister<'a>>,
    pub upgrade: Vec<BorrowedUpgrade<'a>>,
    pub activate: Vec<BorrowedActivate<'a>>,
    pub deactivate: Vec<BorrowedDeactivate<'a>>,
    _fee: Option<oasis7_proto::memory_budget::OrdinaryReservation>,
}

impl<'a> BoundedModuleChanges<'a> {
    pub(super) fn introduced_manifest(
        &self,
        module_id: &str,
        version: &str,
    ) -> Option<&'a serde_json::Value> {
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

    pub(super) fn expected_active<'b>(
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

    fn event_count(&self) -> usize {
        self.register.len() + self.upgrade.len() + self.activate.len() + self.deactivate.len()
    }
}

pub(super) fn check<'a, C: FnMut() -> bool>(
    core: &Core,
    input: &'a Evidence<'_>,
    reader: &PlanReader,
    limits: &mut Limits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(RuleHashV1, Reference, BoundedModuleChanges<'a>)> {
    let bytes = input.governance_receipt;
    core.governance_receipt_ref
        .check(bytes, limits.receipt_bytes, ctx)?;
    // The typed reader preflights the original and compares the canonical
    // encoding on the same context. Keep its owner through the last check.
    let owner = ctx.decode_governance_certificate(bytes).map_err(|error| {
        use oasis7_world_state::control_page_cbor::ControlPageError;
        match error {
            ControlPageError::Invalid("Action original encoding") => {
                Invalid("governance certificate shape")
            }
            ControlPageError::Invalid("noncanonical control bytes") => {
                Invalid("noncanonical governance certificate")
            }
            other => StageError::Control(other),
        }
    })?;
    let cert: &GovernanceFinalityCertificate = &owner;
    if cert.signatures.is_empty()
        || cert.signatures.keys().any(|v| !id(v))
        || (cert.threshold != 0 && cert.threshold != cert.effective_min_unique_signers())
    {
        return Err(Invalid("noncanonical governance certificate"));
    }
    let world = input.before;
    let epoch = world.current_governance_epoch();
    // A bare decimal proposal ID cannot disambiguate reuse across eras.
    if world.next_proposal_id_era != 0
        || core.proposal_id != cert.proposal_id.to_string()
        || world.governance_finality_signer_registry().is_none()
        || cert.epoch_id != epoch
    {
        return Err(Invalid("governance proposal, epoch or registry mismatch"));
    }
    lookup(ctx, world.governance_finality_epoch_snapshots.len(), 8)?;
    let snapshot = world
        .governance_finality_epoch_snapshots
        .get(&epoch)
        .filter(|s| s.epoch_id == epoch)
        .ok_or(Invalid("missing historical finality snapshot"))?;
    lookup(ctx, world.proposals.len(), 8)?;
    let proposal = world
        .proposals
        .get(&cert.proposal_id)
        .ok_or(Invalid("missing original proposal"))?;
    let ProposalStatus::Approved {
        manifest_hash: approved,
        ..
    } = &proposal.status
    else {
        return Err(Invalid("missing governance approval"));
    };
    if proposal.id != cert.proposal_id
        || world.is_governance_emergency_brake_active()
        || proposal
            .not_before_tick
            .is_none_or(|tick| world.state.time < tick)
        || proposal.activate_epoch.is_none_or(|start| epoch < start)
    {
        return Err(Invalid("governance application unavailable"));
    }
    let remaining = &mut limits.total_manifest_bytes;
    let approved_hash = manifest_hash(&proposal.manifest, remaining, ctx)?;
    if Hash32::hex(approved)?.0 != approved_hash
        || manifest_hash(world.manifest(), remaining, ctx)? != core.base_manifest_hash.0
    {
        return Err(Invalid("governance approved or base manifest mismatch"));
    }
    {
        let mut work = FinalityAdmission::paid(ctx)?;
        let result = world.validate_finality_certificate_with_admission(
            proposal.id,
            approved,
            epoch,
            &cert,
            snapshot,
            &mut work,
        );
        work.finish(result)?;
    }
    // The approved digest can include module_changes. Strip only a parsed,
    // bounded non-gameplay/non-legacy-storage change set, matching prepare_proposal_with_finality.
    let applied_hash = if let Some(applied) = applied_projection(&proposal.manifest)? {
        manifest_hash(&applied, remaining, ctx)?
    } else {
        approved_hash
    };
    let changes = parse_bounded_module_changes(&proposal.manifest, &proposal.author, world, ctx)?;
    let GovernanceEvent::Applied {
        proposal_id,
        manifest_hash: Some(recorded),
        consensus_height: Some(height),
        threshold: Some(threshold),
        signer_node_ids,
    } = publication(
        world,
        input.after,
        proposal.id,
        &changes,
        applied_hash,
        remaining,
        ctx,
    )?
    else {
        return Err(Invalid("missing original governance application"));
    };
    if applied_hash != core.new_manifest_hash.0
        || Hash32::hex(recorded)?.0 != applied_hash
        || *proposal_id != cert.proposal_id
        || *height != cert.consensus_height
        || *threshold != cert.effective_min_unique_signers()
        || !signer_node_ids.iter().eq(cert.signatures.keys())
    {
        return Err(Invalid("governance application mismatch"));
    }
    lookup(ctx, input.after.proposals.len(), 8)?;
    let published = input
        .after
        .proposals
        .get(proposal_id)
        .ok_or(Invalid("applied proposal absent from historical World"))?;
    if published.id != *proposal_id
        || !matches!(&published.status, ProposalStatus::Applied { manifest_hash } if manifest_hash == recorded)
        || manifest_hash(&published.manifest, remaining, ctx)? != approved_hash
        || manifest_hash(input.after.manifest(), remaining, ctx)? != applied_hash
    {
        return Err(Invalid("historical publication and proposal mismatch"));
    }
    let submitted = reader.reference(&proposal.manifest, ctx)?;
    let applied = reader.reference(input.after.manifest(), ctx)?;
    if submitted.byte_length != applied.byte_length || submitted.digest != applied.digest {
        return Err(Invalid("plan commitment changed during publication"));
    }
    Ok((approved_hash, submitted, changes))
}

fn same_str<C: FnMut() -> bool>(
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

fn publication<'a, C: FnMut() -> bool>(
    before: &World,
    after: &'a World,
    proposal_id: crate::ProposalId,
    changes: &BoundedModuleChanges<'_>,
    expected: RuleHashV1,
    remaining: &mut u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<&'a GovernanceEvent> {
    use crate::WorldEventBody;
    ctx.charge_work(4, 0)?;
    let k = changes.event_count();
    let tail_len = k + 2;
    let all_events = after.journal.events.as_slice();
    if all_events.len() < tail_len {
        return Err(Invalid("missing publication events"));
    }
    let split = all_events.len() - tail_len;
    let prefix = &all_events[..split];
    let module_events = &all_events[split..split + k];
    let update = &all_events[split + k];
    let applied = &all_events[split + k + 1];

    let (first, mut cursor, mut era) =
        World::preview_next_event_id(before.next_event_id, before.next_event_id_era);
    let wrong_predecessor = |event: &crate::WorldEvent| {
        event.id == 0
            || event.time > before.state.time
            || (first == 1 && before.next_event_id_era == 0)
            || World::preview_next_event_id(event.id, 0).1 != first
    };
    if before.next_event_id == 0
        || before.journal.events.last().is_some_and(wrong_predecessor)
        || prefix.last().is_some_and(wrong_predecessor)
    {
        return Err(Invalid("publication boundary mismatch"));
    }

    let mut expected_id = first;
    for (idx, event) in all_events[split..].iter().enumerate() {
        if idx > 0 {
            ctx.charge_work(1, 16)?;
            let (id, next_id, next_era) = World::preview_next_event_id(cursor, era);
            expected_id = id;
            cursor = next_id;
            era = next_era;
        }
        if event.id != expected_id || event.time != before.state.time || event.caused_by.is_some() {
            return Err(Invalid("publication boundary mismatch"));
        }
    }
    if era == u64::MAX
        || (after.next_event_id_era, after.next_event_id) != (era, cursor)
        || after.next_proposal_id_era != 0
        || after.next_proposal_id != before.next_proposal_id
        || before.state.time != after.state.time
    {
        return Err(Invalid("publication boundary mismatch"));
    }

    if k > 0 {
        verify_published_module_events(module_events, proposal_id, changes, remaining, ctx)?;
    }

    let (WorldEventBody::ManifestUpdated(change), WorldEventBody::Governance(event)) =
        (&update.body, &applied.body)
    else {
        return Err(Invalid("unexpected publication events"));
    };
    if Hash32::hex(&change.manifest_hash)?.0 != expected
        || manifest_hash(&change.manifest, remaining, ctx)? != expected
    {
        return Err(Invalid("publication manifest mismatch"));
    }
    Ok(event)
}

fn verify_published_module_events<C: FnMut() -> bool>(
    events: &[crate::WorldEvent],
    proposal_id: crate::ProposalId,
    changes: &BoundedModuleChanges<'_>,
    remaining: &mut u64,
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
            || module.role == ModuleRole::Gameplay
            || !same_str(registered_by, changes.author, ctx)?
            || manifest_hash(reg.manifest_json, remaining, ctx)?
                != manifest_hash(module, remaining, ctx)?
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
            || manifest.role == ModuleRole::Gameplay
            || !same_str(upgraded_by, changes.author, ctx)?
            || manifest_hash(upg.manifest_json, remaining, ctx)?
                != manifest_hash(manifest, remaining, ctx)?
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

fn non_storage_scanning_module_id(module_id: &str) -> bool {
    id(module_id) && module_id != crate::M1_STORAGE_POWER_MODULE_ID
}

fn inspect_manifest_entry(value: &serde_json::Value) -> Option<(&str, &str, &str)> {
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
        // Gameplay slot conflict validation requires an unbounded active-registry scan.
        if !matches!(role, "domain" | "body") {
            return None;
        }
    }
    Some((module_id, version, wasm_hash))
}

fn inspect_upgrade_entry(
    value: &serde_json::Value,
) -> Option<(&str, &str, &str, &str, &serde_json::Value)> {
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

fn inspect_activate_entry(value: &serde_json::Value) -> Option<(&str, &str)> {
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

fn inspect_deactivate_entry(value: &serde_json::Value) -> Option<(&str, &str)> {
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

fn validate_module_changes_fields(
    fields: &serde_json::Map<String, serde_json::Value>,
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

fn parse_bounded_module_changes<'a, C: FnMut() -> bool>(
    manifest: &'a crate::Manifest,
    author: &'a str,
    before: &World,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<BoundedModuleChanges<'a>> {
    use serde_json::Value;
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
    }
    if u_len > 0 {
        upgrade
            .try_reserve_exact(u_len)
            .map_err(|_| Invalid("module changes index allocation"))?;
    }
    if a_len > 0 {
        activate
            .try_reserve_exact(a_len)
            .map_err(|_| Invalid("module changes index allocation"))?;
    }
    if d_len > 0 {
        deactivate
            .try_reserve_exact(d_len)
            .map_err(|_| Invalid("module changes index allocation"))?;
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

    // Ensure pre-existing activated targets are non-Gameplay so no unbounded
    // gameplay slot scan could have been required.
    for act in &activate {
        let introduced = register
            .binary_search_by_key(&act.module_id, |e| e.module_id)
            .ok()
            .is_some_and(|i| register[i].version == act.version)
            || upgrade
                .binary_search_by_key(&act.module_id, |e| e.module_id)
                .ok()
                .is_some_and(|i| upgrade[i].to_version == act.version);
        if !introduced {
            let mut key_buf = [0u8; 513];
            let split = act.module_id.len();
            let size = split + 1 + act.version.len();
            key_buf[..split].copy_from_slice(act.module_id.as_bytes());
            key_buf[split] = b'@';
            key_buf[split + 1..size].copy_from_slice(act.version.as_bytes());
            let key = std::str::from_utf8(&key_buf[..size])
                .map_err(|_| Invalid("activation module key"))?;
            lookup(ctx, before.module_registry.records.len(), key.len())?;
            let record = before
                .module_registry
                .records
                .get(key)
                .ok_or(Invalid("historical module unavailable"))?;
            if record.manifest.role == ModuleRole::Gameplay {
                return Err(Invalid(
                    "module changes require a bounded publication projection",
                ));
            }
        }
    }

    Ok(BoundedModuleChanges {
        author,
        register,
        upgrade,
        activate,
        deactivate,
        _fee: Some(fee),
    })
}

// The ordinary change validator can scan gameplay slots and decode historical
// storage components. Admit only bounded non-Gameplay / non-legacy-storage
// module change sets after charging the submitted manifest.
pub(super) fn applied_projection(
    manifest: &crate::Manifest,
) -> Result<Option<impl Serialize + '_>> {
    use serde_json::Value;
    let crate::Manifest { version, content } = manifest;
    let Some(map) = content.as_object() else {
        return Ok(None);
    };
    match map.get("module_changes") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(fields)) if validate_module_changes_fields(fields).is_some() => {
            Ok(Some(AppliedManifest {
                version: *version,
                content: AppliedContent(map),
            }))
        }
        _ => Err(Invalid(
            "module changes require a bounded publication projection",
        )),
    }
}

// Borrow the original values, including any nested module_changes. The
// locked serde_json Map is sorted, so skipping one top-level entry preserves
// the order of Manifest::without_module_changes. Keep its exact wire shape.
#[derive(Serialize)]
struct AppliedManifest<'a> {
    version: u64,
    content: AppliedContent<'a>,
}

struct AppliedContent<'a>(&'a serde_json::Map<String, serde_json::Value>);

impl Serialize for AppliedContent<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        // Only constructed after finding the entry and checking its shape.
        let mut out = serializer.serialize_map(Some(self.0.len() - 1))?;
        for (key, value) in self.0 {
            if key != "module_changes" {
                out.serialize_entry(key, value)?;
            }
        }
        out.end()
    }
}
