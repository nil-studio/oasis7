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
};
