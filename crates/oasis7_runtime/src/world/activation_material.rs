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
        let key = ModuleRegistry::record_key(&binding.module_id, &binding.module_version);
        let wasm_key = hex::encode(binding.wasm_hash.0);
        let (prior, prior_bytes) = historical(input.before, &key, &wasm_key, ctx)?;
        let (manifest, wasm) = historical(input.after, &key, &wasm_key, ctx)?;
        // No nonempty module change set is accepted by this reader. Check
        // both Worlds against the binding, without a registry-wide scan.
        if wasm.is_empty() || prior_bytes.len() != wasm.len() {
            return Err(Invalid("incorrect module or artifact bytes"));
        }
        limits.total_wasm_bytes = wasm
            .len()
            .checked_mul(2)
            .and_then(|len| limits.total_wasm_bytes.checked_sub(len))
            .ok_or(Invalid("cumulative module byte limit"))?;
        if manifest.module_id != binding.module_id
            || manifest.version != binding.module_version
            || Hash32::hex(&manifest.wasm_hash)? != binding.wasm_hash
            || super::core::sha256(wasm, ctx)? != binding.wasm_hash.0
            || super::core::sha256(prior_bytes, ctx)? != binding.wasm_hash.0
        {
            return Err(Invalid("incorrect module or artifact bytes"));
        }
        let remaining = &mut limits.total_manifest_bytes;
        let hash = manifest_hash(manifest, remaining, ctx)?;
        if manifest_hash(prior, remaining, ctx)? != hash {
            return Err(Invalid("module changed without approval"));
        }
        let identity = manifest
            .artifact_identity
            .as_ref()
            .ok_or(Invalid("missing signed identity"))?;
        if identity_hash(identity)? != binding.artifact_identity_hash {
            return Err(Invalid("activation identity mismatch"));
        }
        let signer = &identity.signer_node_id;
        for world in [input.before, input.after] {
            lookup(ctx, world.state.node_identity_bindings.len(), signer.len())?;
            if world.node_identity_public_key(signer).map(str::len) != Some(64) {
                return Err(Invalid("historical artifact signer unavailable"));
            }
            lookup(ctx, world.state.node_identity_bindings.len(), signer.len())?;
            // Identity hashes and IDs already have fixed or capped sizes.
            // Reserve verifier scratch before decoding keys or signatures.
            ctx.charge_work(4096, 65536)?;
            let _scratch = ctx
                .memory_budget()
                .reserve(8192, oasis7_proto::memory_budget::MemoryClass::Ordinary)?;
            world
                .validate_module_artifact_identity(manifest)
                .map_err(|_| Invalid("historical artifact signature mismatch"))?;
        }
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

fn historical<'a, C: FnMut() -> bool>(
    world: &'a World,
    key: &str,
    wasm_key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(&'a oasis7_wasm_abi::ModuleManifest, &'a [u8])> {
    lookup(ctx, world.module_registry.records.len(), key.len())?;
    let record = world
        .module_registry
        .records
        .get(key)
        .ok_or(Invalid("historical module unavailable"))?;
    lookup(ctx, world.module_artifacts.len(), wasm_key.len())?;
    lookup(ctx, world.module_artifact_bytes.len(), wasm_key.len())?;
    let bytes = world
        .module_artifact_bytes
        .get(wasm_key)
        .filter(|_| world.module_artifacts.contains(wasm_key))
        .ok_or(Invalid("historical artifact unavailable"))?;
    Ok((&record.manifest, bytes.as_ref()))
}
