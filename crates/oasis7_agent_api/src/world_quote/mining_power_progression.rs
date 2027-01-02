//! Post-first-product mining & power generation progression catalog, single-boundary
//! `owner Electricity` regeneration contracts, and energy-domain separation DTOs.

use super::{
    BuiltinRecipePacingParams, FACTORY_KIND_ASSEMBLER_MK1, FACTORY_KIND_SMELTER_MK1,
    effective_batch_duration_ticks, evaluate_factory_durability_step,
};
use crate::{FactoryModuleSpec, MaterialStack, RecipeExecutionPlan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Canonical progression factory kind ID for `Miner MK1` (`m4.factory.miner.mk1`).
pub const FACTORY_KIND_MINER_MK1: &str = "factory.miner.mk1";

/// Canonical progression factory kind ID for passive `Radiation Power Plant MK1`.
pub const FACTORY_KIND_RADIATION_POWER_MK1: &str = "factory.power.radiation.mk1";

/// Canonical progression factory kind ID for fuel-fed `Carbon Thermal Power Plant MK1`.
pub const FACTORY_KIND_THERMAL_POWER_MK1: &str = "factory.power.thermal.mk1";

/// Canonical default site IDs for starter post-first-product progression facilities.
pub const DEFAULT_SITE_MINER_MK1: &str = "site-miner";
pub const DEFAULT_SITE_RADIATION_POWER_MK1: &str = "site-power";
pub const DEFAULT_SITE_THERMAL_POWER_MK1: &str = "site-power-thermal";

/// Zero-alloc list of post-first-product progression factory kind IDs.
pub const PROGRESSION_FACTORY_KIND_IDS: &[&str] = &[
    FACTORY_KIND_MINER_MK1,
    FACTORY_KIND_RADIATION_POWER_MK1,
    FACTORY_KIND_THERMAL_POWER_MK1,
];

/// Finite site-fragment deposit material kinds consumed by `Miner MK1`.
pub const MATERIAL_FRAGMENT_IRON_VEIN: &str = "fragment_iron_vein";
pub const MATERIAL_FRAGMENT_COPPER_VEIN: &str = "fragment_copper_vein";
pub const MATERIAL_FRAGMENT_CARBON_VEIN: &str = "fragment_carbon_vein";
pub const MATERIAL_FRAGMENT_SILICATE_VEIN: &str = "fragment_silicate_vein";

/// Zero-alloc list of finite site-fragment vein material kinds.
pub const PROGRESSION_VEIN_MATERIAL_KINDS: &[&str] = &[
    MATERIAL_FRAGMENT_IRON_VEIN,
    MATERIAL_FRAGMENT_COPPER_VEIN,
    MATERIAL_FRAGMENT_CARBON_VEIN,
    MATERIAL_FRAGMENT_SILICATE_VEIN,
];

/// Canonical progression mining extraction recipe IDs executed on `Miner MK1`.
pub const RECIPE_MINER_EXTRACT_IRON_ORE: &str = "recipe.miner.extract_iron_ore";
pub const RECIPE_MINER_EXTRACT_COPPER_ORE: &str = "recipe.miner.extract_copper_ore";
pub const RECIPE_MINER_EXTRACT_CARBON_FUEL: &str = "recipe.miner.extract_carbon_fuel";
pub use crate::phase3_midgame_economy::RECIPE_MINER_EXTRACT_SILICATE_ORE;

/// Zero-alloc list of canonical progression mining extraction recipe IDs.
pub const PROGRESSION_MINING_RECIPE_IDS: &[&str] = &[
    RECIPE_MINER_EXTRACT_IRON_ORE,
    RECIPE_MINER_EXTRACT_COPPER_ORE,
    RECIPE_MINER_EXTRACT_CARBON_FUEL,
    RECIPE_MINER_EXTRACT_SILICATE_ORE,
];

/// Returns `true` if `factory_kind` is a canonical post-first-product progression kind.
pub fn is_progression_factory_kind_id(factory_kind: &str) -> bool {
    PROGRESSION_FACTORY_KIND_IDS.contains(&factory_kind)
}

/// Returns `true` if `recipe_id` is a canonical progression mining extraction recipe ID.
pub fn is_progression_mining_recipe_id(recipe_id: &str) -> bool {
    PROGRESSION_MINING_RECIPE_IDS.contains(&recipe_id)
}

/// Returns the default starter site ID for a canonical progression `factory_kind`.
pub fn default_progression_site_id(factory_kind: &str) -> Option<&'static str> {
    match factory_kind {
        FACTORY_KIND_MINER_MK1 => Some(DEFAULT_SITE_MINER_MK1),
        FACTORY_KIND_RADIATION_POWER_MK1 => Some(DEFAULT_SITE_RADIATION_POWER_MK1),
        FACTORY_KIND_THERMAL_POWER_MK1 => Some(DEFAULT_SITE_THERMAL_POWER_MK1),
        _ => None,
    }
}

/// Canonical native specification for post-first-product mining & power generation
/// progression facilities.
///
/// Kept in a dedicated progression catalog so `builtin_factory_spec` and its
/// codegen-fingerprinted starter catalog remain byte-stable.
pub fn progression_factory_spec(factory_kind: &str, factory_id: &str) -> Option<FactoryModuleSpec> {
    if factory_id.is_empty() || factory_id.trim() != factory_id {
        return None;
    }
    let mut spec = match factory_kind {
        FACTORY_KIND_MINER_MK1 => FactoryModuleSpec {
            factory_id: FACTORY_KIND_MINER_MK1.to_string(),
            display_name: "Miner MK1".to_string(),
            tier: 1,
            tags: vec!["miner".to_string(), "extraction".to_string()],
            build_cost: vec![MaterialStack::new("iron_ingot", 8)],
            build_time_ticks: 1,
            base_power_draw: 12,
            recipe_slots: 2,
            throughput_bps: 10_000,
            maintenance_per_tick: 1,
        },
        FACTORY_KIND_RADIATION_POWER_MK1 => FactoryModuleSpec {
            factory_id: FACTORY_KIND_RADIATION_POWER_MK1.to_string(),
            display_name: "Radiation Power Plant MK1".to_string(),
            tier: 2,
            tags: vec!["power".to_string(), "radiation".to_string()],
            build_cost: vec![MaterialStack::new("iron_ingot", 6)],
            build_time_ticks: 1,
            base_power_draw: 0,
            recipe_slots: 1,
            throughput_bps: 10_000,
            maintenance_per_tick: 1,
        },
        FACTORY_KIND_THERMAL_POWER_MK1 => FactoryModuleSpec {
            factory_id: FACTORY_KIND_THERMAL_POWER_MK1.to_string(),
            display_name: "Carbon Thermal Power Plant MK1".to_string(),
            tier: 2,
            tags: vec!["power".to_string(), "carbon_generator".to_string()],
            build_cost: vec![
                MaterialStack::new("iron_ingot", 8),
                MaterialStack::new("gear", 2),
            ],
            build_time_ticks: 1,
            base_power_draw: 0,
            recipe_slots: 1,
            throughput_bps: 10_000,
            maintenance_per_tick: 1,
        },
        _ => return None,
    };
    spec.factory_id = factory_id.to_string();
    Some(spec)
}

/// Resolves either a starter built-in factory spec or a post-first-product progression spec.
pub fn builtin_or_progression_factory_spec(
    factory_kind: &str,
    factory_id: &str,
) -> Option<FactoryModuleSpec> {
    if factory_id.is_empty() || factory_id.trim() != factory_id {
        return None;
    }
    super::builtin_factory_spec(factory_kind, factory_id)
        .or_else(|| progression_factory_spec(factory_kind, factory_id))
}

/// Canonical M4 `StartOnlySink` construction electricity cost for progression facilities.
///
/// - `factory.power.radiation.mk1` costs `0` electricity so players who exhausted
///   all `132` starter `Electricity` on their first product chain can still bootstrap
///   passive regeneration from their settled `iron_ingot` output without soft-locking.
/// - `factory.miner.mk1` costs `4` electricity, matching `m4.factory.miner.mk1` WASM `FACTORY_MIN_POWER`.
/// - `factory.power.thermal.mk1` costs `6` electricity.
pub fn progression_factory_construction_electricity_cost(factory_kind: &str) -> Option<i64> {
    match factory_kind {
        FACTORY_KIND_MINER_MK1 => Some(4),
        FACTORY_KIND_RADIATION_POWER_MK1 => Some(0),
        FACTORY_KIND_THERMAL_POWER_MK1 => Some(6),
        _ => None,
    }
}

/// Single declared authoritative settlement boundary for M4 power generation.
///
/// Power plants credit `owner Electricity` strictly once per `depreciation_tick`
/// durability transition (`t > built_at`), never at `FactoryBuilt` activation and
/// never via wall-clock offline time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerGenerationSettlementBoundary {
    PeriodicDepreciationTick,
}

/// Authoritative per-tick `owner Electricity` generation contract for a power facility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerPlantGenerationProfileV1 {
    pub factory_kind: String,
    pub settlement_boundary: PowerGenerationSettlementBoundary,
    pub gross_output_per_tick: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuel_input_per_tick: Option<MaterialStack>,
}

/// Returns the canonical generation profile for a power plant `factory_kind`.
pub fn power_plant_generation_profile(factory_kind: &str) -> Option<PowerPlantGenerationProfileV1> {
    match factory_kind {
        FACTORY_KIND_RADIATION_POWER_MK1 => Some(PowerPlantGenerationProfileV1 {
            factory_kind: FACTORY_KIND_RADIATION_POWER_MK1.to_string(),
            settlement_boundary: PowerGenerationSettlementBoundary::PeriodicDepreciationTick,
            gross_output_per_tick: 12,
            fuel_input_per_tick: None,
        }),
        FACTORY_KIND_THERMAL_POWER_MK1 => Some(PowerPlantGenerationProfileV1 {
            factory_kind: FACTORY_KIND_THERMAL_POWER_MK1.to_string(),
            settlement_boundary: PowerGenerationSettlementBoundary::PeriodicDepreciationTick,
            gross_output_per_tick: 24,
            fuel_input_per_tick: Some(MaterialStack::new("carbon_fuel", 1)),
        }),
        _ => None,
    }
}

fn normalized_tag_set(tags: &[String]) -> BTreeSet<String> {
    tags.iter()
        .map(|tag| tag.trim().to_ascii_lowercase())
        .filter(|tag| !tag.is_empty())
        .collect()
}

/// Resolves the canonical generation profile for an installed [`FactoryModuleSpec`],
/// supporting both canonical `factory_id == factory_kind` and delegated custom
/// `factory_id` instances built from [`progression_factory_spec`].
pub fn power_plant_generation_profile_for_spec(
    spec: &FactoryModuleSpec,
) -> Option<PowerPlantGenerationProfileV1> {
    if let Some(profile) = power_plant_generation_profile(spec.factory_id.as_str()) {
        return Some(profile);
    }
    let tags = normalized_tag_set(&spec.tags);
    if !tags.contains("power") {
        return None;
    }
    if tags.contains("radiation") && tags.len() == 2 {
        return power_plant_generation_profile(FACTORY_KIND_RADIATION_POWER_MK1);
    }
    if tags.contains("carbon_generator") && tags.len() == 2 {
        return power_plant_generation_profile(FACTORY_KIND_THERMAL_POWER_MK1);
    }
    None
}

/// Returns `true` when `spec` represents a Miner facility (`factory.miner.mk1` or canonical `["miner", "extraction"]` tags).
pub fn is_miner_factory_spec(spec: &FactoryModuleSpec) -> bool {
    if spec.factory_id == FACTORY_KIND_MINER_MK1 {
        return true;
    }
    let tags = normalized_tag_set(&spec.tags);
    tags.contains("miner") && tags.contains("extraction") && tags.len() == 2
}

/// Canonical `(role, factory_kind)` table for per-parcel ordinary-starter facilities
/// (`ordinary-starter-<role>-<index>`).
pub const ORDINARY_STARTER_PARCEL_FACILITY_ROLES: &[(&str, &str)] = &[
    ("smelter-2", FACTORY_KIND_SMELTER_MK1),
    ("smelter", FACTORY_KIND_SMELTER_MK1),
    ("rad-power", FACTORY_KIND_RADIATION_POWER_MK1),
    ("miner", FACTORY_KIND_MINER_MK1),
    ("thermal-power", FACTORY_KIND_THERMAL_POWER_MK1),
    ("assembler-2", FACTORY_KIND_ASSEMBLER_MK1),
    ("assembler", FACTORY_KIND_ASSEMBLER_MK1),
];

/// Parses the canonical positive parcel index from an ordinary-starter slot,
/// site, or parcel facility ID (`ordinary-starter-{slot,site,<role>}-<N>`).
pub fn ordinary_starter_slot_index(slot_or_site_or_factory_id: &str) -> Option<usize> {
    let rest = slot_or_site_or_factory_id.strip_prefix("ordinary-starter-")?;
    let valid_index = |s: &str| {
        !s.is_empty() && !s.starts_with('0') && s.bytes().all(|byte| byte.is_ascii_digit())
    };
    let suffix = rest
        .strip_prefix("slot-")
        .or_else(|| rest.strip_prefix("site-"))
        .filter(|s| valid_index(s))
        .or_else(|| {
            ORDINARY_STARTER_PARCEL_FACILITY_ROLES
                .iter()
                .find_map(|&(role, _)| {
                    rest.strip_prefix(role)?
                        .strip_prefix('-')
                        .filter(|s| valid_index(s))
                })
        })?;
    if suffix.is_empty()
        || suffix.starts_with('0')
        || !suffix.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    suffix.parse::<usize>().ok().filter(|&index| index > 0)
}

/// Formats a canonical per-parcel ordinary-starter facility ID.
pub fn ordinary_starter_parcel_facility_id(role: &str, index: usize) -> String {
    format!("ordinary-starter-{role}-{index}")
}

/// Derives the canonical per-parcel progression facility ID (`miner`, `rad-power`,
/// or `thermal-power`) for `factory_kind` from an ordinary-starter slot, site, or
/// facility ID.
pub fn ordinary_starter_progression_facility_id_for_kind(
    slot_or_site_id: &str,
    factory_kind: &str,
) -> Option<String> {
    let index = ordinary_starter_slot_index(slot_or_site_id)?;
    let role = match factory_kind {
        FACTORY_KIND_MINER_MK1 => "miner",
        FACTORY_KIND_RADIATION_POWER_MK1 => "rad-power",
        FACTORY_KIND_THERMAL_POWER_MK1 => "thermal-power",
        _ => return None,
    };
    Some(ordinary_starter_parcel_facility_id(role, index))
}

/// Returns `true` when `spec` represents a post-first-product progression facility
/// (either a canonical singleton ID or a per-parcel/custom spec with canonical
/// miner or power-plant tags).
pub fn is_progression_factory_spec(spec: &FactoryModuleSpec) -> bool {
    is_progression_factory_kind_id(&spec.factory_id)
        || is_miner_factory_spec(spec)
        || power_plant_generation_profile_for_spec(spec).is_some()
}

/// Canonical base duration (`1` tick) for progression mining extraction recipes.
pub fn progression_mining_recipe_base_duration_ticks(recipe_id: &str) -> Option<u32> {
    match recipe_id.trim().to_ascii_lowercase().as_str() {
        RECIPE_MINER_EXTRACT_IRON_ORE
        | RECIPE_MINER_EXTRACT_COPPER_ORE
        | RECIPE_MINER_EXTRACT_CARBON_FUEL
        | RECIPE_MINER_EXTRACT_SILICATE_ORE => Some(1),
        _ => None,
    }
}

/// Canonical throughput quantum `K` (`K = 2`) for progression mining extraction recipes.
pub fn progression_mining_recipe_throughput_quantum_k(recipe_id: &str) -> Option<u32> {
    match recipe_id {
        RECIPE_MINER_EXTRACT_IRON_ORE
        | RECIPE_MINER_EXTRACT_COPPER_ORE
        | RECIPE_MINER_EXTRACT_CARBON_FUEL
        | RECIPE_MINER_EXTRACT_SILICATE_ORE => Some(2),
        _ => None,
    }
}

/// Canonical `[Small, Balanced, FullLoad]` batch counts for progression mining recipes.
pub fn progression_mining_recipe_batch_preset_counts(recipe_id: &str) -> Option<[u32; 3]> {
    match recipe_id {
        RECIPE_MINER_EXTRACT_IRON_ORE
        | RECIPE_MINER_EXTRACT_COPPER_ORE
        | RECIPE_MINER_EXTRACT_CARBON_FUEL
        | RECIPE_MINER_EXTRACT_SILICATE_ORE => Some([1, 2, 4]),
        _ => None,
    }
}

fn literal_stacks<E>(
    stacks: &[(&str, i64)],
    work: &mut impl FnMut(u64, usize, usize) -> Result<(), E>,
) -> Result<Vec<MaterialStack>, E> {
    work(1, 0, stacks.len() * std::mem::size_of::<MaterialStack>())?;
    let mut out = Vec::with_capacity(stacks.len());
    for (kind, amount) in stacks {
        work(1, kind.len(), kind.len())?;
        out.push(MaterialStack::new((*kind).to_owned(), *amount));
    }
    Ok(out)
}

fn scale_stacks<E>(
    stacks: &[MaterialStack],
    scale: i64,
    work: &mut impl FnMut(u64, usize, usize) -> Result<(), E>,
) -> Result<Option<Vec<MaterialStack>>, E> {
    work(1, 0, std::mem::size_of_val(stacks))?;
    let mut out = Vec::with_capacity(stacks.len());
    for stack in stacks {
        work(1, stack.kind.len(), stack.kind.len())?;
        let Some(amount) = stack.amount.checked_mul(scale) else {
            return Ok(None);
        };
        out.push(MaterialStack::new(stack.kind.clone(), amount));
    }
    Ok(Some(out))
}

/// Metered plan constructor for progression mining extraction recipes consuming
/// finite site-fragment vein deposits on `Miner MK1`.
pub fn progression_mining_recipe_plan_with_work_v1<E>(
    recipe_id: &str,
    accepted_batches: u32,
    work: &mut impl FnMut(u64, usize, usize) -> Result<(), E>,
) -> Result<Option<RecipeExecutionPlan>, E> {
    work(1, recipe_id.len(), 0)?;
    if accepted_batches == 0 {
        return Ok(None);
    }
    let scale = i64::from(accepted_batches);
    let (consume, produce, power_per_batch) = match recipe_id {
        RECIPE_MINER_EXTRACT_IRON_ORE => (
            literal_stacks(&[(MATERIAL_FRAGMENT_IRON_VEIN, 4)], work)?,
            literal_stacks(&[("iron_ore", 8)], work)?,
            3_i64,
        ),
        RECIPE_MINER_EXTRACT_COPPER_ORE => (
            literal_stacks(&[(MATERIAL_FRAGMENT_COPPER_VEIN, 3)], work)?,
            literal_stacks(&[("copper_ore", 6)], work)?,
            3_i64,
        ),
        RECIPE_MINER_EXTRACT_CARBON_FUEL => (
            literal_stacks(&[(MATERIAL_FRAGMENT_CARBON_VEIN, 3)], work)?,
            literal_stacks(&[("carbon_fuel", 6)], work)?,
            3_i64,
        ),
        RECIPE_MINER_EXTRACT_SILICATE_ORE => (
            literal_stacks(&[(MATERIAL_FRAGMENT_SILICATE_VEIN, 1)], work)?,
            literal_stacks(&[("silicate_ore", 2)], work)?,
            4_i64,
        ),
        _ => return Ok(None),
    };
    let Some(consume_scaled) = scale_stacks(&consume, scale, work)? else {
        return Ok(None);
    };
    let Some(produce_scaled) = scale_stacks(&produce, scale, work)? else {
        return Ok(None);
    };
    let Some(power_required) = power_per_batch.checked_mul(scale) else {
        return Ok(None);
    };
    let Some(duration_ticks) = progression_mining_recipe_base_duration_ticks(recipe_id) else {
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
        duration_ticks,
    )))
}

/// Non-metered wrapper around [`progression_mining_recipe_plan_with_work_v1`].
pub fn progression_mining_recipe_plan(
    recipe_id: &str,
    accepted_batches: u32,
) -> Option<RecipeExecutionPlan> {
    match progression_mining_recipe_plan_with_work_v1(
        recipe_id,
        accepted_batches,
        &mut |_, _, _| Ok::<_, std::convert::Infallible>(()),
    ) {
        Ok(value) => value,
        Err(never) => match never {},
    }
}

/// Metered resolver covering the 11 starter built-in recipes, the 4 progression
/// mining extraction recipes, and the 10 supply-chain progression recipes.
pub fn builtin_or_progression_recipe_plan_with_work_v1<E>(
    recipe_id: &str,
    accepted_batches: u32,
    work: &mut impl FnMut(u64, usize, usize) -> Result<(), E>,
) -> Result<Option<RecipeExecutionPlan>, E> {
    if let Some(plan) = super::builtin_recipe_plan_with_work_v1(recipe_id, accepted_batches, work)?
    {
        return Ok(Some(plan));
    }
    if let Some(plan) =
        progression_mining_recipe_plan_with_work_v1(recipe_id, accepted_batches, work)?
    {
        return Ok(Some(plan));
    }
    super::supply_chain_progression_recipe_plan_with_work_v1(recipe_id, accepted_batches, work)
}

/// Non-metered wrapper around [`builtin_or_progression_recipe_plan_with_work_v1`].
pub fn builtin_or_progression_recipe_plan(
    recipe_id: &str,
    accepted_batches: u32,
) -> Option<RecipeExecutionPlan> {
    match builtin_or_progression_recipe_plan_with_work_v1(
        recipe_id,
        accepted_batches,
        &mut |_, _, _| Ok::<_, std::convert::Infallible>(()),
    ) {
        Ok(value) => value,
        Err(never) => match never {},
    }
}

/// Metered paced recipe plan constructor covering both starter built-in recipes
/// and progression mining extraction recipes.
pub fn builtin_or_progression_paced_recipe_plan_with_work_v1<E>(
    recipe_id: &str,
    accepted_batches: u32,
    pacing: BuiltinRecipePacingParams,
    work: &mut impl FnMut(u64, usize, usize) -> Result<(), E>,
) -> Result<Option<RecipeExecutionPlan>, E> {
    if let Some(plan) =
        super::builtin_paced_recipe_plan_with_work_v1(recipe_id, accepted_batches, pacing, work)?
    {
        return Ok(Some(plan));
    }
    let Some(mut plan) =
        progression_mining_recipe_plan_with_work_v1(recipe_id, accepted_batches, work)?
    else {
        return super::supply_chain_progression_paced_recipe_plan_with_work_v1(
            recipe_id,
            accepted_batches,
            pacing,
            work,
        );
    };
    if pacing == BuiltinRecipePacingParams::default() {
        return Ok(Some(plan));
    }
    work(2, 0, 0)?;
    let Some(base_duration) = progression_mining_recipe_base_duration_ticks(recipe_id) else {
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

/// Non-metered wrapper around [`builtin_or_progression_paced_recipe_plan_with_work_v1`].
pub fn builtin_or_progression_paced_recipe_plan(
    recipe_id: &str,
    accepted_batches: u32,
    pacing: BuiltinRecipePacingParams,
) -> Option<RecipeExecutionPlan> {
    match builtin_or_progression_paced_recipe_plan_with_work_v1(
        recipe_id,
        accepted_batches,
        pacing,
        &mut |_, _, _| Ok::<_, std::convert::Infallible>(()),
    ) {
        Ok(value) => value,
        Err(never) => match never {},
    }
}

/// Explicit 3-domain energy isolation invariant projected into pure API & Viewer read models.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnergyDomainSeparationContractV1 {
    pub owner_electricity_authoritative: bool,
    pub simulator_idle_battery_isolated: bool,
    pub retired_location_electricity_pool_disabled: bool,
    pub settlement_boundary: PowerGenerationSettlementBoundary,
}

impl Default for EnergyDomainSeparationContractV1 {
    fn default() -> Self {
        Self {
            owner_electricity_authoritative: true,
            simulator_idle_battery_isolated: true,
            retired_location_electricity_pool_disabled: true,
            settlement_boundary: PowerGenerationSettlementBoundary::PeriodicDepreciationTick,
        }
    }
}

/// Candidate readiness and build quote summary for one post-first-product progression facility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressionFacilityCandidateV1 {
    pub factory_kind: String,
    pub default_factory_id: String,
    pub default_site_id: String,
    pub display_name: String,
    pub unlocked: bool,
    pub built: bool,
    pub in_flight: bool,
    pub construction_electricity_cost: i64,
    pub build_cost: Vec<MaterialStack>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation_profile: Option<PowerPlantGenerationProfileV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
}

/// Owner-scoped `Electricity` regeneration, demand, and post-first-product progression
/// read model shared by pure API queries and Viewer cards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerEnergyLoopProjectionV1 {
    pub owner_agent_id: String,
    pub first_product_settled: bool,
    pub owner_electricity_balance: i64,
    pub active_power_plant_count: u32,
    pub stalled_power_plant_count: u32,
    pub active_miner_count: u32,
    pub gross_generation_per_tick: i64,
    pub active_recipe_power_demand_per_tick: i64,
    pub net_electricity_per_tick: i64,
    pub positive_net_self_sustaining: bool,
    pub domain_separation: EnergyDomainSeparationContractV1,
    pub candidates: Vec<ProgressionFacilityCandidateV1>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINER_WASM_SOURCE: &str =
        include_str!("../../../oasis7_builtin_wasm_modules/m4_factory_miner_mk1/src/lib.rs");

    fn wasm_const<'a>(source: &'a str, name: &str) -> &'a str {
        source
            .split_once(&format!("const {name}:"))
            .expect("wasm constant")
            .1
            .split_once('=')
            .unwrap()
            .1
            .split_once(';')
            .unwrap()
            .0
            .trim()
    }

    #[test]
    fn progression_miner_spec_aligns_with_signed_wasm_identity_and_power() {
        let wasm_factory_id = wasm_const(MINER_WASM_SOURCE, "FACTORY_ID").trim_matches('"');
        let wasm_min_power: i64 = wasm_const(MINER_WASM_SOURCE, "FACTORY_MIN_POWER")
            .parse()
            .unwrap();
        let wasm_duration: u32 = wasm_const(MINER_WASM_SOURCE, "FACTORY_DURATION_TICKS")
            .parse()
            .unwrap();

        assert_eq!(wasm_factory_id, FACTORY_KIND_MINER_MK1);
        let spec =
            progression_factory_spec(FACTORY_KIND_MINER_MK1, "miner.alpha").expect("miner spec");
        assert_eq!(spec.factory_id, "miner.alpha");
        assert_eq!(spec.tier, 1);
        assert_eq!(spec.recipe_slots, 2);
        assert_eq!(spec.build_time_ticks, wasm_duration);
        assert!(is_miner_factory_spec(&spec));
        assert_eq!(
            progression_factory_construction_electricity_cost(FACTORY_KIND_MINER_MK1),
            Some(wasm_min_power)
        );
    }

    #[test]
    fn power_plant_specs_avoid_smelter_tag_collisions_and_resolve_generation_profiles() {
        let smelter =
            super::super::builtin_factory_spec("factory.smelter.mk1", "factory.smelter.mk1")
                .unwrap();
        let smelter_tags = normalized_tag_set(&smelter.tags);

        for &kind in &[
            FACTORY_KIND_RADIATION_POWER_MK1,
            FACTORY_KIND_THERMAL_POWER_MK1,
        ] {
            let spec = progression_factory_spec(kind, "custom.power.1").expect("power spec");
            assert!(spec.recipe_slots > 0);
            let tags = normalized_tag_set(&spec.tags);
            assert!(
                tags.is_disjoint(&smelter_tags),
                "power plant tags {tags:?} must not overlap smelter tags {smelter_tags:?}"
            );
            let profile =
                power_plant_generation_profile_for_spec(&spec).expect("generation profile");
            assert_eq!(profile.factory_kind, kind);
            assert_eq!(
                profile.settlement_boundary,
                PowerGenerationSettlementBoundary::PeriodicDepreciationTick
            );
            assert!(profile.gross_output_per_tick > 0);
        }

        assert_eq!(
            progression_factory_construction_electricity_cost(FACTORY_KIND_RADIATION_POWER_MK1),
            Some(0)
        );
        let thermal = power_plant_generation_profile(FACTORY_KIND_THERMAL_POWER_MK1).unwrap();
        assert_eq!(
            thermal.fuel_input_per_tick,
            Some(MaterialStack::new("carbon_fuel", 1))
        );
    }

    #[test]
    fn progression_mining_recipes_scale_checked_and_support_pacing() {
        for &recipe_id in PROGRESSION_MINING_RECIPE_IDS {
            assert!(is_progression_mining_recipe_id(recipe_id));
            assert!(progression_mining_recipe_plan(recipe_id, 0).is_none());
            let single =
                progression_mining_recipe_plan(recipe_id, 1).expect("single mining batch plan");
            let expected_power = if recipe_id == RECIPE_MINER_EXTRACT_SILICATE_ORE {
                4
            } else {
                3
            };
            assert_eq!(single.accepted_batches, 1);
            assert_eq!(single.power_required, expected_power);
            assert_eq!(single.duration_ticks, 1);
            assert!(single.byproducts.is_empty());

            let paced = builtin_or_progression_paced_recipe_plan(
                recipe_id,
                4,
                BuiltinRecipePacingParams {
                    throughput_quantum_k: Some(2),
                    durability_ppm: 450_000,
                    degraded_power_surcharge_bps: 2_500,
                },
            )
            .expect("paced mining plan");
            assert_eq!(paced.duration_ticks, 2);
            assert_eq!(paced.power_required, expected_power * 5);
        }
        assert!(progression_factory_spec(FACTORY_KIND_MINER_MK1, "").is_none());
        assert!(progression_factory_spec(FACTORY_KIND_MINER_MK1, " padded ").is_none());
    }

    #[test]
    fn ordinary_starter_parcel_facility_helpers_parse_and_derive_all_roles() {
        assert_eq!(
            ORDINARY_STARTER_PARCEL_FACILITY_ROLES,
            &[
                ("smelter-2", FACTORY_KIND_SMELTER_MK1),
                ("smelter", FACTORY_KIND_SMELTER_MK1),
                ("rad-power", FACTORY_KIND_RADIATION_POWER_MK1),
                ("miner", FACTORY_KIND_MINER_MK1),
                ("thermal-power", FACTORY_KIND_THERMAL_POWER_MK1),
                ("assembler-2", FACTORY_KIND_ASSEMBLER_MK1),
                ("assembler", FACTORY_KIND_ASSEMBLER_MK1),
            ]
        );

        assert_eq!(
            ordinary_starter_slot_index("ordinary-starter-slot-1"),
            Some(1)
        );
        assert_eq!(
            ordinary_starter_slot_index("ordinary-starter-site-32"),
            Some(32)
        );
        for &(role, _) in ORDINARY_STARTER_PARCEL_FACILITY_ROLES {
            let id = ordinary_starter_parcel_facility_id(role, 7);
            assert_eq!(id, format!("ordinary-starter-{role}-7"));
            assert_eq!(ordinary_starter_slot_index(&id), Some(7));
        }

        for invalid in [
            "",
            "ordinary-starter-slot-0",
            "ordinary-starter-site-0",
            "ordinary-starter-miner-0",
            "ordinary-starter-slot-01",
            "ordinary-starter-slot--1",
            "ordinary-starter-slot-+1",
            "ordinary-starter-slot-1a",
            "ordinary-starter-slot-",
            "ordinary-starter-unknown-7",
            "prefix-ordinary-starter-slot-7",
            "ordinary-starter-slot-7-extra",
            "ordinary-starter-miner-7 ",
            " ordinary-starter-miner-7",
            "factory.miner.mk1",
        ] {
            assert_eq!(
                ordinary_starter_slot_index(invalid),
                None,
                "expected None for {invalid:?}"
            );
        }

        assert_eq!(
            ordinary_starter_progression_facility_id_for_kind(
                "ordinary-starter-slot-7",
                FACTORY_KIND_MINER_MK1
            ),
            Some("ordinary-starter-miner-7".to_string())
        );
        assert_eq!(
            ordinary_starter_progression_facility_id_for_kind(
                "ordinary-starter-site-7",
                FACTORY_KIND_RADIATION_POWER_MK1
            ),
            Some("ordinary-starter-rad-power-7".to_string())
        );
        assert_eq!(
            ordinary_starter_progression_facility_id_for_kind(
                "ordinary-starter-smelter-7",
                FACTORY_KIND_THERMAL_POWER_MK1
            ),
            Some("ordinary-starter-thermal-power-7".to_string())
        );
        assert_eq!(
            ordinary_starter_progression_facility_id_for_kind(
                "ordinary-starter-slot-7",
                FACTORY_KIND_SMELTER_MK1
            ),
            None
        );
        assert_eq!(
            ordinary_starter_progression_facility_id_for_kind(
                "ordinary-starter-slot-7",
                FACTORY_KIND_ASSEMBLER_MK1
            ),
            None
        );
        assert_eq!(
            ordinary_starter_progression_facility_id_for_kind(
                "ordinary-starter-slot-0",
                FACTORY_KIND_MINER_MK1
            ),
            None
        );
    }

    #[test]
    fn is_progression_factory_spec_matches_singleton_and_parcel_progression_ids_only() {
        for &kind in PROGRESSION_FACTORY_KIND_IDS {
            let singleton = builtin_or_progression_factory_spec(kind, kind).expect("singleton");
            assert!(
                is_progression_factory_spec(&singleton),
                "singleton {kind} must be recognized as progression"
            );
            let parcel_id =
                ordinary_starter_progression_facility_id_for_kind("ordinary-starter-slot-7", kind)
                    .expect("parcel progression id");
            let parcel =
                builtin_or_progression_factory_spec(kind, &parcel_id).expect("parcel spec");
            assert!(
                is_progression_factory_spec(&parcel),
                "parcel {parcel_id} must be recognized as progression"
            );
        }

        assert_eq!(
            ordinary_starter_slot_index("ordinary-starter-smelter-2-7"),
            Some(7)
        );
        assert_eq!(
            ordinary_starter_slot_index("ordinary-starter-assembler-2-128"),
            Some(128)
        );
        for &(role, kind) in &[
            ("smelter", FACTORY_KIND_SMELTER_MK1),
            ("smelter-2", FACTORY_KIND_SMELTER_MK1),
            ("assembler", FACTORY_KIND_ASSEMBLER_MK1),
            ("assembler-2", FACTORY_KIND_ASSEMBLER_MK1),
        ] {
            let singleton = builtin_or_progression_factory_spec(kind, kind).expect("singleton");
            assert!(
                !is_progression_factory_spec(&singleton),
                "singleton {kind} must not be progression"
            );
            let parcel_id = ordinary_starter_parcel_facility_id(role, 7);
            let parcel =
                builtin_or_progression_factory_spec(kind, &parcel_id).expect("parcel spec");
            assert!(
                !is_progression_factory_spec(&parcel),
                "parcel {parcel_id} must not be progression"
            );
        }
    }
}
