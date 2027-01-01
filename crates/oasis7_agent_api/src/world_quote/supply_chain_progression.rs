//! Post-first-product construction-material self-production, single-input byproduct
//! reclamation, and baseline `hardware_part` progression catalog (`#11829`).
//!
//! Mounted on [`super::builtin_or_progression_recipe_plan`] and
//! [`super::builtin_or_progression_paced_recipe_plan`] so the four frozen fingerprint
//! baselines (`factory_catalog.rs`, `recipe_catalog.rs`, `m4_builtin_modules.*`,
//! `product_stack_admission.rs`, and `ordinary_starter_offer_digest`) remain byte-identical.

use crate::phase3_midgame_economy::RECIPE_ASSEMBLER_HARDWARE_PART;
use crate::{MaterialStack, RecipeExecutionPlan};

use super::{
    BuiltinRecipePacingParams, effective_batch_duration_ticks, evaluate_factory_durability_step,
};

/// Smelter construction-material self-production recipe: `iron_ingot ×3 + copper_wire ×1 -> structural_frame ×2`.
pub const RECIPE_SMELTER_STRUCTURAL_FRAME: &str = "recipe.smelter.structural_frame";
/// Smelter construction-material self-production recipe: `slag ×2 + silicate_ore ×2 -> refractory_brick ×2`.
pub const RECIPE_SMELTER_REFRACTORY_BRICK: &str = "recipe.smelter.refractory_brick";
/// Smelter construction-material self-production recipe: `copper_wire ×4 + iron_ingot ×1 -> heat_coil ×2`.
pub const RECIPE_SMELTER_HEAT_COIL: &str = "recipe.smelter.heat_coil";

/// Smelter single-input byproduct reclamation recipe: `slag ×4 + carbon_fuel ×1 -> iron_ingot ×1`.
pub const RECIPE_SMELTER_RECLAIM_SLAG: &str = "recipe.smelter.reclaim_slag";
/// Smelter single-input byproduct reclamation recipe: `waste_resin ×3 + carbon_fuel ×1 -> polymer_resin ×2`.
pub const RECIPE_SMELTER_RECLAIM_WASTE_RESIN: &str = "recipe.smelter.reclaim_waste_resin";
/// Smelter single-input byproduct reclamation recipe: `assembly_scrap ×2 -> iron_ingot ×2`.
pub const RECIPE_SMELTER_RECLAIM_ASSEMBLY_SCRAP: &str = "recipe.smelter.reclaim_assembly_scrap";
/// Smelter single-input byproduct reclamation recipe: `calibration_scrap ×2 -> copper_wire ×2`.
pub const RECIPE_SMELTER_RECLAIM_CALIBRATION_SCRAP: &str =
    "recipe.smelter.reclaim_calibration_scrap";
/// Smelter single-input byproduct reclamation recipe: `precision_scrap ×2 -> copper_wire ×3`.
pub const RECIPE_SMELTER_RECLAIM_PRECISION_SCRAP: &str = "recipe.smelter.reclaim_precision_scrap";
/// Smelter single-input byproduct reclamation recipe: `structural_waste ×2 -> alloy_plate ×1`.
pub const RECIPE_SMELTER_RECLAIM_STRUCTURAL_WASTE: &str = "recipe.smelter.reclaim_structural_waste";

/// Zero-alloc list of canonical post-first-product construction, reclamation, and
/// maintenance supply-chain recipe IDs admitted by [`super::builtin_or_progression_recipe_plan`].
pub const SUPPLY_CHAIN_PROGRESSION_RECIPE_IDS: &[&str] = &[
    RECIPE_SMELTER_STRUCTURAL_FRAME,
    RECIPE_SMELTER_REFRACTORY_BRICK,
    RECIPE_SMELTER_HEAT_COIL,
    RECIPE_SMELTER_RECLAIM_SLAG,
    RECIPE_SMELTER_RECLAIM_WASTE_RESIN,
    RECIPE_SMELTER_RECLAIM_ASSEMBLY_SCRAP,
    RECIPE_SMELTER_RECLAIM_CALIBRATION_SCRAP,
    RECIPE_SMELTER_RECLAIM_PRECISION_SCRAP,
    RECIPE_SMELTER_RECLAIM_STRUCTURAL_WASTE,
    RECIPE_ASSEMBLER_HARDWARE_PART,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SupplyChainProgressionRecipeDef {
    recipe_id: &'static str,
    facility_tag: &'static str,
    stage_gate: &'static str,
    inputs: &'static [(&'static str, i64)],
    outputs: &'static [(&'static str, i64)],
    power_per_batch: i64,
}

const SUPPLY_CHAIN_PROGRESSION_RECIPE_DEFS: &[SupplyChainProgressionRecipeDef] = &[
    SupplyChainProgressionRecipeDef {
        recipe_id: RECIPE_SMELTER_STRUCTURAL_FRAME,
        facility_tag: "smelter",
        stage_gate: "bootstrap",
        inputs: &[("iron_ingot", 3), ("copper_wire", 1)],
        outputs: &[("structural_frame", 2)],
        power_per_batch: 7,
    },
    SupplyChainProgressionRecipeDef {
        recipe_id: RECIPE_SMELTER_REFRACTORY_BRICK,
        facility_tag: "smelter",
        stage_gate: "bootstrap",
        inputs: &[("slag", 2), ("silicate_ore", 2)],
        outputs: &[("refractory_brick", 2)],
        power_per_batch: 6,
    },
    SupplyChainProgressionRecipeDef {
        recipe_id: RECIPE_SMELTER_HEAT_COIL,
        facility_tag: "smelter",
        stage_gate: "bootstrap",
        inputs: &[("copper_wire", 4), ("iron_ingot", 1)],
        outputs: &[("heat_coil", 2)],
        power_per_batch: 6,
    },
    SupplyChainProgressionRecipeDef {
        recipe_id: RECIPE_SMELTER_RECLAIM_SLAG,
        facility_tag: "smelter",
        stage_gate: "scale_out",
        inputs: &[("slag", 4), ("carbon_fuel", 1)],
        outputs: &[("iron_ingot", 1)],
        power_per_batch: 6,
    },
    SupplyChainProgressionRecipeDef {
        recipe_id: RECIPE_SMELTER_RECLAIM_WASTE_RESIN,
        facility_tag: "smelter",
        stage_gate: "bootstrap",
        inputs: &[("waste_resin", 3), ("carbon_fuel", 1)],
        outputs: &[("polymer_resin", 2)],
        power_per_batch: 5,
    },
    SupplyChainProgressionRecipeDef {
        recipe_id: RECIPE_SMELTER_RECLAIM_ASSEMBLY_SCRAP,
        facility_tag: "smelter",
        stage_gate: "bootstrap",
        inputs: &[("assembly_scrap", 2)],
        outputs: &[("iron_ingot", 2)],
        power_per_batch: 4,
    },
    SupplyChainProgressionRecipeDef {
        recipe_id: RECIPE_SMELTER_RECLAIM_CALIBRATION_SCRAP,
        facility_tag: "smelter",
        stage_gate: "scale_out",
        inputs: &[("calibration_scrap", 2)],
        outputs: &[("copper_wire", 2)],
        power_per_batch: 4,
    },
    SupplyChainProgressionRecipeDef {
        recipe_id: RECIPE_SMELTER_RECLAIM_PRECISION_SCRAP,
        facility_tag: "smelter",
        stage_gate: "governance",
        inputs: &[("precision_scrap", 2)],
        outputs: &[("copper_wire", 3)],
        power_per_batch: 5,
    },
    SupplyChainProgressionRecipeDef {
        recipe_id: RECIPE_SMELTER_RECLAIM_STRUCTURAL_WASTE,
        facility_tag: "smelter",
        stage_gate: "governance",
        inputs: &[("structural_waste", 2)],
        outputs: &[("alloy_plate", 1)],
        power_per_batch: 5,
    },
    SupplyChainProgressionRecipeDef {
        recipe_id: RECIPE_ASSEMBLER_HARDWARE_PART,
        facility_tag: "assembler",
        stage_gate: "scale_out",
        inputs: &[("alloy_plate", 1), ("gear", 1)],
        outputs: &[("hardware_part", 2)],
        power_per_batch: 4,
    },
];

fn lookup_def(recipe_id: &str) -> Option<&'static SupplyChainProgressionRecipeDef> {
    SUPPLY_CHAIN_PROGRESSION_RECIPE_DEFS
        .iter()
        .find(|def| def.recipe_id == recipe_id)
}

/// Returns `true` if `recipe_id` is one of the 10 canonical supply-chain progression recipes.
pub fn is_supply_chain_progression_recipe_id(recipe_id: &str) -> bool {
    lookup_def(recipe_id).is_some()
}

/// Static facility, stage-gate, and input metadata for one supply-chain progression recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupplyChainProgressionRecipeMetadata {
    pub facility_tag: &'static str,
    pub stage_gate: &'static str,
    pub inputs: &'static [(&'static str, i64)],
}

/// Canonical facility, stage-gate, and bottleneck-input metadata for supply-chain
/// progression recipes.
pub fn supply_chain_progression_recipe_metadata(
    recipe_id: &str,
) -> Option<SupplyChainProgressionRecipeMetadata> {
    let def = lookup_def(recipe_id)?;
    Some(SupplyChainProgressionRecipeMetadata {
        facility_tag: def.facility_tag,
        stage_gate: def.stage_gate,
        inputs: def.inputs,
    })
}

/// Canonical base duration (`1` tick) for supply-chain progression recipes.
pub fn supply_chain_progression_recipe_base_duration_ticks(recipe_id: &str) -> Option<u32> {
    let normalized = recipe_id.trim().to_ascii_lowercase();
    lookup_def(normalized.as_str()).map(|_| 1)
}

/// Canonical throughput quantum `K` (`K = 2`) for supply-chain progression recipes.
pub fn supply_chain_progression_recipe_throughput_quantum_k(recipe_id: &str) -> Option<u32> {
    lookup_def(recipe_id).map(|_| 2)
}

/// Canonical `[Small, Balanced, FullLoad]` batch counts (`[1, 2, 4]`) for supply-chain
/// progression recipes.
pub fn supply_chain_progression_recipe_batch_preset_counts(recipe_id: &str) -> Option<[u32; 3]> {
    lookup_def(recipe_id).map(|_| [1, 2, 4])
}

fn build_scaled_stacks<E>(
    pairs: &[(&str, i64)],
    scale: i64,
    work: &mut impl FnMut(u64, usize, usize) -> Result<(), E>,
) -> Result<Option<Vec<MaterialStack>>, E> {
    work(1, 0, pairs.len() * std::mem::size_of::<MaterialStack>())?;
    let mut out = Vec::with_capacity(pairs.len());
    for (kind, qty) in pairs {
        work(1, kind.len(), kind.len())?;
        let Some(amount) = qty.checked_mul(scale) else {
            return Ok(None);
        };
        out.push(MaterialStack::new((*kind).to_owned(), amount));
    }
    Ok(Some(out))
}

/// Metered plan constructor for the 10 supply-chain progression recipes (`9` Smelter
/// construction/reclamation recipes + `recipe.assembler.hardware_part`).
pub fn supply_chain_progression_recipe_plan_with_work_v1<E>(
    recipe_id: &str,
    accepted_batches: u32,
    work: &mut impl FnMut(u64, usize, usize) -> Result<(), E>,
) -> Result<Option<RecipeExecutionPlan>, E> {
    work(1, recipe_id.len(), 0)?;
    if accepted_batches == 0 {
        return Ok(None);
    }
    let Some(def) = lookup_def(recipe_id) else {
        return Ok(None);
    };
    let scale = i64::from(accepted_batches);
    let Some(consume_scaled) = build_scaled_stacks(def.inputs, scale, work)? else {
        return Ok(None);
    };
    let Some(produce_scaled) = build_scaled_stacks(def.outputs, scale, work)? else {
        return Ok(None);
    };
    let Some(power_required) = def.power_per_batch.checked_mul(scale) else {
        return Ok(None);
    };
    work(
        1,
        std::mem::size_of::<RecipeExecutionPlan>(),
        std::mem::size_of::<RecipeExecutionPlan>(),
    )?;
    Ok(Some(RecipeExecutionPlan::accepted(
        accepted_batches,
        consume_scaled,
        produce_scaled,
        Vec::new(),
        power_required,
        1,
    )))
}

/// Non-metered wrapper around [`supply_chain_progression_recipe_plan_with_work_v1`].
pub fn supply_chain_progression_recipe_plan(
    recipe_id: &str,
    accepted_batches: u32,
) -> Option<RecipeExecutionPlan> {
    match supply_chain_progression_recipe_plan_with_work_v1(
        recipe_id,
        accepted_batches,
        &mut |_, _, _| Ok::<_, std::convert::Infallible>(()),
    ) {
        Ok(value) => value,
        Err(never) => match never {},
    }
}

pub(crate) fn supply_chain_progression_paced_recipe_plan_with_work_v1<E>(
    recipe_id: &str,
    accepted_batches: u32,
    pacing: BuiltinRecipePacingParams,
    work: &mut impl FnMut(u64, usize, usize) -> Result<(), E>,
) -> Result<Option<RecipeExecutionPlan>, E> {
    let Some(mut plan) =
        supply_chain_progression_recipe_plan_with_work_v1(recipe_id, accepted_batches, work)?
    else {
        return Ok(None);
    };
    if pacing == BuiltinRecipePacingParams::default() {
        return Ok(Some(plan));
    }
    work(2, 0, 0)?;
    let Some(base_duration) = supply_chain_progression_recipe_base_duration_ticks(recipe_id) else {
        return Ok(None);
    };
    let duration_ticks = match pacing.throughput_quantum_k {
        Some(k) => {
            let Some(ticks) = effective_batch_duration_ticks(accepted_batches, k) else {
                return Ok(None);
            };
            ticks
        }
        None => base_duration,
    };
    let Some(step) = evaluate_factory_durability_step(
        pacing.durability_ppm,
        1,
        plan.power_required,
        pacing.degraded_power_surcharge_bps,
    ) else {
        return Ok(None);
    };
    plan.duration_ticks = duration_ticks;
    plan.power_required = step.effective_electricity_cost;
    Ok(Some(plan))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_quote::{
        BUILTIN_RECIPE_IDS, BatchPreset, BuiltinRecipePacingParams, FACTORY_KIND_ASSEMBLER_MK1,
        FACTORY_KIND_SMELTER_MK1, builtin_factory_spec, builtin_or_progression_paced_recipe_plan,
        builtin_or_progression_recipe_plan, builtin_recipe_plan, canonical_recipe_preset_batches,
        canonical_recipe_throughput_quantum_k, resolve_recipe_batch_preset_specs,
    };

    #[test]
    fn supply_chain_progression_preserves_frozen_starter_catalog_and_scales_cleanly() {
        assert_eq!(BUILTIN_RECIPE_IDS.len(), 11);
        assert_eq!(SUPPLY_CHAIN_PROGRESSION_RECIPE_IDS.len(), 10);

        for &id in SUPPLY_CHAIN_PROGRESSION_RECIPE_IDS {
            assert!(is_supply_chain_progression_recipe_id(id));
            assert!(builtin_recipe_plan(id, 1).is_none());
            assert!(builtin_or_progression_recipe_plan(id, 0).is_none());
            let plan = builtin_or_progression_recipe_plan(id, 1).expect("single batch plan");
            assert_eq!(plan.accepted_batches, 1);
            assert_eq!(plan.duration_ticks, 1);
            assert!(plan.byproducts.is_empty());
            assert!(plan.power_required >= 4);
            assert_eq!(canonical_recipe_throughput_quantum_k(id), Some(2));
            assert_eq!(
                canonical_recipe_preset_batches(id, BatchPreset::Small),
                Some(1)
            );
            assert_eq!(
                canonical_recipe_preset_batches(id, BatchPreset::Balanced),
                Some(2)
            );
            assert_eq!(
                canonical_recipe_preset_batches(id, BatchPreset::FullLoad),
                Some(4)
            );
            let specs = resolve_recipe_batch_preset_specs(id, None).expect("preset specs");
            assert_eq!(specs[2].batches, 4);
            assert_eq!(specs[2].effective_duration_ticks, 2);
        }
    }

    #[test]
    fn construction_recipes_close_first_assembler_and_second_smelter_with_1_to_1_slag_bite() {
        let assembler =
            builtin_factory_spec(FACTORY_KIND_ASSEMBLER_MK1, FACTORY_KIND_ASSEMBLER_MK1).unwrap();
        let frame_4 =
            builtin_or_progression_recipe_plan(RECIPE_SMELTER_STRUCTURAL_FRAME, 4).unwrap();
        assert_eq!(
            frame_4.produce,
            vec![MaterialStack::new("structural_frame", 8)]
        );
        assert_eq!(
            frame_4.consume,
            vec![
                MaterialStack::new("iron_ingot", 12),
                MaterialStack::new("copper_wire", 4),
            ]
        );
        assert_eq!(frame_4.power_required, 28);
        assert!(assembler.build_cost.contains(&frame_4.produce[0]));

        let smelter =
            builtin_factory_spec(FACTORY_KIND_SMELTER_MK1, FACTORY_KIND_SMELTER_MK1).unwrap();
        let iron_6 = builtin_recipe_plan("recipe.smelter.iron_ingot", 6).unwrap();
        let frame_6 =
            builtin_or_progression_recipe_plan(RECIPE_SMELTER_STRUCTURAL_FRAME, 6).unwrap();
        let brick_3 =
            builtin_or_progression_recipe_plan(RECIPE_SMELTER_REFRACTORY_BRICK, 3).unwrap();
        let coil_2 = builtin_or_progression_recipe_plan(RECIPE_SMELTER_HEAT_COIL, 2).unwrap();

        assert_eq!(iron_6.produce, vec![MaterialStack::new("iron_ingot", 18)]);
        assert_eq!(iron_6.byproducts, vec![MaterialStack::new("slag", 6)]);
        assert_eq!(frame_6.consume[0], MaterialStack::new("iron_ingot", 18));
        assert_eq!(brick_3.consume[0], MaterialStack::new("slag", 6));
        assert_eq!(
            smelter.build_cost,
            vec![
                frame_6.produce[0].clone(),
                coil_2.produce[0].clone(),
                brick_3.produce[0].clone(),
            ]
        );

        let paced = builtin_or_progression_paced_recipe_plan(
            RECIPE_ASSEMBLER_HARDWARE_PART,
            4,
            BuiltinRecipePacingParams {
                throughput_quantum_k: Some(2),
                durability_ppm: 400_000,
                degraded_power_surcharge_bps: 2_500,
            },
        )
        .unwrap();
        assert_eq!(paced.duration_ticks, 2);
        assert_eq!(paced.power_required, 20);
    }

    #[test]
    fn reclamation_recipes_are_single_byproduct_and_strictly_contractive() {
        for &id in &[
            RECIPE_SMELTER_RECLAIM_SLAG,
            RECIPE_SMELTER_RECLAIM_WASTE_RESIN,
            RECIPE_SMELTER_RECLAIM_ASSEMBLY_SCRAP,
            RECIPE_SMELTER_RECLAIM_CALIBRATION_SCRAP,
            RECIPE_SMELTER_RECLAIM_PRECISION_SCRAP,
            RECIPE_SMELTER_RECLAIM_STRUCTURAL_WASTE,
        ] {
            let plan = builtin_or_progression_recipe_plan(id, 1).unwrap();
            assert!(plan.byproducts.is_empty());
            let scrap_inputs = plan
                .consume
                .iter()
                .filter(|s| s.kind != "carbon_fuel")
                .count();
            assert_eq!(
                scrap_inputs, 1,
                "{id} must require only one byproduct kind so a single line can drain independently"
            );
        }

        // Slag cycle: 12 iron_ingot (4 batches) -> 4 slag -> 1 iron_ingot (1/12 < 1).
        let iron_4 = builtin_recipe_plan("recipe.smelter.iron_ingot", 4).unwrap();
        let reclaim_slag =
            builtin_or_progression_recipe_plan(RECIPE_SMELTER_RECLAIM_SLAG, 1).unwrap();
        assert_eq!(iron_4.byproducts[0].amount, reclaim_slag.consume[0].amount);
        assert!(reclaim_slag.produce[0].amount < iron_4.produce[0].amount);
    }
}
