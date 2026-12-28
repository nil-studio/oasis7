//! Subject admission and unattached retained-reader accounting for paged commands.
use super::*;

pub(super) fn retained_error_bytes() -> Result<usize> {
    const SOURCE: &str = "verified formal history reader is not attached";
    const PREFIX: &str = "retained history unavailable: ";
    // The original reader owns SOURCE, then Display's formatting buffer can
    // coexist until WorldError takes the formatted text.
    add(
        SOURCE.len(),
        add(mul(add(PREFIX.len(), SOURCE.len())?, 4)?, 8)?,
    )
}

fn lookup_work<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    count: usize,
    key: &str,
    calls: usize,
) -> Result<()> {
    let visits = super::super::tree_comparisons(count, calls)?;
    ctx.charge_work(visits as u64, mul(mul(visits, key.len())?, 2)? as u64)?;
    Ok(())
}
fn pair_work<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    a: &str,
    b: &str,
) -> Result<()> {
    ctx.charge_work(1, add(a.len(), b.len())? as u64)?;
    Ok(())
}
pub(super) fn subject_admission<C: FnMut() -> bool>(
    w: &World,
    who: &CapabilitySubject,
    manifest: &ModuleManifest,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<MemoryReservation> {
    ctx.qualify_owned_control_allocations()?;
    let mut phase = 0usize;
    match who {
        CapabilitySubject::Agent {
            agent_id,
            owner_binding,
            generation: _,
        } => {
            lookup_work(ctx, w.state.agents.len(), agent_id, 1)?;
            pair_work(ctx, agent_id, agent_id)?;
            let n = w
                .state
                .world_rules
                .as_ref()
                .map_or(0, |r| r.agent_orders.len());
            let height = usize::BITS - n.max(1).leading_zeros();
            // BTree values iteration: descent + at most two edges per entry;
            // the original predicates add Eq, delivered, and phase reads.
            let scan_visits = add(add(mul(n, 5)?, height as usize)?, 1)?;
            let scan_bytes = mul(mul(n, agent_id.len())?, 2)?;
            ctx.charge_work(scan_visits as u64, scan_bytes as u64)?;
            let manufactured = w.state.is_manufactured_agent(agent_id);
            ctx.charge_work(
                mul(scan_visits, if manufactured { 4 } else { 1 })? as u64,
                mul(scan_bytes, if manufactured { 4 } else { 1 })? as u64,
            )?;
            if !manufactured {
                lookup_work(
                    ctx,
                    w.capability_revocation_state.agent_identities.len(),
                    agent_id,
                    2,
                )?;
                if let Some(identity) = w.capability_revocation_state.agent_identities.get(agent_id)
                {
                    phase = identity.owner_binding.len();
                    ctx.charge_work(1, identity.owner_binding.len() as u64)?;
                    pair_work(ctx, &identity.owner_binding, owner_binding)?;
                }
            } else {
                lookup_work(ctx, w.state.agents.len(), agent_id, 1)?;
                lookup_work(ctx, w.state.agent_claims.len(), agent_id, 2)?;
                lookup_work(
                    ctx,
                    w.state.agent_claim_acquisition_sequences.len(),
                    agent_id,
                    1,
                )?;
                lookup_work(
                    ctx,
                    w.capability_revocation_state
                        .manufactured_identity_acquisition_sequences
                        .len(),
                    agent_id,
                    1,
                )?;
                lookup_work(
                    ctx,
                    w.capability_revocation_state.agent_identities.len(),
                    agent_id,
                    1,
                )?;
                // The original binding uses the already-streaming JSON hash
                // kernel. There is no former Vec to charge in this source.
                let m = &w.chain_resource_manifest;
                if let Some(genesis) = m.genesis_ref.as_deref().filter(|s| !s.is_empty())
                    && !m.world_id.is_empty()
                    && !m.chain_id.is_empty()
                {
                    let text = add(add(m.world_id.len(), m.chain_id.len())?, genesis.len())?;
                    let json = add(
                        mul(text, 6)?,
                        "oasis7-world-rule-world-v1".len() + 8 + 3 + 2,
                    )?;
                    ctx.charge_work(
                        add(add(mul(json, 4)?, json.div_ceil(64))?, 32)? as u64,
                        add(mul(json, 2)?, 64)? as u64,
                    )?;
                    phase = add(phase, 64)?;
                }
                ctx.charge_work(2, 128)?; // quote binding vs computed plain64
                if let Some(claim) = w.state.agent_claims.get(agent_id)
                    && let Some(source) = &claim.control_source
                {
                    pair_work(ctx, &claim.target_agent_id, agent_id)?;
                    pair_work(ctx, &claim.claim_owner_id, &source.root_agent_id)?;
                    lookup_work(
                        ctx,
                        w.state.starter_oc_claims.len(),
                        &source.root_agent_id,
                        2,
                    )?;
                    lookup_work(
                        ctx,
                        w.capability_revocation_state.agent_identities.len(),
                        &source.root_agent_id,
                        1,
                    )?;
                    if let Some(root) = w.state.starter_oc_claims.get(&source.root_agent_id) {
                        lookup_work(ctx, w.state.agents.len(), &root.agent_id, 1)?;
                        pair_work(ctx, &root.agent_id, &source.root_agent_id)?;
                        pair_work(ctx, &root.player_id, &source.player_id)?;
                        // ResolvedOwner clones these three strings; its
                        // source-id formatting may grow before returning.
                        phase = add(
                            phase,
                            add(source.root_agent_id.len(), source.player_id.len())?,
                        )?;
                        phase = add(phase, root.public_key.as_ref().map_or(0, String::len))?;
                        phase = add(phase, add(mul("manufactured_claim:".len() + 64, 4)?, 8)?)?;
                        let cloned = add(
                            add(source.root_agent_id.len(), source.player_id.len())?,
                            root.public_key.as_ref().map_or(0, String::len),
                        )?;
                        let formatted = "manufactured_claim:".len() + 64;
                        ctx.charge_work(4, add(cloned, mul(formatted, 2)?)? as u64)?;
                        pair_work(ctx, &source.player_id, &source.player_id)?; // rev root binding
                        pair_work(ctx, &source.player_id, owner_binding)?; // final identity binding
                    }
                }
                ctx.charge_work(128, 0)?; // all fixed tag/empty/sequence checks
            }
        }
        CapabilitySubject::Module {
            module_id,
            module_version,
            instance_id,
        } => {
            pair_work(ctx, module_id, &manifest.module_id)?;
            pair_work(ctx, module_version, &manifest.version)?;
            lookup_work(ctx, w.state.module_instances.len(), instance_id, 1)?;
            ctx.charge_work(
                8,
                mul(
                    add(
                        add(module_id.len(), module_version.len())?,
                        add(instance_id.len(), manifest.wasm_hash.len())?,
                    )?,
                    2,
                )? as u64,
            )?;
        }
        CapabilitySubject::System {
            system_id,
            epoch: _,
        } => lookup_work(
            ctx,
            w.capability_revocation_state.system_identities.len(),
            system_id,
            1,
        )?,
    }
    Ok(ctx.memory_budget().reserve(phase, MemoryClass::Ordinary)?)
}

pub(super) fn read_unattached_context<C: FnMut() -> bool>(
    world: &World,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<oasis7_agent_api::CapabilityInvocationContext>> {
    if world.formal_history_reader.is_some() {
        return Err(PagedActionError::Unsupported(
            "legacy Formal/BFT Effects profile",
        ));
    }
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        const SOURCE: &str = "verified formal history reader is not attached";
        const PREFIX: &str = "retained history unavailable: ";
        ctx.charge_work(2, add(mul(SOURCE.len(), 2)?, PREFIX.len())? as u64)?;
        let fee = ctx
            .memory_budget()
            .reserve(retained_error_bytes()?, MemoryClass::Ordinary)?;
        match world.read_retained_capability_invocation_context(key) {
            Err(error) => Err(stage_error(StageError::PaidWorld {
                error: error.into(),
                _fee: fee,
            })),
            Ok(_) => Err(PagedActionError::Invalid(
                "unattached retained reader contract",
            )),
        }
    })
}
