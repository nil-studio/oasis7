//! Canonical [`MaterialProfileV1`] and [`RecipeProfileV1`] builders for the
//! post-first-product construction-material self-production, single-input byproduct
//! reclamation, and baseline `hardware_part` supply-chain progression catalog (`#11829`).

use super::{MaterialProfileV1, RecipeProfileV1};
use oasis7_agent_api::world_quote::{
    SUPPLY_CHAIN_PROGRESSION_RECIPE_IDS, supply_chain_progression_recipe_metadata,
};
use oasis7_agent_api::{MaterialDefaultPriority, MaterialTransportLossClass};

/// Canonical default [`MaterialProfileV1`] entries for the 12 non-vein material kinds
/// closing the M4 industrial construction, byproduct reclamation, and Phase-3 material triangle
/// (`fragment_silicate_vein` is covered by [`super::default_progression_vein_material_profiles`]).
pub fn default_progression_supply_chain_material_profiles() -> Vec<MaterialProfileV1> {
    let mk = |kind: &str,
              tier: u8,
              category: &str,
              stack_limit: i64,
              transport_loss_class: MaterialTransportLossClass| MaterialProfileV1 {
        kind: kind.to_string(),
        tier,
        category: category.to_string(),
        stack_limit,
        transport_loss_class,
        decay_bps_per_tick: 0,
        default_priority: MaterialDefaultPriority::Standard,
    };

    vec![
        // 3 construction materials (`tier = 2`, `"construction"`, `500`, `Medium`)
        mk(
            "structural_frame",
            2,
            "construction",
            500,
            MaterialTransportLossClass::Medium,
        ),
        mk(
            "heat_coil",
            2,
            "construction",
            500,
            MaterialTransportLossClass::Medium,
        ),
        mk(
            "refractory_brick",
            2,
            "construction",
            500,
            MaterialTransportLossClass::Medium,
        ),
        // 6 production byproducts (`tier = 1`, `"byproduct"`, `1000`, `High` -> guides local reclamation)
        mk(
            "slag",
            1,
            "byproduct",
            1_000,
            MaterialTransportLossClass::High,
        ),
        mk(
            "waste_resin",
            1,
            "byproduct",
            1_000,
            MaterialTransportLossClass::High,
        ),
        mk(
            "assembly_scrap",
            1,
            "byproduct",
            1_000,
            MaterialTransportLossClass::High,
        ),
        mk(
            "calibration_scrap",
            1,
            "byproduct",
            1_000,
            MaterialTransportLossClass::High,
        ),
        mk(
            "precision_scrap",
            1,
            "byproduct",
            1_000,
            MaterialTransportLossClass::High,
        ),
        mk(
            "structural_waste",
            1,
            "byproduct",
            1_000,
            MaterialTransportLossClass::High,
        ),
        // 3 Phase-3 specialty materials (`water_ice_fuel`, `resin_precursor`, `cryo_coolant_charge`)
        mk(
            "water_ice_fuel",
            1,
            "ore",
            1_000,
            MaterialTransportLossClass::High,
        ),
        mk(
            "resin_precursor",
            1,
            "ore",
            1_000,
            MaterialTransportLossClass::High,
        ),
        mk(
            "cryo_coolant_charge",
            2,
            "component",
            500,
            MaterialTransportLossClass::Low,
        ),
    ]
}

/// Canonical default [`RecipeProfileV1`] entries for the 10 supply-chain progression
/// recipes (3 Smelter construction-material recipes, 6 Smelter byproduct reclamation
/// recipes, and `recipe.assembler.hardware_part`).
pub fn default_progression_supply_chain_recipe_profiles() -> Vec<RecipeProfileV1> {
    SUPPLY_CHAIN_PROGRESSION_RECIPE_IDS
        .iter()
        .filter_map(|&recipe_id| {
            let meta = supply_chain_progression_recipe_metadata(recipe_id)?;
            Some(RecipeProfileV1 {
                substitution_rules: Vec::new(),
                recipe_id: recipe_id.to_string(),
                bottleneck_tags: meta
                    .inputs
                    .iter()
                    .map(|(kind, _)| (*kind).to_string())
                    .collect(),
                stage_gate: meta.stage_gate.to_string(),
                preferred_factory_tags: vec![meta.facility_tag.to_string()],
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn supply_chain_material_and_recipe_profiles_cover_all_declared_entries() {
        let materials = default_progression_supply_chain_material_profiles();
        assert_eq!(materials.len(), 12);
        let kinds: BTreeSet<&str> = materials.iter().map(|m| m.kind.as_str()).collect();
        assert_eq!(kinds.len(), 12);
        for vein in super::super::default_progression_vein_material_profiles() {
            assert!(
                !kinds.contains(vein.kind.as_str()),
                "vein profile {} must not duplicate supply-chain material profile",
                vein.kind
            );
        }

        let recipes = default_progression_supply_chain_recipe_profiles();
        assert_eq!(recipes.len(), SUPPLY_CHAIN_PROGRESSION_RECIPE_IDS.len());
        for profile in &recipes {
            assert!(!profile.bottleneck_tags.is_empty());
            assert!(matches!(
                profile.stage_gate.as_str(),
                "bootstrap" | "scale_out" | "governance"
            ));
            assert_eq!(profile.preferred_factory_tags.len(), 1);
        }
    }

    #[test]
    fn emergency_recipe_admission_recognizes_progression_and_supply_chain_recipes() {
        use crate::state::industry_transition::recipe_lifecycle::prepare_emergency_recipe_start;
        use crate::state::industry_transition::recipe_start::RecipeStart;
        use crate::{MaterialLedgerId, WorldError, WorldState};
        use oasis7_agent_api::phase3_midgame_economy::RECIPE_ASSEMBLER_HARDWARE_PART;
        use oasis7_agent_api::world_quote::{
            RECIPE_MINER_EXTRACT_SILICATE_ORE, RECIPE_SMELTER_RECLAIM_SLAG,
            RECIPE_SMELTER_STRUCTURAL_FRAME,
        };

        let state = WorldState::default();
        let ledger = MaterialLedgerId::site("site-1");
        let empty_origin = None;
        let empty_strings = Vec::new();
        let empty_quotes = Vec::new();
        for recipe_id in [
            RECIPE_MINER_EXTRACT_SILICATE_ORE,
            RECIPE_SMELTER_STRUCTURAL_FRAME,
            RECIPE_SMELTER_RECLAIM_SLAG,
            RECIPE_ASSEMBLER_HARDWARE_PART,
        ] {
            let plan = crate::builtin_or_progression_recipe_plan(recipe_id, 2).expect("plan");
            let consume =
                crate::state::apply_domain_event_industry_helpers::recipe_consume_with_maintenance(
                    &state,
                    &plan.consume,
                    &plan.produce,
                );
            let input = RecipeStart {
                emergency_power_obligation: Some("ob-1"),
                committed_recipe_origin: &empty_origin,
                job_id: 1,
                requester: "agent-1",
                factory_id: "factory-1",
                recipe_id,
                accepted_batches: plan.accepted_batches,
                consume: &consume,
                produce: &plan.produce,
                byproducts: &plan.byproducts,
                power_required: plan.power_required,
                power_owner: None,
                duration_ticks: plan.duration_ticks,
                consume_ledger: &ledger,
                output_ledger: &ledger,
                bottleneck_tags: &empty_strings,
                market_quotes: &empty_quotes,
                logistics_route_ids: &empty_strings,
                logistics_path_ids: &empty_strings,
                ready_at: 10 + u64::from(plan.duration_ticks),
            };
            assert_eq!(
                prepare_emergency_recipe_start(&state, input, "ob-1", 10),
                Err(WorldError::ResourceBalanceInvalid {
                    reason: "resource_blocked".into()
                }),
                "{recipe_id} must pass canonical plan lookup in emergency recipe start"
            );
        }
    }
}
