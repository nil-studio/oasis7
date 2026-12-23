use super::super::*;
use ed25519_dalek::SigningKey;

#[path = "reward_asset_core.rs"]
mod core;
#[path = "reward_asset_regressions.rs"]
mod regressions;

use core::bind_node_identity;
