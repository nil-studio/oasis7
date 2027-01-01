//! Rule-gated Phase-3 midgame economy extensions (`#10877`):
//! - Finite `SensorPack` deep-survey service units with zero-drift `LegacyDisabled` default.
//! - Bounded deterministic `RadiationPowerPlant` ambient wear depreciation with
//!   cryo-coolant stabilizer mitigation for `Metal` fragment sites.
//! - Four-fragment comparative-advantage recipe specs (`extract_silicate_ore`,
//!   `cryo_coolant_stabilizer`, `polymer_from_precursor`, `hardware_part`).

use serde::{Deserialize, Serialize};

use crate::world_quote::PROGRESSION_MINING_RECIPE_IDS;
use crate::{MaterialStack, RecipeExecutionPlan};

/// Finite deep-survey service units granted to a mounted `SensorPack` under `ActiveV1`.
pub const PHASE3_SENSOR_PACK_SURVEY_SERVICE_UNITS: u32 = 4;

/// Base per-tick depreciation in ppm applied to `RadiationPowerPlant` under `ActiveV1`.
pub const PHASE3_RADIATION_POWER_BASE_DEPRECIATION_PPM: u32 = 1_000;

/// Baseline ambient wear multiplier (`1.0x`) expressed in basis points.
pub const PHASE3_DEFAULT_WEAR_MULTIPLIER_BPS: u32 = 10_000;

/// High-radiation `Metal` fragment ambient wear multiplier (`3.0x`) in basis points.
pub const PHASE3_METAL_AMBIENT_WEAR_MULTIPLIER_BPS: u32 = 30_000;

/// Cryo-coolant mitigated `Metal` fragment wear multiplier (`1.5x`) in basis points.
pub const PHASE3_CRYO_MITIGATED_METAL_WEAR_MULTIPLIER_BPS: u32 = 15_000;

/// Bounded tick window during which one `cryo_coolant_charge` mitigates ambient wear.
pub const PHASE3_CRYO_COOLANT_MITIGATION_WINDOW_TICKS: u64 = 16;

/// Durability restored per consumed `hardware_part` in `MaintainFactory`.
pub const PHASE3_HARDWARE_PART_DURABILITY_RECOVERY_PPM: i64 = 25_000;

/// Canonical Phase-3 mining extraction recipe ID for silicate ore.
pub const RECIPE_MINER_EXTRACT_SILICATE_ORE: &str = "recipe.miner.extract_silicate_ore";

/// Canonical Phase-3 stabilizer recipe converting `water_ice_fuel` to `cryo_coolant_charge`.
pub const RECIPE_SMELTER_CRYO_COOLANT_STABILIZER: &str = "recipe.smelter.cryo_coolant_stabilizer";

/// Canonical Phase-3 comparative-advantage polymer recipe using `resin_precursor`.
pub const RECIPE_SMELTER_POLYMER_FROM_PRECURSOR: &str = "recipe.smelter.polymer_from_precursor";

/// Canonical Phase-3 maintenance part recipe closing the `MaintainFactory` supply line.
pub const RECIPE_ASSEMBLER_HARDWARE_PART: &str = "recipe.assembler.hardware_part";

/// Rule-version gate controlling Phase-3 midgame economy mechanics.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Phase3MidgameRuleModeV1 {
    /// Default disabled mode preserving legacy replay hashes and `u32::MAX` lifetimes verbatim.
    #[default]
    LegacyDisabled,
    /// Active Phase-3 ruleset enabling finite probe wear, plant depreciation, and extended recipes.
    ActiveV1,
}

impl Phase3MidgameRuleModeV1 {
    /// Returns `true` when Phase-3 midgame rules are active.
    pub const fn is_active(self) -> bool {
        matches!(self, Self::ActiveV1)
    }
}

/// Returns the initial deep-survey service units for a mounted `SensorPack`.
///
/// Under [`Phase3MidgameRuleModeV1::LegacyDisabled`], returns `u32::MAX` so existing
/// replays remain byte- and hash-identical.
pub const fn sensor_pack_service_units_for_mode(mode: Phase3MidgameRuleModeV1) -> u32 {
    match mode {
        Phase3MidgameRuleModeV1::LegacyDisabled => u32::MAX,
        Phase3MidgameRuleModeV1::ActiveV1 => PHASE3_SENSOR_PACK_SURVEY_SERVICE_UNITS,
    }
}

/// Consumes one deep-survey service unit from a mounted `SensorPack`.
///
/// Returns `(new_remaining_units, retired)`:
/// - Under `LegacyDisabled`, leaves `remaining_units` unchanged and never retires.
/// - Under `ActiveV1`, rejects when `remaining_units == 0`; otherwise decrements by `1`
///   and marks `retired = true` when reaching `0`.
pub fn consume_sensor_pack_survey_unit(
    remaining_units: u32,
    mode: Phase3MidgameRuleModeV1,
) -> Result<(u32, bool), &'static str> {
    match mode {
        Phase3MidgameRuleModeV1::LegacyDisabled => Ok((remaining_units, false)),
        Phase3MidgameRuleModeV1::ActiveV1 => {
            if remaining_units == 0 {
                return Err("sensor_pack_service_units_exhausted");
            }
            let next = remaining_units - 1;
            Ok((next, next == 0))
        }
    }
}

/// Applies cryo-coolant stabilizer mitigation to an ambient wear multiplier in bps.
///
/// Halves elevated ambient wear penalties (e.g. `Metal` fragment `30_000 bps` -> `15_000 bps`)
/// while never reducing wear below baseline `10_000 bps` (`1.0x`).
pub const fn effective_ambient_wear_multiplier_bps(
    ambient_wear_multiplier_bps: u32,
    cryo_coolant_active: bool,
) -> u32 {
    if !cryo_coolant_active || ambient_wear_multiplier_bps <= PHASE3_DEFAULT_WEAR_MULTIPLIER_BPS {
        return ambient_wear_multiplier_bps;
    }
    let halved = ambient_wear_multiplier_bps / 2;
    if halved < PHASE3_DEFAULT_WEAR_MULTIPLIER_BPS {
        PHASE3_DEFAULT_WEAR_MULTIPLIER_BPS
    } else {
        halved
    }
}

/// Computes bounded deterministic `RadiationPowerPlant` depreciation in ppm.
///
/// Returns `0` under [`Phase3MidgameRuleModeV1::LegacyDisabled`].
pub fn radiation_power_plant_depreciation_ppm(
    mode: Phase3MidgameRuleModeV1,
    ambient_wear_multiplier_bps: u32,
) -> u32 {
    match mode {
        Phase3MidgameRuleModeV1::LegacyDisabled => 0,
        Phase3MidgameRuleModeV1::ActiveV1 => {
            let scaled = (u64::from(PHASE3_RADIATION_POWER_BASE_DEPRECIATION_PPM)
                .saturating_mul(u64::from(ambient_wear_multiplier_bps)))
                / u64::from(PHASE3_DEFAULT_WEAR_MULTIPLIER_BPS);
            u32::try_from(scaled).unwrap_or(u32::MAX)
        }
    }
}

/// Computes bounded deterministic `RadiationPowerPlant` depreciation in ppm with
/// optional active cryo-coolant stabilizer mitigation.
pub fn radiation_power_plant_depreciation_ppm_with_coolant(
    mode: Phase3MidgameRuleModeV1,
    ambient_wear_multiplier_bps: u32,
    cryo_coolant_active: bool,
) -> u32 {
    let effective_bps =
        effective_ambient_wear_multiplier_bps(ambient_wear_multiplier_bps, cryo_coolant_active);
    radiation_power_plant_depreciation_ppm(mode, effective_bps)
}

/// Static specification for a Phase-3 comparative-advantage or maintenance recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Phase3RecipeSpecV1 {
    pub recipe_id: &'static str,
    pub facility_tag: &'static str,
    pub inputs: &'static [(&'static str, i64)],
    pub outputs: &'static [(&'static str, i64)],
    pub byproducts: &'static [(&'static str, i64)],
    pub power_required: i64,
    pub base_duration_ticks: u32,
}

impl Phase3RecipeSpecV1 {
    /// Expands this static spec into a concrete [`RecipeExecutionPlan`] for `accepted_batches`.
    pub fn to_execution_plan(&self, accepted_batches: u32) -> Option<RecipeExecutionPlan> {
        if accepted_batches == 0 {
            return None;
        }
        let scale = i64::from(accepted_batches);
        let consume = scale_pairs(self.inputs, scale)?;
        let produce = scale_pairs(self.outputs, scale)?;
        let byproducts = scale_pairs(self.byproducts, scale)?;
        let power = self.power_required.checked_mul(scale)?;
        Some(RecipeExecutionPlan::accepted(
            accepted_batches,
            consume,
            produce,
            byproducts,
            power,
            self.base_duration_ticks,
        ))
    }
}

fn scale_pairs(pairs: &[(&str, i64)], scale: i64) -> Option<Vec<MaterialStack>> {
    let mut out = Vec::with_capacity(pairs.len());
    for (kind, qty) in pairs {
        out.push(MaterialStack::new(
            (*kind).to_owned(),
            qty.checked_mul(scale)?,
        ));
    }
    Some(out)
}

const PHASE3_COMPARATIVE_ADVANTAGE_RECIPES: &[Phase3RecipeSpecV1] = &[
    Phase3RecipeSpecV1 {
        recipe_id: RECIPE_MINER_EXTRACT_SILICATE_ORE,
        facility_tag: "miner",
        inputs: &[("fragment_silicate_vein", 1)],
        outputs: &[("silicate_ore", 2)],
        byproducts: &[],
        power_required: 4,
        base_duration_ticks: 1,
    },
    Phase3RecipeSpecV1 {
        recipe_id: RECIPE_SMELTER_CRYO_COOLANT_STABILIZER,
        facility_tag: "smelter",
        inputs: &[("water_ice_fuel", 2)],
        outputs: &[("cryo_coolant_charge", 1)],
        byproducts: &[],
        power_required: 3,
        base_duration_ticks: 1,
    },
    Phase3RecipeSpecV1 {
        recipe_id: RECIPE_SMELTER_POLYMER_FROM_PRECURSOR,
        facility_tag: "smelter",
        inputs: &[("resin_precursor", 2), ("silicate_ore", 1)],
        outputs: &[("polymer_resin", 2)],
        byproducts: &[],
        power_required: 5,
        base_duration_ticks: 1,
    },
    Phase3RecipeSpecV1 {
        recipe_id: RECIPE_ASSEMBLER_HARDWARE_PART,
        facility_tag: "assembler",
        inputs: &[("alloy_plate", 1), ("gear", 1)],
        outputs: &[("hardware_part", 2)],
        byproducts: &[],
        power_required: 4,
        base_duration_ticks: 1,
    },
];

/// Returns the rule-gated Phase-3 comparative-advantage extension recipe catalog.
///
/// Leaves all existing built-in and starter progression recipes unchanged.
pub const fn phase3_comparative_advantage_recipes() -> &'static [Phase3RecipeSpecV1] {
    PHASE3_COMPARATIVE_ADVANTAGE_RECIPES
}

/// Returns the progression mining recipe IDs unlocked under `mode`.
///
/// `RECIPE_MINER_EXTRACT_SILICATE_ORE` is promoted into baseline [`PROGRESSION_MINING_RECIPE_IDS`]
/// so `LegacyDisabled` worlds can extract `silicate_ore` natively for `refractory_brick` and
/// `polymer_resin`; `mode.is_active()` guards against duplicate entries.
pub fn progression_mining_recipe_ids_for_mode(mode: Phase3MidgameRuleModeV1) -> Vec<&'static str> {
    let mut ids = PROGRESSION_MINING_RECIPE_IDS.to_vec();
    if mode.is_active() && !ids.contains(&RECIPE_MINER_EXTRACT_SILICATE_ORE) {
        ids.push(RECIPE_MINER_EXTRACT_SILICATE_ORE);
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_disabled_preserves_zero_drift_defaults() {
        let mode = Phase3MidgameRuleModeV1::default();
        assert_eq!(mode, Phase3MidgameRuleModeV1::LegacyDisabled);
        assert_eq!(sensor_pack_service_units_for_mode(mode), u32::MAX);
        assert_eq!(
            consume_sensor_pack_survey_unit(u32::MAX, mode),
            Ok((u32::MAX, false))
        );
        assert_eq!(
            radiation_power_plant_depreciation_ppm(mode, PHASE3_METAL_AMBIENT_WEAR_MULTIPLIER_BPS),
            0
        );
        assert_eq!(
            progression_mining_recipe_ids_for_mode(mode),
            PROGRESSION_MINING_RECIPE_IDS.to_vec()
        );
    }

    #[test]
    fn active_v1_sensor_pack_counts_down_and_retires_at_zero() {
        let mode = Phase3MidgameRuleModeV1::ActiveV1;
        let mut remaining = sensor_pack_service_units_for_mode(mode);
        assert_eq!(remaining, 4);

        for expected_remaining in [3, 2, 1] {
            let (next, retired) = consume_sensor_pack_survey_unit(remaining, mode).unwrap();
            assert_eq!(next, expected_remaining);
            assert!(!retired);
            remaining = next;
        }

        let (next, retired) = consume_sensor_pack_survey_unit(remaining, mode).unwrap();
        assert_eq!(next, 0);
        assert!(retired);
        assert!(consume_sensor_pack_survey_unit(next, mode).is_err());
    }

    #[test]
    fn cryo_coolant_mitigates_metal_wear_penalty_by_half() {
        let mode = Phase3MidgameRuleModeV1::ActiveV1;
        assert_eq!(
            radiation_power_plant_depreciation_ppm(mode, PHASE3_DEFAULT_WEAR_MULTIPLIER_BPS),
            1_000
        );
        assert_eq!(
            radiation_power_plant_depreciation_ppm_with_coolant(
                mode,
                PHASE3_METAL_AMBIENT_WEAR_MULTIPLIER_BPS,
                false,
            ),
            3_000
        );
        assert_eq!(
            radiation_power_plant_depreciation_ppm_with_coolant(
                mode,
                PHASE3_METAL_AMBIENT_WEAR_MULTIPLIER_BPS,
                true,
            ),
            1_500
        );
        // Never reduces below 1.0x baseline.
        assert_eq!(
            effective_ambient_wear_multiplier_bps(PHASE3_DEFAULT_WEAR_MULTIPLIER_BPS, true),
            PHASE3_DEFAULT_WEAR_MULTIPLIER_BPS
        );
    }

    #[test]
    fn phase3_recipes_are_complete_and_conserved() {
        let recipes = phase3_comparative_advantage_recipes();
        assert_eq!(recipes.len(), 4);
        let active_mining =
            progression_mining_recipe_ids_for_mode(Phase3MidgameRuleModeV1::ActiveV1);
        assert!(active_mining.contains(&RECIPE_MINER_EXTRACT_SILICATE_ORE));
        assert_eq!(active_mining.len(), PROGRESSION_MINING_RECIPE_IDS.len());

        for spec in recipes {
            assert!(!spec.inputs.is_empty());
            assert!(!spec.outputs.is_empty());
            assert!(spec.power_required > 0);
            assert!(spec.base_duration_ticks > 0);
            let plan = spec.to_execution_plan(2).expect("batch plan");
            assert_eq!(plan.consume.len(), spec.inputs.len());
            assert_eq!(plan.produce.len(), spec.outputs.len());
            assert_eq!(plan.power_required, spec.power_required * 2);
            for (stack, (kind, qty)) in plan.consume.iter().zip(spec.inputs.iter()) {
                assert_eq!(stack.kind, *kind);
                assert_eq!(stack.amount, qty * 2);
            }
            for (stack, (kind, qty)) in plan.produce.iter().zip(spec.outputs.iter()) {
                assert_eq!(stack.kind, *kind);
                assert_eq!(stack.amount, qty * 2);
            }
        }
    }
}
