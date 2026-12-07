#![cfg(all(unix, not(target_arch = "wasm32")))]
#![allow(dead_code, unused_imports)]
#![allow(clippy::duplicate_mod)]

#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_organization_pages.rs"]
mod incremental_world_rule_organization_pages;
#[path = "suites/incremental_world_rule_organization_records.rs"]
mod incremental_world_rule_organization_records;
