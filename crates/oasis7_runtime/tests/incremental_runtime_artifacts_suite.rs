#![cfg(all(unix, not(target_arch = "wasm32")))]
#![allow(dead_code, unused_imports)]
#![allow(clippy::duplicate_mod)]

#[path = "suites/incremental_agent_subtree.rs"]
mod incremental_agent_subtree;
#[path = "suites/incremental_installed_module_targets.rs"]
mod incremental_installed_module_targets;
#[path = "suites/incremental_runtime_artifact_resources.rs"]
mod incremental_runtime_artifact_resources;
