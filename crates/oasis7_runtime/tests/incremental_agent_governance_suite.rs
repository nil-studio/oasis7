#![cfg(all(unix, not(target_arch = "wasm32")))]
#![allow(dead_code, unused_imports)]
#![allow(clippy::duplicate_mod)]

#[path = "suites/incremental_agent_event.rs"]
mod incremental_agent_event;
#[path = "suites/incremental_cognition_records.rs"]
mod incremental_cognition_records;
#[path = "suites/incremental_governance_records.rs"]
mod incremental_governance_records;
