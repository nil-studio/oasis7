use super::super::*;
#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
use super::power_bootstrap;
#[cfg(feature = "wasmtime")]
use super::test_wasm_executor_config;
use super::{pos, signed_test_artifact_identity};
use crate::agent_state::BodyKernelView;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleCallFailure, ModuleCallRequest, ModuleEmit, ModuleOutput,
    ModuleSandbox,
};
use oasis7_wasm_executor::FixedSandbox;
#[cfg(feature = "wasmtime")]
use oasis7_wasm_executor::WasmExecutor;
use std::collections::BTreeMap;

#[path = "rules_enforcement.rs"]
mod enforcement;
#[path = "rules_regressions.rs"]
mod regressions;

#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
pub(in crate::tests) use enforcement::install_m1_move_rule;
pub(in crate::tests) use enforcement::install_rule_modules;
use enforcement::{MapSandbox, rule_decision_output, rule_decision_with_notes};
