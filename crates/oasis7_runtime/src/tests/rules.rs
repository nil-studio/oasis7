use super::super::*;
#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
use super::power_bootstrap;
#[cfg(feature = "wasmtime")]
use super::test_wasm_executor_config;
use super::{pos, signed_test_artifact_identity};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_wasm_abi::{ModuleEmit, ModuleOutput};
use oasis7_wasm_executor::FixedSandbox;
#[cfg(feature = "wasmtime")]
use oasis7_wasm_executor::WasmExecutor;

#[path = "rules_enforcement.rs"]
mod enforcement;

#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
pub(in crate::tests) use enforcement::install_m1_move_rule;
#[cfg(feature = "test_tier_full")]
pub(in crate::tests) use enforcement::install_rule_modules;
