use oasis7_agent_api::world_quote::{
    BatchPreset, BuiltinRecipePacingParams, builtin_paced_recipe_plan,
    canonical_recipe_preset_batches, canonical_recipe_throughput_quantum_k,
};
use oasis7_proto::viewer::{GameplayActionError, GameplayActionRequest};
use oasis7_runtime::{
    Action as RuntimeAction, RecipeExecutionPlan, WorldState,
    build_world_paced_builtin_recipe_plan, build_world_preset_builtin_recipe_plan,
};
use oasis7_simulator::{
    AgentSpawnConfig, AsteroidFragmentInitConfig, ChunkCoord, GeoPos, OriginLocationConfig,
    ResourceKind, ResourceStock, WorldConfig, WorldInitConfig, WorldModel, build_world_model,
};
use oasis7_wasm_abi::{FactoryModuleSpec, MaterialStack};

pub use oasis7_client_api::gameplay_actions::*;

// The formal/generated starter world must be able to pay the first canonical
// industrial bootstrap from one owner-held balance: 10 electricity for each
// starter factory, 12 iron-ingot batches at 8 electricity each, and 4 gear
// batches at 4 electricity each.
pub const STARTER_INDUSTRIAL_ELECTRICITY: i64 = 10 + (12 * 8) + 10 + (4 * 4);

const RECIPE_SMELTER_IRON_INGOT: &str = "recipe.smelter.iron_ingot";
const RECIPE_SMELTER_COPPER_WIRE: &str = "recipe.smelter.copper_wire";
const RECIPE_SMELTER_POLYMER_RESIN: &str = "recipe.smelter.polymer_resin";
const RECIPE_SMELTER_ALLOY_PLATE: &str = "recipe.smelter.alloy_plate";
const RECIPE_ASSEMBLER_GEAR: &str = "recipe.assembler.gear";
const RECIPE_ASSEMBLER_CONTROL_CHIP: &str = "recipe.assembler.control_chip";
const RECIPE_ASSEMBLER_MOTOR_MK1: &str = "recipe.assembler.motor_mk1";
const RECIPE_ASSEMBLER_LOGISTICS_DRONE: &str = "recipe.assembler.logistics_drone";
const RECIPE_ASSEMBLER_SENSOR_PACK: &str = "recipe.assembler.sensor_pack";
const RECIPE_ASSEMBLER_MODULE_RACK: &str = "recipe.assembler.module_rack";
const RECIPE_ASSEMBLER_FACTORY_CORE: &str = "recipe.assembler.factory_core";

pub(crate) const FORMAL_RELEASE_DEFAULT_WORLD_SEED: u64 = 0x0A51_5700_0000_0001;
const FORMAL_RELEASE_DEFAULT_BOOTSTRAP_CHUNK: ChunkCoord = ChunkCoord { x: 0, y: 0, z: 0 };

fn base_schedule_recipe_batches_for_action_id(
    action_id: &str,
) -> Option<(&'static str, &'static str, u32)> {
    match action_id {
        ACTION_SCHEDULE_SMELTER_IRON_INGOT => {
            Some((FACTORY_SMELTER_MK1, RECIPE_SMELTER_IRON_INGOT, 12))
        }
        ACTION_SCHEDULE_SMELTER_COPPER_WIRE => {
            Some((FACTORY_SMELTER_MK1, RECIPE_SMELTER_COPPER_WIRE, 12))
        }
        ACTION_SCHEDULE_SMELTER_POLYMER_RESIN => {
            Some((FACTORY_SMELTER_MK1, RECIPE_SMELTER_POLYMER_RESIN, 4))
        }
        ACTION_SCHEDULE_SMELTER_ALLOY_PLATE => {
            Some((FACTORY_SMELTER_MK1, RECIPE_SMELTER_ALLOY_PLATE, 4))
        }
        ACTION_SCHEDULE_ASSEMBLER_GEAR => Some((FACTORY_ASSEMBLER_MK1, RECIPE_ASSEMBLER_GEAR, 4)),
        ACTION_SCHEDULE_ASSEMBLER_CONTROL_CHIP => {
            Some((FACTORY_ASSEMBLER_MK1, RECIPE_ASSEMBLER_CONTROL_CHIP, 4))
        }
        ACTION_SCHEDULE_ASSEMBLER_MOTOR_MK1 => {
            Some((FACTORY_ASSEMBLER_MK1, RECIPE_ASSEMBLER_MOTOR_MK1, 2))
        }
        ACTION_SCHEDULE_ASSEMBLER_LOGISTICS_DRONE => {
            Some((FACTORY_ASSEMBLER_MK1, RECIPE_ASSEMBLER_LOGISTICS_DRONE, 1))
        }
        ACTION_SCHEDULE_ASSEMBLER_SENSOR_PACK => {
            Some((FACTORY_ASSEMBLER_MK1, RECIPE_ASSEMBLER_SENSOR_PACK, 2))
        }
        ACTION_SCHEDULE_ASSEMBLER_MODULE_RACK => {
            Some((FACTORY_ASSEMBLER_MK1, RECIPE_ASSEMBLER_MODULE_RACK, 1))
        }
        ACTION_SCHEDULE_ASSEMBLER_FACTORY_CORE => {
            Some((FACTORY_ASSEMBLER_MK1, RECIPE_ASSEMBLER_FACTORY_CORE, 1))
        }
        _ => None,
    }
}

pub fn build_runtime_action_from_gameplay_request(
    request: &GameplayActionRequest,
) -> Result<RuntimeAction, GameplayActionError> {
    let target_agent_id = request.target_agent_id.trim();
    if target_agent_id.is_empty() {
        return Err(GameplayActionError {
            code: "target_agent_required".to_string(),
            message: "gameplay_action requires non-empty target_agent_id".to_string(),
            action_id: Some(request.action_id.clone()),
            target_agent_id: Some(request.target_agent_id.clone()),
        });
    }

    let action = match request.action_id.as_str() {
        ACTION_CLAIM_FIRST_AGENT => Some(RuntimeAction::RegisterAgent {
            agent_id: require_first_agent_claim_target(request, target_agent_id)?,
            pos: formal_release_default_first_agent_spawn_pos().map_err(|message| {
                GameplayActionError {
                    code: "starter_spawn_location_missing".to_string(),
                    message,
                    action_id: Some(request.action_id.clone()),
                    target_agent_id: Some(request.target_agent_id.clone()),
                }
            })?,
        }),
        ACTION_CLAIM_AGENT => Some(RuntimeAction::ClaimAgent {
            claimer_agent_id: required_actor_agent_id(request)?,
            target_agent_id: target_agent_id.to_string(),
        }),
        ACTION_CLAIM_STARTER_OC => Some(RuntimeAction::ClaimStarterOc {
            agent_id: target_agent_id.to_string(),
            player_id: required_player_id(request)?,
            public_key: request
                .public_key
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned),
        }),
        ACTION_RELEASE_AGENT_CLAIM => Some(RuntimeAction::ReleaseAgentClaim {
            claimer_agent_id: required_actor_agent_id(request)?,
            target_agent_id: target_agent_id.to_string(),
        }),
        ACTION_BUILD_SMELTER_MK1 => runtime_factory_build_action(
            target_agent_id,
            "site-smelter",
            FACTORY_SMELTER_MK1,
            FACTORY_SMELTER_MK1,
        ),
        ACTION_BUILD_ASSEMBLER_MK1 => runtime_factory_build_action(
            target_agent_id,
            "site-assembler",
            FACTORY_ASSEMBLER_MK1,
            FACTORY_ASSEMBLER_MK1,
        ),
<<<<<<< HEAD
        other => {
            if let Some((factory_id, recipe_id, batches)) =
                base_schedule_recipe_batches_for_action_id(other)
            {
                runtime_schedule_recipe_action(target_agent_id, factory_id, recipe_id, batches)
            } else if let Some((factory_id, recipe_id, preset)) =
                parse_schedule_recipe_preset_gameplay_action_id(other)
            {
                runtime_preset_schedule_recipe_action(
                    target_agent_id,
                    factory_id,
                    recipe_id,
                    preset,
                )
            } else {
                None
            }
        }
=======
        ACTION_SCHEDULE_SMELTER_IRON_INGOT => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_SMELTER_MK1,
            RECIPE_SMELTER_IRON_INGOT,
            12,
        ),
        ACTION_SCHEDULE_SMELTER_COPPER_WIRE => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_SMELTER_MK1,
            RECIPE_SMELTER_COPPER_WIRE,
            12,
        ),
        ACTION_SCHEDULE_SMELTER_POLYMER_RESIN => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_SMELTER_MK1,
            RECIPE_SMELTER_POLYMER_RESIN,
            4,
        ),
        ACTION_SCHEDULE_SMELTER_ALLOY_PLATE => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_SMELTER_MK1,
            RECIPE_SMELTER_ALLOY_PLATE,
            4,
        ),
        ACTION_SCHEDULE_ASSEMBLER_GEAR => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_ASSEMBLER_MK1,
            RECIPE_ASSEMBLER_GEAR,
            4,
        ),
        ACTION_SCHEDULE_ASSEMBLER_CONTROL_CHIP => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_ASSEMBLER_MK1,
            RECIPE_ASSEMBLER_CONTROL_CHIP,
            4,
        ),
        ACTION_SCHEDULE_ASSEMBLER_MOTOR_MK1 => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_ASSEMBLER_MK1,
            RECIPE_ASSEMBLER_MOTOR_MK1,
            2,
        ),
        ACTION_SCHEDULE_ASSEMBLER_LOGISTICS_DRONE => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_ASSEMBLER_MK1,
            RECIPE_ASSEMBLER_LOGISTICS_DRONE,
            1,
        ),
        ACTION_SCHEDULE_ASSEMBLER_SENSOR_PACK => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_ASSEMBLER_MK1,
            RECIPE_ASSEMBLER_SENSOR_PACK,
            2,
        ),
        ACTION_SCHEDULE_ASSEMBLER_MODULE_RACK => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_ASSEMBLER_MK1,
            RECIPE_ASSEMBLER_MODULE_RACK,
            1,
        ),
        ACTION_SCHEDULE_ASSEMBLER_FACTORY_CORE => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_ASSEMBLER_MK1,
            RECIPE_ASSEMBLER_FACTORY_CORE,
            1,
        ),
        ACTION_BUILD_MINER_MK1 => runtime_factory_build_action(
            target_agent_id,
            SITE_MINER_MK1,
            FACTORY_MINER_MK1,
            FACTORY_MINER_MK1,
        ),
        ACTION_BUILD_RADIATION_POWER_MK1 => runtime_factory_build_action(
            target_agent_id,
            SITE_RADIATION_POWER_MK1,
            FACTORY_RADIATION_POWER_MK1,
            FACTORY_RADIATION_POWER_MK1,
        ),
        ACTION_BUILD_THERMAL_POWER_MK1 => runtime_factory_build_action(
            target_agent_id,
            SITE_THERMAL_POWER_MK1,
            FACTORY_THERMAL_POWER_MK1,
            FACTORY_THERMAL_POWER_MK1,
        ),
        ACTION_SCHEDULE_MINER_EXTRACT_IRON_ORE => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_MINER_MK1,
            "recipe.miner.extract_iron_ore",
            2,
        ),
        ACTION_SCHEDULE_MINER_EXTRACT_COPPER_ORE => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_MINER_MK1,
            "recipe.miner.extract_copper_ore",
            2,
        ),
        ACTION_SCHEDULE_MINER_EXTRACT_CARBON_FUEL => runtime_schedule_recipe_action(
            target_agent_id,
            FACTORY_MINER_MK1,
            "recipe.miner.extract_carbon_fuel",
            2,
        ),
        _ => None,
>>>>>>> daef93a ([Slice: Adapter] Wire mining and power plant runtime settlement and closed-loop progression (#9837))
    }
    .ok_or_else(|| GameplayActionError {
        code: "unknown_gameplay_action".to_string(),
        message: format!(
            "unknown gameplay action `{}` for target `{}`",
            request.action_id, request.target_agent_id
        ),
        action_id: Some(request.action_id.clone()),
        target_agent_id: Some(request.target_agent_id.clone()),
    })?;
    Ok(action)
}

// dark: #9836
/// Builds a [`RuntimeAction`] bound to the live [`WorldState`] so recipe schedule
/// submissions freeze active `throughput_quantum_k` pacing and `durability_ppm` surcharges.
pub fn build_runtime_action_from_gameplay_request_with_state(
    state: &WorldState,
    request: &GameplayActionRequest,
) -> Result<RuntimeAction, GameplayActionError> {
    let target_agent_id = request.target_agent_id.trim();
    if target_agent_id.is_empty() {
        return Err(GameplayActionError {
            code: "target_agent_required".to_string(),
            message: "gameplay_action requires non-empty target_agent_id".to_string(),
            action_id: Some(request.action_id.clone()),
            target_agent_id: Some(request.target_agent_id.clone()),
        });
    }
    if let Some((factory_id, recipe_id, batches)) =
        base_schedule_recipe_batches_for_action_id(request.action_id.as_str())
    {
        return runtime_schedule_recipe_action_with_state(
            state,
            target_agent_id,
            factory_id,
            recipe_id,
            batches,
        )
        .ok_or_else(|| GameplayActionError {
            code: "unknown_gameplay_action".to_string(),
            message: format!(
                "unknown gameplay action `{}` for target `{}`",
                request.action_id, request.target_agent_id
            ),
            action_id: Some(request.action_id.clone()),
            target_agent_id: Some(request.target_agent_id.clone()),
        });
    }
    if let Some((factory_id, recipe_id, preset)) =
        parse_schedule_recipe_preset_gameplay_action_id(request.action_id.as_str())
    {
        return runtime_preset_schedule_recipe_action_with_state(
            state,
            target_agent_id,
            factory_id,
            recipe_id,
            preset,
        )
        .ok_or_else(|| GameplayActionError {
            code: "unknown_gameplay_action".to_string(),
            message: format!(
                "unknown gameplay action `{}` for target `{}`",
                request.action_id, request.target_agent_id
            ),
            action_id: Some(request.action_id.clone()),
            target_agent_id: Some(request.target_agent_id.clone()),
        });
    }
    build_runtime_action_from_gameplay_request(request)
}

pub fn runtime_factory_build_action(
    builder_agent_id: &str,
    site_id: &str,
    factory_id: &str,
    factory_kind: &str,
) -> Option<RuntimeAction> {
    Some(RuntimeAction::BuildFactory {
        builder_agent_id: builder_agent_id.to_string(),
        site_id: site_id.to_string(),
        spec: factory_spec_for_kind(factory_kind, factory_id)?,
    })
}

pub fn runtime_schedule_recipe_action(
    requester_agent_id: &str,
    factory_id: &str,
    recipe_id: &str,
    accepted_batches: u32,
) -> Option<RuntimeAction> {
    Some(RuntimeAction::ScheduleRecipe {
        requester_agent_id: requester_agent_id.to_string(),
        factory_id: factory_id.to_string(),
        recipe_id: recipe_id.to_string(),
        plan: recipe_plan_for_id(recipe_id, accepted_batches)?,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    })
}

// dark: #9836
/// Builds a stateless preset [`RuntimeAction::ScheduleRecipe`] freezing `D = ceil(b / K)`.
pub fn runtime_preset_schedule_recipe_action(
    requester_agent_id: &str,
    factory_id: &str,
    recipe_id: &str,
    preset: BatchPreset,
) -> Option<RuntimeAction> {
    let batches = canonical_recipe_preset_batches(recipe_id, preset)?;
    let quantum = canonical_recipe_throughput_quantum_k(recipe_id)?;
    let pacing = BuiltinRecipePacingParams {
        throughput_quantum_k: Some(quantum),
        ..BuiltinRecipePacingParams::default()
    };
    Some(RuntimeAction::ScheduleRecipe {
        requester_agent_id: requester_agent_id.to_string(),
        factory_id: factory_id.to_string(),
        recipe_id: recipe_id.to_string(),
        plan: builtin_paced_recipe_plan(recipe_id, batches, pacing)?,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    })
}

// dark: #9836
/// Builds a [`WorldState`]-aware [`RuntimeAction::ScheduleRecipe`] for `accepted_batches`.
pub fn runtime_schedule_recipe_action_with_state(
    state: &WorldState,
    requester_agent_id: &str,
    factory_id: &str,
    recipe_id: &str,
    accepted_batches: u32,
) -> Option<RuntimeAction> {
    Some(RuntimeAction::ScheduleRecipe {
        requester_agent_id: requester_agent_id.to_string(),
        factory_id: factory_id.to_string(),
        recipe_id: recipe_id.to_string(),
        plan: build_world_paced_builtin_recipe_plan(
            state,
            factory_id,
            recipe_id,
            accepted_batches,
        )?,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    })
}

// dark: #9836
/// Builds a [`WorldState`]-aware [`RuntimeAction::ScheduleRecipe`] for one [`BatchPreset`].
pub fn runtime_preset_schedule_recipe_action_with_state(
    state: &WorldState,
    requester_agent_id: &str,
    factory_id: &str,
    recipe_id: &str,
    preset: BatchPreset,
) -> Option<RuntimeAction> {
    Some(RuntimeAction::ScheduleRecipe {
        requester_agent_id: requester_agent_id.to_string(),
        factory_id: factory_id.to_string(),
        recipe_id: recipe_id.to_string(),
        plan: build_world_preset_builtin_recipe_plan(state, factory_id, recipe_id, preset)?,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    })
}

fn required_actor_agent_id(request: &GameplayActionRequest) -> Result<String, GameplayActionError> {
    let actor_agent_id = request
        .actor_agent_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| GameplayActionError {
            code: "actor_agent_required".to_string(),
            message: format!(
                "gameplay_action `{}` requires non-empty actor_agent_id",
                request.action_id
            ),
            action_id: Some(request.action_id.clone()),
            target_agent_id: Some(request.target_agent_id.clone()),
        })?;
    Ok(actor_agent_id.to_string())
}

fn required_player_id(request: &GameplayActionRequest) -> Result<String, GameplayActionError> {
    let player_id = request.player_id.trim();
    if player_id.is_empty() {
        return Err(GameplayActionError {
            code: "player_id_required".to_string(),
            message: format!(
                "gameplay_action `{}` requires non-empty player_id",
                request.action_id
            ),
            action_id: Some(request.action_id.clone()),
            target_agent_id: Some(request.target_agent_id.clone()),
        });
    }
    Ok(player_id.to_string())
}

pub fn formal_release_default_seed_model() -> Result<(WorldConfig, WorldModel), String> {
    let config = WorldConfig::default();
    let mut starter_resources = ResourceStock::new();
    starter_resources
        .set(ResourceKind::Electricity, STARTER_INDUSTRIAL_ELECTRICITY)
        .map_err(|err| format!("formal release starter electricity stock failed: {err:?}"))?;
    starter_resources
        .set(ResourceKind::Data, 8)
        .map_err(|err| format!("formal release starter data stock failed: {err:?}"))?;

    let init = WorldInitConfig {
        seed: FORMAL_RELEASE_DEFAULT_WORLD_SEED,
        origin: OriginLocationConfig {
            enabled: false,
            ..OriginLocationConfig::default()
        },
        asteroid_fragment: AsteroidFragmentInitConfig {
            enabled: true,
            bootstrap_chunks: vec![FORMAL_RELEASE_DEFAULT_BOOTSTRAP_CHUNK],
            ..AsteroidFragmentInitConfig::default()
        },
        agents: AgentSpawnConfig {
            count: 1,
            id_prefix: "starter-agent-".to_string(),
            start_index: 0,
            resources: starter_resources,
        },
        ..WorldInitConfig::default()
    };

    let (model, _) = build_world_model(&config, &init)
        .map_err(|err| format!("formal release seed model build failed: {err:?}"))?;
    Ok((config, model))
}

pub(crate) fn formal_release_default_first_agent_spawn_pos() -> Result<GeoPos, String> {
    let (_, model) = formal_release_default_seed_model()?;
    model
        .agents
        .get(FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
        .map(|agent| agent.pos)
        .ok_or_else(|| {
            format!(
                "formal release seed model missing bootstrap agent {}",
                FIRST_AGENT_CLAIM_TARGET_AGENT_ID
            )
        })
}

fn require_first_agent_claim_target(
    request: &GameplayActionRequest,
    target_agent_id: &str,
) -> Result<String, GameplayActionError> {
    if target_agent_id != FIRST_AGENT_CLAIM_TARGET_AGENT_ID {
        return Err(GameplayActionError {
            code: "invalid_first_agent_claim_target".to_string(),
            message: format!(
                "gameplay_action `{}` must target {}",
                request.action_id, FIRST_AGENT_CLAIM_TARGET_AGENT_ID
            ),
            action_id: Some(request.action_id.clone()),
            target_agent_id: Some(request.target_agent_id.clone()),
        });
    }
    Ok(target_agent_id.to_string())
}

fn factory_spec_for_kind(factory_kind: &str, factory_id: &str) -> Option<FactoryModuleSpec> {
    oasis7_runtime::builtin_or_progression_factory_spec(factory_kind, factory_id)
}

fn recipe_plan_for_id(recipe_id: &str, accepted_batches: u32) -> Option<RecipeExecutionPlan> {
    oasis7_runtime::builtin_or_progression_recipe_plan(recipe_id, accepted_batches)
}

pub fn first_delivery_preview_inputs(action_id: &str) -> Option<Vec<MaterialStack>> {
    match action_id {
        ACTION_BUILD_ASSEMBLER_MK1 => {
            factory_spec_for_kind(FACTORY_ASSEMBLER_MK1, FACTORY_ASSEMBLER_MK1)
                .map(|spec| spec.build_cost)
        }
        ACTION_SCHEDULE_SMELTER_ALLOY_PLATE => {
            recipe_plan_for_id(RECIPE_SMELTER_ALLOY_PLATE, 1).map(|plan| plan.consume)
        }
        ACTION_SCHEDULE_ASSEMBLER_MODULE_RACK => {
            recipe_plan_for_id(RECIPE_ASSEMBLER_MODULE_RACK, 1).map(|plan| plan.consume)
        }
        ACTION_SCHEDULE_ASSEMBLER_FACTORY_CORE => {
            recipe_plan_for_id(RECIPE_ASSEMBLER_FACTORY_CORE, 1).map(|plan| plan.consume)
        }
        ACTION_BUILD_MINER_MK1 => {
            factory_spec_for_kind(FACTORY_MINER_MK1, FACTORY_MINER_MK1).map(|spec| spec.build_cost)
        }
        ACTION_BUILD_RADIATION_POWER_MK1 => {
            factory_spec_for_kind(FACTORY_RADIATION_POWER_MK1, FACTORY_RADIATION_POWER_MK1)
                .map(|spec| spec.build_cost)
        }
        ACTION_BUILD_THERMAL_POWER_MK1 => {
            factory_spec_for_kind(FACTORY_THERMAL_POWER_MK1, FACTORY_THERMAL_POWER_MK1)
                .map(|spec| spec.build_cost)
        }
        ACTION_SCHEDULE_MINER_EXTRACT_IRON_ORE => {
            recipe_plan_for_id("recipe.miner.extract_iron_ore", 2).map(|plan| plan.consume)
        }
        ACTION_SCHEDULE_MINER_EXTRACT_COPPER_ORE => {
            recipe_plan_for_id("recipe.miner.extract_copper_ore", 2).map(|plan| plan.consume)
        }
        ACTION_SCHEDULE_MINER_EXTRACT_CARBON_FUEL => {
            recipe_plan_for_id("recipe.miner.extract_carbon_fuel", 2).map(|plan| plan.consume)
        }
        _ => None,
    }
}

#[cfg(test)]
mod native_owner_tests {
    use super::*;
    use oasis7_runtime::{FactoryProductionState, FactoryState};

    fn request(action: &str, target: &str) -> GameplayActionRequest {
        GameplayActionRequest {
            action_id: action.to_string(),
            target_agent_id: target.to_string(),
            actor_agent_id: None,
            player_id: "owner".to_string(),
            public_key: None,
            auth: None,
        }
    }

    #[test]
    fn original_gameplay_admission_rejects_blank_target() {
        let error =
            build_runtime_action_from_gameplay_request(&request(ACTION_CLAIM_FIRST_AGENT, "  "))
                .expect_err("blank target must not be admitted");
        assert_eq!(error.code, "target_agent_required");
    }

    #[test]
    fn first_agent_action_uses_exact_canonical_seed_position() {
        let (_, model) = formal_release_default_seed_model().expect("canonical starter seed");
        let position = formal_release_default_first_agent_spawn_pos().expect("spawn position");
        assert_eq!(model.agents.len(), 1);
        assert_eq!(
            model
                .agents
                .get(FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
                .map(|agent| agent.pos),
            Some(position)
        );
        let action = build_runtime_action_from_gameplay_request(&request(
            ACTION_CLAIM_FIRST_AGENT,
            FIRST_AGENT_CLAIM_TARGET_AGENT_ID,
        ))
        .expect("first agent claim action");
        assert!(matches!(
            action,
            RuntimeAction::RegisterAgent { agent_id, pos }
                if agent_id == FIRST_AGENT_CLAIM_TARGET_AGENT_ID && pos == position
        ));
    }

    #[test]
    fn first_claim_rejects_mismatched_agent_id() {
        let error = build_runtime_action_from_gameplay_request(&request(
            ACTION_CLAIM_FIRST_AGENT,
            "different-agent",
        ))
        .expect_err("claim target must match canonical starter");
        assert_eq!(error.code, "invalid_first_agent_claim_target");
    }

    #[test]
<<<<<<< HEAD
    fn preset_gameplay_actions_freeze_batch_duration_ladder_and_state_durability_surcharge() {
        for (action_id, expected_batches, expected_duration, expected_base_power) in [
            (ACTION_SCHEDULE_SMELTER_IRON_INGOT_SMALL, 2, 1, 16),
            (ACTION_SCHEDULE_SMELTER_IRON_INGOT_BALANCED, 6, 3, 48),
            (ACTION_SCHEDULE_SMELTER_IRON_INGOT_FULL_LOAD, 12, 6, 96),
        ] {
            let action = build_runtime_action_from_gameplay_request(&request(
                action_id,
                FIRST_AGENT_CLAIM_TARGET_AGENT_ID,
            ))
            .expect("preset action");
            let RuntimeAction::ScheduleRecipe { plan, .. } = action else {
                panic!("expected ScheduleRecipe");
            };
            assert_eq!(plan.accepted_batches, expected_batches);
            assert_eq!(plan.duration_ticks, expected_duration);
            assert_eq!(plan.power_required, expected_base_power);
        }

        // Degraded world state (`durability_ppm = 400_000`) adds +25% ceiling surcharge
        // while legacy unpaced base action keeps duration_ticks = 1 unless ladder tag is set.
        let mut state = WorldState::default();
        state.factories.insert(
            FACTORY_SMELTER_MK1.to_string(),
            FactoryState {
                factory_id: FACTORY_SMELTER_MK1.to_string(),
                site_id: "site-smelter".to_string(),
                builder_agent_id: FIRST_AGENT_CLAIM_TARGET_AGENT_ID.to_string(),
                spec: factory_spec_for_kind(FACTORY_SMELTER_MK1, FACTORY_SMELTER_MK1).unwrap(),
                input_ledger: oasis7_runtime::MaterialLedgerId::site("site-smelter"),
                output_ledger: oasis7_runtime::MaterialLedgerId::site("site-smelter"),
                durability_ppm: 400_000,
                production: FactoryProductionState::default(),
                site_authority_revision: None,
                site_location_id: None,
                location_anchor_revision: None,
                construction_power_profile_key: None,
                construction_power_profile_revision: None,
                built_at: 0,
            },
        );
        let balanced = build_runtime_action_from_gameplay_request_with_state(
            &state,
            &request(
                ACTION_SCHEDULE_SMELTER_IRON_INGOT_BALANCED,
                FIRST_AGENT_CLAIM_TARGET_AGENT_ID,
            ),
        )
        .expect("state-bound balanced preset");
        let RuntimeAction::ScheduleRecipe { plan, .. } = balanced else {
            panic!("expected ScheduleRecipe");
        };
        assert_eq!(plan.accepted_batches, 6);
        assert_eq!(plan.duration_ticks, 3);
        assert_eq!(plan.power_required, 60);
=======
    fn progression_mining_and_power_gameplay_actions_resolve_canonical_specs_and_plans() {
        for (action_id, expected_site, expected_factory) in [
            (ACTION_BUILD_MINER_MK1, SITE_MINER_MK1, FACTORY_MINER_MK1),
            (
                ACTION_BUILD_RADIATION_POWER_MK1,
                SITE_RADIATION_POWER_MK1,
                FACTORY_RADIATION_POWER_MK1,
            ),
            (
                ACTION_BUILD_THERMAL_POWER_MK1,
                SITE_THERMAL_POWER_MK1,
                FACTORY_THERMAL_POWER_MK1,
            ),
        ] {
            let action = build_runtime_action_from_gameplay_request(&request(action_id, "agent-1"))
                .expect("progression build gameplay action");
            assert!(matches!(
                action,
                RuntimeAction::BuildFactory {
                    ref builder_agent_id,
                    ref site_id,
                    ref spec,
                } if builder_agent_id == "agent-1"
                    && site_id == expected_site
                    && spec.factory_id == expected_factory
            ));
            assert!(first_delivery_preview_inputs(action_id).is_some());
        }

        for (action_id, expected_recipe) in [
            (
                ACTION_SCHEDULE_MINER_EXTRACT_IRON_ORE,
                "recipe.miner.extract_iron_ore",
            ),
            (
                ACTION_SCHEDULE_MINER_EXTRACT_COPPER_ORE,
                "recipe.miner.extract_copper_ore",
            ),
            (
                ACTION_SCHEDULE_MINER_EXTRACT_CARBON_FUEL,
                "recipe.miner.extract_carbon_fuel",
            ),
        ] {
            let action = build_runtime_action_from_gameplay_request(&request(action_id, "agent-1"))
                .expect("progression miner schedule gameplay action");
            assert!(matches!(
                action,
                RuntimeAction::ScheduleRecipe {
                    ref requester_agent_id,
                    ref factory_id,
                    ref recipe_id,
                    ref plan,
                    ..
                } if requester_agent_id == "agent-1"
                    && factory_id == FACTORY_MINER_MK1
                    && recipe_id == expected_recipe
                    && plan.accepted_batches == 2
            ));
            assert!(first_delivery_preview_inputs(action_id).is_some());
        }
>>>>>>> daef93a ([Slice: Adapter] Wire mining and power plant runtime settlement and closed-loop progression (#9837))
    }
}
