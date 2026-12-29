use super::*;

impl World {
    pub(in crate::world) fn verify_trusted_effect_grant(
        &self,
        cap_ref: &str,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        response: &AgentCommandResponse,
        effect: &oasis7_wasm_abi::ModuleEffectIntent,
    ) -> Result<(), WorldError> {
        self.verify_trusted_effect_grant_with_policy(cap_ref, manifest, response, effect, false)
    }

    pub(in crate::world) fn verify_institution_effect_grant(
        &self,
        cap_ref: &str,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        response: &AgentCommandResponse,
        effect: &oasis7_wasm_abi::ModuleEffectIntent,
    ) -> Result<(), WorldError> {
        self.verify_trusted_effect_grant_with_policy(cap_ref, manifest, response, effect, true)
    }

    fn verify_trusted_effect_grant_with_policy(
        &self,
        cap_ref: &str,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        response: &AgentCommandResponse,
        effect: &oasis7_wasm_abi::ModuleEffectIntent,
        allow_unconstrained_instance_domain_ids: bool,
    ) -> Result<(), WorldError> {
        let encoded = self
            .capability_grants_v2
            .get(cap_ref)
            .ok_or_else(|| deny("trusted effect grant is not in the durable registry"))?;
        let grant: CapabilityGrantV2 = serde_json::from_value(encoded.clone())
            .map_err(|_| deny("trusted effect grant is malformed"))?;
        grant
            .validate()
            .map_err(|error| deny(format!("trusted effect grant validation: {error}")))?;
        if !grant
            .body_hash_matches()
            .map_err(|error| deny(format!("trusted effect grant body hash: {error}")))?
            || grant
                .expected_grant_id()
                .map_err(|error| deny(format!("trusted effect grant id hash: {error}")))?
                != grant.grant_id
        {
            return Err(deny("trusted effect grant canonical hash mismatch"));
        }
        if grant.grant_id != cap_ref
            || grant.status != "verified"
            || grant.subject != response.subject
            || grant.audience != response.audience
            || grant.expires_at_tick.is_none()
            || grant
                .expires_at_tick
                .is_some_and(|expiry| self.state.time > expiry)
            || grant.issued_at_tick > self.state.time
            || grant.scope.module_id != manifest.module_id
            || grant.scope.module_version != manifest.version
            || grant.scope.object_kind != "effect"
            || grant.scope.object_name != effect.kind
            || !matches!(grant.scope.operation.as_str(), "invoke" | "execute")
        {
            return Err(deny("trusted effect grant scope does not match output"));
        }
        let unconstrained_instance_grant = allow_unconstrained_instance_domain_ids
            && grant.audience.target_kind == "module_instance"
            && grant
                .audience
                .target_id
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty())
            && grant.scope.entity_selector.is_none()
            && grant.scope.resource_selector.is_none();
        if !unconstrained_instance_grant
            && !crate::world::capability_authorization_events::scope_selectors_match_json(
                &grant.scope,
                &effect.params,
            )
        {
            return Err(deny("trusted effect output is outside the grant selectors"));
        }
        let params_bytes = serde_json::to_vec(&effect.params)?;
        if !grant
            .scope
            .max_payload_bytes
            .is_some_and(|limit| u64::try_from(params_bytes.len()).is_ok_and(|size| size <= limit))
        {
            return Err(deny("trusted effect payload exceeds grant bound"));
        }
        self.verify_issuer(&grant)?;
        self.verify_live_revocation(&grant)?;
        self.verify_parent_chain(&grant)
    }

    pub(in crate::world) fn validate_institution_command_inputs(
        &self,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        verify_root: &mut impl FnMut(&World) -> Result<(), WorldError>,
    ) -> Result<CommandPreflight<'_>, WorldError> {
        let mut work = InstitutionInputWork(
            crate::world::paged_actions::commands::authorization::input::HotInputWork {
                root: verify_root,
            },
        );
        self.validate_trusted_command_inputs_with_work(grant, catalog, response, None, &mut work)
    }

    pub(in crate::world) fn verify_institution_live_authorization_before_commit(
        &self,
        inputs: crate::world::paged_actions::commands::authorization::input::CommandLiveInputs<'_>,
    ) -> Result<(), WorldError> {
        let mut root = |world: &World| world.verify_capability_authorization_root();
        let mut work = InstitutionInputWork(
            crate::world::paged_actions::commands::authorization::input::HotInputWork {
                root: &mut root,
            },
        );
        self.verify_live_authorization_with_input_work(inputs, &mut work)
    }
}

fn institution_scope_matches_command(
    grant: &CapabilityGrantV2,
    entry: &oasis7_wasm_abi::CapabilityCatalogEntry,
    payload: &[u8],
) -> bool {
    let instance_scoped = grant.audience.target_kind == "module_instance"
        && grant
            .audience
            .target_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty());
    if !instance_scoped
        || grant.scope.module_id != entry.module_id
        || grant.scope.module_version != entry.module_version
        || grant.scope.namespace != entry.namespace
        || grant.scope.object_kind != "command"
        || grant.scope.object_name != entry.command
        || grant.scope.operation != "execute"
        || !grant
            .scope
            .max_payload_bytes
            .is_some_and(|max| u64::try_from(payload.len()).is_ok_and(|len| len <= max))
    {
        return false;
    }
    let Some(value) = serde_json::from_slice::<serde_json::Value>(payload)
        .ok()
        .or_else(|| serde_cbor::from_slice::<serde_json::Value>(payload).ok())
    else {
        return false;
    };
    if grant.scope.entity_selector.is_some() || grant.scope.resource_selector.is_some() {
        crate::world::capability_authorization_events::scope_selectors_match_json(
            &grant.scope,
            &value,
        )
    } else {
        true
    }
}

struct InstitutionInputWork<'a, F>(
    crate::world::paged_actions::commands::authorization::input::HotInputWork<'a, F>,
);

impl<F: FnMut(&World) -> Result<(), WorldError>>
    crate::world::paged_actions::commands::authorization::input::CommandInputWork
    for InstitutionInputWork<'_, F>
{
    type Error = WorldError;
    fn hash_data<T: serde::Serialize>(
        &mut self,
        v: &T,
        l: &'static str,
    ) -> Result<String, WorldError> {
        self.0.hash_data(v, l)
    }
    fn context_key(&mut self, gid: &str, nonce: &str) -> Result<String, WorldError> {
        self.0.context_key(gid, nonce)
    }
    fn retained_context(
        &mut self,
        w: &World,
        k: &str,
    ) -> Result<Option<oasis7_agent_api::CapabilityInvocationContext>, WorldError> {
        self.0.retained_context(w, k)
    }
    fn context_fields(
        &mut self,
        ctx: &oasis7_agent_api::CapabilityInvocationContext,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
    ) -> Result<(), WorldError> {
        self.0.context_fields(ctx, g, c, r)
    }
    fn manifest_equal(
        &mut self,
        a: &oasis7_wasm_abi::ModuleManifest,
        b: &oasis7_wasm_abi::ModuleManifest,
    ) -> Result<(), WorldError> {
        self.0.manifest_equal(a, b)
    }
    fn catalog_declarations(
        &mut self,
        d: &oasis7_wasm_abi::ModuleSchemaDeclarations,
        c: &CapabilityCatalogSnapshot,
    ) -> Result<(), WorldError> {
        self.0.catalog_declarations(d, c)
    }
    fn invocation_parts(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
        s: Option<(&str, &oasis7_agent_api::CapabilityInvocationContext)>,
    ) -> Result<(), WorldError> {
        self.0.invocation_parts(view, g, c, r, s)
    }
    fn denied(&mut self, message: &'static str) -> WorldError {
        self.0.denied(message)
    }
    fn grant_shape(&mut self, g: &CapabilityGrantV2) -> Result<(), WorldError> {
        self.0.grant_shape(g)
    }
    fn grant_hashes(&mut self, g: &CapabilityGrantV2) -> Result<bool, WorldError> {
        self.0.grant_hashes(g)
    }
    fn root(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
    ) -> Result<(), WorldError> {
        self.0.root(view)
    }
    fn catalog_shape(&mut self, v: &CapabilityCatalogSnapshot) -> Result<(), WorldError> {
        self.0.catalog_shape(v)
    }
    fn response_shape(&mut self, v: &AgentCommandResponse) -> Result<(), WorldError> {
        self.0.response_shape(v)
    }
    fn catalog_hash(&mut self, v: &CapabilityCatalogSnapshot) -> Result<String, WorldError> {
        self.0.catalog_hash(v)
    }
    fn matches_catalog(
        &mut self,
        r: &AgentCommandResponse,
        c: &CapabilityCatalogSnapshot,
    ) -> Result<bool, WorldError> {
        self.0.matches_catalog(r, c)
    }
    fn invocation(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
        s: Option<&(String, oasis7_agent_api::CapabilityInvocationContext)>,
    ) -> Result<(), WorldError> {
        self.0.invocation(view, g, c, r, s)
    }
    fn request_hash(&mut self, r: &AgentCommandResponse) -> Result<String, WorldError> {
        self.0.request_hash(r)
    }
    fn nonce_key(&mut self, g: &CapabilityGrantV2, n: &str) -> Result<String, WorldError> {
        self.0.nonce_key(g, n)
    }
    fn lookup(&mut self, count: usize, key: &str) -> Result<(), WorldError> {
        self.0.lookup(count, key)
    }
    fn compare(&mut self, values: &[&str], passes: u64) -> Result<(), WorldError> {
        self.0.compare(values, passes)
    }
    fn nonce_conflict(&mut self, key: String, committed: &str, supplied: String) -> WorldError {
        self.0.nonce_conflict(key, committed, supplied)
    }
    fn idempotent(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        key: &str,
        value: &CapabilityAuthorizationAuditReceipt,
    ) -> Result<CapabilityAuthorizationAuditReceipt, WorldError> {
        self.0.idempotent(view, key, value)
    }
    fn retained_nonce(
        &mut self,
        world: &World,
        key: &str,
        request: &str,
    ) -> Result<Option<CapabilityAuthorizationAuditReceipt>, WorldError> {
        self.0.retained_nonce(world, key, request)
    }
    fn bindings(
        &mut self,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
    ) -> Result<(), WorldError> {
        self.0.bindings(g, c, r)
    }
    fn audience(
        &mut self,
        w: &World,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
    ) -> Result<(), WorldError> {
        self.0.audience(w, g, c, r)
    }
    fn authority(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        g: &CapabilityGrantV2,
    ) -> Result<(), WorldError> {
        self.0.authority(view, g)
    }
    fn manifest<'w>(
        &mut self,
        w: &'w World,
        id: &str,
        label: &'static str,
    ) -> Result<&'w oasis7_wasm_abi::ModuleManifest, WorldError> {
        self.0.manifest(w, id, label)
    }
    fn target_manifest_and_state_key<'w>(
        &mut self,
        w: &'w World,
        a: &oasis7_wasm_abi::CapabilityAudience,
        mid: &str,
        label: &'static str,
    ) -> Result<(&'w oasis7_wasm_abi::ModuleManifest, &'w str), WorldError> {
        self.0.target_manifest_and_state_key(w, a, mid, label)
    }
    fn declarations(
        &mut self,
        v: &oasis7_wasm_abi::ModuleSchemaDeclarations,
    ) -> Result<(), WorldError> {
        self.0.declarations(v)
    }
    fn envelope(
        &mut self,
        v: &oasis7_wasm_abi::ModuleCommandEnvelope,
        d: &oasis7_wasm_abi::ModuleSchemaDeclarations,
    ) -> Result<(), WorldError> {
        self.0.envelope(v, d)
    }
    fn search(&mut self, count: usize, query: &[&str]) -> Result<(), WorldError> {
        self.0.search(count, query)
    }
    fn subject(
        &mut self,
        w: &World,
        s: &oasis7_wasm_abi::CapabilitySubject,
        m: &oasis7_wasm_abi::ModuleManifest,
    ) -> Result<(), WorldError> {
        self.0.subject(w, s, m)
    }
    fn scope(
        &mut self,
        grant: &CapabilityGrantV2,
        entry: &oasis7_wasm_abi::CapabilityCatalogEntry,
        bytes: &[u8],
    ) -> Result<bool, WorldError> {
        Ok(institution_scope_matches_command(grant, entry, bytes))
    }
    fn freshness(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        c: &CapabilityCatalogSnapshot,
        m: &oasis7_wasm_abi::ModuleManifest,
    ) -> Result<(), WorldError> {
        self.0.freshness(view, c, m)
    }
    fn immutable(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        g: &CapabilityGrantV2,
    ) -> Result<(), WorldError> {
        self.0.immutable(view, g)
    }
    fn state_hash(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
    ) -> Result<String, WorldError> {
        self.0.state_hash(view)
    }
    fn budget_key(&mut self, g: &CapabilityGrantV2) -> Result<String, WorldError> {
        self.0.budget_key(g)
    }
    fn reservation(
        &mut self,
        bytes: usize,
        limits: &oasis7_wasm_abi::ModuleLimits,
    ) -> Result<i64, WorldError> {
        self.0.reservation(bytes, limits)
    }
}
