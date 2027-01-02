//! Elastic Rolling Frontier multi-ring inspection, parcel biome table, and journaled ring publish.
//! Preserves each published ring offer's `ordinary_starter_offer_digest` unchanged.

use std::collections::BTreeMap;

use oasis7_agent_api::FactoryProfileV1;
use oasis7_agent_api::spatial_beacon::FragmentMaterialKind::{self, Carbon, Metal, Silicate};
use oasis7_agent_api::world_action::{
    MaterialLedgerId, ORDINARY_STARTER_FACTORY_KIND, ORDINARY_STARTER_PROFILE_ID,
    ORDINARY_STARTER_PROFILE_REVISION, ORDINARY_STARTER_RECIPE_ID, ORDINARY_STARTER_RING_SLOTS,
    ORDINARY_STARTER_UNLOCK_THRESHOLD, OrdinaryStarterOfferStatusV1, OrdinaryStarterOfferV1,
    OrdinaryStarterSlotV1, ResourceKind, ordinary_starter_offer_ring_index,
    ordinary_starter_ring_offer_id, ordinary_starter_ring_slot_range,
    ordinary_starter_unbounded_parcel_ring,
};
use oasis7_agent_api::world_geometry::ChunkCoord;
use oasis7_agent_api::world_quote::{
    MATERIAL_FRAGMENT_CARBON_VEIN as CV, MATERIAL_FRAGMENT_COPPER_VEIN as UV,
    MATERIAL_FRAGMENT_IRON_VEIN as IV, MATERIAL_FRAGMENT_SILICATE_VEIN as SV,
    ORDINARY_STARTER_PARCEL_FACILITY_ROLES, builtin_factory_spec,
    builtin_or_progression_factory_spec, ordinary_starter_parcel_facility_id,
    progression_factory_construction_electricity_cost,
};

use crate::state::STARTER_ASSEMBLER_FACTORY_ID;
use crate::{
    FactoryConstructionPowerMode, FactoryConstructionPowerProfileV1, FactorySiteAuthorityV1,
    WorldError, WorldState, WorldTime,
};

use super::ordinary_starter::{
    ORDINARY_STARTER_MAX_INPUT_BATCHES, is_active_ordinary_starter_claim,
    ordinary_starter_offer_digest, ordinary_starter_public_offers, package_for_batches,
};
use super::{PreparedWorldRule, invalid, validate_id};

pub const FRONTIER_STARTER_CONSTRUCTION_POWER: i64 = 10;
pub const ORDINARY_STARTER_FRONTIER_RING_REQUEST_PREFIX: &str = "ordinary-starter-frontier-ring:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontierParcelBiomeV1 {
    pub material: FragmentMaterialKind,
    pub chunk_coord: ChunkCoord,
    pub veins: [(&'static str, i64); 4],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElasticFrontierRingSummaryV1 {
    pub materialized_rings: u32,
    pub unlocked_ring: u32,
    pub ready_available_slots: usize,
    pub unlocked_available_slots: usize,
    pub needs_next_ring: bool,
    pub next_ring_to_materialize: Option<u32>,
}

fn canonical_slot_sort_key(slot_id: &str) -> (u8, u64, &str) {
    if let Some((_, suffix)) = slot_id.rsplit_once('-')
        && !suffix.is_empty()
        && suffix.bytes().all(|b| b.is_ascii_digit())
        && let Ok(index) = suffix.parse::<u64>()
    {
        return (0, index, slot_id);
    }
    (1, 0, slot_id)
}

pub fn ordinary_starter_slot_rings(offer: &OrdinaryStarterOfferV1) -> (u32, BTreeMap<String, u32>) {
    let total_rings = u32::try_from(
        offer
            .slots
            .len()
            .div_ceil(ORDINARY_STARTER_RING_SLOTS)
            .max(1),
    )
    .unwrap_or(1);
    let mut ordered = offer.slots.keys().map(String::as_str).collect::<Vec<_>>();
    ordered.sort_by_key(|slot_id| canonical_slot_sort_key(slot_id));
    let rings = ordered
        .into_iter()
        .enumerate()
        .map(|(rank, slot_id)| {
            let ring = u32::try_from(rank / ORDINARY_STARTER_RING_SLOTS + 1).unwrap_or(1);
            (slot_id.to_owned(), ring)
        })
        .collect();
    (total_rings, rings)
}

pub fn compute_unlocked_ring(
    state: &WorldState,
    offer: &OrdinaryStarterOfferV1,
    total_rings: u32,
    rings: &BTreeMap<String, u32>,
    is_claimed: impl Fn(&OrdinaryStarterSlotV1) -> bool,
    is_ready: impl Fn(&OrdinaryStarterSlotV1) -> bool,
) -> u32 {
    let mut unlocked = 1_u32;
    for slot in offer.slots.values() {
        let ring = rings.get(&slot.slot_id).copied().unwrap_or(1);
        let built_or_pending = state.retired_factory_ids.contains(&slot.factory_id)
            || state
                .factories
                .values()
                .any(|f| f.factory_id == slot.factory_id || f.site_id == slot.site_id)
            || state
                .pending_factory_builds
                .values()
                .any(|b| b.spec.factory_id == slot.factory_id || b.site_id == slot.site_id);
        if is_claimed(slot) || built_or_pending {
            unlocked = unlocked.max(ring);
        }
    }
    while unlocked < total_rings {
        let available_in_unlocked = offer
            .slots
            .values()
            .filter(|slot| {
                rings.get(&slot.slot_id).copied().unwrap_or(1) <= unlocked && is_ready(slot)
            })
            .count();
        if available_in_unlocked < ORDINARY_STARTER_UNLOCK_THRESHOLD {
            unlocked += 1;
        } else {
            break;
        }
    }
    unlocked
}

pub fn frontier_parcel_biome_unbounded(slot_index: usize) -> Result<FrontierParcelBiomeV1, String> {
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
    let (material, chunk_coord, veins) = match slot_index % 3 {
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
    };
    Ok(FrontierParcelBiomeV1 {
        material,
        chunk_coord,
        veins,
    })
}

pub fn frontier_facility_construction_power(kind: &str) -> Result<i64, String> {
    if kind == ORDINARY_STARTER_FACTORY_KIND || kind == STARTER_ASSEMBLER_FACTORY_ID {
        return Ok(FRONTIER_STARTER_CONSTRUCTION_POWER);
    }
    progression_factory_construction_electricity_cost(kind)
        .ok_or_else(|| format!("frontier progression construction power unavailable for {kind}"))
}

fn ring_has_claim_or_structure(state: &WorldState, status: &OrdinaryStarterOfferStatusV1) -> bool {
    let claims = state
        .world_rules
        .as_ref()
        .map(|r| &r.ordinary_starter.claims);
    status.offer.slots.values().any(|slot| {
        let active_claim = claims.is_some_and(|map| {
            map.values().any(|claim| {
                is_active_ordinary_starter_claim(claim)
                    && (claim.site_id == slot.site_id || claim.factory_id == slot.factory_id)
            })
        });
        let built_or_pending = state.retired_factory_ids.contains(&slot.factory_id)
            || state
                .factories
                .values()
                .any(|f| f.factory_id == slot.factory_id || f.site_id == slot.site_id)
            || state
                .pending_factory_builds
                .values()
                .any(|b| b.spec.factory_id == slot.factory_id || b.site_id == slot.site_id);
        active_claim || built_or_pending
    })
}

pub fn is_canonical_frontier_ring_offer(offer: &OrdinaryStarterOfferV1, ring: u32) -> bool {
    let Some(slot_range) = ordinary_starter_ring_slot_range(ring) else {
        return false;
    };
    offer.slots.len() == ORDINARY_STARTER_RING_SLOTS
        && slot_range.into_iter().all(|idx| {
            let slot_id = format!("ordinary-starter-slot-{idx}");
            offer.slots.get(&slot_id).is_some_and(|slot| {
                slot.site_id == format!("ordinary-starter-site-{idx}")
                    && slot.factory_id == format!("ordinary-starter-smelter-{idx}")
            })
        })
}

pub fn inspect_elastic_frontier_rings(
    state: &WorldState,
    world_binding: Option<&str>,
    now: WorldTime,
) -> Option<ElasticFrontierRingSummaryV1> {
    let offers = ordinary_starter_public_offers(state, world_binding, now);
    let mut by_ring = BTreeMap::<u32, OrdinaryStarterOfferStatusV1>::new();
    for (offer_id, status) in offers {
        if let Some(ring) = ordinary_starter_offer_ring_index(&offer_id)
            && is_canonical_frontier_ring_offer(&status.offer, ring)
        {
            by_ring.insert(ring, status);
        }
    }
    if !by_ring.contains_key(&1) {
        return None;
    }
    let mut materialized_rings = 0u32;
    for expected in 1..=u32::MAX {
        if by_ring.contains_key(&expected) {
            materialized_rings = expected;
        } else {
            break;
        }
    }
    let mut unlocked_ring = 1u32;
    for ring in 1..=materialized_rings {
        if let Some(status) = by_ring.get(&ring)
            && ring_has_claim_or_structure(state, status)
        {
            unlocked_ring = unlocked_ring.max(ring);
        }
    }
    let ready_in_ring = |ring: u32| -> usize {
        by_ring
            .get(&ring)
            .filter(|s| s.blocker.is_none())
            .map_or(0, |s| s.available_slots.len())
    };
    while unlocked_ring < materialized_rings {
        let cumulative_ready: usize = (1..=unlocked_ring).map(ready_in_ring).sum();
        if cumulative_ready < ORDINARY_STARTER_UNLOCK_THRESHOLD {
            unlocked_ring = unlocked_ring.saturating_add(1);
        } else {
            break;
        }
    }
    let ready_available_slots: usize = (1..=materialized_rings).map(ready_in_ring).sum();
    let unlocked_available_slots: usize = (1..=unlocked_ring).map(ready_in_ring).sum();
    let needs_next_ring = ready_available_slots < ORDINARY_STARTER_UNLOCK_THRESHOLD;
    let next_ring_to_materialize = needs_next_ring
        .then(|| materialized_rings.checked_add(1))
        .flatten();
    Some(ElasticFrontierRingSummaryV1 {
        materialized_rings,
        unlocked_ring,
        ready_available_slots,
        unlocked_available_slots,
        needs_next_ring,
        next_ring_to_materialize,
    })
}

impl WorldState {
    /// Builds the canonical 32-slot `OrdinaryStarterOfferV1` for frontier `ring` before commit.
    pub fn build_frontier_ring_offer(
        &self,
        ring: u32,
        supplier: &str,
        location_id: &str,
        world_binding: &str,
        input_batches: u32,
        now: WorldTime,
    ) -> Result<OrdinaryStarterOfferV1, WorldError> {
        let offer_id = ordinary_starter_ring_offer_id(ring)
            .ok_or_else(|| invalid("ordinary_starter_frontier_ring_invalid"))?;
        let slot_range = ordinary_starter_ring_slot_range(ring)
            .ok_or_else(|| invalid("ordinary_starter_frontier_ring_invalid"))?;
        validate_id(&offer_id)?;
        validate_id(supplier)?;
        validate_id(location_id)?;
        if world_binding.is_empty()
            || !(1..=ORDINARY_STARTER_MAX_INPUT_BATCHES).contains(&input_batches)
            || !self.agents.contains_key(supplier)
        {
            return Err(invalid("ordinary_starter_configuration_invalid"));
        }
        let anchor_revision = self.active_location_anchor_revision(location_id, now)?;
        let (materials, recipe_electricity, dependency_digest) =
            package_for_batches(self, input_batches)?;
        let mut slots = BTreeMap::new();
        for slot_index in slot_range {
            let slot_id = format!("ordinary-starter-slot-{slot_index}");
            let site_id = format!("ordinary-starter-site-{slot_index}");
            let factory_id = format!("ordinary-starter-smelter-{slot_index}");
            let spec = builtin_factory_spec(ORDINARY_STARTER_FACTORY_KIND, &factory_id)
                .ok_or_else(|| invalid("ordinary_starter_factory_unavailable"))?;
            slots.insert(
                slot_id.clone(),
                OrdinaryStarterSlotV1 {
                    slot_id,
                    site_id,
                    factory_id: factory_id.clone(),
                    location_id: location_id.into(),
                    location_anchor_revision: anchor_revision,
                    site_authority_revision: 1,
                    factory_profile: FactoryProfileV1 {
                        factory_id,
                        tier: spec.tier,
                        recipe_slots: spec.recipe_slots,
                        tags: spec.tags,
                    },
                    construction_power_revision: 1,
                    construction_electricity: FRONTIER_STARTER_CONSTRUCTION_POWER,
                },
            );
        }
        Ok(OrdinaryStarterOfferV1 {
            offer_id,
            revision: 1,
            world_binding: world_binding.into(),
            supplier_agent_id: supplier.into(),
            profile_id: ORDINARY_STARTER_PROFILE_ID.into(),
            profile_revision: ORDINARY_STARTER_PROFILE_REVISION,
            factory_kind: ORDINARY_STARTER_FACTORY_KIND.into(),
            recipe_id: ORDINARY_STARTER_RECIPE_ID.into(),
            input_batches,
            materials,
            recipe_electricity,
            dependency_digest,
            slots,
            published_at: now,
        })
    }
}

fn parse_frontier_ring_request(
    request: &str,
    offer: &OrdinaryStarterOfferV1,
) -> Result<u32, WorldError> {
    let rest = request
        .strip_prefix(ORDINARY_STARTER_FRONTIER_RING_REQUEST_PREFIX)
        .ok_or_else(|| invalid("ordinary_starter_frontier_ring_request_invalid"))?;
    let (ring_str, expected_digest) = rest
        .split_once(':')
        .ok_or_else(|| invalid("ordinary_starter_frontier_ring_request_invalid"))?;
    if ring_str.is_empty()
        || ring_str.starts_with('0')
        || !ring_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(invalid("ordinary_starter_frontier_ring_request_invalid"));
    }
    let ring: u32 = ring_str
        .parse()
        .map_err(|_| invalid("ordinary_starter_frontier_ring_request_invalid"))?;
    if ordinary_starter_offer_ring_index(&offer.offer_id) != Some(ring) {
        return Err(invalid("ordinary_starter_frontier_ring_mismatch"));
    }
    if ordinary_starter_offer_digest(offer)? != expected_digest {
        return Err(invalid("ordinary_starter_frontier_ring_digest_mismatch"));
    }
    Ok(ring)
}

impl PreparedWorldRule {
    pub(super) fn apply_frontier_ring_publish(
        &mut self,
        state: &WorldState,
        offer: &OrdinaryStarterOfferV1,
        request: &str,
        now: WorldTime,
    ) -> Result<String, WorldError> {
        let ring = parse_frontier_ring_request(request, offer)?;
        if ring >= 2 {
            let prev_id = ordinary_starter_ring_offer_id(ring - 1)
                .ok_or_else(|| invalid("ordinary_starter_frontier_ring_predecessor_missing"))?;
            if !self.rules.ordinary_starter.offers.contains_key(&prev_id) {
                return Err(invalid(
                    "ordinary_starter_frontier_ring_predecessor_missing",
                ));
            }
        }
        validate_id(&offer.offer_id)?;
        validate_id(&offer.supplier_agent_id)?;
        if offer.revision != 1
            || offer.world_binding.is_empty()
            || offer.slots.len() != ORDINARY_STARTER_RING_SLOTS
            || offer.profile_id != ORDINARY_STARTER_PROFILE_ID
            || offer.profile_revision != ORDINARY_STARTER_PROFILE_REVISION
            || offer.factory_kind != ORDINARY_STARTER_FACTORY_KIND
            || offer.recipe_id != ORDINARY_STARTER_RECIPE_ID
            || !(1..=ORDINARY_STARTER_MAX_INPUT_BATCHES).contains(&offer.input_batches)
            || offer.published_at > now
            || state.is_manufactured_agent(&offer.supplier_agent_id)
            || state
                .starter_oc_claims
                .contains_key(&offer.supplier_agent_id)
            || state.agent_claims.contains_key(&offer.supplier_agent_id)
        {
            return Err(invalid("ordinary_starter_offer_invalid"));
        }
        let (materials, electricity, digest) = package_for_batches(state, offer.input_batches)?;
        if offer.materials != materials
            || offer.recipe_electricity != electricity
            || offer.dependency_digest != digest
        {
            return Err(invalid("ordinary_starter_recipe_obligation_changed"));
        }
        let slot_range = ordinary_starter_ring_slot_range(ring)
            .ok_or_else(|| invalid("ordinary_starter_frontier_ring_invalid"))?;
        for slot_index in slot_range {
            self.stage_frontier_ring_slot(state, offer, slot_index, now)?;
        }
        self.replenish_frontier_ring_supplier_stock(state, offer, electricity)?;
        self.rules
            .ordinary_starter
            .offers
            .insert(offer.offer_id.clone(), offer.clone());
        Ok(offer.offer_id.clone())
    }

    fn stage_frontier_ring_slot(
        &mut self,
        state: &WorldState,
        offer: &OrdinaryStarterOfferV1,
        slot_index: usize,
        now: WorldTime,
    ) -> Result<(), WorldError> {
        let slot_id = format!("ordinary-starter-slot-{slot_index}");
        let site_id = format!("ordinary-starter-site-{slot_index}");
        let smelter_id = format!("ordinary-starter-smelter-{slot_index}");
        let slot = offer
            .slots
            .get(&slot_id)
            .ok_or_else(|| invalid("ordinary_starter_frontier_ring_slot_mismatch"))?;
        if slot.slot_id != slot_id
            || slot.site_id != site_id
            || slot.factory_id != smelter_id
            || slot.site_authority_revision != 1
            || slot.construction_power_revision != 1
            || slot.construction_electricity != FRONTIER_STARTER_CONSTRUCTION_POWER
            || state.active_location_anchor_revision(&slot.location_id, now)?
                != slot.location_anchor_revision
        {
            return Err(invalid("ordinary_starter_frontier_ring_slot_mismatch"));
        }
        if state.factory_site_authorities.contains_key(&site_id)
            || state.retired_factory_ids.contains(&smelter_id)
            || state
                .factories
                .values()
                .any(|f| f.factory_id == smelter_id || f.site_id == site_id)
            || state
                .pending_factory_builds
                .values()
                .any(|b| b.spec.factory_id == smelter_id || b.site_id == site_id)
        {
            return Err(invalid("ordinary_starter_slot_occupied"));
        }
        let site_ledger = MaterialLedgerId::site(&site_id);
        if state
            .material_ledgers
            .get(&site_ledger)
            .is_some_and(|m| m.values().any(|&v| v != 0))
        {
            return Err(invalid(
                "ordinary_starter_frontier_site_veins_already_seeded",
            ));
        }
        let biome = frontier_parcel_biome_unbounded(slot_index).map_err(invalid)?;
        for (vein_kind, amount) in biome.veins {
            self.credit(state, &site_ledger, vein_kind, amount)?;
        }
        self.sites.insert(
            site_id.clone(),
            FactorySiteAuthorityV1 {
                site_id,
                location_id: slot.location_id.clone(),
                owner_agent_id: offer.supplier_agent_id.clone(),
                authorized_agent_ids: vec![offer.supplier_agent_id.clone()],
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: offer.published_at,
            },
        );
        for &(role, kind) in ORDINARY_STARTER_PARCEL_FACILITY_ROLES {
            let facility_id = ordinary_starter_parcel_facility_id(role, slot_index);
            let spec = builtin_or_progression_factory_spec(kind, &facility_id)
                .ok_or_else(|| invalid("ordinary_starter_factory_unavailable"))?;
            let profile = FactoryProfileV1 {
                factory_id: facility_id.clone(),
                tier: spec.tier,
                recipe_slots: spec.recipe_slots,
                tags: spec.tags,
            };
            if facility_id == smelter_id && slot.factory_profile != profile {
                return Err(invalid("ordinary_starter_factory_profile_changed"));
            }
            if state.factory_profiles.contains_key(&facility_id)
                || state
                    .factory_construction_power_profiles
                    .contains_key(&facility_id)
            {
                return Err(invalid("ordinary_starter_frontier_facility_already_seeded"));
            }
            self.factory_profiles.insert(facility_id.clone(), profile);
            self.construction_power_profiles.insert(
                facility_id.clone(),
                FactoryConstructionPowerProfileV1 {
                    factory_id: facility_id,
                    factory_kind: kind.into(),
                    source_module_id: None,
                    electricity_amount: frontier_facility_construction_power(kind)
                        .map_err(invalid)?,
                    mode: FactoryConstructionPowerMode::StartOnlySink,
                    authority_revision: 1,
                    active: true,
                },
            );
        }
        Ok(())
    }

    fn replenish_frontier_ring_supplier_stock(
        &mut self,
        state: &WorldState,
        offer: &OrdinaryStarterOfferV1,
        recipe_electricity: i64,
    ) -> Result<(), WorldError> {
        let count = i64::try_from(offer.slots.len())
            .map_err(|_| invalid("ordinary_starter_material_overflow"))?;
        let supplier_ledger = MaterialLedgerId::agent(&offer.supplier_agent_id);
        for (kind, per_slot) in &offer.materials {
            let delta = per_slot
                .checked_mul(count)
                .ok_or_else(|| invalid("ordinary_starter_material_overflow"))?;
            self.credit(state, &supplier_ledger, kind, delta)?;
        }
        let total_power = FRONTIER_STARTER_CONSTRUCTION_POWER
            .checked_add(recipe_electricity)
            .and_then(|per_slot| per_slot.checked_mul(count))
            .ok_or_else(|| invalid("ordinary_starter_power_overflow"))?;
        let supplier = self
            .agents
            .get_mut(&offer.supplier_agent_id)
            .ok_or_else(|| invalid("ordinary_starter_supplier_missing"))?;
        supplier
            .state
            .resources
            .add(ResourceKind::Electricity, total_power)
            .map_err(|_| invalid("ordinary_starter_power_overflow"))?;
        Ok(())
    }
}
