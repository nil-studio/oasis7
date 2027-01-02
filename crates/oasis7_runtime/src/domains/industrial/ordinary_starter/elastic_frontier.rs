//! Deterministic on-demand frontier ring parcel materialization and `< 4` expansion operator.
//! Preserves every published ring offer's `ordinary_starter_offer_digest` unchanged.

use oasis7_agent_api::spatial_beacon::{
    FRAGMENT_MATERIAL_TABLE_MANIFEST_VERSION as MANIFEST_VER,
    FragmentMaterialKind::{self, Carbon, Metal, Silicate},
    M4_SPATIAL_BEACON_STATE_KEY, SiteFragmentEnvironmentBindingV1,
};
use oasis7_agent_api::world_action::{
    MaterialLedgerId, ORDINARY_STARTER_FACTORY_KIND as SMELTER_KIND, ORDINARY_STARTER_RING_SLOTS,
    OrdinaryStarterOfferV1, OrdinaryStarterSlotInputV1, ResourceKind,
    ordinary_starter_ring_offer_id, ordinary_starter_ring_slot_range,
    ordinary_starter_unbounded_parcel_ring,
};
use oasis7_agent_api::world_geometry::ChunkCoord;
use oasis7_agent_api::world_quote::{
    MATERIAL_FRAGMENT_CARBON_VEIN as CV, MATERIAL_FRAGMENT_COPPER_VEIN as UV,
    MATERIAL_FRAGMENT_IRON_VEIN as IV, MATERIAL_FRAGMENT_SILICATE_VEIN as SV,
    ORDINARY_STARTER_PARCEL_FACILITY_ROLES, builtin_or_progression_factory_spec,
    ordinary_starter_parcel_facility_id, progression_factory_construction_electricity_cost,
};
use oasis7_wasm_abi::ModuleStateUpdate;
use oasis7_world_state::subsurface_discovery::{
    M4_SUBSURFACE_DISCOVERY_STATE_KEY, SubsurfaceDiscoveryRuleVersionV1,
    derive_subsurface_discovery_slot,
};
use oasis7_world_state::world_rules::inspect_elastic_frontier_rings;

use crate::{
    FactoryConstructionPowerMode, FactoryConstructionPowerProfileV1, FactoryProfileV1,
    FactorySiteAuthorityV1, STARTER_ASSEMBLER_FACTORY_ID as ASSEMBLER_KIND, World, WorldEventBody,
};

pub const FRONTIER_STARTER_CONSTRUCTION_POWER: i64 = 10;

pub fn frontier_parcel_biome_unbounded(
    slot_index: usize,
) -> Result<(FragmentMaterialKind, ChunkCoord, [(&'static str, i64); 4]), String> {
    let ring = ordinary_starter_unbounded_parcel_ring(slot_index)
        .ok_or("frontier parcel slot_index must be >= 1")?;
    let slot_in_ring = (slot_index - 1) % ORDINARY_STARTER_RING_SLOTS + 1;
    let x = i32::try_from(slot_in_ring).unwrap_or(i32::MAX);
    let y_base = i32::try_from((ring - 1).saturating_mul(8)).unwrap_or(i32::MAX - 8);
    let coord = |dy: i32| ChunkCoord {
        x,
        y: y_base.saturating_add(dy),
        z: 0,
    };
    let ring_i64 = i64::from(ring);
    let scale = |amt: i64| amt.saturating_mul(3 + ring_i64) / 4;
    Ok(match slot_index % 3 {
        1 => (
            Metal,
            coord(1),
            [
                (IV, scale(240)),
                (CV, scale(80)),
                (UV, scale(20)),
                (SV, scale(20)),
            ],
        ),
        2 => (
            Carbon,
            coord(3),
            [
                (CV, scale(240)),
                (IV, scale(120)),
                (UV, scale(40)),
                (SV, scale(40)),
            ],
        ),
        _ => (
            Silicate,
            coord(5),
            [
                (UV, scale(200)),
                (IV, scale(100)),
                (CV, scale(80)),
                (SV, scale(220)),
            ],
        ),
    })
}

fn facility_construction_power(kind: &str) -> Result<i64, String> {
    if kind == SMELTER_KIND || kind == ASSEMBLER_KIND {
        return Ok(FRONTIER_STARTER_CONSTRUCTION_POWER);
    }
    progression_factory_construction_electricity_cost(kind)
        .ok_or_else(|| format!("frontier progression construction power unavailable for {kind}"))
}

fn site_subsurface_seed(site_id: &str, version: u32) -> u64 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"oasis7.m4.subsurface_discovery.site_seed.v1:");
    hasher.update(&version.to_le_bytes());
    hasher.update(site_id.as_bytes());
    u64::from_le_bytes(
        hasher.finalize().as_bytes()[..8]
            .try_into()
            .unwrap_or_default(),
    )
}

impl World {
    pub fn materialize_frontier_ring(
        &mut self,
        supplier_agent_id: &str,
        location_id: &str,
        ring: u32,
        input_batches: u32,
    ) -> Result<OrdinaryStarterOfferV1, String> {
        let offer_id =
            ordinary_starter_ring_offer_id(ring).ok_or("frontier ring index must be >= 1")?;
        let slot_range =
            ordinary_starter_ring_slot_range(ring).ok_or("frontier ring slot range overflow")?;
        let world_binding = self
            .world_rule_binding()
            .ok_or("frontier ring materialization requires a bound world genesis")?;
        if self
            .state
            .world_rules
            .as_ref()
            .is_some_and(|r| r.ordinary_starter.offers.contains_key(&offer_id))
        {
            return Err(format!(
                "frontier ring {ring} ({offer_id}) already materialized"
            ));
        }
        let now = self.state.time;
        let mut spatial = self
            .state
            .spatial_beacon_registry()
            .map_err(|e| format!("frontier spatial registry: {e:?}"))?;
        let mut subsurface = self
            .state
            .subsurface_discovery_registry()
            .map_err(|e| format!("frontier subsurface registry: {e:?}"))?;
        let subsurface_rv = match subsurface.rule_version {
            active @ SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 { .. } => {
                Some(active)
            }
            SubsurfaceDiscoveryRuleVersionV1::LegacyDisabled if MANIFEST_VER >= 2 => Some(
                SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 {
                    rule_manifest_version: MANIFEST_VER,
                },
            ),
            SubsurfaceDiscoveryRuleVersionV1::LegacyDisabled => None,
        };

        let mut slots = Vec::with_capacity(ORDINARY_STARTER_RING_SLOTS);
        for slot_index in slot_range {
            let input = OrdinaryStarterSlotInputV1 {
                slot_id: format!("ordinary-starter-slot-{slot_index}"),
                site_id: format!("ordinary-starter-site-{slot_index}"),
                factory_id: format!("ordinary-starter-smelter-{slot_index}"),
            };
            let (material, chunk_coord, veins) = frontier_parcel_biome_unbounded(slot_index)?;
            let site_ledger = MaterialLedgerId::site(&input.site_id);
            for (vein_kind, amount) in veins {
                self.set_ledger_material_balance(site_ledger.clone(), vein_kind, amount)
                    .map_err(|e| format!("frontier site vein: {e:?}"))?;
            }
            self.set_factory_site_authority(FactorySiteAuthorityV1 {
                site_id: input.site_id.clone(),
                location_id: location_id.into(),
                owner_agent_id: supplier_agent_id.into(),
                authorized_agent_ids: vec![supplier_agent_id.into()],
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: now,
            })
            .map_err(|e| format!("frontier site authority: {e:?}"))?;
            for &(role, kind) in ORDINARY_STARTER_PARCEL_FACILITY_ROLES {
                let factory_id = ordinary_starter_parcel_facility_id(role, slot_index);
                let spec = builtin_or_progression_factory_spec(kind, &factory_id)
                    .ok_or("frontier canonical factory spec unavailable")?;
                self.upsert_factory_profile(FactoryProfileV1 {
                    factory_id: factory_id.clone(),
                    tier: spec.tier,
                    recipe_slots: spec.recipe_slots,
                    tags: spec.tags,
                })
                .map_err(|e| format!("frontier factory profile: {e:?}"))?;
                self.set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
                    factory_id,
                    factory_kind: kind.into(),
                    source_module_id: None,
                    electricity_amount: facility_construction_power(kind)?,
                    mode: FactoryConstructionPowerMode::StartOnlySink,
                    authority_revision: 1,
                    active: true,
                })
                .map_err(|e| format!("frontier construction power profile: {e:?}"))?;
            }
            spatial.site_environments.insert(
                input.site_id.clone(),
                SiteFragmentEnvironmentBindingV1 {
                    site_id: input.site_id.clone(),
                    location_id: location_id.into(),
                    fragment_id: Some(format!("ordinary-starter-fragment-{slot_index}")),
                    material,
                    chunk_coord,
                    is_micro_depot: false,
                    manifest_version: MANIFEST_VER,
                },
            );
            if let Some(rv) = subsurface_rv
                && !subsurface.slots.contains_key(&input.site_id)
                && let Some(sub_slot) = derive_subsurface_discovery_slot(
                    site_subsurface_seed(
                        &input.site_id,
                        rv.active_manifest_version().unwrap_or(MANIFEST_VER),
                    ),
                    &input.site_id,
                    material,
                    rv,
                )
            {
                subsurface.slots.insert(input.site_id.clone(), sub_slot);
            }
            slots.push(input);
        }

        self.replenish_frontier_ring_supplier(supplier_agent_id, input_batches)?;
        let mut spatial_scratch = self.state.clone();
        let spatial_bytes = spatial_scratch.store_spatial_beacon_registry(&spatial);
        self.append_event(
            WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                module_id: M4_SPATIAL_BEACON_STATE_KEY.into(),
                trace_id: format!("bind-site-fragment-env-frontier-ring-{ring}-{now}"),
                state: spatial_bytes,
            }),
            None,
        )
        .map_err(|e| format!("frontier spatial module state: {e:?}"))?;
        if let Some(rv) = subsurface_rv {
            subsurface.rule_version = rv;
            self.append_event(
                WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                    module_id: M4_SUBSURFACE_DISCOVERY_STATE_KEY.into(),
                    trace_id: format!("subsurface-seed-frontier-ring-{ring}-{now}"),
                    state: subsurface.encode_bytes(),
                }),
                None,
            )
            .map_err(|e| format!("frontier subsurface module state: {e:?}"))?;
        }
        let offer = self
            .state
            .ordinary_starter_offer_with_batches(
                &offer_id,
                supplier_agent_id,
                &world_binding,
                &slots,
                input_batches,
                now,
            )
            .map_err(|e| format!("frontier ring offer build: {e:?}"))?;
        self.publish_ordinary_starter_offer(offer.clone())
            .map_err(|e| format!("frontier ring offer publish: {e:?}"))?;
        Ok(offer)
    }

    fn replenish_frontier_ring_supplier(
        &mut self,
        supplier_agent_id: &str,
        input_batches: u32,
    ) -> Result<(), String> {
        let (materials, recipe_electricity, _) = self
            .state
            .ordinary_starter_package_for_batches(input_batches)
            .map_err(|e| format!("frontier package for batches: {e:?}"))?;
        let ring_count =
            i64::try_from(ORDINARY_STARTER_RING_SLOTS).map_err(|_| "ring slot count overflow")?;
        let supplier_ledger = MaterialLedgerId::agent(supplier_agent_id);
        for (material, per_claim) in materials {
            let delta = per_claim
                .checked_mul(ring_count)
                .ok_or("frontier supplier material delta overflow")?;
            let existing = self
                .state
                .material_ledgers
                .get(&supplier_ledger)
                .and_then(|m| m.get(&material))
                .copied()
                .unwrap_or(0);
            let next = existing
                .checked_add(delta)
                .ok_or("frontier supplier material balance overflow")?;
            self.set_ledger_material_balance(supplier_ledger.clone(), &material, next)
                .map_err(|e| format!("frontier supplier material update: {e:?}"))?;
        }
        let power_delta = recipe_electricity
            .checked_add(FRONTIER_STARTER_CONSTRUCTION_POWER)
            .and_then(|per_claim| per_claim.checked_mul(ring_count))
            .ok_or("frontier supplier electricity delta overflow")?;
        let existing_power = self
            .state
            .agents
            .get(supplier_agent_id)
            .map(|a| a.state.resources.get(ResourceKind::Electricity))
            .ok_or("frontier supplier agent missing")?;
        let next_power = existing_power
            .checked_add(power_delta)
            .ok_or("frontier supplier electricity balance overflow")?;
        self.set_agent_resource_balance(supplier_agent_id, ResourceKind::Electricity, next_power)
            .map_err(|e| format!("frontier supplier electricity update: {e:?}"))?;
        Ok(())
    }

    pub fn expand_frontier_ring_if_needed(
        &mut self,
        supplier_agent_id: &str,
        location_id: &str,
        input_batches: u32,
    ) -> Result<Option<OrdinaryStarterOfferV1>, String> {
        let binding = self.world_rule_binding();
        let Some(summary) =
            inspect_elastic_frontier_rings(&self.state, binding.as_deref(), self.state.time)
        else {
            return Ok(None);
        };
        let Some(next_ring) = summary.next_ring_to_materialize else {
            return Ok(None);
        };
        self.materialize_frontier_ring(supplier_agent_id, location_id, next_ring, input_batches)
            .map(Some)
    }
}

#[cfg(test)]
#[path = "elastic_frontier_tests.rs"]
mod tests;
