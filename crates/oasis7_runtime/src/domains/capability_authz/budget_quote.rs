//! Authoritative live-World assembly of `OwnerBudgetQuoteViewV1` (`SC32-budgetread`).

use oasis7_agent_api::owner_budget_quote::{
    BudgetAffordabilityV1, CapabilitySubject, OwnerBudgetQuoteDerivationInputV1,
    OwnerBudgetQuoteViewV1, derive_owner_budget_quote_v1,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_wasm_abi::{
    CapabilityCatalogSnapshot, CapabilityGrantV2, ModuleKind, ModuleManifest, ModuleRegistry,
};

use super::World;
use crate::WorldError;
use crate::world::capability_authorization_state::{
    budget_reservation_units, capability_budget_key,
};

type QuoteErr = (&'static str, &'static str);

fn to_reason((code, action): QuoteErr) -> (String, String) {
    (code.to_string(), action.to_string())
}

/// Request for deriving one live-World `OwnerBudgetQuoteViewV1`.
#[derive(Clone, Debug)]
pub struct WorldOwnerBudgetQuoteRequestV1 {
    pub catalog_snapshot_id: String,
    pub subject: CapabilitySubject,
    pub expected_owner_binding: Option<String>,
    pub budget_payer: Option<CapabilitySubject>,
    pub explicit_resource_payer: Option<String>,
    pub grant_id: String,
    pub module_id: String,
    pub module_version: String,
    pub instance_id: Option<String>,
    pub namespace: String,
    pub command: String,
    pub payload_bytes_hint: Option<usize>,
    pub degraded_detail: Option<String>,
}

impl World {
    /// Derive one owner-bound 4-state budget & runtime-fee quote view from live
    /// authoritative `World` state. Unproven governance activation, authority
    /// anchor, subject generation, or payer identity deterministically classifies
    /// as `BudgetAffordabilityV1::Unknown` rather than guessing `Affordable` or `0`.
    pub fn derive_owner_budget_quote(
        &self,
        request: WorldOwnerBudgetQuoteRequestV1,
    ) -> Result<OwnerBudgetQuoteViewV1, WorldError> {
        let state_root = self.current_state_root_hash()?;
        let logical_tick = self.state.time;
        let catalog_snapshot_id = if request.catalog_snapshot_id.trim().is_empty() {
            "unbound_catalog_snapshot".to_string()
        } else {
            request.catalog_snapshot_id.clone()
        };

        let (mut world_id, mut branch_id, mut finality_epoch) = self.fallback_quote_anchor();
        let mut unknown: Option<QuoteErr> =
            self.verify_capability_authorization_root().err().map(|_| {
                (
                    "authorization_root_unproven",
                    "await_authoritative_recovery_verification",
                )
            });

        let resolved_owner_binding = match self.resolve_live_subject_owner_binding(
            &request.subject,
            request.expected_owner_binding.as_deref(),
        ) {
            Ok(binding) => binding,
            Err((err, fallback_binding)) => {
                unknown.get_or_insert(err);
                fallback_binding
            }
        };

        let budget_payer = request
            .budget_payer
            .clone()
            .unwrap_or_else(|| request.subject.clone());
        if budget_payer != request.subject {
            unknown.get_or_insert((
                "budget_payer_subject_mismatch",
                "bind_grant_to_explicit_payer_subject",
            ));
        }

        let parsed_grant = self
            .capability_grants_v2
            .get(&request.grant_id)
            .and_then(|encoded| serde_json::from_value::<CapabilityGrantV2>(encoded.clone()).ok());

        let mut valid_until_tick = 0u64;
        if let Some(ref grant) = parsed_grant {
            if !grant.audience.world_id.trim().is_empty() {
                world_id = grant.audience.world_id.clone();
            }
            if !grant.audience.branch_id.trim().is_empty() {
                branch_id = grant.audience.branch_id.clone();
            }
            finality_epoch = grant.audience.finality_epoch;
            valid_until_tick = grant.expires_at_tick.unwrap_or(0);
            if let Err(err) = self.verify_grant_for_budget_quote(grant, &request) {
                unknown.get_or_insert(err);
            }
        } else {
            unknown.get_or_insert((
                "capability_grant_unproven",
                "refresh_capability_catalog_and_grant",
            ));
        }

        let (manifest_opt, state_key_opt) =
            match self.resolve_manifest_and_state_key_for_quote(parsed_grant.as_ref(), &request) {
                Ok((manifest, state_key)) => (Some(manifest), Some(state_key)),
                Err(err) => {
                    unknown.get_or_insert(err);
                    (None, None)
                }
            };

        let (mut quoted_budget_units, mut quoted_electricity, mut quoted_data) = (0i64, 0i64, 0i64);
        if let (Some(manifest), Some(state_key)) = (manifest_opt, state_key_opt) {
            match self.compute_quoted_upper_bounds(manifest, state_key, &request) {
                Ok(bounds) => (quoted_budget_units, quoted_electricity, quoted_data) = bounds,
                Err(err) => {
                    unknown.get_or_insert(err);
                }
            }
        }

        let remaining_budget_units = (budget_payer == request.subject)
            .then(|| capability_budget_key(&budget_payer, &request.grant_id).ok())
            .flatten()
            .and_then(|key| self.capability_budget_accounts.get(&key))
            .map(|account| account.remaining_units);

        let (resource_payer, remaining_electricity, remaining_data) = self
            .resolve_resource_payer_balances(
                request.explicit_resource_payer,
                manifest_opt,
                &mut unknown,
            );

        let quote = derive_owner_budget_quote_v1(OwnerBudgetQuoteDerivationInputV1 {
            world_id,
            branch_id,
            finality_epoch,
            logical_tick,
            catalog_snapshot_id,
            state_root,
            subject: request.subject,
            owner_binding: resolved_owner_binding,
            budget_payer,
            resource_payer,
            grant_id: request.grant_id,
            module_id: request.module_id,
            module_version: request.module_version,
            instance_id: request.instance_id,
            namespace: request.namespace,
            command: request.command,
            quoted_budget_units,
            remaining_budget_units,
            quoted_electricity,
            remaining_electricity,
            quoted_data,
            remaining_data,
            valid_until_tick,
            unknown_reason: unknown.map(to_reason),
            degraded_detail: request.degraded_detail,
        });
        quote
            .validate()
            .map_err(|reason| WorldError::CapabilityAuthorizationDenied { reason })?;
        Ok(quote)
    }

    /// Derive deterministic `OwnerBudgetQuoteViewV1` entries for every command and
    /// eligible grant advertised in a `CapabilityCatalogSnapshot`.
    pub fn derive_owner_budget_quotes_for_catalog(
        &self,
        catalog: &CapabilityCatalogSnapshot,
        explicit_resource_payer: Option<&str>,
        degraded_detail: Option<&str>,
    ) -> Result<Vec<OwnerBudgetQuoteViewV1>, WorldError> {
        let catalog_hash_ok = catalog
            .canonical_hash()
            .is_ok_and(|expected| expected == catalog.snapshot_id);
        let current_head = self.journal.events.last().map_or(0, |event| event.id);
        let catalog_stale = !catalog_hash_ok
            || catalog.world_head != current_head
            || catalog.logical_tick != self.state.time
            || catalog.revocation_epoch != self.capability_revocation_state.epoch
            || catalog.valid_until_tick < self.state.time;

        let instance_id = (catalog.audience.target_kind == "module_instance")
            .then(|| catalog.audience.target_id.clone())
            .flatten();

        let mut quotes = Vec::new();
        for entry in &catalog.entries {
            for grant_id in &entry.eligible_grant_ids {
                let mut quote = self.derive_owner_budget_quote(WorldOwnerBudgetQuoteRequestV1 {
                    catalog_snapshot_id: catalog.snapshot_id.clone(),
                    subject: catalog.subject.clone(),
                    expected_owner_binding: None,
                    budget_payer: None,
                    explicit_resource_payer: explicit_resource_payer.map(str::to_owned),
                    grant_id: grant_id.clone(),
                    module_id: entry.module_id.clone(),
                    module_version: entry.module_version.clone(),
                    instance_id: instance_id.clone(),
                    namespace: entry.namespace.clone(),
                    command: entry.command.clone(),
                    payload_bytes_hint: Some(entry.max_payload_bytes as usize),
                    degraded_detail: degraded_detail.map(str::to_owned),
                })?;
                if catalog_stale {
                    quote.affordability = BudgetAffordabilityV1::Unknown;
                    quote.reason_code = "catalog_snapshot_unproven_or_stale".to_string();
                    quote.next_action = "refresh_capability_catalog_snapshot".to_string();
                    quote.budget_shortfall_units = 0;
                    quote.electricity_shortfall = 0;
                    quote.data_shortfall = 0;
                    quote.degraded_detail = None;
                    if quote.valid_until_tick < quote.logical_tick {
                        quote.valid_until_tick = 0;
                    }
                } else if quote.valid_until_tick > 0 {
                    quote.valid_until_tick = quote.valid_until_tick.min(catalog.valid_until_tick);
                }
                quote
                    .validate()
                    .map_err(|reason| WorldError::CapabilityAuthorizationDenied { reason })?;
                quotes.push(quote);
            }
        }
        Ok(quotes)
    }

    fn fallback_quote_anchor(&self) -> (String, String, u64) {
        if let Some(record) = self
            .capability_revocation_state
            .authority_records
            .values()
            .next()
        {
            let non_empty = |s: &str, d: &str| {
                if s.trim().is_empty() {
                    d.to_string()
                } else {
                    s.to_string()
                }
            };
            return (
                non_empty(&record.world_id, "unbound"),
                non_empty(&record.branch_id, "main"),
                record.finality_epoch,
            );
        }
        let wid = self.chain_resource_manifest().world_id.as_str();
        let world_id = if wid.trim().is_empty() {
            "unbound"
        } else {
            wid
        };
        (world_id.to_string(), "main".to_string(), 0)
    }

    fn resolve_live_subject_owner_binding(
        &self,
        subject: &CapabilitySubject,
        expected_owner_binding: Option<&str>,
    ) -> Result<String, (QuoteErr, String)> {
        match subject {
            CapabilitySubject::Agent {
                agent_id,
                owner_binding,
                generation,
            } => {
                let fb = if owner_binding.trim().is_empty() {
                    "unproven_owner".to_string()
                } else {
                    owner_binding.clone()
                };
                let Some(cell) = self.state.agents.get(agent_id) else {
                    return Err((
                        (
                            "agent_subject_missing",
                            "refresh_subject_identity_and_catalog",
                        ),
                        fb,
                    ));
                };
                if cell.state.agent_id != *agent_id {
                    return Err((
                        (
                            "agent_subject_registry_mismatch",
                            "refresh_subject_identity_and_catalog",
                        ),
                        fb,
                    ));
                }
                let Some(identity) = self.current_agent_identity(agent_id) else {
                    return Err((
                        (
                            "agent_capability_identity_unbound",
                            "bind_agent_capability_identity",
                        ),
                        fb,
                    ));
                };
                if identity.owner_binding != *owner_binding || identity.generation != *generation {
                    return Err((
                        (
                            "subject_generation_or_owner_unproven",
                            "refresh_subject_identity_and_catalog",
                        ),
                        fb,
                    ));
                }
                if expected_owner_binding.is_some_and(|exp| exp != identity.owner_binding) {
                    return Err((
                        (
                            "subject_owner_binding_mismatch",
                            "refresh_subject_identity_and_catalog",
                        ),
                        fb,
                    ));
                }
                Ok(identity.owner_binding)
            }
            CapabilitySubject::Module {
                module_id,
                module_version,
                instance_id,
            } => {
                let fb = expected_owner_binding
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("module_instance:{instance_id}"));
                let Some(instance) = self.state.module_instances.get(instance_id) else {
                    return Err((
                        (
                            "module_subject_instance_unproven",
                            "refresh_module_instance_activation_view",
                        ),
                        fb,
                    ));
                };
                let key = ModuleRegistry::record_key(module_id, module_version);
                let record_ok = self.module_registry.records.get(&key).is_some_and(|rec| {
                    rec.manifest.module_id == *module_id
                        && rec.manifest.version == *module_version
                        && rec.manifest.wasm_hash == instance.wasm_hash
                });
                if !instance.active
                    || instance.instance_id != *instance_id
                    || instance.module_id != *module_id
                    || instance.module_version != *module_version
                    || !record_ok
                {
                    return Err((
                        (
                            "module_subject_activation_unproven",
                            "refresh_module_instance_activation_view",
                        ),
                        fb,
                    ));
                }
                let owner_binding = self
                    .current_agent_identity(&instance.owner_agent_id)
                    .map(|id| id.owner_binding)
                    .or_else(|| {
                        (!instance.owner_agent_id.trim().is_empty())
                            .then(|| instance.owner_agent_id.clone())
                    })
                    .ok_or_else(|| {
                        (
                            (
                                "module_subject_owner_unproven",
                                "bind_module_instance_owner_identity",
                            ),
                            fb.clone(),
                        )
                    })?;
                if expected_owner_binding.is_some_and(|exp| exp != owner_binding) {
                    return Err((
                        (
                            "module_owner_binding_mismatch",
                            "refresh_module_instance_owner_binding",
                        ),
                        fb,
                    ));
                }
                Ok(owner_binding)
            }
            CapabilitySubject::System { system_id, epoch } => {
                let canonical = format!("system:{system_id}");
                if self
                    .capability_revocation_state
                    .system_identities
                    .get(system_id)
                    != Some(epoch)
                {
                    return Err((
                        (
                            "system_subject_epoch_unproven",
                            "refresh_system_authority_epoch",
                        ),
                        canonical,
                    ));
                }
                if expected_owner_binding.is_some_and(|exp| exp != canonical) {
                    return Err((
                        (
                            "system_owner_binding_mismatch",
                            "refresh_system_authority_epoch",
                        ),
                        canonical,
                    ));
                }
                Ok(canonical)
            }
        }
    }

    fn verify_grant_for_budget_quote(
        &self,
        grant: &CapabilityGrantV2,
        request: &WorldOwnerBudgetQuoteRequestV1,
    ) -> Result<(), QuoteErr> {
        if grant.validate().is_err()
            || !grant.body_hash_matches().unwrap_or(false)
            || grant.expected_grant_id().ok().as_deref() != Some(grant.grant_id.as_str())
            || grant.grant_id != request.grant_id
        {
            return Err((
                "capability_grant_integrity_unproven",
                "reissue_capability_grant",
            ));
        }
        if grant.subject != request.subject {
            return Err((
                "capability_grant_subject_mismatch",
                "refresh_capability_catalog_and_grant",
            ));
        }
        if grant.status != "verified"
            || grant.issued_at_tick > self.state.time
            || grant
                .expires_at_tick
                .is_none_or(|expiry| expiry < self.state.time)
        {
            return Err((
                "capability_grant_expired_or_unverified",
                "reissue_capability_grant",
            ));
        }
        if grant.scope.module_id != request.module_id
            || grant.scope.module_version != request.module_version
            || grant.scope.namespace != request.namespace
            || grant.scope.object_kind != "command"
            || grant.scope.object_name != request.command
            || !matches!(grant.scope.operation.as_str(), "execute" | "invoke")
        {
            return Err((
                "capability_grant_scope_mismatch",
                "request_matching_command_grant",
            ));
        }
        if grant.audience.target_kind == "module_instance" {
            if request.instance_id.is_none() || grant.audience.target_id != request.instance_id {
                return Err((
                    "target_instance_mismatch",
                    "bind_quote_to_exact_module_instance",
                ));
            }
        } else if request.instance_id.is_some() {
            return Err((
                "unexpected_instance_id_for_world_audience",
                "align_quote_target_with_grant_audience",
            ));
        }
        if self.verify_issuer(grant).is_err()
            || self.verify_live_revocation(grant).is_err()
            || self.verify_parent_chain(grant).is_err()
            || self.verify_capability_catalog_audience(grant).is_err()
        {
            return Err((
                "capability_authority_or_epoch_unproven",
                "refresh_governance_authority_and_catalog",
            ));
        }
        Ok(())
    }

    fn resolve_manifest_and_state_key_for_quote<'a>(
        &'a self,
        grant: Option<&CapabilityGrantV2>,
        request: &'a WorldOwnerBudgetQuoteRequestV1,
    ) -> Result<(&'a ModuleManifest, &'a str), QuoteErr> {
        if let Some(ref instance_id) = request.instance_id {
            let target = self
                .resolve_explicit_module_instance_target(instance_id)
                .map_err(|_| {
                    (
                        "target_instance_unproven",
                        "refresh_catalog_and_instance_activation_view",
                    )
                })?;
            if target.module_id != request.module_id
                || target.manifest.version != request.module_version
            {
                return Err((
                    "target_instance_unproven",
                    "refresh_catalog_and_instance_activation_view",
                ));
            }
            return Ok((target.manifest, target.state_key));
        }
        if grant.is_some_and(|g| g.audience.target_kind == "module_instance") {
            return Err((
                "target_instance_required",
                "bind_quote_to_exact_module_instance",
            ));
        }
        let target = self
            .resolve_legacy_module_command_target(&request.module_id)
            .map_err(|_| ("target_module_not_active", "refresh_module_registry_view"))?;
        if target.manifest.version != request.module_version {
            return Err((
                "target_module_version_mismatch",
                "refresh_module_registry_view",
            ));
        }
        Ok((target.manifest, target.state_key))
    }

    fn compute_quoted_upper_bounds(
        &self,
        manifest: &ModuleManifest,
        state_key: &str,
        request: &WorldOwnerBudgetQuoteRequestV1,
    ) -> Result<(i64, i64, i64), QuoteErr> {
        let declaration = manifest
            .abi_contract
            .declarations
            .commands
            .iter()
            .find(|decl| decl.namespace == request.namespace && decl.name == request.command)
            .ok_or((
                "command_declaration_unproven",
                "refresh_module_command_declarations",
            ))?;
        let decl_max = usize::try_from(declaration.max_payload_bytes).map_err(|_| {
            (
                "command_payload_bound_overflow",
                "inspect_module_manifest_limits",
            )
        })?;
        let payload_len = match request.payload_bytes_hint {
            Some(hint) if hint > decl_max => {
                return Err((
                    "command_payload_exceeds_declaration_bound",
                    "shrink_command_payload_within_envelope_bound",
                ));
            }
            Some(hint) => hint,
            None => decl_max,
        };
        let quoted_budget_units =
            budget_reservation_units(payload_len, &manifest.limits).map_err(|_| {
                (
                    "capability_budget_quote_overflow",
                    "inspect_module_manifest_limits",
                )
            })?;
        let envelope = oasis7_wasm_abi::ModuleCommandEnvelope {
            namespace: declaration.namespace.clone(),
            name: declaration.name.clone(),
            schema_version: declaration.schema_version,
            schema_hash: declaration.schema_hash.clone(),
            encoding: "cbor".to_string(),
            payload: vec![0u8; payload_len],
        };
        let state = (manifest.kind == ModuleKind::Reducer).then(|| {
            self.state
                .module_states
                .get(state_key)
                .cloned()
                .unwrap_or_default()
        });
        let (_trace_id, input_bytes) = self
            .encode_trusted_module_call_input_bytes_for_envelope(
                state,
                manifest,
                &envelope,
                "budget-quote",
                &request.subject,
            )
            .map_err(|_| {
                (
                    "module_call_input_quote_encoding_failed",
                    "inspect_module_manifest",
                )
            })?;
        let fee_bounds = oasis7_runtime_kernel::world::incremental_module_fee::upper_bound(
            &manifest.limits,
            input_bytes.len() as u64,
        );
        Ok((
            quoted_budget_units,
            fee_bounds.electricity,
            fee_bounds.compute,
        ))
    }

    fn resolve_resource_payer_balances(
        &self,
        explicit_resource_payer: Option<String>,
        manifest_opt: Option<&ModuleManifest>,
        unknown: &mut Option<QuoteErr>,
    ) -> (Option<String>, Option<i64>, Option<i64>) {
        if let Some(explicit_payer) = explicit_resource_payer {
            if let Some(cell) = self.state.agents.get(&explicit_payer) {
                return (
                    Some(explicit_payer),
                    Some(cell.state.resources.get(ResourceKind::Electricity)),
                    Some(cell.state.resources.get(ResourceKind::Data)),
                );
            }
            unknown.get_or_insert((
                "explicit_resource_payer_unproven",
                "verify_resource_payer_agent_identity",
            ));
            return (Some(explicit_payer), None, None);
        }
        let Some(manifest) = manifest_opt else {
            return (None, None, None);
        };
        let Some(owner_id) = self.state.module_artifact_owners.get(&manifest.wasm_hash) else {
            return (None, None, None);
        };
        let Some(cell) = self.state.agents.get(owner_id) else {
            unknown.get_or_insert((
                "artifact_owner_payer_unproven",
                "verify_module_artifact_owner_agent",
            ));
            return (Some(owner_id.clone()), None, None);
        };
        (
            Some(owner_id.clone()),
            Some(cell.state.resources.get(ResourceKind::Electricity)),
            Some(cell.state.resources.get(ResourceKind::Data)),
        )
    }
}
