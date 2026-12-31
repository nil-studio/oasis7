//! Candidate-only checks for the existing immutable module manifest.
//! This module does not authenticate a plan, an activation, or a system instance.

use oasis7_wasm_abi::{
    ModuleArtifactIdentity, ModuleCallCaller, ModuleCallInput, ModuleCallOrigin, ModuleCallRequest,
    ModuleContext, ModuleEmit, ModuleKind, ModuleLimits, ModuleManifest, ModuleOutput, ModuleRole,
    rule_plan::{
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleHashV1, RuleNodeV1, RulePlanV1,
        rule_hash_hex_v1,
    },
};

use super::{
    World,
    paged_actions::commands::authorization::tick::{
        manifest_hash::{ManifestHashOutcome, ManifestHashSource, hash_manifest},
        module_read_view::{ModuleReadView, paid_module_record_key},
    },
    rule_plan_compile_candidate::PlanCandidateError,
};
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NodeManifestError {
    Identity,
    ManifestHash,
    UnsupportedContract,
    Limits,
    MissingInstance,
    MissingManifest,
    MissingArtifact,
    ArtifactLimit,
    ArtifactHash,
    ArtifactIdentity,
    DescriptorMismatch,
    MeteringMismatch,
    SystemMismatch,
    PlanShape,
    PlanLimit,
}

// The wire requires exact lowercase hex. Compare on the stack so a
// temporary String need not outlive the paid manifest hash.
pub(super) fn matches_hex(value: &str, expected: &RuleHashV1) -> bool {
    let mut encoded = [0; 64];
    hex::encode_to_slice(expected, &mut encoded).is_ok() && value.as_bytes() == encoded
}

pub(super) fn matches_manifest<C: FnMut() -> bool>(
    source: ManifestHashSource<'_>,
    expected: &RuleHashV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool, PlanCandidateError> {
    let ManifestHashOutcome::Hash(hash) = hash_manifest(source, ctx)? else {
        return Ok(false);
    };
    ctx.charge_work(33, 128)?;
    Ok(matches_hex(hash.as_str(), expected))
}

pub(super) fn read_manifest<'a, C: FnMut() -> bool>(
    view: ModuleReadView<'a>,
    node: &RuleNodeV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<&'a ModuleManifest, PlanCandidateError> {
    // Both IDs passed the RulePlanV1 wire bound. Include the '@' separator.
    let maximum = size_of::<String>() + 256 * 2 + 1;
    let key = paid_module_record_key(&node.module_id, &node.module_version, maximum, ctx)?;
    let record = view
        .record(key.as_str(), ctx)?
        .ok_or(NodeManifestError::MissingManifest)?;
    Ok(&record.manifest)
}

/// Compare a node's declared immutable identity with a resolved manifest.
/// A successful comparison is deliberately not an execution capability.
/// The caller must separately resolve the authoritative active system instance,
/// activation, descriptor and metering schedule, and verify the artifact bytes.
fn check_node_manifest<C: FnMut() -> bool>(
    node: &RuleNodeV1,
    manifest: &ModuleManifest,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PlanCandidateError> {
    ctx.charge_work(36, 2 * (3 * 256 + 64))?;
    if node.module_id != manifest.module_id
        || node.module_version != manifest.version
        || node.interface_version != manifest.interface_version
        || !matches_hex(&manifest.wasm_hash, &node.wasm_hash)
    {
        return Err(NodeManifestError::Identity.into());
    }
    if !matches_manifest(
        ManifestHashSource::Module(manifest),
        &node.module_manifest_hash,
        ctx,
    )? {
        return Err(NodeManifestError::ManifestHash.into());
    }
    check_callable_domain(manifest, ctx)
}

pub(super) fn check_callable_domain<C: FnMut() -> bool>(
    manifest: &ModuleManifest,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PlanCandidateError> {
    let mut callable = false;
    for export in &manifest.exports {
        ctx.charge_work(1, 8)?;
        if export == "call" {
            callable = true;
            break;
        }
    }
    if manifest.interface_version != "wasm-1"
        || manifest.abi_contract.abi_version.is_some_and(|v| v != 1)
        || manifest.kind != ModuleKind::Pure
        || manifest.role != ModuleRole::Domain
        || !callable
        || !manifest.subscriptions.is_empty()
        || !manifest.required_caps.is_empty()
        || !manifest.abi_contract.cap_slots.is_empty()
        || !manifest.abi_contract.policy_hooks.is_empty()
        || manifest.abi_contract.gameplay.is_some()
        || !manifest.abi_contract.declarations.is_empty()
    {
        return Err(NodeManifestError::UnsupportedContract.into());
    }
    if manifest.limits.max_gas == 0
        || manifest.limits.max_call_rate == 0
        || manifest.limits.max_emits == 0
    {
        return Err(NodeManifestError::Limits.into());
    }
    Ok(())
}

/// Compare the references against independently resolved inputs. This does
/// not resolve, authenticate, or authorize those inputs. In particular a
/// caller must not obtain them by echoing fields from the candidate plan.
pub(super) fn check_resolved_node_binding(
    node: &RuleNodeV1,
    system_id: &str,
    instance_id: &str,
    descriptor: &RuleDescriptorRefV1,
    metering_schedule_hash: &RuleHashV1,
) -> Result<(), NodeManifestError> {
    if node.system_id != system_id || node.instance_id != instance_id {
        return Err(NodeManifestError::SystemMismatch);
    }
    if &node.schema != descriptor {
        return Err(NodeManifestError::DescriptorMismatch);
    }
    if &node.metering_schedule_hash != metering_schedule_hash {
        return Err(NodeManifestError::MeteringMismatch);
    }
    Ok(())
}

/// A borrowed, read-only candidate. This does not prove a system assignment,
/// the activation closure, or the right to invoke or publish.
pub(super) struct ResolvedRuleNodeCandidate<'a> {
    pub(super) manifest: &'a ModuleManifest,
    pub(super) artifact_bytes: &'a [u8],
}

fn is_canonical_lower_hex32(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

pub(super) fn check_artifact_bytes<C: FnMut() -> bool>(
    expected: &RuleHashV1,
    bytes: &[u8],
    max_bytes: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PlanCandidateError> {
    if bytes.is_empty() || bytes.len() > max_bytes {
        return Err(NodeManifestError::ArtifactLimit.into());
    }
    // Keep the artifact borrowed. Charge before every update so a large
    // installed module cannot postpone cancellation for the entire digest.
    let mut digest = Sha256::new();
    for chunk in bytes.chunks(8192) {
        let length = chunk.len() as u64;
        ctx.charge_work(1 + length.div_ceil(64), length)?;
        digest.update(chunk);
    }
    ctx.charge_work(3, 64)?;
    let actual: RuleHashV1 = digest.finalize().into();
    if &actual != expected {
        return Err(NodeManifestError::ArtifactHash.into());
    }
    Ok(())
}

impl World {
    /// Verify the existing modsig payload against this immutable World's key
    /// binding. The caller still owes proof of the historical World, the
    /// activation's artifact identity digest and release authorization.
    pub(super) fn check_rule_artifact_identity<C: FnMut() -> bool>(
        &self,
        manifest: &ModuleManifest,
        expected: &ModuleArtifactIdentity,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PlanCandidateError> {
        let identity = manifest
            .artifact_identity
            .as_ref()
            .ok_or(NodeManifestError::ArtifactIdentity)?;
        // The verifier uses the registry key once. Preflight its width first
        // so malformed stored keys cannot cause unbounded hex allocations.
        // Charge both BTree probes, including common prefixes on both sides.
        let count = self.state.node_identity_bindings.len().max(1);
        let probes = 2 * 12 * u64::from(usize::BITS - count.leading_zeros());
        let signer = &identity.signer_node_id;
        let lookup = (signer.len() as u64)
            .checked_mul(2 * probes)
            .ok_or(NodeManifestError::PlanLimit)?;
        ctx.charge_work(probes, lookup)?;
        if !(1..=256).contains(&signer.len())
            || !(1..=256).contains(&identity.artifact_signature.len())
            || !is_canonical_lower_hex32(&identity.source_hash)
            || !is_canonical_lower_hex32(&identity.build_manifest_hash)
            || self.node_identity_public_key(signer).map(str::len) != Some(64)
        {
            return Err(NodeManifestError::ArtifactIdentity.into());
        }

        // Admit both sides of the exact identity comparison, the signing
        // payload's growing Vec, hex decoding and temporary error strings.
        // Source bytes stay borrowed. No verifier error escapes this phase.
        let source = [
            manifest.module_id.len(),
            manifest.wasm_hash.len(),
            identity.source_hash.len(),
            identity.build_manifest_hash.len(),
            signer.len(),
            identity.signature_scheme.len(),
            identity.artifact_signature.len(),
        ]
        .into_iter()
        .try_fold(0usize, usize::checked_add)
        .ok_or(NodeManifestError::PlanLimit)?;
        let scratch = source
            .checked_mul(4)
            .and_then(|n| n.checked_add(4096))
            .ok_or(NodeManifestError::PlanLimit)?;
        let work = (scratch as u64)
            .checked_mul(8)
            .ok_or(NodeManifestError::PlanLimit)?;
        ctx.qualify_owned_control_allocations()?;
        let _phase = ctx
            .memory_budget()
            .reserve(scratch, MemoryClass::Ordinary)
            .map_err(ControlPageError::from)?;
        ctx.charge_work(4096, work)?;
        // A locally permitted identity-only hash does not sign the WASM.
        if identity != expected
            || identity.signature_scheme != ModuleArtifactIdentity::SIGNATURE_SCHEME_ED25519
            || self
                .validate_module_artifact_identity_fields(manifest, identity)
                .is_err()
        {
            return Err(NodeManifestError::ArtifactIdentity.into());
        }
        Ok(())
    }

    /// Inspect an explicit instance without singleton fallback or promotion.
    /// The World owner retains the fee for the borrowed source graph.
    fn resolve_rule_node_candidate<C: FnMut() -> bool>(
        &self,
        node: &RuleNodeV1,
        max_artifact_bytes: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ResolvedRuleNodeCandidate<'_>, PlanCandidateError> {
        Self::resolve_rule_node_candidate_in_view(
            ModuleReadView::base(self),
            node,
            max_artifact_bytes,
            ctx,
        )
    }

    fn resolve_rule_node_candidate_in_view<'a, C: FnMut() -> bool>(
        view: ModuleReadView<'a>,
        node: &RuleNodeV1,
        max_artifact_bytes: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ResolvedRuleNodeCandidate<'a>, PlanCandidateError> {
        let instance = view
            .instance(&node.instance_id, ctx)?
            .ok_or(NodeManifestError::MissingInstance)?;
        ctx.charge_work(37, 2 * (3 * 256 + 64))?;
        if !instance.active
            || instance.instance_id != node.instance_id
            || instance.module_id != node.module_id
            || instance.module_version != node.module_version
            || !matches_hex(&instance.wasm_hash, &node.wasm_hash)
        {
            return Err(NodeManifestError::Identity.into());
        }
        let manifest = read_manifest(view, node, ctx)?;
        check_node_manifest(node, manifest, ctx)?;
        if !view.has_module_artifact(&manifest.wasm_hash, ctx)? {
            return Err(NodeManifestError::MissingArtifact.into());
        }
        let bytes = view
            .artifact(&manifest.wasm_hash, ctx)?
            .ok_or(NodeManifestError::MissingArtifact)?;
        check_artifact_bytes(&node.wasm_hash, bytes, max_artifact_bytes, ctx)?;
        Ok(ResolvedRuleNodeCandidate {
            manifest,
            artifact_bytes: bytes,
        })
    }

    /// Re-authenticate a governed rule-plan node against a live Tick `ModuleReadView`
    /// prior to group entry (including when the group freezes zero rows).
    pub(super) fn verify_live_rule_node_candidate<'a, C: FnMut() -> bool>(
        &self,
        view: ModuleReadView<'a>,
        node: &RuleNodeV1,
        expected_identity: &ModuleArtifactIdentity,
        expected_metering_hash: &RuleHashV1,
        max_artifact_bytes: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ResolvedRuleNodeCandidate<'a>, PlanCandidateError> {
        if &node.metering_schedule_hash != expected_metering_hash {
            return Err(NodeManifestError::MeteringMismatch.into());
        }
        if view.active_version(&node.module_id, ctx)? != Some(node.module_version.as_str()) {
            return Err(NodeManifestError::Identity.into());
        }
        let resolved =
            Self::resolve_rule_node_candidate_in_view(view, node, max_artifact_bytes, ctx)?;
        check_not_frozen(view, resolved.manifest, ctx)?;
        self.check_rule_artifact_identity(resolved.manifest, expected_identity, ctx)?;
        Ok(resolved)
    }
}

pub(super) fn check_not_frozen<C: FnMut() -> bool>(
    view: ModuleReadView<'_>,
    manifest: &ModuleManifest,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PlanCandidateError> {
    struct FreezeKeyBuf<'b> {
        buf: &'b mut [u8],
        len: usize,
    }
    impl std::io::Write for FreezeKeyBuf<'_> {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            let end = self
                .len
                .checked_add(data.len())
                .filter(|end| *end <= self.buf.len())
                .ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::WriteZero, "freeze key overflow")
                })?;
            self.buf[self.len..end].copy_from_slice(data);
            self.len = end;
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut raw_freeze = [0u8; 4096];
    let mut writer = FreezeKeyBuf {
        buf: &mut raw_freeze,
        len: 0,
    };
    serde_json::to_writer(
        &mut writer,
        &(
            manifest.module_id.as_str(),
            manifest.version.as_str(),
            manifest.wasm_hash.as_str(),
        ),
    )
    .map_err(|_| NodeManifestError::Identity)?;
    let freeze_len = writer.len;
    let freeze_key = std::str::from_utf8(&raw_freeze[..freeze_len])
        .map_err(|_| NodeManifestError::Identity)?;
    if view.admission_freeze(freeze_key, ctx)?.is_some() {
        return Err(NodeManifestError::Identity.into());
    }
    Ok(())
}

/// Independent resolver output, in the declaration order of a decoded plan.
/// These references are comparison inputs, not proof of authority.
pub(super) struct CandidateNodeBinding<'a> {
    pub(super) group_id: &'a str,
    pub(super) node_id: &'a str,
    pub(super) system_id: &'a str,
    pub(super) instance_id: &'a str,
    pub(super) module_id: &'a str,
    pub(super) module_version: &'a str,
    pub(super) module_manifest_hash: &'a RuleHashV1,
    pub(super) wasm_hash: &'a RuleHashV1,
    /// Exact release identity independently resolved for the selected activation.
    pub(super) artifact_identity: &'a ModuleArtifactIdentity,
    pub(super) descriptor: &'a RuleDescriptorRefV1,
    pub(super) metering_schedule_hash: &'a RuleHashV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CandidatePlanLimits {
    pub(super) groups: usize,
    pub(super) nodes: usize,
    pub(super) artifact_bytes: usize,
    pub(super) total_artifact_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CandidateNodeSummary {
    pub(super) nodes: usize,
    pub(super) artifact_bytes: usize,
}

impl World {
    /// Check every node of an already bounded, decoded plan. No execution,
    /// authorization, graph compilation or cache promotion takes place.
    /// Count repeated artifacts each time: every hash has a work cost.
    /// The independent caller must admit the supplied limits and resolve
    /// governance, source/sink descriptors and actual execution resources.
    pub(super) fn check_rule_plan_node_candidates<C: FnMut() -> bool>(
        &self,
        plan: &RulePlanV1,
        bindings: &[CandidateNodeBinding<'_>],
        limits: CandidatePlanLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<CandidateNodeSummary, PlanCandidateError> {
        if plan.groups.len() > limits.groups || bindings.len() > limits.nodes {
            return Err(NodeManifestError::PlanLimit.into());
        }
        if plan.groups.is_empty() {
            return Err(NodeManifestError::PlanShape.into());
        }
        let mut count = 0usize;
        for group in &plan.groups {
            ctx.charge_work(1, 0)?;
            if group.nodes.is_empty() {
                return Err(NodeManifestError::PlanShape.into());
            }
            count = count
                .checked_add(group.nodes.len())
                .filter(|count| *count <= limits.nodes)
                .ok_or(NodeManifestError::PlanLimit)?;
        }
        if count != bindings.len() {
            return Err(NodeManifestError::PlanShape.into());
        }
        let mut index = 0usize;
        let mut total = 0usize;
        for group in &plan.groups {
            for node in &group.nodes {
                // Eight wire IDs (at most 256 bytes each) and four hashes,
                // compared against the separately resolved binding.
                ctx.charge_work(12, 2 * (8 * 256 + 4 * 32))?;
                let binding = &bindings[index];
                if binding.group_id != group.group_id || binding.node_id != node.node_id {
                    return Err(NodeManifestError::PlanShape.into());
                }
                check_resolved_node_binding(
                    node,
                    binding.system_id,
                    binding.instance_id,
                    binding.descriptor,
                    binding.metering_schedule_hash,
                )?;
                // A matching installed instance alone cannot establish which
                // executable the independently resolved plan selected. Compare
                // the complete immutable module identity before artifact work.
                if binding.module_id != node.module_id
                    || binding.module_version != node.module_version
                    || binding.module_manifest_hash != &node.module_manifest_hash
                    || binding.wasm_hash != &node.wasm_hash
                {
                    return Err(NodeManifestError::Identity.into());
                }
                let remaining = limits.total_artifact_bytes - total;
                let resolved = self.resolve_rule_node_candidate(
                    node,
                    limits.artifact_bytes.min(remaining),
                    ctx,
                )?;
                self.check_rule_artifact_identity(
                    resolved.manifest,
                    binding.artifact_identity,
                    ctx,
                )?;
                total += resolved.artifact_bytes.len();
                index += 1;
            }
        }
        Ok(CandidateNodeSummary {
            nodes: count,
            artifact_bytes: total,
        })
    }
}

pub(in crate::world) struct PreparedRuleNodeCallTemplates {
    pub module_limits: ModuleLimits,
    pub effective_limits: RuleBatchLimitsV1,
    pub eff_batches: u64,
    pub eff_gas: u64,
    pub eff_rate: u32,
    pub wasm: std::sync::Arc<[u8]>,
    pub tpl_input: ModuleCallInput,
    pub tpl_request: ModuleCallRequest,
    pub tpl_output: ModuleOutput,
}

#[allow(clippy::too_many_arguments)]
pub(in crate::world) fn prepare_effective_rule_node_call_templates(
    node: &RuleNodeV1,
    proj_node: &crate::world::governed_rule_plan_binding::VerifiedNodeProjection,
    resolved: &ResolvedRuleNodeCandidate<'_>,
    time: u64,
    journal_height: u64,
    world_config_hex: &str,
    dummy_trace: &str,
    emit_payload: serde_json::Value,
) -> Option<PreparedRuleNodeCallTemplates> {
    let eff_in = node.batch_limits.input_bytes.min(proj_node.input_per_call);
    let eff_req = node
        .batch_limits
        .request_bytes
        .min(proj_node.request_per_call);
    let eff_out = node
        .batch_limits
        .output_bytes
        .min(proj_node.output_per_call)
        .min(resolved.manifest.limits.max_output_bytes);
    let eff_batches = node.batch_limits.batches.min(proj_node.max_batches);
    let eff_gas = resolved
        .manifest
        .limits
        .max_gas
        .min(proj_node.fuel_per_call);
    let eff_rate = resolved
        .manifest
        .limits
        .max_call_rate
        .min(u32::try_from(proj_node.instance_call_limit).unwrap_or(u32::MAX));
    if eff_in == 0
        || eff_req == 0
        || eff_out == 0
        || eff_batches == 0
        || eff_gas == 0
        || eff_rate == 0
    {
        return None;
    }
    let module_limits = ModuleLimits {
        max_gas: eff_gas,
        max_output_bytes: eff_out,
        max_call_rate: eff_rate,
        ..resolved.manifest.limits.clone()
    };
    let effective_limits = RuleBatchLimitsV1 {
        rows: node.batch_limits.rows,
        input_bytes: eff_in,
        request_bytes: eff_req,
        output_bytes: eff_out,
        batches: eff_batches,
    };
    let wasm: std::sync::Arc<[u8]> = std::sync::Arc::from(resolved.artifact_bytes);
    let tpl_input = ModuleCallInput {
        ctx: ModuleContext {
            v: node.interface_version.clone(),
            module_id: node.module_id.clone(),
            trace_id: dummy_trace.to_owned(),
            time,
            origin: ModuleCallOrigin {
                kind: "system".into(),
                id: node.system_id.clone(),
            },
            caller: ModuleCallCaller::System {
                system_id: node.system_id.clone(),
            },
            limits: module_limits.clone(),
            stage: Some("rule_plan_v1".into()),
            world_config_hash: Some(world_config_hex.to_owned()),
            manifest_hash: Some(rule_hash_hex_v1(&node.module_manifest_hash)),
            journal_height: Some(journal_height),
            module_version: Some(node.module_version.clone()),
            module_kind: Some("pure".into()),
            module_role: Some("domain".into()),
        },
        event: None,
        action: Some(Vec::new()),
        state: None,
    };
    let tpl_request = ModuleCallRequest {
        module_id: node.module_id.clone(),
        wasm_hash: rule_hash_hex_v1(&node.wasm_hash),
        trace_id: dummy_trace.to_owned(),
        entrypoint: "call".into(),
        input: Vec::new(),
        limits: module_limits.clone(),
        wasm_bytes: wasm.clone(),
    };
    let tpl_output = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![ModuleEmit {
            kind: "runtime.rule_result.v1".into(),
            payload: emit_payload,
        }],
        tick_lifecycle: None,
        output_bytes: u64::MAX,
    };
    Some(PreparedRuleNodeCallTemplates {
        module_limits,
        effective_limits,
        eff_batches,
        eff_gas,
        eff_rate,
        wasm,
        tpl_input,
        tpl_request,
        tpl_output,
    })
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "../../tests/unit/rule_plan_candidate_tests.rs"]
mod tests;
