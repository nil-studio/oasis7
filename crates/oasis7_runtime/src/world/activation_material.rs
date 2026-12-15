//! Bind every artifact and plan node to the same activation. Release
//! authorization and live instance checks remain independent obligations.
use super::*;
use oasis7_wasm_abi::ModuleRecord;

// Historical registry strings are borrowed and need not have the wire ID
// bound. Compare in paid chunks without cloning or scanning unrelated records.
fn same_text<C: FnMut() -> bool>(
    before: Option<&str>,
    after: Option<&str>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool> {
    ctx.charge_work(1, 0)?;
    let (Some(a), Some(b)) = (before, after) else {
        return Ok(before.is_none() && after.is_none());
    };
    if a.len() != b.len() {
        return Ok(false);
    }
    for (left, right) in a.as_bytes().chunks(8192).zip(b.as_bytes().chunks(8192)) {
        ctx.charge_work(1, 2 * left.len() as u64)?;
        if left != right {
            return Ok(false);
        }
    }
    Ok(true)
}

// An unchanged active entry can be absent or refer to another version.
// Continuity alone does not establish which instance may run the plan.
fn registration<C: FnMut() -> bool>(
    input: &Evidence<'_>,
    module_id: &str,
    prior: &ModuleRecord,
    current: &ModuleRecord,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    ctx.charge_work(3, 64)?;
    if prior.registered_at != current.registered_at
        || prior.audit_event_id != current.audit_event_id
        || !same_text(
            Some(&prior.registered_by),
            Some(&current.registered_by),
            ctx,
        )?
    {
        return Err(Invalid("registration changed without approval"));
    }
    let before = &input.before.module_registry.active;
    let after = &input.after.module_registry.active;
    lookup(ctx, before.len(), module_id.len())?;
    lookup(ctx, after.len(), module_id.len())?;
    if !same_text(
        before.get(module_id).map(String::as_str),
        after.get(module_id).map(String::as_str),
        ctx,
    )? {
        return Err(Invalid("active version changed without approval"));
    }
    Ok(())
}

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
    body: &[u8],
    limits: &mut Limits,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(
    oasis7_proto::memory_budget::ReservedValue<RulePlanV1>,
    RuleHashV1,
)> {
    let plan = super::plan_decode::decode(body, limits.plan, ctx)?;
    if !rule_plan_encoding_matches_v1(&plan, body, limits.plan)
        .map_err(|_| Invalid("plan encoding"))?
    {
        return Err(Invalid("noncanonical plan body"));
    }
    ctx.charge_work(1, 8)?;
    if input.before.release_security_policy() != input.after.release_security_policy() {
        return Err(Invalid("release policy changed during publication"));
    }
    let mut modules = Vec::with_capacity(core.artifact_identities.len());
    for binding in &core.artifact_identities {
        let key = ModuleRegistry::record_key(&binding.module_id, &binding.module_version);
        let wasm_key = hex::encode(binding.wasm_hash.0);
        let (prior, prior_bytes) = historical(input.before, &key, &wasm_key, ctx)?;
        let (current, wasm) = historical(input.after, &key, &wasm_key, ctx)?;
        registration(input, &binding.module_id, prior, current, ctx)?;
        let manifest = &current.manifest;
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
        if manifest_hash(&prior.manifest, remaining, ctx)? != hash {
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
) -> Result<(&'a ModuleRecord, &'a [u8])> {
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
    Ok((record, bytes.as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::paged_actions::tests::{quota, work};
    use oasis7_proto::memory_budget::MemoryBudget;

    #[test]
    fn registration_continuity_charges_both_sides_of_the_last_chunk() {
        let text = "x".repeat(8193);
        let exact = 2 * text.len() as u64;
        for bytes in [exact - 1, exact] {
            let memory = MemoryBudget::new(1 << 20, 0).unwrap();
            let mut io = quota();
            let mut budget = work();
            budget.bytes_remaining = bytes;
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, budget, 100_000, || false).unwrap();
            let result = same_text(Some(&text), Some(&text), &mut ctx);
            assert_eq!(ctx.is_poisoned(), bytes < exact);
            if bytes < exact {
                assert!(result.is_err());
            } else {
                assert!(result.unwrap());
            }
        }
    }
}
