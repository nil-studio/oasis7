#![cfg(all(unix, not(target_arch = "wasm32")))]
#![allow(dead_code, unused_imports)]
#![allow(clippy::duplicate_mod)]

#[path = "suites/incremental_runtime_capability_records.rs"]
mod incremental_runtime_capability_records;
#[path = "suites/incremental_runtime_effect_records.rs"]
mod incremental_runtime_effect_records;
