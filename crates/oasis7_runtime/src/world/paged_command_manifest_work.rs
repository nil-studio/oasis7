//! Work-only bound of the actual ModuleManifest derived equality graph.
use super::*;
fn text<C: FnMut() -> bool>(s: &str, d: usize, ctx: &mut ControlPageContext<'_, C>) -> Result<()> {
    ctx.charge_work_at_depth(2, mul(s.len(), 2)? as u64, d)?;
    Ok(())
}
fn optional<C: FnMut() -> bool>(
    s: &Option<String>,
    d: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    ctx.charge_work_at_depth(1, 0, d)?;
    if let Some(s) = s {
        text(s, d, ctx)?;
    }
    Ok(())
}
fn list<C: FnMut() -> bool>(
    v: &[String],
    d: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    ctx.charge_work_at_depth(mul(v.len(), 2)? as u64, 0, d)?;
    for s in v {
        text(s, d + 1, ctx)?;
    }
    Ok(())
}
pub(super) fn manifest<C: FnMut() -> bool>(
    m: &ModuleManifest,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let ModuleManifest {
        module_id,
        name,
        version,
        kind: _,
        role: _,
        wasm_hash,
        interface_version,
        exports,
        subscriptions,
        required_caps,
        abi_contract,
        artifact_identity,
        limits,
    } = m;
    ctx.charge_work_at_depth(16, 0, 0)?;
    for s in [module_id, name, version, wasm_hash, interface_version] {
        text(s, 1, ctx)?;
    }
    list(exports, 1, ctx)?;
    list(required_caps, 1, ctx)?;
    ctx.charge_work_at_depth(mul(subscriptions.len(), 2)? as u64, 0, 1)?;
    for value in subscriptions {
        let ModuleSubscription {
            event_kinds,
            action_kinds,
            stage: _,
            filters,
        } = value;
        list(event_kinds, 3, ctx)?;
        list(action_kinds, 3, ctx)?;
        ctx.charge_work_at_depth(1, 0, 3)?;
        if let Some(value) = filters {
            for _ in 0..2 {
                crate::world::effect_event_stage::EffectEventStage::json_clone_allocation(
                    value, 3, ctx,
                )
                .map_err(stage_error)?;
            }
        }
    }
    let ModuleAbiContract {
        abi_version: _,
        input_schema,
        output_schema,
        cap_slots,
        policy_hooks,
        gameplay,
        declarations,
    } = abi_contract;
    ctx.charge_work_at_depth(2, 0, 1)?;
    optional(input_schema, 2, ctx)?;
    optional(output_schema, 2, ctx)?;
    let height = usize::BITS - cap_slots.len().max(1).leading_zeros();
    ctx.charge_work_at_depth(
        add(mul(cap_slots.len(), 5)?, height as usize + 1)? as u64,
        0,
        2,
    )?;
    for (key, value) in cap_slots {
        text(key, 3, ctx)?;
        text(value, 3, ctx)?;
    }
    list(policy_hooks, 2, ctx)?;
    if let Some(value) = gameplay {
        let GameplayContract {
            kind: _,
            game_modes,
            min_players: _,
            max_players: _,
        } = value;
        ctx.charge_work_at_depth(4, 0, 2)?;
        list(game_modes, 3, ctx)?;
    }
    let ModuleSchemaDeclarations { commands } = declarations;
    ctx.charge_work_at_depth(mul(commands.len(), 2)? as u64, 0, 3)?;
    for value in commands {
        let ModuleCommandDeclaration {
            namespace,
            name,
            schema_version: _,
            schema_hash,
            max_payload_bytes: _,
        } = value;
        ctx.charge_work_at_depth(2, 0, 4)?;
        for s in [namespace, name, schema_hash] {
            text(s, 4, ctx)?;
        }
    }
    if let Some(value) = artifact_identity {
        let ModuleArtifactIdentity {
            source_hash,
            build_manifest_hash,
            signer_node_id,
            signature_scheme,
            artifact_signature,
        } = value;
        for s in [
            source_hash,
            build_manifest_hash,
            signer_node_id,
            signature_scheme,
            artifact_signature,
        ] {
            text(s, 2, ctx)?;
        }
    }
    let ModuleLimits {
        max_mem_bytes: _,
        max_gas: _,
        max_call_rate: _,
        max_output_bytes: _,
        max_effects: _,
        max_emits: _,
    } = limits;
    ctx.charge_work_at_depth(6, 0, 1)?;
    Ok(())
}
