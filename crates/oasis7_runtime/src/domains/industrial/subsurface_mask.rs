//! Anti-oracle subsurface discovery quote & reveal helpers for `World`.

use oasis7_agent_api::spatial_beacon::FragmentMaterialKind;
use oasis7_agent_api::world_action::M4_CAPABILITY_BACKPRESSURE_STATE_KEY;
use oasis7_wasm_abi::ModuleStateUpdate;
use serde::{Deserialize, Serialize};

use super::{NativeBuiltinRecipeQuote, World, WorldError};
use crate::WorldEventBody;

pub use oasis7_world_state::subsurface_discovery::{
    M4_SUBSURFACE_DISCOVERY_STATE_KEY, SUBSURFACE_HIDDEN_ORACLE_FIELDS,
    SubsurfaceDiscoveryOutcomeV1, SubsurfaceDiscoveryRegistryV1, SubsurfaceDiscoveryRuleVersionV1,
    SubsurfaceDiscoverySlotV1, SubsurfaceDiscoveryTriggerKindV1, SubsurfacePocketRevealedV1,
    SubsurfacePublicMaskV1, SubsurfaceRevealedSummaryV1, SubsurfaceRewardTierV1,
    derive_subsurface_discovery_slot, sanitize_json_for_unrevealed_subsurface,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubsurfaceMaskedRecipeQuoteV1 {
    pub quote: NativeBuiltinRecipeQuote,
    pub subsurface: SubsurfacePublicMaskV1,
}

fn site_seed(site_id: &str, ver: u32) -> u64 {
    let mut h = blake3::Hasher::new();
    h.update(b"oasis7.m4.subsurface_discovery.site_seed.v1:");
    h.update(&ver.to_le_bytes());
    h.update(site_id.as_bytes());
    u64::from_le_bytes(h.finalize().as_bytes()[..8].try_into().unwrap_or_default())
}

fn dist_err(e: impl std::fmt::Debug) -> WorldError {
    WorldError::DistributedValidationFailed {
        reason: format!("{e:?}"),
    }
}

impl World {
    fn put_mod(&mut self, id: &str, trace_id: String, state: Vec<u8>) -> Result<(), WorldError> {
        let u = ModuleStateUpdate {
            module_id: id.into(),
            trace_id,
            state,
        };
        self.append_event(WorldEventBody::ModuleStateUpdated(u), None)
            .map(|_| ())
    }

    pub fn enable_deterministic_subsurface_discovery(
        &mut self,
        world_seed: u64,
        ver: u32,
    ) -> Result<usize, WorldError> {
        let mut reg = self
            .state
            .subsurface_discovery_registry()
            .map_err(dist_err)?;
        let rv = SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 {
            rule_manifest_version: ver,
        };
        reg.rule_version = rv;
        let spatial = self.state.spatial_beacon_registry().map_err(dist_err)?;
        let mut n = 0usize;
        for (id, env) in &spatial.site_environments {
            if !reg.slots.contains_key(id)
                && let Some(s) = derive_subsurface_discovery_slot(world_seed, id, env.material, rv)
            {
                reg.slots.insert(id.clone(), s);
                n += 1;
            }
        }
        let tr = format!("subsurface-enable-{world_seed}-{ver}");
        self.put_mod(M4_SUBSURFACE_DISCOVERY_STATE_KEY, tr, reg.encode_bytes())?;
        Ok(n)
    }

    pub(in crate::world) fn seed_subsurface_slot_if_active_journaled(
        &mut self,
        site_id: &str,
        mat: FragmentMaterialKind,
        mv: u32,
    ) -> Result<bool, WorldError> {
        use SubsurfaceDiscoveryRuleVersionV1::{DeterministicSubsurfaceV1 as Det, LegacyDisabled};
        let mut reg = self
            .state
            .subsurface_discovery_registry()
            .map_err(dist_err)?;
        let rv = match reg.rule_version {
            a @ Det { .. } => a,
            LegacyDisabled if mv >= 2 => Det {
                rule_manifest_version: mv,
            },
            LegacyDisabled => return Ok(false),
        };
        if reg.slots.contains_key(site_id) {
            return Ok(false);
        }
        let ver = rv.active_manifest_version().unwrap_or(mv);
        let Some(s) = derive_subsurface_discovery_slot(site_seed(site_id, ver), site_id, mat, rv)
        else {
            return Ok(false);
        };
        reg.rule_version = rv;
        reg.slots.insert(site_id.into(), s);
        let tr = format!("subsurface-seed-{site_id}-v{ver}");
        self.put_mod(M4_SUBSURFACE_DISCOVERY_STATE_KEY, tr, reg.encode_bytes())?;
        Ok(true)
    }

    pub(in crate::world) fn record_subsurface_mining_cycle_journaled(
        &mut self,
        site_id: &str,
        delta: u32,
    ) -> Result<Option<u32>, WorldError> {
        if delta == 0
            || !self
                .state
                .module_states
                .contains_key(M4_SUBSURFACE_DISCOVERY_STATE_KEY)
        {
            return Ok(None);
        }
        let mut reg = self
            .state
            .subsurface_discovery_registry()
            .map_err(dist_err)?;
        if reg.rule_version == SubsurfaceDiscoveryRuleVersionV1::LegacyDisabled {
            return Ok(None);
        }
        let Some(slot) = reg.slots.get_mut(site_id) else {
            return Ok(None);
        };
        slot.settled_mining_cycles = slot.settled_mining_cycles.saturating_add(delta);
        let n = slot.settled_mining_cycles;
        let tr = format!("subsurface-cycle-{site_id}-{n}");
        self.put_mod(M4_SUBSURFACE_DISCOVERY_STATE_KEY, tr, reg.encode_bytes())?;
        Ok(Some(n))
    }

    pub fn builtin_recipe_quote_subsurface_masked(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
    ) -> Result<SubsurfaceMaskedRecipeQuoteV1, WorldError> {
        let quote = self.builtin_recipe_quote(agent, factory, recipe, batches)?;
        let subsurface = self
            .state
            .factories
            .get(factory)
            .map(|r| self.state.subsurface_masked_quote_view(&r.site_id))
            .unwrap_or_else(SubsurfacePublicMaskV1::legacy_none);
        Ok(SubsurfaceMaskedRecipeQuoteV1 { quote, subsurface })
    }

    pub fn try_reveal_subsurface_pocket_at_site(
        &mut self,
        site_id: &str,
        target_factory_id: &str,
        operator_agent_id: &str,
        trigger_kind: SubsurfaceDiscoveryTriggerKindV1,
    ) -> Result<SubsurfaceDiscoveryOutcomeV1, WorldError> {
        self.state
            .try_reveal_subsurface_pocket(
                site_id,
                target_factory_id,
                operator_agent_id,
                trigger_kind,
            )
            .map_err(dist_err)
    }

    pub fn settle_subsurface_reveal_journaled(
        &mut self,
        site: &str,
        fac: &str,
        op: &str,
        trig: SubsurfaceDiscoveryTriggerKindV1,
    ) -> Result<SubsurfaceDiscoveryOutcomeV1, WorldError> {
        if !self
            .state
            .module_states
            .contains_key(M4_SUBSURFACE_DISCOVERY_STATE_KEY)
        {
            return Ok(SubsurfaceDiscoveryOutcomeV1::NotConfigured {
                site_id: site.into(),
            });
        }
        let mut p = self.state.clone();
        let out = p
            .try_reveal_subsurface_pocket(site, fac, op, trig)
            .map_err(dist_err)?;
        if let SubsurfaceDiscoveryOutcomeV1::Revealed(ref r) = out {
            let t = r.settled_at_tick;
            let bp_key = M4_CAPABILITY_BACKPRESSURE_STATE_KEY;
            if !r.held_in_output_buffer.is_empty()
                && let Some(bp) = p.module_states.get(bp_key).cloned()
            {
                self.put_mod(bp_key, format!("subsurface-hold-{site}-{t}"), bp)?;
            }
            if let Some(reg) = p
                .module_states
                .get(M4_SUBSURFACE_DISCOVERY_STATE_KEY)
                .cloned()
            {
                let k = M4_SUBSURFACE_DISCOVERY_STATE_KEY;
                self.put_mod(k, format!("subsurface-reveal-{site}-{t}"), reg)?;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests;
