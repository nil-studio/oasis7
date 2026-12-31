//! Recheck the independently selected release on the owner's current
//! module view. This is not a rule-plan node or an activation resolver.
use super::*;
use crate::world::{
    World,
    paged_actions::commands::authorization::tick::{
        manifest_hash::ManifestHashSource,
        module_read_view::{ModuleReadView, paid_module_record_key},
    },
    rule_plan_candidate::{
        NodeManifestError, check_callable_domain, check_not_frozen, matches_manifest,
    },
    rule_plan_compile_candidate::PlanCandidateError,
};
use oasis7_wasm_abi::ModuleArtifactIdentity;

pub(super) fn failure(error: PlanCandidateError) -> Failure {
    use crate::world::paged_actions::PagedActionError;
    use oasis7_formal_protocol::incremental_execution::ExecutionError;

    match error {
        PlanCandidateError::Control(error) => error.into(),
        PlanCandidateError::Read(PagedActionError::Execution(ExecutionError::Memory(error))) => {
            ControlPageError::from(error).into()
        }
        _ => Failure::Invalid,
    }
}

#[derive(Clone, Copy)]
pub(in crate::world) struct Release<'a> {
    pub base: &'a World,
    pub view: ModuleReadView<'a>,
    pub instance: &'a str,
    pub manifest_hash: &'a [u8; 32],
    pub identity: &'a ModuleArtifactIdentity,
}

impl Release<'_> {
    // The caller already checked the bounded template digest and limits.
    pub(super) fn verify(
        self,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
        pin: Admission<'_>,
        template: &ModuleCallRequest,
    ) -> Result<(), PlanCandidateError> {
        let view = self.view;
        let width = 6 * 256 + 2 * 64 + size_of::<oasis7_wasm_abi::ModuleLimits>();
        ctx.charge_work(16, 2 * width as u64)?;
        if !view.has_base(self.base)
            || !(1..=256).contains(&self.instance.len())
            || self.instance.trim().is_empty()
            || view.active_version(pin.module, ctx)? != Some(pin.version)
        {
            return Err(NodeManifestError::Identity.into());
        }
        let instance = view
            .instance(self.instance, ctx)?
            .ok_or(NodeManifestError::MissingInstance)?;
        if !instance.active
            || instance.instance_id != self.instance
            || instance.module_id != pin.module
            || instance.module_version != pin.version
            || instance.wasm_hash != template.wasm_hash
        {
            return Err(NodeManifestError::Identity.into());
        }
        let cap = size_of::<String>() + 2 * 256 + 1;
        let key = paid_module_record_key(pin.module, pin.version, cap, ctx)?;
        let manifest = &view
            .record(key.as_str(), ctx)?
            .ok_or(NodeManifestError::MissingManifest)?
            .manifest;
        drop(key);
        if manifest.module_id != pin.module
            || manifest.version != pin.version
            || manifest.wasm_hash != template.wasm_hash
            || manifest.limits != template.limits
        {
            return Err(NodeManifestError::Identity.into());
        }
        let source = ManifestHashSource::Module(manifest);
        if !matches_manifest(source, self.manifest_hash, ctx)? {
            return Err(NodeManifestError::ManifestHash.into());
        }
        check_callable_domain(manifest, ctx)?;
        check_not_frozen(view, manifest, ctx)?;
        if !view.has_module_artifact(&manifest.wasm_hash, ctx)? {
            return Err(NodeManifestError::MissingArtifact.into());
        }
        let bytes = view
            .artifact(&manifest.wasm_hash, ctx)?
            .ok_or(NodeManifestError::MissingArtifact)?;
        if bytes.len() != template.wasm_bytes.len() {
            return Err(NodeManifestError::ArtifactHash.into());
        }
        // Shared backing was already hashed. Staged or reloaded bytes can
        // have distinct storage. Pay before each bounded comparison.
        if !std::ptr::eq(bytes, template.wasm_bytes.as_ref()) {
            for (live, pinned) in bytes.chunks(8192).zip(template.wasm_bytes.chunks(8192)) {
                ctx.charge_work(1, 2 * live.len() as u64)?;
                if live != pinned {
                    return Err(NodeManifestError::ArtifactHash.into());
                }
            }
        }
        self.base
            .check_rule_artifact_identity(manifest, self.identity, ctx)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/paid_decision_release_tests.rs"]
pub(in crate::world) mod tests;
