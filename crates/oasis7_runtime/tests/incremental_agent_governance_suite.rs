#![cfg(all(unix, not(target_arch = "wasm32")))]
#![allow(dead_code, unused_imports)]
#![allow(clippy::duplicate_mod)]

#[allow(dead_code)]
#[path = "support/incremental_inventory_fixture.rs"]
mod fixture;

#[path = "suites/incremental_agent_event.rs"]
mod incremental_agent_event;
#[path = "suites/incremental_cognition_records.rs"]
mod incremental_cognition_records;
#[path = "suites/incremental_governance_records.rs"]
mod incremental_governance_records;
