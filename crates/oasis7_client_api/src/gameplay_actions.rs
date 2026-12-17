//! Stable gameplay action identifiers consumed by clients and native hosts.
use oasis7_agent_api::world_quote::{
    BatchPreset, DEFAULT_SITE_MINER_MK1, DEFAULT_SITE_RADIATION_POWER_MK1,
    DEFAULT_SITE_THERMAL_POWER_MK1, FACTORY_KIND_MINER_MK1, FACTORY_KIND_RADIATION_POWER_MK1,
    FACTORY_KIND_THERMAL_POWER_MK1, RECIPE_MINER_EXTRACT_CARBON_FUEL,
    RECIPE_MINER_EXTRACT_COPPER_ORE, RECIPE_MINER_EXTRACT_IRON_ORE,
};

pub const ACTION_BUILD_SMELTER_MK1: &str = "build_factory_smelter_mk1";
pub const ACTION_BUILD_ASSEMBLER_MK1: &str = "build_factory_assembler_mk1";
// dark: #9837
pub const ACTION_BUILD_MINER_MK1: &str = "build_factory_miner_mk1";
// dark: #9837
pub const ACTION_BUILD_RADIATION_POWER_MK1: &str = "build_factory_radiation_power_mk1";
// dark: #9837
pub const ACTION_BUILD_THERMAL_POWER_MK1: &str = "build_factory_thermal_power_mk1";
pub const ACTION_CLAIM_AGENT: &str = "claim_agent";
pub const ACTION_CLAIM_FIRST_AGENT: &str = "claim_first_agent";
pub const ACTION_CLAIM_STARTER_OC: &str = "claim_starter_oc";
pub const ACTION_RELEASE_AGENT_CLAIM: &str = "release_agent_claim";
pub const ACTION_SCHEDULE_SMELTER_IRON_INGOT: &str = "schedule_recipe_smelter_iron_ingot";
// dark: #9836
pub const ACTION_SCHEDULE_SMELTER_IRON_INGOT_SMALL: &str =
    "schedule_recipe_smelter_iron_ingot_small";
// dark: #9836
pub const ACTION_SCHEDULE_SMELTER_IRON_INGOT_BALANCED: &str =
    "schedule_recipe_smelter_iron_ingot_balanced";
// dark: #9836
pub const ACTION_SCHEDULE_SMELTER_IRON_INGOT_FULL_LOAD: &str =
    "schedule_recipe_smelter_iron_ingot_full_load";
pub const ACTION_SCHEDULE_SMELTER_COPPER_WIRE: &str = "schedule_recipe_smelter_copper_wire";
pub const ACTION_SCHEDULE_SMELTER_POLYMER_RESIN: &str = "schedule_recipe_smelter_polymer_resin";
pub const ACTION_SCHEDULE_SMELTER_ALLOY_PLATE: &str = "schedule_recipe_smelter_alloy_plate";
pub const ACTION_SCHEDULE_ASSEMBLER_GEAR: &str = "schedule_recipe_assembler_gear";
pub const ACTION_SCHEDULE_ASSEMBLER_CONTROL_CHIP: &str = "schedule_recipe_assembler_control_chip";
pub const ACTION_SCHEDULE_ASSEMBLER_MOTOR_MK1: &str = "schedule_recipe_assembler_motor_mk1";
pub const ACTION_SCHEDULE_ASSEMBLER_LOGISTICS_DRONE: &str =
    "schedule_recipe_assembler_logistics_drone";
pub const ACTION_SCHEDULE_ASSEMBLER_SENSOR_PACK: &str = "schedule_recipe_assembler_sensor_pack";
pub const ACTION_SCHEDULE_ASSEMBLER_MODULE_RACK: &str = "schedule_recipe_assembler_module_rack";
pub const ACTION_SCHEDULE_ASSEMBLER_FACTORY_CORE: &str = "schedule_recipe_assembler_factory_core";
// dark: #9837
pub const ACTION_SCHEDULE_MINER_EXTRACT_IRON_ORE: &str = "schedule_recipe_miner_extract_iron_ore";
// dark: #9837
pub const ACTION_SCHEDULE_MINER_EXTRACT_COPPER_ORE: &str =
    "schedule_recipe_miner_extract_copper_ore";
// dark: #9837
pub const ACTION_SCHEDULE_MINER_EXTRACT_CARBON_FUEL: &str =
    "schedule_recipe_miner_extract_carbon_fuel";
pub const FACTORY_SMELTER_MK1: &str = "factory.smelter.mk1";
pub const FACTORY_ASSEMBLER_MK1: &str = "factory.assembler.mk1";
// dark: #9837
pub const FACTORY_MINER_MK1: &str = FACTORY_KIND_MINER_MK1;
// dark: #9837
pub const FACTORY_RADIATION_POWER_MK1: &str = FACTORY_KIND_RADIATION_POWER_MK1;
// dark: #9837
pub const FACTORY_THERMAL_POWER_MK1: &str = FACTORY_KIND_THERMAL_POWER_MK1;
// dark: #9837
pub const SITE_MINER_MK1: &str = DEFAULT_SITE_MINER_MK1;
// dark: #9837
pub const SITE_RADIATION_POWER_MK1: &str = DEFAULT_SITE_RADIATION_POWER_MK1;
// dark: #9837
pub const SITE_THERMAL_POWER_MK1: &str = DEFAULT_SITE_THERMAL_POWER_MK1;

pub const FIRST_AGENT_CLAIM_TARGET_AGENT_ID: &str = "starter-agent-0";

pub fn gameplay_action_requires_actor_agent(action_id: &str) -> bool {
    matches!(action_id, ACTION_CLAIM_AGENT | ACTION_RELEASE_AGENT_CLAIM)
}

// dark: #9837
/// Maps a post-first-product progression build gameplay action ID to `(factory_kind, default_site_id)`.
pub fn progression_build_factory_target_for_action_id(
    action_id: &str,
) -> Option<(&'static str, &'static str)> {
    match action_id {
        ACTION_BUILD_MINER_MK1 => Some((FACTORY_MINER_MK1, SITE_MINER_MK1)),
        ACTION_BUILD_RADIATION_POWER_MK1 => {
            Some((FACTORY_RADIATION_POWER_MK1, SITE_RADIATION_POWER_MK1))
        }
        ACTION_BUILD_THERMAL_POWER_MK1 => Some((FACTORY_THERMAL_POWER_MK1, SITE_THERMAL_POWER_MK1)),
        _ => None,
    }
}

// dark: #9837
/// Maps a progression `(factory_id, recipe_id)` pair to its base mining gameplay action ID.
pub fn progression_schedule_recipe_gameplay_action_id(
    factory_id: &str,
    recipe_id: &str,
) -> Option<&'static str> {
    match (factory_id, recipe_id) {
        (FACTORY_MINER_MK1, RECIPE_MINER_EXTRACT_IRON_ORE) => {
            Some(ACTION_SCHEDULE_MINER_EXTRACT_IRON_ORE)
        }
        (FACTORY_MINER_MK1, RECIPE_MINER_EXTRACT_COPPER_ORE) => {
            Some(ACTION_SCHEDULE_MINER_EXTRACT_COPPER_ORE)
        }
        (FACTORY_MINER_MK1, RECIPE_MINER_EXTRACT_CARBON_FUEL) => {
            Some(ACTION_SCHEDULE_MINER_EXTRACT_CARBON_FUEL)
        }
        _ => None,
    }
}

// dark: #9837
/// Maps a progression mining schedule gameplay action ID to `(factory_id, recipe_id)`.
pub fn progression_schedule_recipe_target_for_base_action_id(
    base_action_id: &str,
) -> Option<(&'static str, &'static str)> {
    match base_action_id {
        ACTION_SCHEDULE_MINER_EXTRACT_IRON_ORE => {
            Some((FACTORY_MINER_MK1, RECIPE_MINER_EXTRACT_IRON_ORE))
        }
        ACTION_SCHEDULE_MINER_EXTRACT_COPPER_ORE => {
            Some((FACTORY_MINER_MK1, RECIPE_MINER_EXTRACT_COPPER_ORE))
        }
        ACTION_SCHEDULE_MINER_EXTRACT_CARBON_FUEL => {
            Some((FACTORY_MINER_MK1, RECIPE_MINER_EXTRACT_CARBON_FUEL))
        }
        _ => None,
    }
}

// dark: #9836
/// Maps a canonical built-in `(factory_id, recipe_id)` pair to its base gameplay action ID.
pub fn base_schedule_recipe_gameplay_action_id(
    factory_id: &str,
    recipe_id: &str,
) -> Option<&'static str> {
    match (factory_id, recipe_id) {
        (FACTORY_SMELTER_MK1, "recipe.smelter.iron_ingot") => {
            Some(ACTION_SCHEDULE_SMELTER_IRON_INGOT)
        }
        (FACTORY_SMELTER_MK1, "recipe.smelter.copper_wire") => {
            Some(ACTION_SCHEDULE_SMELTER_COPPER_WIRE)
        }
        (FACTORY_SMELTER_MK1, "recipe.smelter.polymer_resin") => {
            Some(ACTION_SCHEDULE_SMELTER_POLYMER_RESIN)
        }
        (FACTORY_SMELTER_MK1, "recipe.smelter.alloy_plate") => {
            Some(ACTION_SCHEDULE_SMELTER_ALLOY_PLATE)
        }
        (FACTORY_ASSEMBLER_MK1, "recipe.assembler.gear") => Some(ACTION_SCHEDULE_ASSEMBLER_GEAR),
        (FACTORY_ASSEMBLER_MK1, "recipe.assembler.control_chip") => {
            Some(ACTION_SCHEDULE_ASSEMBLER_CONTROL_CHIP)
        }
        (FACTORY_ASSEMBLER_MK1, "recipe.assembler.motor_mk1") => {
            Some(ACTION_SCHEDULE_ASSEMBLER_MOTOR_MK1)
        }
        (FACTORY_ASSEMBLER_MK1, "recipe.assembler.logistics_drone") => {
            Some(ACTION_SCHEDULE_ASSEMBLER_LOGISTICS_DRONE)
        }
        (FACTORY_ASSEMBLER_MK1, "recipe.assembler.sensor_pack") => {
            Some(ACTION_SCHEDULE_ASSEMBLER_SENSOR_PACK)
        }
        (FACTORY_ASSEMBLER_MK1, "recipe.assembler.module_rack") => {
            Some(ACTION_SCHEDULE_ASSEMBLER_MODULE_RACK)
        }
        (FACTORY_ASSEMBLER_MK1, "recipe.assembler.factory_core") => {
            Some(ACTION_SCHEDULE_ASSEMBLER_FACTORY_CORE)
        }
        _ => None,
    }
}

// dark: #9836
/// Maps a base schedule gameplay action ID to its `(factory_id, recipe_id)` pair.
pub fn schedule_recipe_target_for_base_action_id(
    base_action_id: &str,
) -> Option<(&'static str, &'static str)> {
    match base_action_id {
        ACTION_SCHEDULE_SMELTER_IRON_INGOT => {
            Some((FACTORY_SMELTER_MK1, "recipe.smelter.iron_ingot"))
        }
        ACTION_SCHEDULE_SMELTER_COPPER_WIRE => {
            Some((FACTORY_SMELTER_MK1, "recipe.smelter.copper_wire"))
        }
        ACTION_SCHEDULE_SMELTER_POLYMER_RESIN => {
            Some((FACTORY_SMELTER_MK1, "recipe.smelter.polymer_resin"))
        }
        ACTION_SCHEDULE_SMELTER_ALLOY_PLATE => {
            Some((FACTORY_SMELTER_MK1, "recipe.smelter.alloy_plate"))
        }
        ACTION_SCHEDULE_ASSEMBLER_GEAR => Some((FACTORY_ASSEMBLER_MK1, "recipe.assembler.gear")),
        ACTION_SCHEDULE_ASSEMBLER_CONTROL_CHIP => {
            Some((FACTORY_ASSEMBLER_MK1, "recipe.assembler.control_chip"))
        }
        ACTION_SCHEDULE_ASSEMBLER_MOTOR_MK1 => {
            Some((FACTORY_ASSEMBLER_MK1, "recipe.assembler.motor_mk1"))
        }
        ACTION_SCHEDULE_ASSEMBLER_LOGISTICS_DRONE => {
            Some((FACTORY_ASSEMBLER_MK1, "recipe.assembler.logistics_drone"))
        }
        ACTION_SCHEDULE_ASSEMBLER_SENSOR_PACK => {
            Some((FACTORY_ASSEMBLER_MK1, "recipe.assembler.sensor_pack"))
        }
        ACTION_SCHEDULE_ASSEMBLER_MODULE_RACK => {
            Some((FACTORY_ASSEMBLER_MK1, "recipe.assembler.module_rack"))
        }
        ACTION_SCHEDULE_ASSEMBLER_FACTORY_CORE => {
            Some((FACTORY_ASSEMBLER_MK1, "recipe.assembler.factory_core"))
        }
        _ => None,
    }
}

// dark: #9836
/// Builds the canonical preset-qualified gameplay action ID (`<base>_<small|balanced|full_load>`).
pub fn schedule_recipe_preset_gameplay_action_id(
    factory_id: &str,
    recipe_id: &str,
    preset: BatchPreset,
) -> Option<String> {
    let base = base_schedule_recipe_gameplay_action_id(factory_id, recipe_id)?;
    Some(format!("{base}_{}", preset.as_str()))
}

// dark: #9836
/// Parses a preset-qualified schedule gameplay action ID into `(factory_id, recipe_id, preset)`.
pub fn parse_schedule_recipe_preset_gameplay_action_id(
    action_id: &str,
) -> Option<(&'static str, &'static str, BatchPreset)> {
    let trimmed = action_id.trim();
    let (base, preset) = if let Some(base) = trimmed.strip_suffix("_full_load") {
        (base, BatchPreset::FullLoad)
    } else if let Some(base) = trimmed.strip_suffix("_balanced") {
        (base, BatchPreset::Balanced)
    } else if let Some(base) = trimmed.strip_suffix("_small") {
        (base, BatchPreset::Small)
    } else {
        return None;
    };
    let (factory_id, recipe_id) = schedule_recipe_target_for_base_action_id(base)?;
    Some((factory_id, recipe_id, preset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_gameplay_action_ids_round_trip_for_all_eleven_recipes() {
        assert_eq!(
            schedule_recipe_preset_gameplay_action_id(
                FACTORY_SMELTER_MK1,
                "recipe.smelter.iron_ingot",
                BatchPreset::Small
            )
            .as_deref(),
            Some(ACTION_SCHEDULE_SMELTER_IRON_INGOT_SMALL)
        );
        assert_eq!(
            schedule_recipe_preset_gameplay_action_id(
                FACTORY_SMELTER_MK1,
                "recipe.smelter.iron_ingot",
                BatchPreset::Balanced
            )
            .as_deref(),
            Some(ACTION_SCHEDULE_SMELTER_IRON_INGOT_BALANCED)
        );
        assert_eq!(
            schedule_recipe_preset_gameplay_action_id(
                FACTORY_SMELTER_MK1,
                "recipe.smelter.iron_ingot",
                BatchPreset::FullLoad
            )
            .as_deref(),
            Some(ACTION_SCHEDULE_SMELTER_IRON_INGOT_FULL_LOAD)
        );

        for preset in BatchPreset::ALL {
            for (factory_id, recipe_id) in [
                (FACTORY_SMELTER_MK1, "recipe.smelter.iron_ingot"),
                (FACTORY_SMELTER_MK1, "recipe.smelter.copper_wire"),
                (FACTORY_SMELTER_MK1, "recipe.smelter.polymer_resin"),
                (FACTORY_SMELTER_MK1, "recipe.smelter.alloy_plate"),
                (FACTORY_ASSEMBLER_MK1, "recipe.assembler.gear"),
                (FACTORY_ASSEMBLER_MK1, "recipe.assembler.control_chip"),
                (FACTORY_ASSEMBLER_MK1, "recipe.assembler.motor_mk1"),
                (FACTORY_ASSEMBLER_MK1, "recipe.assembler.logistics_drone"),
                (FACTORY_ASSEMBLER_MK1, "recipe.assembler.sensor_pack"),
                (FACTORY_ASSEMBLER_MK1, "recipe.assembler.module_rack"),
                (FACTORY_ASSEMBLER_MK1, "recipe.assembler.factory_core"),
            ] {
                let encoded =
                    schedule_recipe_preset_gameplay_action_id(factory_id, recipe_id, preset)
                        .expect("preset action id");
                assert_eq!(
                    parse_schedule_recipe_preset_gameplay_action_id(&encoded),
                    Some((factory_id, recipe_id, preset))
                );
            }
        }
        assert_eq!(
            parse_schedule_recipe_preset_gameplay_action_id(ACTION_SCHEDULE_SMELTER_IRON_INGOT),
            None
        );
    }

    #[test]
    fn progression_mining_and_power_gameplay_actions_round_trip() {
        assert_eq!(
            progression_build_factory_target_for_action_id(ACTION_BUILD_MINER_MK1),
            Some((FACTORY_MINER_MK1, SITE_MINER_MK1))
        );
        assert_eq!(
            progression_build_factory_target_for_action_id(ACTION_BUILD_RADIATION_POWER_MK1),
            Some((FACTORY_RADIATION_POWER_MK1, SITE_RADIATION_POWER_MK1))
        );
        assert_eq!(
            progression_build_factory_target_for_action_id(ACTION_BUILD_THERMAL_POWER_MK1),
            Some((FACTORY_THERMAL_POWER_MK1, SITE_THERMAL_POWER_MK1))
        );
        for (action_id, recipe_id) in [
            (
                ACTION_SCHEDULE_MINER_EXTRACT_IRON_ORE,
                RECIPE_MINER_EXTRACT_IRON_ORE,
            ),
            (
                ACTION_SCHEDULE_MINER_EXTRACT_COPPER_ORE,
                RECIPE_MINER_EXTRACT_COPPER_ORE,
            ),
            (
                ACTION_SCHEDULE_MINER_EXTRACT_CARBON_FUEL,
                RECIPE_MINER_EXTRACT_CARBON_FUEL,
            ),
        ] {
            assert_eq!(
                progression_schedule_recipe_target_for_base_action_id(action_id),
                Some((FACTORY_MINER_MK1, recipe_id))
            );
            assert_eq!(
                progression_schedule_recipe_gameplay_action_id(FACTORY_MINER_MK1, recipe_id),
                Some(action_id)
            );
        }
    }
}
