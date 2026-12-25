//! World-owned capability catalog and invocation-context projection.
//!
//! Provider turns may observe capabilities, but they must not construct a
//! catalog from request text or a process-local grant cache.  This module
//! derives both DTOs from the live World authorization registry, module
//! declarations, and the current authority/tick binding.

use super::World;
use crate::capability_authorization::CapabilityInvocationContext;
use crate::error::WorldError;
use oasis7_wasm_abi::{
    CapabilityCatalogEntry, CapabilityCatalogSnapshot, CapabilityGrantV2, CapabilityPresenter,
    CapabilitySubject, canonical_hash,
};
use serde_json::Value;

impl World {
    /// Derive the capability catalog and invocation context for one provider
    /// turn.  All subject, audience, grant, module, revocation, and lifetime
    /// fields are read from the live World; the presenter and response nonce
    /// are the only transport inputs.  The first matching command grant and
    /// command declaration are selected in canonical registry order for the
    /// invocation context, while the catalog includes every matching grant.
    pub fn capability_context_for_agent(
        &self,
        agent_id: &str,
        presenter: CapabilityPresenter,
        response_nonce: impl Into<String>,
    ) -> Result<(CapabilityCatalogSnapshot, CapabilityInvocationContext), WorldError> {
        let response_nonce = response_nonce.into();
        let grants =
            self.collect_live_agent_command_grants(agent_id, &presenter, &response_nonce, None)?;
        let first_audience = grants[0].audience.clone();
        if grants.iter().any(|grant| grant.audience != first_audience) {
            return Err(deny("agent capability grants have conflicting audiences"));
        }
        self.build_capability_context_for_audience(
            &grants,
            first_audience,
            presenter,
            response_nonce,
        )
    }

    /// Derive the capability catalog and invocation context scoped to one
    /// explicit active `instance_id` (`CapabilityAudience.target_kind == "module_instance"`),
    /// allowing an agent to hold concurrent live grants across multiple active
    /// instances of the same or different module artifacts without cross-instance
    /// audience interference.
    pub fn capability_context_for_agent_on_instance(
        &self,
        agent_id: &str,
        instance_id: &str,
        presenter: CapabilityPresenter,
        response_nonce: impl Into<String>,
    ) -> Result<(CapabilityCatalogSnapshot, CapabilityInvocationContext), WorldError> {
        if instance_id.trim().is_empty() {
            return Err(deny("capability target instance id is required"));
        }
        let response_nonce = response_nonce.into();
        let grants = self.collect_live_agent_command_grants(
            agent_id,
            &presenter,
            &response_nonce,
            Some(instance_id),
        )?;
        let audience = grants[0].audience.clone();
        if grants.iter().any(|grant| grant.audience != audience) {
            return Err(deny("agent capability grants have conflicting audiences"));
        }
        self.build_capability_context_for_audience(&grants, audience, presenter, response_nonce)
    }

    /// Deterministically project one `(CapabilityCatalogSnapshot, CapabilityInvocationContext)`
    /// per distinct live `CapabilityAudience` for an agent holding grants across
    /// multiple active module instances within the same `(world_id, branch_id, finality_epoch)`.
    pub fn capability_contexts_for_agent(
        &self,
        agent_id: &str,
        presenter: CapabilityPresenter,
        response_nonce_prefix: &str,
    ) -> Result<Vec<(CapabilityCatalogSnapshot, CapabilityInvocationContext)>, WorldError> {
        if response_nonce_prefix.trim().is_empty() {
            return Err(deny("capability response nonce is required"));
        }
        let grants = self.collect_live_agent_command_grants(
            agent_id,
            &presenter,
            response_nonce_prefix,
            None,
        )?;
        let first = &grants[0].audience;
        if grants.iter().any(|grant| {
            grant.audience.world_id != first.world_id
                || grant.audience.branch_id != first.branch_id
                || grant.audience.finality_epoch != first.finality_epoch
        }) {
            return Err(deny(
                "agent capability grants have conflicting world/branch/epoch bindings",
            ));
        }
        let mut grouped: std::collections::BTreeMap<
            (String, Option<String>),
            Vec<CapabilityGrantV2>,
        > = std::collections::BTreeMap::new();
        for grant in grants {
            grouped
                .entry((
                    grant.audience.target_kind.clone(),
                    grant.audience.target_id.clone(),
                ))
                .or_default()
                .push(grant);
        }
        let total = grouped.len();
        let mut contexts = Vec::with_capacity(total);
        for (index, ((_target_kind, target_id), group)) in grouped.into_iter().enumerate() {
            let audience = group[0].audience.clone();
            let nonce = if total == 1 {
                response_nonce_prefix.to_string()
            } else if let Some(ref instance_id) = target_id {
                format!("{response_nonce_prefix}:instance:{instance_id}")
            } else {
                format!("{response_nonce_prefix}:world:{index}")
            };
            contexts.push(self.build_capability_context_for_audience(
                &group,
                audience,
                presenter.clone(),
                nonce,
            )?);
        }
        Ok(contexts)
    }

    fn collect_live_agent_command_grants(
        &self,
        agent_id: &str,
        presenter: &CapabilityPresenter,
        response_nonce: &str,
        filter_instance_id: Option<&str>,
    ) -> Result<Vec<CapabilityGrantV2>, WorldError> {
        if agent_id.trim().is_empty() || !self.state.agents.contains_key(agent_id) {
            return Err(deny("capability subject agent is not live"));
        }
        presenter
            .validate()
            .map_err(|error| deny(format!("capability presenter: {error}")))?;
        if response_nonce.trim().is_empty() {
            return Err(deny("capability response nonce is required"));
        }
        let identity = self
            .current_agent_identity(agent_id)
            .ok_or_else(|| deny("capability subject identity is not installed"))?;

        let mut grants = Vec::new();
        for (grant_id, encoded) in &self.capability_grants_v2 {
            let grant: CapabilityGrantV2 = serde_json::from_value(encoded.clone())
                .map_err(|_| deny("durable capability grant is malformed"))?;
            if grant.grant_id != *grant_id {
                return Err(deny("durable capability grant key does not match grant id"));
            }
            let CapabilitySubject::Agent {
                agent_id: subject_id,
                owner_binding,
                generation,
            } = &grant.subject
            else {
                continue;
            };
            if subject_id != agent_id
                || owner_binding != &identity.owner_binding
                || *generation != identity.generation
            {
                continue;
            }
            if let Some(target_instance_id) = filter_instance_id
                && (grant.audience.target_kind != "module_instance"
                    || grant.audience.target_id.as_deref() != Some(target_instance_id))
            {
                continue;
            }
            grant
                .validate()
                .map_err(|error| deny(format!("capability grant: {error}")))?;
            if !grant
                .body_hash_matches()
                .map_err(|error| deny(format!("capability grant body hash: {error}")))?
                || grant
                    .expected_grant_id()
                    .map_err(|error| deny(format!("capability grant id hash: {error}")))?
                    != grant.grant_id
            {
                return Err(deny("capability grant canonical identity mismatch"));
            }
            if grant.status != "verified"
                || grant.issued_at_tick > self.state.time
                || grant
                    .expires_at_tick
                    .is_none_or(|expires_at| expires_at < self.state.time)
            {
                continue;
            }
            if grant.scope.object_kind != "command"
                || !matches!(grant.scope.operation.as_str(), "execute" | "invoke")
            {
                continue;
            }
            self.verify_issuer(&grant)?;
            self.verify_live_revocation(&grant)?;
            self.verify_parent_chain(&grant)?;
            self.verify_capability_catalog_audience(&grant)?;
            grants.push(grant);
        }
        if grants.is_empty() {
            return Err(deny("no live command capability grant for agent"));
        }
        Ok(grants)
    }

    fn command_declarations_for_audience(
        &self,
        audience: &oasis7_wasm_abi::CapabilityAudience,
    ) -> Vec<oasis7_wasm_abi::ModuleCommandCatalogEntry> {
        if audience.target_kind == "module_instance"
            && let Some(target_id) = audience.target_id.as_deref()
            && let Some(instance) = self.state.module_instances.get(target_id)
            && instance.active
        {
            let record_key = oasis7_wasm_abi::ModuleRegistry::record_key(
                &instance.module_id,
                &instance.module_version,
            );
            if let Some(record) = self.module_registry.records.get(&record_key)
                && record.manifest.module_id == instance.module_id
                && record.manifest.version == instance.module_version
                && record.manifest.wasm_hash == instance.wasm_hash
                && oasis7_wasm_abi::validate_module_command_declarations(
                    &record.manifest.abi_contract.declarations,
                )
                .is_ok()
            {
                let mut entries: Vec<_> = record
                    .manifest
                    .abi_contract
                    .declarations
                    .commands
                    .iter()
                    .map(|declaration| oasis7_wasm_abi::ModuleCommandCatalogEntry {
                        module_id: instance.module_id.clone(),
                        module_version: instance.module_version.clone(),
                        namespace: declaration.namespace.clone(),
                        name: declaration.name.clone(),
                        schema_version: declaration.schema_version,
                        schema_hash: declaration.schema_hash.clone(),
                        max_payload_bytes: declaration.max_payload_bytes,
                    })
                    .collect();
                entries.sort_unstable();
                entries.dedup_by(|left, right| {
                    left.module_id == right.module_id
                        && left.module_version == right.module_version
                        && left.namespace == right.namespace
                        && left.name == right.name
                        && left.schema_version == right.schema_version
                });
                return entries;
            }
            return Vec::new();
        }
        self.module_command_catalog()
    }

    fn build_capability_context_for_audience(
        &self,
        grants: &[CapabilityGrantV2],
        audience: oasis7_wasm_abi::CapabilityAudience,
        presenter: CapabilityPresenter,
        response_nonce: String,
    ) -> Result<(CapabilityCatalogSnapshot, CapabilityInvocationContext), WorldError> {
        let mut entries = Vec::new();
        for command in self.command_declarations_for_audience(&audience) {
            let eligible_grant_ids: Vec<String> = grants
                .iter()
                .filter(|grant| {
                    grant.scope.module_id == command.module_id
                        && grant.scope.module_version == command.module_version
                        && grant.scope.namespace == command.namespace
                        && grant.scope.object_name == command.name
                })
                .map(|grant| grant.grant_id.clone())
                .collect();
            if eligible_grant_ids.is_empty() {
                continue;
            }
            let max_payload_bytes = grants
                .iter()
                .filter(|grant| eligible_grant_ids.contains(&grant.grant_id))
                .filter_map(|grant| grant.scope.max_payload_bytes)
                .min()
                .unwrap_or(command.max_payload_bytes)
                .min(command.max_payload_bytes);
            if max_payload_bytes == 0 {
                continue;
            }
            entries.push(CapabilityCatalogEntry {
                module_id: command.module_id,
                module_version: command.module_version,
                namespace: command.namespace,
                command: command.name,
                schema_version: command.schema_version,
                schema_hash: command.schema_hash,
                max_payload_bytes,
                eligible_grant_ids,
            });
        }
        let selected_entry = entries
            .first()
            .ok_or_else(|| deny("live command grants have no active declaration"))?;
        let selected_grant_id = selected_entry
            .eligible_grant_ids
            .first()
            .cloned()
            .ok_or_else(|| deny("live command declaration has no eligible grant"))?;
        let selected_module_id = selected_entry.module_id.clone();
        let selected_module_version = selected_entry.module_version.clone();
        let module_registry_hash = canonical_hash(&self.module_registry)
            .map_err(|error| deny(format!("module registry hash: {error}")))?;
        let policy_hash = canonical_hash(self.policies())
            .map_err(|error| deny(format!("policy hash: {error}")))?;
        let valid_until_tick = grants
            .iter()
            .filter_map(|grant| grant.expires_at_tick)
            .min()
            .ok_or_else(|| deny("live command grant expiry is missing"))?;
        let catalog = CapabilityCatalogSnapshot {
            snapshot_id: String::new(),
            world_id: audience.world_id.clone(),
            world_head: self
                .journal
                .events
                .last()
                .map(|event| event.id)
                .unwrap_or(0),
            branch_id: audience.branch_id.clone(),
            finality_epoch: audience.finality_epoch,
            logical_tick: self.state.time,
            module_registry_hash,
            policy_hash,
            revocation_epoch: self.capability_revocation_state.epoch,
            subject: grants[0].subject.clone(),
            presenter: presenter.clone(),
            audience,
            entries,
            valid_until_tick,
        };
        let snapshot_id = catalog
            .canonical_hash()
            .map_err(|error| deny(format!("capability catalog hash: {error}")))?;
        let mut catalog = catalog;
        catalog.snapshot_id = snapshot_id.clone();
        catalog
            .validate()
            .map_err(|error| deny(format!("capability catalog: {error}")))?;
        let invocation = CapabilityInvocationContext {
            grant_id: selected_grant_id,
            subject: catalog.subject.clone(),
            presenter,
            audience: catalog.audience.clone(),
            catalog_snapshot_id: snapshot_id,
            module_id: selected_module_id,
            module_version: selected_module_version,
            response_nonce,
        };
        Ok((catalog, invocation))
    }

    /// Persist a provider invocation selected from the live authority view.
    /// This bootstrap/lease boundary never accepts a caller-supplied grant or
    /// subject and publishes no partial context when installation fails.
    pub fn install_capability_invocation_context_for_agent(
        &mut self,
        agent_id: &str,
        presenter: CapabilityPresenter,
        response_nonce: impl Into<String>,
    ) -> Result<CapabilityInvocationContext, WorldError> {
        let (_, invocation) =
            self.capability_context_for_agent(agent_id, presenter, response_nonce)?;
        self.install_capability_invocation_context(invocation.clone())?;
        Ok(invocation)
    }

    /// Persist a provider invocation scoped to one explicit active `instance_id`.
    pub fn install_capability_invocation_context_for_agent_on_instance(
        &mut self,
        agent_id: &str,
        instance_id: &str,
        presenter: CapabilityPresenter,
        response_nonce: impl Into<String>,
    ) -> Result<CapabilityInvocationContext, WorldError> {
        let (_, invocation) = self.capability_context_for_agent_on_instance(
            agent_id,
            instance_id,
            presenter,
            response_nonce,
        )?;
        self.install_capability_invocation_context(invocation.clone())?;
        Ok(invocation)
    }

    pub(crate) fn verify_capability_catalog_audience(
        &self,
        grant: &CapabilityGrantV2,
    ) -> Result<(), WorldError> {
        let audience = &grant.audience;
        match audience.target_kind.as_str() {
            "world" if audience.target_id.is_none() => {
                let mut total_for_module = 0usize;
                let mut active_for_module = 0usize;
                let mut matching_active_hash: Option<&str> = None;
                for instance in self.state.module_instances.values() {
                    if instance.module_id != grant.scope.module_id {
                        continue;
                    }
                    total_for_module += 1;
                    if instance.active {
                        active_for_module += 1;
                        if instance.module_version == grant.scope.module_version {
                            matching_active_hash = Some(instance.wasm_hash.as_str());
                        }
                    }
                }
                if total_for_module > 0 {
                    if active_for_module > 1 {
                        return Err(deny(
                            "world capability audience is ambiguous across multiple active module instances",
                        ));
                    }
                    let Some(expected_hash) = matching_active_hash else {
                        return Err(deny(
                            "world capability audience has no matching active module instance",
                        ));
                    };
                    let key = oasis7_wasm_abi::ModuleRegistry::record_key(
                        &grant.scope.module_id,
                        &grant.scope.module_version,
                    );
                    let valid_record = self.module_registry.records.get(&key).is_some_and(|rec| {
                        rec.manifest.module_id == grant.scope.module_id
                            && rec.manifest.version == grant.scope.module_version
                            && rec.manifest.wasm_hash == expected_hash
                    });
                    if !valid_record {
                        return Err(deny(
                            "world capability audience active instance manifest mismatch",
                        ));
                    }
                }
            }
            "module_instance" => {
                let target_id = audience
                    .target_id
                    .as_deref()
                    .ok_or_else(|| deny("capability module-instance target id is required"))?;
                let live = self
                    .state
                    .module_instances
                    .get(target_id)
                    .is_some_and(|instance| {
                        let key = oasis7_wasm_abi::ModuleRegistry::record_key(
                            &instance.module_id,
                            &instance.module_version,
                        );
                        instance.active
                            && instance.instance_id == target_id
                            && instance.module_id == grant.scope.module_id
                            && instance.module_version == grant.scope.module_version
                            && self.module_registry.records.get(&key).is_some_and(|rec| {
                                rec.manifest.module_id == instance.module_id
                                    && rec.manifest.version == instance.module_version
                                    && rec.manifest.wasm_hash == instance.wasm_hash
                            })
                    });
                if !live {
                    return Err(deny("capability module-instance target is not live"));
                }
            }
            _ => return Err(deny("capability audience target is not live")),
        }
        let authority = self
            .capability_revocation_state
            .authority_records
            .get(&grant.issuer.issuer_id)
            .ok_or_else(|| deny("capability audience authority is not installed"))?;
        if authority.finality_status != "finalized"
            || authority.branch_id != audience.branch_id
            || authority.finality_epoch != audience.finality_epoch
        {
            return Err(deny("capability audience is not bound to live finality"));
        }
        if self.chain_resource_manifest().world_id != "unbound"
            && self.chain_resource_manifest().world_id != audience.world_id
        {
            return Err(deny("capability audience world does not match live world"));
        }
        if let Some(binding) = self.cognition.get("runtime_binding")
            && (binding.get("world_id").and_then(Value::as_str) != Some(audience.world_id.as_str())
                || binding.get("branch_id").and_then(Value::as_str)
                    != Some(audience.branch_id.as_str())
                || binding.get("finality_epoch").and_then(Value::as_u64)
                    != Some(audience.finality_epoch))
        {
            return Err(deny("capability audience conflicts with Runtime binding"));
        }
        if let Some(record) = self.tick_consensus_records().last() {
            let block_hash = record.block.block_hash();
            if record.certificate.block_hash != block_hash || record.certificate.threshold == 0 {
                return Err(deny("capability live finality record is invalid"));
            }
            if let Some(chain_epoch) = record.block.header.chain_epoch
                && chain_epoch < audience.finality_epoch
            {
                return Err(deny("capability finality epoch is ahead of live chain"));
            }
        }
        Ok(())
    }
}

fn deny(reason: impl Into<String>) -> WorldError {
    WorldError::CapabilityAuthorizationDenied {
        reason: reason.into(),
    }
}
