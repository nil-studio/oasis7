//! Anti-oracle subsurface discovery quote & reveal helpers for `World`.

use std::collections::BTreeMap;

use oasis7_agent_api::phase3_midgame_economy::{
    Phase3MidgameRuleModeV1, Phase3RecipeSpecV1, consume_sensor_pack_survey_unit,
    phase3_comparative_advantage_recipes,
};
use oasis7_agent_api::phase4_playability_escort::Phase4PlayabilityRuleModeV1;
use oasis7_agent_api::spatial_beacon::FragmentMaterialKind;
use oasis7_agent_api::world_action::{
    CapabilityItemKind, M4_CAPABILITY_BACKPRESSURE_STATE_KEY, MountedCapabilityStatus,
};
use oasis7_wasm_abi::ModuleStateUpdate;
pub use oasis7_world_state::pitstop_and_regional_recognition::{
    M4_REGIONAL_SUPPLY_RECOGNITION_STATE_KEY, RegionalSupplyDownstreamUseInputV1,
    RegionalSupplyRecognitionLedgerV1, RegionalSupplyRecognitionReceiptV1,
    world_phase4_playability_rule_mode,
};
pub use oasis7_world_state::regional_charter_sink::{
    M4_REGIONAL_CHARTER_SINK_STATE_KEY, RegionalCharterDemandSlotV1,
    RegionalCharterFulfillmentReceiptV1, RegionalCharterLedgerStateV1,
    derive_regional_charter_slot_v1,
};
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

    pub(crate) fn seed_subsurface_slot_if_active_journaled(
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

    pub(crate) fn record_subsurface_mining_cycle_journaled(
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
            if trig == SubsurfaceDiscoveryTriggerKindV1::SensorPackSurvey
                && self.phase3_midgame_rule_mode().is_active()
                && let Ok(mut bp) = p.capability_backpressure_registry()
                && let Some(slot) = bp.mounted_slots.values_mut().find(|s| {
                    s.kind == CapabilityItemKind::SensorPack && s.owner_id == op && s.is_active()
                })
                && let Ok((next, retired)) = consume_sensor_pack_survey_unit(
                    slot.remaining_service_units,
                    Phase3MidgameRuleModeV1::ActiveV1,
                )
            {
                slot.remaining_service_units = next;
                if retired {
                    slot.status = MountedCapabilityStatus::Retired {
                        retired_at_tick: t,
                        reason: "sensor_pack_service_units_exhausted".into(),
                    };
                }
                self.put_mod(
                    bp_key,
                    format!("subsurface-wear-{site}-{t}"),
                    bp.encode_bytes(),
                )?;
            }
        }
        Ok(out)
    }

    /// Exposes the rule-gated Phase-3 comparative-advantage recipe catalog.
    pub const fn phase3_comparative_advantage_recipes_catalog() -> &'static [Phase3RecipeSpecV1] {
        phase3_comparative_advantage_recipes()
    }

    /// Reads the active Phase-3 midgame rule mode (defaults to `LegacyDisabled`).
    pub fn phase3_midgame_rule_mode(&self) -> Phase3MidgameRuleModeV1 {
        self.regional_charter_ledger()
            .map(|l| l.mode)
            .unwrap_or_default()
    }

    /// Loads the regional charter sink ledger or returns the empty legacy default.
    pub fn regional_charter_ledger(&self) -> Result<RegionalCharterLedgerStateV1, WorldError> {
        let Some(raw) = self
            .state
            .module_states
            .get(M4_REGIONAL_CHARTER_SINK_STATE_KEY)
        else {
            return Ok(RegionalCharterLedgerStateV1::default());
        };
        serde_json::from_slice(raw).map_err(dist_err)
    }

    /// Activates Phase-3 midgame rules and registers a deterministic regional charter slot.
    pub fn enable_phase3_midgame_regional_charter(
        &mut self,
        world_seed: &[u8],
        region_id: &str,
        charter_epoch: u64,
        epoch_duration_ticks: u64,
        rule_version: u32,
    ) -> Result<RegionalCharterDemandSlotV1, WorldError> {
        let mut ledger = self.regional_charter_ledger()?;
        ledger.mode = Phase3MidgameRuleModeV1::ActiveV1;
        let slot = derive_regional_charter_slot_v1(
            world_seed,
            region_id,
            charter_epoch,
            self.state.time,
            epoch_duration_ticks,
            rule_version,
        );
        ledger.register_slot(slot.clone());
        let bytes = serde_json::to_vec(&ledger).map_err(dist_err)?;
        let tr = format!("phase3-charter-{region_id}-e{charter_epoch}-v{rule_version}");
        self.put_mod(M4_REGIONAL_CHARTER_SINK_STATE_KEY, tr, bytes)?;
        Ok(slot)
    }

    /// Settles an explicit colocated regional charter fulfillment request and journals the ledger.
    pub fn fulfill_regional_charter_journaled(
        &mut self,
        request_id: &str,
        charter_id: &str,
        owner_id: &str,
        site_id: &str,
        site_inventory: &mut BTreeMap<String, u64>,
        deliver_qty: u64,
    ) -> Result<RegionalCharterFulfillmentReceiptV1, WorldError> {
        let mut ledger = self.regional_charter_ledger()?;
        let receipt = ledger
            .fulfill_regional_charter_v1(
                request_id,
                charter_id,
                owner_id,
                site_id,
                site_inventory,
                true,
                deliver_qty,
                self.state.time,
            )
            .map_err(dist_err)?;
        let bytes = serde_json::to_vec(&ledger).map_err(dist_err)?;
        let tr = format!("phase3-charter-fulfill-{request_id}");
        self.put_mod(M4_REGIONAL_CHARTER_SINK_STATE_KEY, tr, bytes)?;
        Ok(receipt)
    }

    /// Reads the active Phase-4 playability escort rule mode (defaults to `LegacyDisabled`).
    pub fn phase4_playability_rule_mode(&self) -> Phase4PlayabilityRuleModeV1 {
        world_phase4_playability_rule_mode(&self.state)
    }

    /// Loads the regional supply reciprocal recognition ledger or returns the empty default.
    pub fn regional_supply_recognition_ledger(
        &self,
    ) -> Result<RegionalSupplyRecognitionLedgerV1, WorldError> {
        let Some(raw) = self
            .state
            .module_states
            .get(M4_REGIONAL_SUPPLY_RECOGNITION_STATE_KEY)
        else {
            return Ok(RegionalSupplyRecognitionLedgerV1::default());
        };
        serde_json::from_slice(raw).map_err(dist_err)
    }

    /// Enables Phase-4 playability escort rules on this world in a journaled state update.
    pub fn enable_phase4_playability_escort(&mut self) -> Result<(), WorldError> {
        let mut ledger = self.regional_supply_recognition_ledger()?;
        ledger.mode = Phase4PlayabilityRuleModeV1::ActiveV1;
        let bytes = serde_json::to_vec(&ledger).map_err(dist_err)?;
        self.put_mod(
            M4_REGIONAL_SUPPLY_RECOGNITION_STATE_KEY,
            "phase4-escort-enable-v1".into(),
            bytes,
        )
    }

    /// Records verified downstream manufacturing use of regional supply and journals recognition.
    pub fn record_regional_supply_downstream_use_journaled(
        &mut self,
        input: &RegionalSupplyDownstreamUseInputV1<'_>,
    ) -> Result<RegionalSupplyRecognitionReceiptV1, WorldError> {
        let mut ledger = self.regional_supply_recognition_ledger()?;
        let receipt = ledger
            .record_downstream_supply_use_v1(input)
            .map_err(dist_err)?;
        let bytes = serde_json::to_vec(&ledger).map_err(dist_err)?;
        let tr = format!("phase4-reg-supply-{}", receipt.settlement_id);
        self.put_mod(M4_REGIONAL_SUPPLY_RECOGNITION_STATE_KEY, tr, bytes)?;
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests;
