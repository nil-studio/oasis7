//! Shared ordered live-command validation for the Hot and paid consumers.
use super::*;
impl World {
    pub(in crate::world) fn validate_trusted_command_inputs_with_work<
        K: crate::world::paged_actions::commands::authorization::input::CommandInputWork,
    >(
        &self,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        staged_context: Option<&(String, oasis7_agent_api::CapabilityInvocationContext)>,
        work: &mut K,
    ) -> Result<CommandPreflight<'_>, K::Error> {
        self.validate_trusted_command_inputs_in_view(
            &crate::world::paged_actions::commands::authorization::read_view::CommandReadView::base(
                self,
            ),
            grant,
            catalog,
            response,
            staged_context,
            work,
        )
    }

    pub(in crate::world) fn validate_trusted_command_inputs_in_view<
        K: crate::world::paged_actions::commands::authorization::input::CommandInputWork,
    >(
        &self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        staged_context: Option<&(String, oasis7_agent_api::CapabilityInvocationContext)>,
        work: &mut K,
    ) -> Result<CommandPreflight<'_>, K::Error> {
        work.grant_shape(grant)?;
        if !work.grant_hashes(grant)? {
            return Err(work.denied("grant canonical body hash or id mismatch"));
        }
        work.root(view)?;
        work.catalog_shape(catalog)?;
        work.response_shape(response)?;
        let catalog_hash = work.catalog_hash(catalog)?;
        work.compare(&[&catalog.snapshot_id, &catalog_hash], 1)?;
        if catalog.snapshot_id != catalog_hash {
            return Err(work.denied("catalog snapshot id is not its canonical hash"));
        }
        if !work.matches_catalog(response, catalog)? {
            return Err(work.denied("response does not match catalog snapshot"));
        }
        work.invocation(view, grant, catalog, response, staged_context)?;
        if grant.issued_at_tick > self.state.time {
            return Err(work.denied("grant is not issued at the current logical tick"));
        }
        let request_hash = work.request_hash(response)?;
        let nonce_key_hash = work.nonce_key(grant, &response.response_nonce)?;
        for count in view.nonce_reads().into_iter().flatten() {
            work.lookup(count, &nonce_key_hash)?;
        }
        if let Some(record) = view.nonce(&nonce_key_hash) {
            work.compare(&[&record.request_hash, &request_hash], 1)?;
            if record.request_hash != request_hash {
                return Err(work.nonce_conflict(
                    nonce_key_hash,
                    &record.request_hash,
                    request_hash,
                ));
            }
            if let Some(receipt_id) = &record.committed_receipt_id {
                for count in view.audit_reads().into_iter().flatten() {
                    work.lookup(count, receipt_id)?;
                }
                if let Some(receipt) = view.audit(receipt_id) {
                    return Ok(CommandPreflight::Idempotent(Box::new(
                        work.idempotent(view, receipt_id, receipt)?,
                    )));
                }
            }
            return Err(work.denied("committed nonce has no durable receipt"));
        }

        // A committed nonce may have been moved to the authenticated archive.
        // Treat an unavailable archive as an error; never rerun its module call.
        if self.state.retained_history_root.is_some()
            && let Some(receipt) = work.retained_nonce(self, &nonce_key_hash, &request_hash)?
        {
            return Ok(CommandPreflight::Idempotent(Box::new(receipt)));
        }
        work.compare(&[&grant.status, "verified"], 1)?;

        if grant.status != "verified" {
            return Err(work.denied("grant is not finalized and verified"));
        }
        if grant.expires_at_tick.is_none() {
            return Err(work.denied("grant lifetime is not currently valid"));
        }
        if grant
            .expires_at_tick
            .is_some_and(|expiry| self.state.time > expiry)
        {
            return Err(work.denied("grant expired"));
        }
        work.bindings(grant, catalog, response)?;
        if !crate::world::capability_authorization_events::audience_matches(
            grant,
            &catalog.audience,
        ) || grant.audience != response.audience
            || catalog.audience != response.audience
            || catalog.subject != response.subject
            || grant.subject != response.subject
            || catalog.presenter != response.presenter
        {
            return Err(work.denied("subject, presenter, or audience mismatch"));
        }
        work.compare(
            &[
                response.provider_id.as_deref().unwrap_or_default(),
                &response.presenter.presenter_id,
            ],
            1,
        )?;
        if response.provider_id.as_deref() != Some(response.presenter.presenter_id.as_str()) {
            return Err(work.denied("provider identity is not the presented presenter"));
        }
        work.audience(self, grant, catalog, response)?;

        work.authority(view, grant)?;

        let (manifest, state_key) = work.target_manifest_and_state_key(
            self,
            &grant.audience,
            response.selected_entry.module_id.as_str(),
            "active module",
        )?;
        work.compare(
            &[
                &manifest.version,
                &response.selected_entry.module_version,
                &manifest.module_id,
                &grant.scope.module_id,
                &grant.scope.module_version,
            ],
            2,
        )?;
        if manifest.version != response.selected_entry.module_version
            || manifest.module_id != grant.scope.module_id
            || manifest.version != grant.scope.module_version
        {
            return Err(work.denied("module identity or active version mismatch"));
        }
        work.declarations(&manifest.abi_contract.declarations)?;
        work.envelope(&response.envelope, &manifest.abi_contract.declarations)?;
        let entry = &response.selected_entry;
        work.compare(
            &[
                &entry.module_id,
                &manifest.module_id,
                &entry.module_version,
                &manifest.version,
                &entry.namespace,
                &response.envelope.namespace,
                &entry.command,
                &response.envelope.name,
                &entry.schema_hash,
                &response.envelope.schema_hash,
            ],
            1,
        )?;
        if entry.module_id != manifest.module_id
            || entry.module_version != manifest.version
            || entry.namespace != response.envelope.namespace
            || entry.command != response.envelope.name
            || entry.schema_version != response.envelope.schema_version
            || entry.schema_hash != response.envelope.schema_hash
        {
            return Err(work.denied("selected declaration or envelope mismatch"));
        }
        work.search(
            manifest.abi_contract.declarations.commands.len(),
            &[&entry.namespace, &entry.command, &entry.schema_hash],
        )?;
        let declaration = manifest
            .abi_contract
            .declarations
            .commands
            .iter()
            .find(|decl| {
                decl.namespace == entry.namespace
                    && decl.name == entry.command
                    && decl.schema_version == entry.schema_version
                    && decl.schema_hash == entry.schema_hash
            })
            .ok_or_else(|| work.denied("selected declaration is not active"))?;
        if entry.max_payload_bytes != declaration.max_payload_bytes {
            return Err(work.denied("catalog payload bound does not match active declaration"));
        }
        work.subject(self, &grant.subject, manifest)?;
        if !work.scope(grant, entry, response.envelope.payload.as_slice())? {
            return Err(work.denied("grant scope does not exactly authorize command"));
        }
        work.search(
            catalog.entries.len(),
            &[
                &entry.module_id,
                &entry.module_version,
                &entry.namespace,
                &entry.command,
                &entry.schema_hash,
            ],
        )?;
        let catalog_entry = catalog
            .entries
            .iter()
            .find(|candidate| {
                candidate.module_id == entry.module_id
                    && candidate.module_version == entry.module_version
                    && candidate.namespace == entry.namespace
                    && candidate.command == entry.command
                    && candidate.schema_version == entry.schema_version
                    && candidate.schema_hash == entry.schema_hash
                    && candidate.max_payload_bytes == entry.max_payload_bytes
            })
            .ok_or_else(|| {
                work.denied("selected catalog entry is not present in the live catalog")
            })?;
        work.search(catalog_entry.eligible_grant_ids.len(), &[&grant.grant_id])?;
        if catalog_entry.eligible_grant_ids.is_empty()
            || !catalog_entry
                .eligible_grant_ids
                .iter()
                .any(|id| id == &grant.grant_id)
        {
            return Err(work.denied("grant is not eligible for selected catalog entry"));
        }
        work.freshness(view, catalog, manifest)?;
        work.immutable(view, grant)?;
        let state_hash_before = work.state_hash(view)?;
        let world_head_before = view.head;
        let budget_key = work.budget_key(grant)?;
        for count in view.budget_reads().into_iter().flatten() {
            work.lookup(count, &budget_key)?;
        }
        let budget_account = view
            .budget(&budget_key)
            .ok_or_else(|| work.denied("capability budget account is not available"))?;
        let budget_before = budget_account.remaining_units;
        let budget_before_spent = budget_account.spent_units;
        let reservation_units =
            work.reservation(response.envelope.payload.len(), &manifest.limits)?;
        if budget_before < reservation_units {
            return Err(work.denied("capability budget is insufficient before sandbox"));
        }
        Ok(CommandPreflight::Execute(CommandValidation {
            manifest,
            state_key,
            request_hash,
            nonce_key_hash,
            state_hash_before,
            world_head_before,
            budget_key,
            budget_before,
            budget_before_spent,
            reservation_units,
        }))
    }

    pub(in crate::world) fn verify_invocation_context_with_input_work<
        K: crate::world::paged_actions::commands::authorization::input::CommandInputWork,
    >(
        &self,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        staged_context: Option<(&str, &oasis7_agent_api::CapabilityInvocationContext)>,
        work: &mut K,
    ) -> Result<(), K::Error> {
        self.verify_invocation_context_in_view(
            &crate::world::paged_actions::commands::authorization::read_view::CommandReadView::base(
                self,
            ),
            grant,
            catalog,
            response,
            staged_context,
            work,
        )
    }

    pub(in crate::world) fn verify_invocation_context_in_view<
        K: crate::world::paged_actions::commands::authorization::input::CommandInputWork,
    >(
        &self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        staged_context: Option<(&str, &oasis7_agent_api::CapabilityInvocationContext)>,
        work: &mut K,
    ) -> Result<(), K::Error> {
        let key = work.context_key(&grant.grant_id, &response.response_nonce)?;
        for count in view.context_reads().into_iter().flatten() {
            work.lookup(count, &key)?;
        }
        let mut hot_context = view.context(&key);
        if hot_context.is_none()
            && let Some((staged_key, value)) = staged_context
        {
            work.compare(&[staged_key, &key], 1)?;
            if staged_key == key {
                hot_context = Some(value);
            }
        }
        if hot_context.is_none() {
            for count in view.context_reads().into_iter().flatten() {
                work.lookup(count, &grant.grant_id)?;
            }
            hot_context = view.context(&grant.grant_id);
        }
        let retained_context;
        let context = if let Some(context) = hot_context {
            context
        } else if self.state.retained_history_root.is_some() {
            let nonce_key = work.nonce_key(grant, &response.response_nonce)?;
            retained_context = work
                .retained_context(self, &nonce_key)?
                .ok_or_else(|| work.denied("trusted host invocation context is not bound"))?;
            &retained_context
        } else {
            return Err(work.denied("trusted host invocation context is not bound"));
        };
        work.context_fields(context, grant, catalog, response)?;
        if context.grant_id != grant.grant_id
            || context.subject != grant.subject
            || context.subject != catalog.subject
            || context.subject != response.subject
            || context.presenter != catalog.presenter
            || context.presenter != response.presenter
            || context.audience != grant.audience
            || context.audience != catalog.audience
            || context.audience != response.audience
            || context.catalog_snapshot_id != catalog.snapshot_id
            || context.module_id != response.selected_entry.module_id
            || context.module_version != response.selected_entry.module_version
            || context.response_nonce != response.response_nonce
        {
            return Err(work.denied("invocation fields do not match trusted host context"));
        }
        Ok(())
    }

    pub(in crate::world) fn verify_live_authorization_with_input_work<
        K: crate::world::paged_actions::commands::authorization::input::CommandInputWork,
    >(
        &self,
        inputs: crate::world::paged_actions::commands::authorization::input::CommandLiveInputs<'_>,
        work: &mut K,
    ) -> Result<(), K::Error> {
        self.verify_live_authorization_in_view(
            &crate::world::paged_actions::commands::authorization::read_view::CommandReadView::base(
                self,
            ),
            inputs,
            work,
        )
    }

    pub(in crate::world) fn verify_live_authorization_in_view<
        K: crate::world::paged_actions::commands::authorization::input::CommandInputWork,
    >(
        &self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        inputs: crate::world::paged_actions::commands::authorization::input::CommandLiveInputs<'_>,
        work: &mut K,
    ) -> Result<(), K::Error> {
        let crate::world::paged_actions::commands::authorization::input::CommandLiveInputs {
            grant,
            catalog,
            response,
            manifest,
            state_key,
            world_head_before,
            staged_context,
        } = inputs;
        work.root(view)?;
        if view.head < world_head_before {
            return Err(work.denied("staged world head moved backwards"));
        }
        if self.state.time > catalog.valid_until_tick {
            return Err(work.denied("catalog expired before commit"));
        }
        let catalog_hash = work.catalog_hash(catalog)?;
        work.compare(&[&catalog.snapshot_id, &catalog_hash], 1)?;
        if catalog.snapshot_id != catalog_hash || !work.matches_catalog(response, catalog)? {
            return Err(work.denied("catalog or response changed before commit"));
        }
        let registry_hash = work.hash_data(&self.module_registry, "module registry hash")?;
        let policy_hash = work.hash_data(&self.policies, "policy hash")?;
        work.compare(
            &[
                &catalog.module_registry_hash,
                &registry_hash,
                &catalog.policy_hash,
                &policy_hash,
            ],
            1,
        )?;
        if catalog.module_registry_hash != registry_hash
            || catalog.policy_hash != policy_hash
            || catalog.revocation_epoch != self.capability_revocation_state.epoch
        {
            return Err(work.denied("live authorization changed before commit"));
        }
        work.audience(self, grant, catalog, response)?;
        if manifest.module_id != response.selected_entry.module_id
            || manifest.version != response.selected_entry.module_version
        {
            return Err(work.denied("active module changed before commit"));
        }
        let (active_manifest, active_state_key) = work.target_manifest_and_state_key(
            self,
            &grant.audience,
            manifest.module_id.as_str(),
            "active module changed before commit",
        )?;
        work.compare(&[active_state_key, state_key], 1)?;
        work.manifest_equal(active_manifest, manifest)?;
        if active_manifest != manifest || active_state_key != state_key {
            return Err(work.denied("active module manifest changed before commit"));
        }
        if grant.status != "verified" {
            return Err(work.denied("grant status changed before commit"));
        }
        work.invocation_parts(view, grant, catalog, response, staged_context)?;
        work.authority(view, grant)
    }

    pub(in crate::world) fn verify_catalog_freshness_with_input_work<
        K: crate::world::paged_actions::commands::authorization::input::CommandInputWork,
    >(
        &self,
        catalog: &CapabilityCatalogSnapshot,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        head: u64,
        work: &mut K,
    ) -> Result<(), K::Error> {
        if catalog.world_head != head
            || catalog.logical_tick != self.state.time
            || self.state.time > catalog.valid_until_tick
        {
            return Err(work.denied("catalog is stale"));
        }
        let registry_hash = work.hash_data(&self.module_registry, "module registry hash")?;
        let policy_hash = work.hash_data(&self.policies, "policy hash")?;
        work.compare(
            &[
                &catalog.module_registry_hash,
                &registry_hash,
                &catalog.policy_hash,
                &policy_hash,
            ],
            1,
        )?;
        if catalog.module_registry_hash != registry_hash || catalog.policy_hash != policy_hash {
            return Err(work.denied("catalog registry or policy hash is stale"));
        }
        if catalog.revocation_epoch != self.capability_revocation_state.epoch {
            return Err(work.denied("catalog revocation or subject binding is stale"));
        }
        work.catalog_declarations(&manifest.abi_contract.declarations, catalog)?;
        if !manifest
            .abi_contract
            .declarations
            .commands
            .iter()
            .any(|decl| {
                catalog.entries.iter().any(|entry| {
                    decl.namespace == entry.namespace
                        && decl.name == entry.command
                        && decl.schema_version == entry.schema_version
                        && decl.schema_hash == entry.schema_hash
                })
            })
        {
            return Err(work.denied("catalog declaration is not active"));
        }
        Ok(())
    }
}
