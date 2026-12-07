#![cfg(all(unix, not(target_arch = "wasm32")))]
#![allow(dead_code, unused_imports)]
#![allow(clippy::duplicate_mod)]

#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_supply_bad_roots.rs"]
mod incremental_world_rule_supply_bad_roots;
#[path = "suites/incremental_world_rule_supply_roots.rs"]
mod incremental_world_rule_supply_roots;
