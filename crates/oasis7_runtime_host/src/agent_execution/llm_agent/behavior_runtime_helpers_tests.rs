use super::*;

struct DummyClient;

impl LlmCompletionClient for DummyClient {
    fn complete(
        &self,
        _request: &LlmCompletionRequest,
    ) -> Result<LlmCompletionResult, LlmClientError> {
        unreachable!("helper mapping tests never call the completion client");
    }
}

#[test]
fn smelter_recipes_map_to_smelter_factory_kind() {
    assert_eq!(
        LlmAgentBehavior::<DummyClient>::required_factory_kind_for_recipe(
            "recipe.smelter.iron_ingot"
        ),
        Some("factory.smelter.mk1")
    );
    assert_eq!(
        LlmAgentBehavior::<DummyClient>::required_factory_kind_for_recipe(
            "recipe.smelter.copper_wire"
        ),
        Some("factory.smelter.mk1")
    );
    assert_eq!(
        LlmAgentBehavior::<DummyClient>::required_factory_kind_for_recipe(
            "recipe.smelter.polymer_resin"
        ),
        Some("factory.smelter.mk1")
    );
    assert_eq!(
        LlmAgentBehavior::<DummyClient>::required_factory_kind_for_recipe(
            "recipe.smelter.alloy_plate"
        ),
        Some("factory.smelter.mk1")
    );
    assert_eq!(
        LlmAgentBehavior::<DummyClient>::required_factory_kind_for_recipe(
            "recipe.assembler.factory_core"
        ),
        Some("factory.assembler.mk1")
    );
}

#[test]
fn smelter_recipes_expose_default_cost_fallbacks() {
    assert_eq!(
        LlmAgentBehavior::<DummyClient>::default_recipe_hardware_cost_per_batch(
            "recipe.smelter.iron_ingot"
        ),
        Some(DEFAULT_RECIPE_HARDWARE_COST_PER_BATCH)
    );
    assert_eq!(
        LlmAgentBehavior::<DummyClient>::default_recipe_electricity_cost_per_batch(
            "recipe.smelter.iron_ingot"
        ),
        Some(DEFAULT_RECIPE_ELECTRICITY_COST_PER_BATCH)
    );
    assert_eq!(
        LlmAgentBehavior::<DummyClient>::default_recipe_hardware_cost_per_batch(
            "recipe.assembler.gear"
        ),
        Some(DEFAULT_RECIPE_HARDWARE_COST_PER_BATCH)
    );
    assert_eq!(
        LlmAgentBehavior::<DummyClient>::default_recipe_hardware_cost_per_batch(
            "recipe.assembler.control_chip"
        ),
        Some(DEFAULT_RECIPE_HARDWARE_COST_PER_BATCH)
    );
    assert_eq!(
        LlmAgentBehavior::<DummyClient>::default_recipe_electricity_cost_per_batch(
            "recipe.assembler.motor_mk1"
        ),
        Some(DEFAULT_RECIPE_ELECTRICITY_COST_PER_BATCH * 2)
    );
    assert_eq!(
        LlmAgentBehavior::<DummyClient>::default_recipe_electricity_cost_per_batch(
            "recipe.assembler.logistics_drone"
        ),
        Some(DEFAULT_RECIPE_ELECTRICITY_COST_PER_BATCH * 4)
    );
    assert_eq!(
        LlmAgentBehavior::<DummyClient>::default_recipe_electricity_cost_per_batch(
            "recipe.assembler.factory_core"
        ),
        Some(14)
    );
}
