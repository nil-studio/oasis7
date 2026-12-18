//! Shared typed selection and validation contracts for native world quotes.
use crate::world_action::{Action, MaterialLedgerId};
use oasis7_wasm_abi::MaterialStack;
use serde::{Deserialize, Serialize};
mod authority;
mod batch_durability;
mod duration;
mod factory;
mod factory_catalog;
mod factory_catalog_ids;
// dark: #9837
mod mining_power_progression;
mod recipe;
mod recipe_catalog;
pub use authority::*;
pub use batch_durability::*;
pub use duration::*;
pub use factory::*;
pub use factory_catalog::*;
pub use factory_catalog_ids::*;
// dark: #9837
pub use mining_power_progression::*;
pub use recipe::*;
pub use recipe_catalog::*;
