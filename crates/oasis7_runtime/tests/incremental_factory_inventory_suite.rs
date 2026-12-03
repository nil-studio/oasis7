#![cfg(all(unix, not(target_arch = "wasm32")))]
#![allow(dead_code, unused_imports)]
#![allow(clippy::duplicate_mod)]

#[path = "suites/incremental_authenticated_nonces.rs"]
mod incremental_authenticated_nonces;
#[path = "suites/incremental_factory_records.rs"]
mod incremental_factory_records;
#[path = "suites/incremental_inventory_change.rs"]
mod incremental_inventory_change;
