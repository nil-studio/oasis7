#![cfg(all(unix, not(target_arch = "wasm32")))]
#![allow(dead_code, unused_imports)]
#![allow(clippy::duplicate_mod)]

#[allow(dead_code)]
#[path = "support/incremental_inventory_fixture.rs"]
mod fixture;

#[path = "suites/incremental_agent_authority_records.rs"]
mod incremental_agent_authority_records;
#[path = "suites/incremental_agent_genesis.rs"]
mod incremental_agent_genesis;
#[path = "suites/incremental_module_marketplace_physical.rs"]
mod incremental_module_marketplace_physical;
#[path = "suites/incremental_runtime_governance_controls.rs"]
mod incremental_runtime_governance_controls;
#[path = "suites/incremental_runtime_scheduler_controls.rs"]
mod incremental_runtime_scheduler_controls;
