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

fn check_active_transition<C: FnMut() -> bool>(
    input: &Evidence<'_>,
    module_id: &str,
    changes: &super::governance::BoundedModuleChanges<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let before = &input.before.module_registry.active;
    let after = &input.after.module_registry.active;
    lookup(ctx, before.len(), module_id.len())?;
    lookup(ctx, after.len(), module_id.len())?;
    let expected = changes.expected_active(module_id, before.get(module_id).map(String::as_str));
    if !same_text(after.get(module_id).map(String::as_str), expected, ctx)? {
        return Err(Invalid("active version changed without approval"));
    }
    Ok(())
}

fn registration_continuity<C: FnMut() -> bool>(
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
    Ok(())
}

#[cfg(test)]
#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
pub(super) fn identity_hash(identity: &ModuleArtifactIdentity) -> Result<Hash32> {
    use crate::world::paged_actions::tests::{quota, work};
    let memory = oasis7_proto::memory_budget::MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false)?;
    paid_identity_hash(identity, &mut ctx)
}

fn paid_identity_hash<C: FnMut() -> bool>(
    identity: &ModuleArtifactIdentity,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Hash32> {
    ctx.charge_work(1, 128)?;
    if !id(&identity.signer_node_id)
        || identity.signature_scheme != ModuleArtifactIdentity::SIGNATURE_SCHEME_ED25519
        || !id(&identity.artifact_signature)
        || !identity
            .artifact_signature
            .starts_with(ModuleArtifactIdentity::SIGNATURE_PREFIX_ED25519_V1)
    {
        return Err(Invalid("expected a signed module artifact identity"));
    }
    // One tuple header, two 32-byte CBOR byte strings and three texts
    // with at most three header bytes each. The source remains borrowed.
    let bound = 1
        + 2 * 34
        + 3 * 3
        + identity.signer_node_id.len()
        + identity.signature_scheme.len()
        + identity.artifact_signature.len();
    let bytes = ctx.canonical_bytes(
        &(
            Hash32::hex(&identity.source_hash)?,
            Hash32::hex(&identity.build_manifest_hash)?,
            &identity.signer_node_id,
            &identity.signature_scheme,
            &identity.artifact_signature,
        ),
        bound,
    )?;
    const DOMAIN: &[u8] = b"oasis7/module-artifact-identity/v1";
    let n = (DOMAIN.len() + 1 + bytes.len()) as u64;
    ctx.charge_work(1 + n.div_ceil(64), n)?;
    Ok(Hash32(domain_hash(DOMAIN, &bytes)))
}

// Only the index owns storage. Interface versions stay in the historical
// registry, and the reservation outlives the vector on every exit.
struct ModuleIndex<'a> {
    rows: Vec<(RuleHashV1, &'a str)>,
    _fee: oasis7_proto::memory_budget::OrdinaryReservation,
}

impl ModuleIndex<'_> {
    fn new<C: FnMut() -> bool>(n: usize, ctx: &mut ControlPageContext<'_, C>) -> Result<Self> {
        ctx.qualify_owned_control_allocations()?;
        let bytes = n
            .checked_mul(size_of::<(RuleHashV1, &str)>())
            .ok_or(Invalid("activation module index size"))?;
        let fee = ctx.memory_budget().reserve_ordinary(bytes)?;
        let mut rows = Vec::new();
        rows.try_reserve_exact(n)
            .map_err(|_| Invalid("activation module index allocation"))?;
        if rows.capacity() != n {
            return Err(Invalid("activation module index capacity"));
        }
        Ok(Self { rows, _fee: fee })
    }
}

// Same spelling as ModuleRegistry::record_key, with both components
// bounded by the activation core identifier check.
fn registry_key<'a>(module: &str, version: &str, buf: &'a mut [u8; 513]) -> Result<&'a str> {
    if !id(module) || !id(version) {
        return Err(Invalid("activation module identifier"));
    }
    let split = module.len();
    let size = split + 1 + version.len();
    buf[..split].copy_from_slice(module.as_bytes());
    buf[split] = b'@';
    buf[split + 1..size].copy_from_slice(version.as_bytes());
    std::str::from_utf8(&buf[..size]).map_err(|_| Invalid("activation module key"))
}

pub(super) fn check<C: FnMut() -> bool>(
    core: &Core,
    input: &Evidence<'_>,
    body: &[u8],
    changes: &super::governance::BoundedModuleChanges<'_>,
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
    let mut modules = ModuleIndex::new(core.artifact_identities.len(), ctx)?;
    for binding in &core.artifact_identities {
        ctx.charge_work(
            2,
            (binding.module_id.len() + binding.module_version.len() + 65) as u64,
        )?;
        let mut registry = [0; 513];
        let key = registry_key(&binding.module_id, &binding.module_version, &mut registry)?;
        let mut hex = [0; 64];
        hex::encode_to_slice(binding.wasm_hash.0, &mut hex)
            .map_err(|_| Invalid("activation wasm key"))?;
        let wasm_key = std::str::from_utf8(&hex).map_err(|_| Invalid("activation wasm key"))?;
        let hash = if let Some(submitted_json) =
            changes.introduced_manifest(&binding.module_id, &binding.module_version)
        {
            lookup(ctx, input.before.module_registry.records.len(), key.len())?;
            if input.before.module_registry.records.contains_key(key) {
                return Err(Invalid("module version already registered before proposal"));
            }
            lookup(ctx, input.before.module_artifacts.len(), wasm_key.len())?;
            lookup(
                ctx,
                input.before.module_artifact_bytes.len(),
                wasm_key.len(),
            )?;
            let prior_bytes = input
                .before
                .module_artifact_bytes
                .get(wasm_key)
                .filter(|_| input.before.module_artifacts.contains(wasm_key))
                .ok_or(Invalid("historical artifact unavailable"))?
                .as_ref();
            let (current, wasm) = historical(input.after, key, wasm_key, ctx)?;
            let manifest = &current.manifest;
            ctx.charge_work(3, 64)?;
            if current.registered_at != input.before.state.time
                || current.audit_event_id.is_some()
                || !same_text(Some(&current.registered_by), Some(changes.author), ctx)?
            {
                return Err(Invalid("registration changed without approval"));
            }
            check_active_transition(input, &binding.module_id, changes, ctx)?;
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
            if !super::governance::manifest_json_matches_typed(submitted_json, manifest, ctx)? {
                return Err(Invalid("module changed without approval"));
            }
            (manifest, hash)
        } else {
            let (prior, prior_bytes) = historical(input.before, key, wasm_key, ctx)?;
            let (current, wasm) = historical(input.after, key, wasm_key, ctx)?;
            let manifest = &current.manifest;
            registration_continuity(prior, current, ctx)?;
            check_active_transition(input, &binding.module_id, changes, ctx)?;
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
            (manifest, hash)
        };
        let (manifest, hash) = hash;
        let identity = manifest
            .artifact_identity
            .as_ref()
            .ok_or(Invalid("missing signed identity"))?;
        if paid_identity_hash(identity, ctx)? != binding.artifact_identity_hash {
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
        modules
            .rows
            .push((hash, manifest.interface_version.as_str()));
    }
    for node in plan.groups.iter().flat_map(|group| &group.nodes) {
        // Sorted slice search uses at most ceil(log2(n)) + 1 tuple
        // comparisons. Charge both sides and the final manifest checks.
        let probes =
            1 + u64::from(usize::BITS - modules.rows.len().saturating_sub(1).leading_zeros());
        let key_bytes = (node.module_id.len() + node.module_version.len() + 32) as u64;
        ctx.charge_work(
            1 + probes,
            2 * (probes * key_bytes + 64 + node.interface_version.len() as u64),
        )?;
        let key = (
            node.module_id.as_str(),
            node.module_version.as_str(),
            Hash32(node.wasm_hash),
        );
        let index = core
            .artifact_identities
            .binary_search_by(|b| b.key().cmp(&key))
            .map_err(|_| Invalid("plan references an uncommitted module"))?;
        if node.module_manifest_hash != modules.rows[index].0
            || node.metering_schedule_hash != core.metering_schedule_hash.0
            || node.interface_version != modules.rows[index].1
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

    #[test]
    fn activation_registry_key_matches_registry_at_both_identifier_limits() {
        let mut buf = [0; 513];
        for name in ["a".to_owned(), "界".repeat(85) + "@"] {
            for version in ["1".to_owned(), "v".repeat(256)] {
                assert_eq!(
                    registry_key(&name, &version, &mut buf).unwrap(),
                    ModuleRegistry::record_key(&name, &version)
                );
            }
        }
        assert!(registry_key(&"x".repeat(257), "v", &mut buf).is_err());
        assert!(registry_key("m", "", &mut buf).is_err());
    }

    #[test]
    fn activation_module_index_holds_exact_capacity_and_releases_on_stop() {
        const CAP: usize = 1 << 20;
        let count = 1024;
        let required = count * size_of::<(RuleHashV1, &str)>();
        for (available, cancel) in [(required - 1, false), (required, false), (required, true)] {
            let memory = MemoryBudget::new(CAP, 0).unwrap();
            let mut io = quota();
            let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || {
                cancel && memory.used() == CAP
            })
            .unwrap();
            let rival = memory
                .reserve_ordinary(CAP - memory.used() - available)
                .unwrap();
            let result = ctx.contribute(|ctx| {
                let mut index = ModuleIndex::new(count, ctx)?;
                assert_eq!(memory.used(), CAP);
                for _ in 0..count {
                    index.rows.push(([0; 32], "test"));
                }
                assert_eq!(index.rows.capacity(), count);
                ctx.charge_work(1, 0)?;
                Ok::<_, StageError>(())
            });
            if cancel {
                assert!(matches!(result, Err(StageError::Control(_))));
            } else if available < required {
                assert!(matches!(result, Err(StageError::Memory(_))));
            } else {
                result.unwrap();
            }
            assert_eq!(ctx.is_poisoned(), cancel || available < required);
            assert_eq!(memory.used(), CAP - available);
            drop(rival);
            drop(ctx);
            assert_eq!(memory.used(), 0);
        }
    }

    #[test]
    fn activation_identity_cancels_while_encoding_and_returns_the_charge() {
        let identity = ModuleArtifactIdentity {
            source_hash: "00".repeat(32),
            build_manifest_hash: "01".repeat(32),
            signer_node_id: "x".repeat(256),
            signature_scheme: "ed25519".into(),
            artifact_signature: format!("modsig:ed25519:v1:{}", "0".repeat(128)),
        };
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let base = std::cell::Cell::new(usize::MAX);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || {
            memory.used() > base.get()
        })
        .unwrap();
        base.set(memory.used());
        let result = ctx.contribute(|ctx| paid_identity_hash(&identity, ctx));
        assert!(matches!(result, Err(StageError::Control(_))));
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), base.get());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
