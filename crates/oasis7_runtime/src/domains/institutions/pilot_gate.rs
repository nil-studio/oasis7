//! `SC-32` 4-class native surface freeze audit and governed single-pilot exclusivity gate
//! (`DES-WR-SC32-V1` §4.1, §5.1.4, §10.1; `SC32-VERIFY-001`).

use std::collections::BTreeMap;

use oasis7_wasm_abi::ModuleRegistry;
use oasis7_world_state::{
    GovernedSc32PilotActivationV1, InstitutionEscrowError, ModuleInstanceCommandTargetV1,
    ProposalStatus, Sc32InstitutionClassV1, sc32_authoritative_disposition,
};

use crate::World;
use crate::util::hash_json;

pub fn sc32_classification_matrix(world: &World) -> BTreeMap<String, String> {
    Sc32InstitutionClassV1::ALL
        .into_iter()
        .map(|class| {
            let disp = match world.sc32_pilot_activation() {
                Some(active) => active.effective_disposition_str(class),
                None => sc32_authoritative_disposition(class).as_str(),
            };
            (class.as_str().to_string(), disp.to_string())
        })
        .collect()
}

pub fn validate_governed_pilot_activation(
    world: &World,
    candidate: &GovernedSc32PilotActivationV1,
) -> Result<(), InstitutionEscrowError> {
    candidate.validate()?;
    let proposal = world
        .proposals
        .get(&candidate.governance_proposal_id)
        .ok_or_else(|| {
            InstitutionEscrowError::pilot_not_activated("governance proposal missing")
        })?;
    if !matches!(
        proposal.status,
        ProposalStatus::Approved { .. } | ProposalStatus::Applied { .. }
    ) {
        return Err(InstitutionEscrowError::pilot_not_activated(
            "governance proposal is not approved/applied",
        ));
    }
    let key = ModuleRegistry::record_key(&candidate.module_id, &candidate.module_version);
    let record =
        world.module_registry.records.get(&key).ok_or_else(|| {
            InstitutionEscrowError::artifact_mismatch("pilot module unregistered")
        })?;
    let reg_hash = hash_json(&record.manifest)
        .map_err(|e| InstitutionEscrowError::codec(format!("hash manifest: {e:?}")))?;
    if record.manifest.wasm_hash != candidate.artifact_hash || reg_hash != candidate.manifest_hash {
        return Err(InstitutionEscrowError::artifact_mismatch(
            "pilot artifact_hash or manifest_hash mismatches module_registry",
        ));
    }
    if let Some(existing) = world.sc32_pilot_activation() {
        if existing.pilot_kind != candidate.pilot_kind {
            return Err(InstitutionEscrowError::exclusivity(
                "concurrent second SC-32 pilot forbidden",
            ));
        }
        if candidate.activation_epoch <= existing.activation_epoch
            || candidate.activated_at_height < existing.activated_at_height
        {
            return Err(InstitutionEscrowError::artifact_mismatch(
                "pilot activation_epoch/height must advance monotonically",
            ));
        }
    }
    Ok(())
}

pub fn resolve_sc32_command_target(
    world: &World,
    world_id: &str,
    instance_id: &str,
) -> Result<(GovernedSc32PilotActivationV1, ModuleInstanceCommandTargetV1), InstitutionEscrowError>
{
    if instance_id == super::SC32_CONSUMED_STORM_CLAIM_RECEIPTS_KEY
        || instance_id == oasis7_agent_api::spatial_beacon::M4_SPATIAL_BEACON_STATE_KEY
    {
        return Err(InstitutionEscrowError::target_mismatch(
            "reserved kernel state key",
        ));
    }
    let active = world
        .sc32_pilot_activation()
        .cloned()
        .ok_or_else(|| InstitutionEscrowError::pilot_not_activated("no SC-32 pilot active"))?;
    let inst = world
        .state
        .module_instances
        .get(instance_id)
        .ok_or_else(|| InstitutionEscrowError::target_missing("module instance missing"))?;
    if !inst.active {
        return Err(InstitutionEscrowError::pilot_not_activated(
            "module instance inactive",
        ));
    }
    let key = ModuleRegistry::record_key(&inst.module_id, &inst.module_version);
    let record = world.module_registry.records.get(&key).ok_or_else(|| {
        InstitutionEscrowError::artifact_mismatch("module registry entry missing")
    })?;
    let manifest_hash = hash_json(&record.manifest)
        .map_err(|e| InstitutionEscrowError::codec(format!("hash manifest: {e:?}")))?;
    if inst.module_id != active.module_id
        || inst.module_version != active.module_version
        || inst.wasm_hash != active.artifact_hash
        || manifest_hash != active.manifest_hash
    {
        return Err(InstitutionEscrowError::artifact_mismatch(
            "instance module/version/artifact/manifest mismatches active pilot",
        ));
    }
    let target = ModuleInstanceCommandTargetV1 {
        world_id: world_id.to_string(),
        module_id: inst.module_id.clone(),
        module_version: inst.module_version.clone(),
        instance_id: inst.instance_id.clone(),
        artifact_hash: inst.wasm_hash.clone(),
        manifest_hash,
        activation_epoch: active.activation_epoch,
    };
    target.validate()?;
    Ok((active, target))
}
