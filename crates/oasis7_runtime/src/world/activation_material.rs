//! Bind every artifact and plan node to the same activation. Release
//! authorization and live instance checks remain independent obligations.
use super::*;

pub(super) fn identity_hash(identity: &ModuleArtifactIdentity) -> Result<Hash32> {
    if !id(&identity.signer_node_id)
        || identity.signature_scheme != ModuleArtifactIdentity::SIGNATURE_SCHEME_ED25519
        || !id(&identity.artifact_signature)
        || !identity
            .artifact_signature
            .starts_with(ModuleArtifactIdentity::SIGNATURE_PREFIX_ED25519_V1)
    {
        return Err(Invalid("expected a signed module artifact identity"));
    }
    let bytes = encode_canonical_cbor(&(
        Hash32::hex(&identity.source_hash)?,
        Hash32::hex(&identity.build_manifest_hash)?,
        &identity.signer_node_id,
        &identity.signature_scheme,
        &identity.artifact_signature,
    ))
    .map_err(|_| Invalid("artifact identity encoding"))?;
    Ok(Hash32(domain_hash(
        b"oasis7/module-artifact-identity/v1",
        &bytes,
    )))
}

pub(super) fn check<C: FnMut() -> bool>(
    core: &Core,
    input: &Evidence<'_>,
    body: PlanBody<'_>,
    limits: &mut Limits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(RulePlanV1, RuleHashV1)> {
    if body.execution_version != core.to_execution_version
        || body.manifest_hash != core.new_manifest_hash.0
    {
        return Err(Invalid("plan execution version or manifest mismatch"));
    }
    body.commitment
        .check(body.bytes, limits.plan.max_bytes, ctx)?;
    let plan = decode_rule_plan_v1(body.bytes, limits.plan)
        .map_err(|_| Invalid("unsupported rule plan body"))?;
    if encode_rule_plan_v1(&plan, limits.plan).map_err(|_| Invalid("plan encoding"))? != body.bytes
    {
        return Err(Invalid("noncanonical plan body"));
    }
    let mut modules = Vec::with_capacity(core.artifact_identities.len());
    for binding in &core.artifact_identities {
        ctx.charge_work(
            3,
            (binding.module_id.len() + binding.module_version.len() + 128) as u64,
        )?;
        let key = ModuleRegistry::record_key(&binding.module_id, &binding.module_version);
        let manifest = &input
            .after
            .module_registry
            .records
            .get(&key)
            .ok_or(Invalid("historical module unavailable"))?
            .manifest;
        let wasm_key = hex::encode(binding.wasm_hash.0);
        let wasm = input
            .after
            .module_artifact_bytes
            .get(&wasm_key)
            .filter(|_| input.after.module_artifacts.contains(&wasm_key))
            .ok_or(Invalid("historical artifact unavailable"))?;

        limits.total_wasm_bytes = limits
            .total_wasm_bytes
            .checked_sub(wasm.len())
            .ok_or(Invalid("cumulative module byte limit"))?;
        if wasm.is_empty()
            || manifest.module_id != binding.module_id
            || manifest.version != binding.module_version
            || Hash32::hex(&manifest.wasm_hash)? != binding.wasm_hash
            || super::core::sha256(wasm, ctx)? != binding.wasm_hash.0
        {
            return Err(Invalid("incorrect module or artifact bytes"));
        }
        let identity = manifest
            .artifact_identity
            .as_ref()
            .ok_or(Invalid("missing signed identity"))?;
        if identity_hash(identity)? != binding.artifact_identity_hash {
            return Err(Invalid("activation identity mismatch"));
        }
        ctx.charge_work(1, 0)?;
        input.before.validate_module_artifact_identity(manifest)?;
        let hash = manifest_hash(manifest, &mut limits.total_manifest_bytes, ctx)?;
        modules.push((hash, manifest.interface_version.as_str()));
    }
    for node in plan.groups.iter().flat_map(|group| &group.nodes) {
        ctx.charge_work(1, 0)?;
        let key = (
            node.module_id.as_str(),
            node.module_version.as_str(),
            Hash32(node.wasm_hash),
        );
        let index = core
            .artifact_identities
            .binary_search_by(|b| b.key().cmp(&key))
            .map_err(|_| Invalid("plan references an uncommitted module"))?;
        if node.module_manifest_hash != modules[index].0
            || node.metering_schedule_hash != core.metering_schedule_hash.0
            || node.interface_version != modules[index].1
        {
            return Err(Invalid("plan module or metering mismatch"));
        }
    }
    let hash = rule_plan_hash_v1(
        &core.to_execution_version,
        core.new_manifest_hash.0,
        input.activation_id,
        &plan,
        limits.plan,
    )
    .map_err(|_| Invalid("plan binding limit"))?;
    Ok((plan, hash))
}
