//! Industrial bounded context: native factory and recipe admission quotes.
//!
//! The World-owned read-only preview APIs remain unchanged.  They must not
//! install state; future industrial mutations are staged at the shared root
//! transaction rather than independently committed inside this module.

use super::{ActionEnvelope, World, WorldError};

mod factory_authority;
mod factory_quote;
mod recipe_quote;
pub(in crate::world) mod staged_writes;

pub use factory_quote::{BuiltinFactoryStartPreview, NativeBuiltinFactoryQuote};
pub use recipe_quote::{
    BatchPreset, BuiltinRecipeDownstreamAffordability, BuiltinRecipePresetOptionQuote,
    BuiltinRecipeStartPreview, FactoryDurabilityStepEvaluation, FactoryDurabilityTier,
    NativeBuiltinRecipeLiquidityQuote, NativeBuiltinRecipeQuote,
    build_world_paced_builtin_recipe_plan, build_world_preset_builtin_recipe_plan,
    evaluate_world_downstream_affordability, evaluate_world_factory_durability_for_recipe,
    resolve_world_liquidity_preset_pacing_params, resolve_world_recipe_pacing_params,
};
