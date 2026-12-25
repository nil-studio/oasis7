//! Operations of the original ordered command preflight, with no Hot fallback
//! for an implementation that has not supplied a concrete operation.
use crate::world::World;
use crate::world::capability_authorization::deny;
use crate::world::capability_authorization_state::{
    budget_reservation_units, capability_budget_key,
};
use crate::world::paged_actions::commands::authorization::read_view::CommandReadView;
use crate::{CapabilityAuthorizationAuditReceipt, WorldError};
use oasis7_wasm_abi::{
    AgentCommandResponse, CapabilityCatalogSnapshot, CapabilityGrantV2, canonical_hash,
    validate_module_command_declarations, validate_module_command_envelope,
};
use oasis7_wasm_abi::{
    CapabilitySubject, ModuleCommandEnvelope, ModuleLimits, ModuleManifest,
    ModuleSchemaDeclarations,
};
pub(in crate::world) trait CommandInputWork {
    type Error;
    fn hash_data<T: serde::Serialize>(
        &mut self,
        value: &T,
        label: &'static str,
    ) -> Result<String, Self::Error>;
    fn context_key(&mut self, grant_id: &str, nonce: &str) -> Result<String, Self::Error>;
    fn retained_context(
        &mut self,
        world: &World,
        key: &str,
    ) -> Result<Option<oasis7_agent_api::CapabilityInvocationContext>, Self::Error>;
    fn context_fields(
        &mut self,
        context: &oasis7_agent_api::CapabilityInvocationContext,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
    ) -> Result<(), Self::Error>;
    fn manifest_equal(&mut self, a: &ModuleManifest, b: &ModuleManifest)
    -> Result<(), Self::Error>;
    fn catalog_declarations(
        &mut self,
        d: &ModuleSchemaDeclarations,
        c: &CapabilityCatalogSnapshot,
    ) -> Result<(), Self::Error>;
    fn invocation_parts(
        &mut self,
        view: &CommandReadView<'_>,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
        s: Option<(&str, &oasis7_agent_api::CapabilityInvocationContext)>,
    ) -> Result<(), Self::Error>;
    fn denied(&mut self, message: &'static str) -> Self::Error;
    fn grant_shape(&mut self, grant: &CapabilityGrantV2) -> Result<(), Self::Error>;
    fn grant_hashes(&mut self, grant: &CapabilityGrantV2) -> Result<bool, Self::Error>;
    fn root(&mut self, view: &CommandReadView<'_>) -> Result<(), Self::Error>;
    fn catalog_shape(&mut self, value: &CapabilityCatalogSnapshot) -> Result<(), Self::Error>;
    fn response_shape(&mut self, value: &AgentCommandResponse) -> Result<(), Self::Error>;
    fn catalog_hash(&mut self, value: &CapabilityCatalogSnapshot) -> Result<String, Self::Error>;
    fn matches_catalog(
        &mut self,
        response: &AgentCommandResponse,
        catalog: &CapabilityCatalogSnapshot,
    ) -> Result<bool, Self::Error>;
    fn invocation(
        &mut self,
        view: &CommandReadView<'_>,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        staged: Option<&(String, oasis7_agent_api::CapabilityInvocationContext)>,
    ) -> Result<(), Self::Error>;
    fn request_hash(&mut self, response: &AgentCommandResponse) -> Result<String, Self::Error>;
    fn nonce_key(&mut self, grant: &CapabilityGrantV2, nonce: &str) -> Result<String, Self::Error>;
    fn lookup(&mut self, count: usize, key: &str) -> Result<(), Self::Error>;
    fn compare(&mut self, values: &[&str], passes: u64) -> Result<(), Self::Error>;
    fn nonce_conflict(&mut self, key: String, committed: &str, supplied: String) -> Self::Error;
    fn idempotent(
        &mut self,
        view: &CommandReadView<'_>,
        key: &str,
        value: &CapabilityAuthorizationAuditReceipt,
    ) -> Result<CapabilityAuthorizationAuditReceipt, Self::Error>;
    fn retained_nonce(
        &mut self,
        world: &World,
        key: &str,
        request: &str,
    ) -> Result<Option<CapabilityAuthorizationAuditReceipt>, Self::Error>;
    fn bindings(
        &mut self,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
    ) -> Result<(), Self::Error>;
    fn audience(
        &mut self,
        world: &World,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
    ) -> Result<(), Self::Error>;
    fn authority(
        &mut self,
        view: &CommandReadView<'_>,
        grant: &CapabilityGrantV2,
    ) -> Result<(), Self::Error>;
    fn manifest<'w>(
        &mut self,
        world: &'w World,
        id: &str,
        label: &'static str,
    ) -> Result<&'w ModuleManifest, Self::Error>;
    fn target_manifest_and_state_key<'w>(
        &mut self,
        world: &'w World,
        audience: &oasis7_wasm_abi::CapabilityAudience,
        module_id: &str,
        label: &'static str,
    ) -> Result<(&'w ModuleManifest, &'w str), Self::Error>;
    fn declarations(&mut self, value: &ModuleSchemaDeclarations) -> Result<(), Self::Error>;
    fn envelope(
        &mut self,
        value: &ModuleCommandEnvelope,
        declarations: &ModuleSchemaDeclarations,
    ) -> Result<(), Self::Error>;
    fn search(&mut self, count: usize, query: &[&str]) -> Result<(), Self::Error>;
    fn subject(
        &mut self,
        world: &World,
        subject: &CapabilitySubject,
        manifest: &ModuleManifest,
    ) -> Result<(), Self::Error>;
    fn scope(
        &mut self,
        grant: &CapabilityGrantV2,
        entry: &oasis7_wasm_abi::CapabilityCatalogEntry,
        bytes: &[u8],
    ) -> Result<bool, Self::Error>;
    fn freshness(
        &mut self,
        view: &CommandReadView<'_>,
        catalog: &CapabilityCatalogSnapshot,
        manifest: &ModuleManifest,
    ) -> Result<(), Self::Error>;
    fn immutable(
        &mut self,
        view: &CommandReadView<'_>,
        grant: &CapabilityGrantV2,
    ) -> Result<(), Self::Error>;
    fn state_hash(&mut self, view: &CommandReadView<'_>) -> Result<String, Self::Error>;
    fn budget_key(&mut self, grant: &CapabilityGrantV2) -> Result<String, Self::Error>;
    fn reservation(&mut self, bytes: usize, limits: &ModuleLimits) -> Result<i64, Self::Error>;
}
pub(in crate::world) struct HotInputWork<'a, F> {
    pub(in crate::world) root: &'a mut F,
}
impl<F: FnMut(&World) -> Result<(), WorldError>> CommandInputWork for HotInputWork<'_, F> {
    type Error = WorldError;
    fn hash_data<T: serde::Serialize>(
        &mut self,
        value: &T,
        label: &'static str,
    ) -> Result<String, WorldError> {
        canonical_hash(value).map_err(|error| deny(format!("{label}: {error}")))
    }
    fn context_key(&mut self, grant_id: &str, nonce: &str) -> Result<String, WorldError> {
        crate::world::capability_authorization_events::capability_invocation_context_key_for_values(
            grant_id, nonce,
        )
    }
    fn retained_context(
        &mut self,
        world: &World,
        key: &str,
    ) -> Result<Option<oasis7_agent_api::CapabilityInvocationContext>, WorldError> {
        Ok(world.read_retained_capability_invocation_context(key)?)
    }
    fn context_fields(
        &mut self,
        _: &oasis7_agent_api::CapabilityInvocationContext,
        _: &CapabilityGrantV2,
        _: &CapabilityCatalogSnapshot,
        _: &AgentCommandResponse,
    ) -> Result<(), WorldError> {
        Ok(())
    }
    fn manifest_equal(&mut self, _: &ModuleManifest, _: &ModuleManifest) -> Result<(), WorldError> {
        Ok(())
    }
    fn catalog_declarations(
        &mut self,
        _: &ModuleSchemaDeclarations,
        _: &CapabilityCatalogSnapshot,
    ) -> Result<(), WorldError> {
        Ok(())
    }
    fn invocation_parts(
        &mut self,
        view: &CommandReadView<'_>,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
        s: Option<(&str, &oasis7_agent_api::CapabilityInvocationContext)>,
    ) -> Result<(), WorldError> {
        view.base
            .verify_invocation_context_in_view(view, g, c, r, s, self)
    }
    fn denied(&mut self, s: &'static str) -> WorldError {
        deny(s)
    }
    fn grant_shape(&mut self, g: &CapabilityGrantV2) -> Result<(), WorldError> {
        g.validate()
            .map_err(|e| deny(format!("grant validation: {e}")))
    }
    fn grant_hashes(&mut self, g: &CapabilityGrantV2) -> Result<bool, WorldError> {
        Ok(g.body_hash_matches()
            .map_err(|e| deny(format!("grant body hash: {e}")))?
            && g.expected_grant_id()
                .map_err(|e| deny(format!("grant id hash: {e}")))?
                == g.grant_id)
    }
    fn root(&mut self, view: &CommandReadView<'_>) -> Result<(), WorldError> {
        (self.root)(view.base)
    }
    fn catalog_shape(&mut self, v: &CapabilityCatalogSnapshot) -> Result<(), WorldError> {
        v.validate()
            .map_err(|e| deny(format!("catalog validation: {e}")))
    }
    fn response_shape(&mut self, v: &AgentCommandResponse) -> Result<(), WorldError> {
        v.validate()
            .map_err(|e| deny(format!("response validation: {e}")))
    }
    fn catalog_hash(&mut self, v: &CapabilityCatalogSnapshot) -> Result<String, WorldError> {
        v.canonical_hash()
            .map_err(|e| deny(format!("catalog hash: {e}")))
    }
    fn matches_catalog(
        &mut self,
        r: &AgentCommandResponse,
        c: &CapabilityCatalogSnapshot,
    ) -> Result<bool, WorldError> {
        Ok(r.matches_catalog(c))
    }
    fn invocation(
        &mut self,
        view: &CommandReadView<'_>,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
        s: Option<&(String, oasis7_agent_api::CapabilityInvocationContext)>,
    ) -> Result<(), WorldError> {
        view.base
            .verify_invocation_context_with_staged(g, c, r, s.map(|(k, c)| (k.as_str(), c)))
    }
    fn request_hash(&mut self, r: &AgentCommandResponse) -> Result<String, WorldError> {
        r.canonical_request_hash()
            .map_err(|e| deny(format!("request hash: {e}")))
    }
    fn nonce_key(&mut self, g: &CapabilityGrantV2, n: &str) -> Result<String, WorldError> {
        crate::world::capability_authorization_events::authorization_nonce_key(g, n)
    }
    fn lookup(&mut self, _: usize, _: &str) -> Result<(), WorldError> {
        Ok(())
    }
    fn compare(&mut self, _: &[&str], _: u64) -> Result<(), WorldError> {
        Ok(())
    }
    fn nonce_conflict(&mut self, key: String, committed: &str, supplied: String) -> WorldError {
        WorldError::CapabilityNonceConflict {
            nonce_key_hash: key,
            committed_request_hash: committed.to_owned(),
            supplied_request_hash: supplied,
        }
    }
    fn idempotent(
        &mut self,
        _view: &CommandReadView<'_>,
        _key: &str,
        v: &CapabilityAuthorizationAuditReceipt,
    ) -> Result<CapabilityAuthorizationAuditReceipt, WorldError> {
        let mut v = v.clone();
        v.decision = "idempotent".to_owned();
        Ok(v)
    }
    fn retained_nonce(
        &mut self,
        w: &World,
        k: &str,
        request: &str,
    ) -> Result<Option<CapabilityAuthorizationAuditReceipt>, WorldError> {
        let Some(retained) = w.read_retained_capability_nonce_record(k)? else {
            return Ok(None);
        };
        if retained.record.request_hash != request {
            return Err(WorldError::CapabilityNonceConflict {
                nonce_key_hash: k.to_owned(),
                committed_request_hash: retained.record.request_hash,
                supplied_request_hash: request.to_owned(),
            });
        }
        let mut v = retained.receipt;
        v.decision = "idempotent".to_owned();
        Ok(Some(v))
    }
    fn bindings(
        &mut self,
        _: &CapabilityGrantV2,
        _: &CapabilityCatalogSnapshot,
        _: &AgentCommandResponse,
    ) -> Result<(), WorldError> {
        Ok(())
    }
    fn audience(
        &mut self,
        w: &World,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
    ) -> Result<(), WorldError> {
        w.verify_live_capability_audience(g, c, r)
    }
    fn authority(
        &mut self,
        view: &CommandReadView<'_>,
        g: &CapabilityGrantV2,
    ) -> Result<(), WorldError> {
        view.base.verify_issuer(g)?;
        view.base.verify_live_revocation(g)?;
        view.base.verify_parent_chain_in_view(
            view,
            g,
            &view.base.capability_revocation_state,
            view.base.state.time,
            &mut crate::world::capability_authorization::validation_work::HotAuthorityValidation,
        )
    }
    fn manifest<'w>(
        &mut self,
        w: &'w World,
        id: &str,
        label: &'static str,
    ) -> Result<&'w ModuleManifest, WorldError> {
        w.active_module_manifest(id)
            .map_err(|e| deny(format!("{label}: {e:?}")))
    }
    fn target_manifest_and_state_key<'w>(
        &mut self,
        w: &'w World,
        audience: &oasis7_wasm_abi::CapabilityAudience,
        id: &str,
        label: &'static str,
    ) -> Result<(&'w ModuleManifest, &'w str), WorldError> {
        if audience.target_kind == "module_instance" {
            let Some(target_id) = audience.target_id.as_deref() else {
                return Err(deny("module-instance audience target id is required"));
            };
            let Some(instance) = w.state.module_instances.get(target_id) else {
                return Err(deny("module-instance audience target is not live"));
            };
            if !instance.active || instance.instance_id != target_id || instance.module_id != id {
                return Err(deny("module-instance audience target is not live"));
            }
            for record in w.module_registry.records.values() {
                if record.manifest.module_id == instance.module_id
                    && record.manifest.version == instance.module_version
                    && record.manifest.wasm_hash == instance.wasm_hash
                {
                    return Ok((&record.manifest, instance.instance_id.as_str()));
                }
            }
            return Err(deny("module-instance audience target manifest is missing"));
        }
        let manifest = self.manifest(w, id, label)?;
        let mut total_for_module = 0usize;
        let mut active_for_module = 0usize;
        let mut sole_state_key: Option<&'w str> = None;
        for instance in w.state.module_instances.values() {
            if instance.module_id != manifest.module_id {
                continue;
            }
            total_for_module += 1;
            if instance.active {
                active_for_module += 1;
                if instance.module_version == manifest.version
                    && instance.wasm_hash == manifest.wasm_hash
                {
                    sole_state_key = Some(instance.instance_id.as_str());
                }
            }
        }
        if total_for_module == 0 {
            return Ok((manifest, manifest.module_id.as_str()));
        }
        if active_for_module > 1 {
            return Err(deny(
                "world capability audience is ambiguous across multiple active module instances",
            ));
        }
        let Some(state_key) = sole_state_key else {
            return Err(deny(
                "world capability audience has no matching active module instance",
            ));
        };
        Ok((manifest, state_key))
    }
    fn declarations(&mut self, d: &ModuleSchemaDeclarations) -> Result<(), WorldError> {
        validate_module_command_declarations(d)
            .map_err(|e| deny(format!("module declaration: {e}")))
    }
    fn envelope(
        &mut self,
        e: &ModuleCommandEnvelope,
        d: &ModuleSchemaDeclarations,
    ) -> Result<(), WorldError> {
        validate_module_command_envelope(e, d).map_err(|e| deny(format!("module envelope: {e}")))
    }
    fn search(&mut self, _: usize, _: &[&str]) -> Result<(), WorldError> {
        Ok(())
    }
    fn subject(
        &mut self,
        w: &World,
        s: &CapabilitySubject,
        m: &ModuleManifest,
    ) -> Result<(), WorldError> {
        crate::world::capability_authorization_events::validate_subject_for_manifest(w, s, m)
    }
    fn scope(
        &mut self,
        g: &CapabilityGrantV2,
        e: &oasis7_wasm_abi::CapabilityCatalogEntry,
        b: &[u8],
    ) -> Result<bool, WorldError> {
        Ok(crate::world::capability_authorization_events::scope_matches_command(g, e, b))
    }
    fn freshness(
        &mut self,
        view: &CommandReadView<'_>,
        c: &CapabilityCatalogSnapshot,
        m: &ModuleManifest,
    ) -> Result<(), WorldError> {
        view.base.verify_catalog_freshness(c, m)
    }
    fn immutable(
        &mut self,
        view: &CommandReadView<'_>,
        g: &CapabilityGrantV2,
    ) -> Result<(), WorldError> {
        let v = serde_json::to_value(g)?;
        if view.grant(&g.grant_id).is_some_and(|old| old != &v) {
            return Err(deny("immutable grant body changed"));
        }
        Ok(())
    }
    fn state_hash(&mut self, view: &CommandReadView<'_>) -> Result<String, WorldError> {
        canonical_hash(&view.base.state).map_err(|e| deny(format!("state hash: {e}")))
    }
    fn budget_key(&mut self, g: &CapabilityGrantV2) -> Result<String, WorldError> {
        capability_budget_key(&g.subject, &g.grant_id)
    }
    fn reservation(&mut self, b: usize, l: &ModuleLimits) -> Result<i64, WorldError> {
        budget_reservation_units(b, l)
    }
}

pub(in crate::world) struct CommandLiveInputs<'a> {
    pub(in crate::world) grant: &'a CapabilityGrantV2,
    pub(in crate::world) catalog: &'a CapabilityCatalogSnapshot,
    pub(in crate::world) response: &'a AgentCommandResponse,
    pub(in crate::world) manifest: &'a ModuleManifest,
    pub(in crate::world) state_key: &'a str,
    pub(in crate::world) world_head_before: u64,
    pub(in crate::world) staged_context:
        Option<(&'a str, &'a oasis7_agent_api::CapabilityInvocationContext)>,
}
