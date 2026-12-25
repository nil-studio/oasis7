//! Authoritative world-state resolvers for recipe batch pacing `D = ceil(b / K)`
//! and progressive `durability_ppm` performance thresholds.

use super::super::factory_durability_projection::normalized_factory_durability_ppm;
use super::*;
use oasis7_agent_api::world_quote::{
    BatchPreset, BuiltinRecipeDownstreamAffordability, BuiltinRecipePacingParams,
    FACTORY_DURABILITY_MAX_PPM, FactoryDurabilityStepEvaluation,
    STARTER_FOLLOWUP_TRANSFER_RESERVE_ELECTRICITY, STARTER_NEXT_FACTORY_BUILD_COST_ELECTRICITY,
    builtin_or_progression_paced_recipe_plan, canonical_recipe_preset_batches,
    canonical_recipe_throughput_quantum_k, evaluate_factory_durability_step,
    progression_mining_recipe_batch_preset_counts, progression_mining_recipe_throughput_quantum_k,
    resolve_degraded_power_surcharge_bps, resolve_profile_throughput_quantum_k,
};
use oasis7_agent_api::{FactoryProfileV1, RecipeExecutionPlan, RecipeProfileV1};

/// Resolves [`BuiltinRecipePacingParams`] from borrowed profile/factory views
/// so Hot and incremental Paged-Tick admission share identical pure logic.
pub fn resolve_borrowed_recipe_pacing_params(
    recipe_id: &str,
    recipe_profile: Option<&RecipeProfileV1>,
    factory_profile: Option<&FactoryProfileV1>,
    factory_spec_tags: &[String],
    durability_ppm: i64,
) -> BuiltinRecipePacingParams {
    let empty: &[String] = &[];
    let recipe_tags: [&[String]; 2] = [
        recipe_profile.map_or(empty, |p| p.bottleneck_tags.as_slice()),
        recipe_profile.map_or(empty, |p| p.preferred_factory_tags.as_slice()),
    ];
    let factory_tags: [&[String]; 2] = [
        factory_profile.map_or(empty, |p| p.tags.as_slice()),
        factory_spec_tags,
    ];
    let throughput_quantum_k =
        resolve_profile_throughput_quantum_k(recipe_id, &recipe_tags, &factory_tags);
    let degraded_power_surcharge_bps =
        resolve_degraded_power_surcharge_bps(&recipe_tags, &factory_tags);
    BuiltinRecipePacingParams {
        throughput_quantum_k,
        durability_ppm: normalized_factory_durability_ppm(durability_ppm),
        degraded_power_surcharge_bps,
    }
}

/// Resolves [`BuiltinRecipePacingParams`] from committed [`WorldState`].
pub fn resolve_world_recipe_pacing_params(
    state: &WorldState,
    factory_id: &str,
    recipe_id: &str,
) -> BuiltinRecipePacingParams {
    let recipe_profile = state.recipe_profiles.get(recipe_id);
    let factory_profile = state.factory_profiles.get(factory_id);
    let factory = state.factories.get(factory_id);
    let spec_tags = factory.map_or(&[][..], |f| f.spec.tags.as_slice());
    let durability_ppm = factory.map_or(FACTORY_DURABILITY_MAX_PPM, |f| f.durability_ppm);
    resolve_borrowed_recipe_pacing_params(
        recipe_id,
        recipe_profile,
        factory_profile,
        spec_tags,
        durability_ppm,
    )
}

/// Resolves [`BuiltinRecipePacingParams`] for the 3-tier liquidity preset surface,
/// falling back to [`canonical_recipe_throughput_quantum_k`] when no profile override exists.
pub fn resolve_world_liquidity_preset_pacing_params(
    state: &WorldState,
    factory_id: &str,
    recipe_id: &str,
) -> Option<BuiltinRecipePacingParams> {
    let mut pacing = resolve_world_recipe_pacing_params(state, factory_id, recipe_id);
    if pacing.throughput_quantum_k.is_none() {
        pacing.throughput_quantum_k = Some(
            canonical_recipe_throughput_quantum_k(recipe_id)
                .or_else(|| progression_mining_recipe_throughput_quantum_k(recipe_id))?,
        );
    }
    Some(pacing)
}

/// Evaluates the factory's current [`FactoryDurabilityStepEvaluation`] on [`WorldState`].
pub fn evaluate_world_factory_durability_for_recipe(
    state: &WorldState,
    factory_id: &str,
    recipe_id: &str,
    base_electricity_cost: i64,
) -> Option<FactoryDurabilityStepEvaluation> {
    let _factory = state.factories.get(factory_id)?;
    let pacing = resolve_world_recipe_pacing_params(state, factory_id, recipe_id);
    evaluate_factory_durability_step(
        pacing.durability_ppm,
        state.effective_factory_concurrent_job_slots(factory_id),
        base_electricity_cost,
        pacing.degraded_power_surcharge_bps,
    )
}

/// Builds the world-authoritative [`RecipeExecutionPlan`] for `(factory_id, recipe_id, batches)`,
/// freezing active `throughput_quantum_k` duration and `durability_ppm` power surcharge.
pub fn build_world_paced_builtin_recipe_plan(
    state: &WorldState,
    factory_id: &str,
    recipe_id: &str,
    accepted_batches: u32,
) -> Option<RecipeExecutionPlan> {
    let pacing = resolve_world_recipe_pacing_params(state, factory_id, recipe_id);
    builtin_or_progression_paced_recipe_plan(recipe_id, accepted_batches, pacing)
}

/// Builds the world-authoritative [`RecipeExecutionPlan`] for one canonical [`BatchPreset`],
/// always enabling the `D = ceil(b / K)` batch duration ladder and current durability surcharge.
pub fn build_world_preset_builtin_recipe_plan(
    state: &WorldState,
    factory_id: &str,
    recipe_id: &str,
    preset: BatchPreset,
) -> Option<RecipeExecutionPlan> {
    let batches = canonical_recipe_preset_batches(recipe_id, preset).or_else(|| {
        let counts = progression_mining_recipe_batch_preset_counts(recipe_id)?;
        Some(match preset {
            BatchPreset::Small => counts[0],
            BatchPreset::Balanced => counts[1],
            BatchPreset::FullLoad => counts[2],
        })
    })?;
    let pacing = resolve_world_liquidity_preset_pacing_params(state, factory_id, recipe_id)?;
    builtin_or_progression_paced_recipe_plan(recipe_id, batches, pacing)
}

/// Resolves the next starter factory (`factory.assembler.mk1`) construction electricity cost
/// from [`WorldState`] (falling back to [`STARTER_NEXT_FACTORY_BUILD_COST_ELECTRICITY`]).
pub fn resolve_world_next_factory_build_electricity_cost(state: &WorldState) -> i64 {
    state
        .factory_construction_power_profiles
        .get(STARTER_ASSEMBLER_FACTORY_ID)
        .filter(|profile| profile.active && profile.electricity_amount >= 0)
        .map_or(STARTER_NEXT_FACTORY_BUILD_COST_ELECTRICITY, |profile| {
            profile.electricity_amount
        })
}

/// Evaluates post-recipe downstream build and follow-up transfer affordability on [`WorldState`].
pub fn evaluate_world_downstream_affordability(
    state: &WorldState,
    electricity_after: Option<i64>,
) -> BuiltinRecipeDownstreamAffordability {
    let build_cost = resolve_world_next_factory_build_electricity_cost(state);
    BuiltinRecipeDownstreamAffordability::evaluate(
        electricity_after,
        build_cost,
        STARTER_FOLLOWUP_TRANSFER_RESERVE_ELECTRICITY,
    )
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "batch_durability_tests.rs"]
mod tests;
