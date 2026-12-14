//! Release decisions read only the selected rows. The frame owns all replay
//! writes and is discarded as a unit on a failed append or budget check.
use super::*;
use crate::world::{
    capability_authorization_command_stage::MaterialTransferEventKind, module_actions::ReviewRead,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_world_state::state::{
    ModuleAdmissionFreeze, ModuleReleaseManifestMappingState, ModuleReleaseRequestState,
};
use std::collections::BTreeSet;

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("native module review")
}
fn add(x: usize, y: usize) -> Result<usize> {
    x.checked_add(y).ok_or_else(invalid)
}
fn mul(x: usize, y: usize) -> Result<usize> {
    x.checked_mul(y).ok_or_else(invalid)
}
fn tree<K, V>(n: usize) -> Result<usize> {
    requested_btree_bytes::<K, V>(n).ok_or_else(invalid)
}

fn participants(action: &Action) -> Result<(&str, Option<&str>, Option<u64>)> {
    Ok(match action {
        Action::ModuleReleaseSubmit {
            requester_agent_id, ..
        } => (requester_agent_id, None, None),
        Action::ModuleReleaseShadow {
            operator_agent_id,
            request_id,
        }
        | Action::ModuleReleaseSubmitAttestation {
            operator_agent_id,
            request_id,
            ..
        } => (operator_agent_id, None, Some(*request_id)),
        Action::ModuleReleaseApproveRole {
            approver_agent_id,
            request_id,
            ..
        } => (approver_agent_id, None, Some(*request_id)),
        Action::ModuleReleaseReject {
            rejector_agent_id,
            request_id,
            ..
        } => (rejector_agent_id, None, Some(*request_id)),
        Action::ModuleReleaseBindRoles {
            operator_agent_id,
            target_agent_id,
            ..
        } => (operator_agent_id, Some(target_agent_id.as_str()), None),
        _ => return Err(invalid()),
    })
}
impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // The latest artifact set, world manifest and all three profile maps
    // can differ from the parent even in a subscription-free batch.
    pub(super) fn review_shadow(
        &self,
        row: &ModuleReleaseRequestState,
        artifact: bool,
        applying: bool,
        graph: usize,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(std::result::Result<String, String>, MemoryReservation)> {
        let state = &self.base.state;
        let edits = &self.transit.industry;
        let module = &row.manifest;
        let changes = &row.profile_changes;
        let current = self.governance.manifest(ctx)?;
        let (registry, storage, paid) =
            self.validation_registry(module, row.activate, None, graph, maximum, ctx)?;
        let key = oasis7_wasm_abi::ModuleRegistry::record_key(&module.module_id, &module.version);
        if !registry.records.contains_key(&key) {
            self.pay_manifest_requirements(module, ctx)?;
        }
        for p in &changes.product_profiles {
            pay_lookup(state.product_profiles.len(), &p.product_id, ctx)?;
            pay_lookup(edits.products.len(), &p.product_id, ctx)?;
        }
        for p in &changes.recipe_profiles {
            pay_lookup(state.recipe_profiles.len(), &p.recipe_id, ctx)?;
            pay_lookup(edits.recipes.len(), &p.recipe_id, ctx)?;
        }
        for p in &changes.factory_profiles {
            pay_lookup(state.factory_profiles.len(), &p.factory_id, ctx)?;
            pay_lookup(edits.factories.len(), &p.factory_id, ctx)?;
        }
        let verb = if applying { "apply" } else { "shadow" };
        let result = crate::World::validate_release_profiles_at(
            changes,
            |k| edits.products.contains_key(k) || state.product_profiles.contains_key(k),
            |k| edits.recipes.contains_key(k) || state.recipe_profiles.contains_key(k),
            |k| edits.factories.contains_key(k) || state.factory_profiles.contains_key(k),
        )
        .map_err(|reason| format!("module release {verb} rejected: {reason}"))
        .and_then(|()| {
            if applying && row.shadow_manifest_hash.is_none(){
                return Err(format!("module release apply rejected: profile-bearing request {} has no reviewed commitment; resubmit and shadow again",row.request_id));
            }
            self.base.evaluate_shadow_at(
                module,
                row.activate,
                changes,
                crate::world::module_actions::ShadowInput {
                    current,
                    registry: &registry,storage:Some(storage),
                    artifact,
                    now: self.clock.time(),
                    admission: &|candidate| {
                        // The outer decision already checked this exact release against the latest freeze.
                        if candidate == module {
                            Ok(())
                        } else {
                            Err(WorldError::JournalMismatch)
                        }
                    },
                },
            )
        });
        Ok((result, paid))
    }

    fn check_latest_battery_positions(
        &self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool> {
        let pending = self
            .commands
            .stage
            .as_ref()
            .ok_or_else(invalid)?
            .pending_reducer_rows();
        let base = &self.base.state.module_states;
        let view = self.modules.view();
        for (id, bytes) in base.iter().chain(pending) {
            pay_lookup(pending.len(), id, ctx)?;
            if pending
                .get(id)
                .is_some_and(|value| !std::ptr::eq(bytes, value))
                || bytes.is_empty()
            {
                continue;
            }
            if id != crate::M1_STORAGE_POWER_MODULE_ID
                && !view
                    .instance(id, ctx)?
                    .is_some_and(|r| r.module_id == crate::M1_STORAGE_POWER_MODULE_ID)
            {
                continue;
            }
            // One CBOR byte can introduce a container. Include a complete
            // small map node per byte, nested values and the position object.
            let scratch = add(8192, mul(2048, bytes.len())?)?;
            if scratch > maximum {
                return Err(invalid());
            }
            ctx.charge_work(mul(64, bytes.len())? as u64, mul(4, scratch)? as u64)?;
            let _source = ctx
                .memory_budget()
                .reserve(scratch, MemoryClass::Ordinary)?;
            if !crate::World::m1_battery_positions_match(bytes, |agent| {
                self.agents
                    .read(agent, ctx)
                    .map(|row| row.map(|a| a.position()))
            })? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub(super) fn pay_manifest_requirements(
        &self,
        module: &oasis7_wasm_abi::ModuleManifest,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        for cap in &module.required_caps {
            pay_lookup(self.base.capability_grants_v2.len(), cap, ctx)?;
            pay_lookup(self.base.capabilities.len(), cap, ctx)?;
            if self.base.capability_grants_v2.contains_key(cap) {
                return Err(invalid());
            }
        }
        Ok(())
    }
    pub(super) fn validation_registry(
        &self,
        module: &oasis7_wasm_abi::ModuleManifest,
        activate: bool,
        previous: Option<&str>,
        graph: usize,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(oasis7_wasm_abi::ModuleRegistry, bool, MemoryReservation)> {
        use super::super::module_read_view::paid_module_record_key;
        let state = &self.base.state;
        let storage = if activate
            && module.module_id == crate::M1_STORAGE_POWER_MODULE_ID
            && module.version == crate::M1_STORAGE_POWER_MODULE_VERSION
        {
            self.check_latest_battery_positions(maximum, ctx)?
        } else {
            true
        };
        let view = self.modules.view();
        let current = self.governance.manifest(ctx)?;
        let mut source = ctx.tick_shadow_source_bytes(current)?;
        if let Some(identity) = module.artifact_identity.as_ref() {
            let signer = &identity.signer_node_id;
            pay_lookup(state.node_identity_bindings.len(), signer, ctx)?;
            if let Some(key) = state.node_identity_bindings.get(signer) {
                source = add(source, key.len())?;
            }
        }
        let count_modes = |m: &oasis7_wasm_abi::ModuleManifest| {
            m.abi_contract
                .gameplay
                .as_ref()
                .map_or(0, |g| g.game_modes.len())
        };
        let mut modes = count_modes(module);
        let mut visit =
            |id: &str, version: &str, ctx: &mut ControlPageContext<'_, C>| -> Result<()> {
                let key = paid_module_record_key(id, version, maximum, ctx)?;
                source = add(source, key.len())?;
                if let Some(record) = view.record(key.as_str(), ctx)? {
                    source = add(
                        add(source, record.registered_by.len())?,
                        ctx.tick_shadow_module_bytes(&record.manifest)?,
                    )?;
                    modes = add(modes, count_modes(&record.manifest))?;
                }
                Ok(())
            };
        visit(&module.module_id, &module.version, ctx)?;
        if let Some(v) = previous {
            visit(&module.module_id, v, ctx)?;
        }
        let mut active = 0;
        let mut iter = view.iter_active(ctx)?;
        while let Some((id, version)) = iter.next(ctx)? {
            visit(id, version, ctx)?;
            active = add(active, 1)?;
        }
        let nodes = add(
            tree::<String, String>(add(active, 1)?)?,
            tree::<(&str, crate::GameplayModuleKind), &str>(modes)?,
        )?;
        // Each mode can search and insert once. Bound all comparisons
        // by the incoming mode length, including common prefixes.
        let probes = mul(
            24,
            (usize::BITS - modes.max(1).leading_zeros() + 2) as usize,
        )?;
        ctx.charge_work(
            mul(modes, probes)? as u64,
            mul(add(source, graph)?, probes)? as u64,
        )?;
        let nodes = add(
            nodes,
            tree::<String, oasis7_wasm_abi::ModuleRecord>(add(active, 2)?)?,
        )?;
        let scratch = add(
            32768,
            add(mul(4, nodes)?, add(mul(32, source)?, mul(96, graph)?)?)?,
        )?;
        if scratch > maximum {
            return Err(invalid());
        }
        ctx.charge_work(4096, mul(32, scratch)? as u64)?;
        let paid = ctx
            .memory_budget()
            .reserve(scratch, MemoryClass::Ordinary)?;
        // Only the addressed versions and live gameplay slots are required.
        // Inactive unrelated records and artifact contents stay borrowed.
        let mut registry = oasis7_wasm_abi::ModuleRegistry::default();
        let mut copy =
            |id: &str, version: &str, ctx: &mut ControlPageContext<'_, C>| -> Result<()> {
                let key = paid_module_record_key(id, version, maximum, ctx)?;
                if let Some(record) = view.record(key.as_str(), ctx)? {
                    registry.records.insert(key.to_string(), record.clone());
                }
                Ok(())
            };
        copy(&module.module_id, &module.version, ctx)?;
        if let Some(v) = previous {
            copy(&module.module_id, v, ctx)?;
        }
        let mut iter = view.iter_active(ctx)?;
        while let Some((id, version)) = iter.next(ctx)? {
            copy(id, version, ctx)?;
            registry.active.insert(id.to_owned(), version.to_owned());
        }
        Ok((registry, storage, paid))
    }
    fn decide_review(
        &self,
        id: u64,
        action: &Action,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(OwnedTickDomainEvent, MemoryReservation, usize)> {
        let (actor, target, key) = participants(action)?;
        let state = &self.base.state;
        let rows = self.modules.review.rows();
        if self
            .modules
            .review_fee
            .as_ref()
            .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        ctx.charge_work(16 * 64 * 12, size_of::<Action>() as u64)?;
        let request = key.and_then(|k| {
            rows.requests
                .get(&k)
                .or_else(|| state.module_release_requests.get(&k))
        });
        let mapping = key.and_then(|k| {
            rows.mappings
                .get(&k)
                .or_else(|| state.module_release_manifest_mappings.get(&k))
        });
        let graph = ctx.tick_review_bytes(action, request, mapping)?;
        let actor_exists = self.agents.read(actor, ctx)?.is_some();
        let target_exists = if let Some(other) = target {
            self.agents.read(other, ctx)?.is_some()
        } else {
            false
        };
        let has = |id: &str| (actor_exists && actor == id) || (target_exists && Some(id) == target);
        let mut trusted = false;
        let mut roles = None;
        let mut nodes = 0;
        match action {
            Action::ModuleReleaseSubmitAttestation { signer_node_id, .. } => {
                let signer = signer_node_id.trim();
                pay_lookup(state.node_identity_bindings.len(), signer, ctx)?;
                trusted = state.node_identity_bindings.contains_key(signer);
            }
            Action::ModuleReleaseApproveRole { role, .. } => {
                pay_lookup(rows.role_bindings.len(), actor, ctx)?;
                pay_lookup(state.module_release_role_bindings.len(), actor, ctx)?;
                roles = rows.role_bindings.get(actor).map_or_else(
                    || state.module_release_role_bindings.get(actor),
                    Option::as_ref,
                );
                if let Some(bound) = roles {
                    pay_lookup(bound.len(), role, ctx)?;
                }
            }
            Action::ModuleReleaseBindRoles {
                roles,
                target_agent_id,
                ..
            } => {
                pay_lookup(rows.role_bindings.len(), target_agent_id, ctx)?;
                pay_lookup(
                    self.modules.review_binding_bytes.len(),
                    target_agent_id,
                    ctx,
                )?;
                nodes = add(
                    tree::<String, Option<BTreeSet<String>>>(1)?,
                    tree::<String, ()>(roles.len())?,
                )?;
            }
            _ => {}
        }
        if target.is_none() {
            nodes = add(
                tree::<u64, ModuleReleaseRequestState>(1)?,
                tree::<u64, ModuleReleaseManifestMappingState>(1)?,
            )?;
        }
        // Split paths for two maps, normalization, event and selected row copies.
        // A freeze lookup key is a JSON tuple (up to six bytes per source byte).
        nodes = add(
            nodes,
            if target.is_some() {
                tree::<String, usize>(1)?
            } else {
                tree::<u64, usize>(1)?
            },
        )?;
        // Keep the outer row nodes and bounded owned graph only. Temporary
        // normalization, diagnostics and event copies do not survive replay.
        let retained = add(1024, add(nodes, mul(4, graph)?)?)?;
        let bytes = add(8192, add(mul(nodes, 2)?, mul(graph, 12)?)?)?;
        if bytes > maximum {
            return Err(invalid());
        }
        ctx.charge_work(1024, mul(128, graph)? as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut artifact = false;
        let mut owner = None;
        let mut freeze = None;
        let mut scope = String::new();
        let mut extra = None;
        let manifest = match action {
            Action::ModuleReleaseSubmit { manifest, .. } => Some(manifest),
            Action::ModuleReleaseShadow { .. } => request.map(|row| &row.manifest),
            _ => None,
        };
        if let Some(manifest) = manifest {
            let view = self.modules.view();
            artifact = view.has_module_artifact(&manifest.wasm_hash, ctx)?;
            owner = view.artifact_owner(&manifest.wasm_hash, ctx)?;
            scope = ModuleAdmissionFreeze::key(
                &manifest.module_id,
                &manifest.version,
                &manifest.wasm_hash,
            );
            freeze = view.admission_freeze(&scope, ctx)?;
            let text = add(
                owner.map_or(0, str::len),
                freeze.map_or(0, |f| f.reason.len()),
            )?;
            let n = mul(16, add(scope.len(), text)?)?;
            if n > maximum {
                return Err(invalid());
            }
            ctx.charge_work(32, n as u64)?;
            extra = Some(ctx.memory_budget().reserve(n, MemoryClass::Ordinary)?);
        }
        let _extra = extra;
        let read = ReviewRead {
            agent: &has,
            artifact: &|_| artifact,
            owner: &|_| owner,
            admission: &|_| match freeze {
                None => Ok(()),
                Some(marker) => Err(WorldError::ModuleChangeInvalid {
                    reason: format!(
                        "module admission frozen: {} scope={} rollback_proposal_id={}",
                        marker.reason, scope, marker.rollback_proposal_id
                    ),
                }),
            },
            bound: &|_, role| roles.is_some_and(|set| set.contains(role)),
            trusted: &|_| trusted,
            request: &|_| request,
            next_id: rows
                .next_request_id
                .unwrap_or(state.next_module_release_request_id),
        };
        let mut shadow_fee = None;
        let event = if let Action::ModuleReleaseShadow {
            operator_agent_id,
            request_id,
        } = action
        {
            read.shadow(id, operator_agent_id, *request_id, |row| {
                let (result, paid) =
                    self.review_shadow(row, artifact, false, graph, maximum, ctx)?;
                shadow_fee = Some(paid);
                Ok::<_, PagedActionError>(result)
            })?
        } else {
            read.decide(id, action).ok_or_else(invalid)?
        };
        Ok((
            ctx.clone_tick_domain_event_graph(&event, maximum)?,
            fee,
            retained,
        ))
    }

    pub(in super::super) fn publish_review<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        self.ensure_tick_journal_stage()?;
        let id = front.original.id;
        let (event, fee, retained) =
            self.contribute(|ctx| self.decide_review(id, &selected.action, maximum, ctx))?;
        if matches!(event.value(), DomainEvent::ActionRejected { .. }) {
            let result = self.publish_industry_denial(front, event, maximum)?;
            return Ok(Some((result, settled.into_origin())));
        }
        let (actor, target, _) = participants(&selected.action)?;
        let result = self.append_review(id, (actor, target), event, fee, retained, maximum)?;
        Ok(Some((result, settled.into_origin())))
    }
    pub(super) fn append_review(
        &mut self,
        id: u64,
        participants: (&str, Option<&str>),
        event: OwnedTickDomainEvent,
        mut fee: MemoryReservation,
        retained: usize,
        maximum: usize,
    ) -> Result<PublishedActionResult> {
        let (actor, target) = participants;
        let now = self.clock.time();
        let activity = self.contribute(|ctx| {
            self.agents.prepare_activity_batch(
                std::iter::once(actor).chain(target),
                now,
                maximum,
                ctx,
            )
        })?;
        self.modules
            .review
            .apply(&self.base.state, event.value(), now, &|id| {
                id == actor || Some(id) == target
            })
            .map_err(|_| invalid())?;
        let replaced = match event.value() {
            DomainEvent::ModuleReleaseRequested { request_id, .. }
            | DomainEvent::ModuleReleaseRoleApproved { request_id, .. }
            | DomainEvent::ModuleReleaseAttested { request_id, .. }
            | DomainEvent::ModuleReleaseApplied { request_id, .. }
            | DomainEvent::ModuleReleaseShadowed { request_id, .. }
            | DomainEvent::ModuleReleaseRejected { request_id, .. } => self
                .modules
                .review_request_bytes
                .insert(*request_id, retained),
            DomainEvent::ModuleReleaseRolesBound {
                target_agent_id, ..
            } => self
                .modules
                .review_binding_bytes
                .insert(target_agent_id.clone(), retained),
            _ => return Err(invalid()),
        };
        let mut row_fee = fee.split(retained).map_err(|_| invalid())?;
        if let Some(old) = &mut self.modules.review_fee {
            if let Some(bytes) = replaced {
                drop(old.split(bytes).map_err(|_| invalid())?);
            }
            old.merge(&mut row_fee).map_err(|_| invalid())?;
        } else {
            self.modules.review_fee = Some(row_fee);
        }
        drop(fee);
        let control = self.control;
        let stage = self.commands.stage.as_mut().ok_or_else(invalid)?;
        let index = stage.private_event_count();
        let cause = CausedBy::Action(id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let materials = &mut self.materials;
        let (event, normalization) = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                let event = ctx.wrap_tick_domain_event(meta, event, maximum)?;
                let normalization = materials.prepare_normalization(maximum, ctx)?;
                Ok::<_, PagedActionError>((event, normalization))
            })
        })?;
        let agents = &mut self.agents;
        let id = stage.append_indexed_material_transfer_using(
            control,
            id,
            event,
            MaterialTransferEventKind::Review,
            None,
            |body| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            },
        )?;
        normalization.apply();
        activity.apply(agents);
        Ok(PublishedActionResult { id, index })
    }
}
