#![cfg(all(unix, not(target_arch = "wasm32")))]
#![allow(dead_code, unused_imports)]
#![allow(clippy::duplicate_mod)]

#[path = "suites/incremental_factory_record_closure.rs"]
mod incremental_factory_record_closure;
#[path = "suites/incremental_logistics_records.rs"]
mod incremental_logistics_records;
#[path = "suites/incremental_material_records.rs"]
mod incremental_material_records;
