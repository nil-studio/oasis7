//! L3 headless Agent execution, cognition continuation, harness authority, and hosted provider reconciliation host.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_provider_decision::{
    agent, agent_api_compat, decision_provider, llm_decision_field_identity, llm_request_budget,
    provider_json_admission, provider_loopback_http, provider_material_capture,
};
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use oasis7_runtime_world_host::install_runtime_capabilities;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_runtime_world_host::simulator_archive;
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test_tier_required")))]
pub(crate) use oasis7_runtime_world_host::world;

#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_policy;
#[cfg(not(target_arch = "wasm32"))]
pub mod feedback;
#[cfg(not(target_arch = "wasm32"))]
pub mod harness_authority;
#[cfg(not(target_arch = "wasm32"))]
pub mod hosted_service_cognition_primitives;
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test_tier_required")))]
#[doc(hidden)]
#[path = "hosted_service_probes_test_support.rs"]
pub mod hosted_service_probes;
#[cfg(not(target_arch = "wasm32"))]
pub mod hosted_service_reconciliation;
#[cfg(not(target_arch = "wasm32"))]
pub mod provider_loopback_adapter;
#[cfg(not(target_arch = "wasm32"))]
pub mod runner;
#[cfg(not(target_arch = "wasm32"))]
pub mod world_service_feedback_host;

pub mod agent_execution {
    #[cfg(not(target_arch = "wasm32"))]
    pub mod agent_harness_adapter;
    #[cfg(not(target_arch = "wasm32"))]
    pub mod async_agent_pilot;
    #[cfg(not(target_arch = "wasm32"))]
    pub mod async_agent_runner;
    #[cfg(not(target_arch = "wasm32"))]
    pub mod continuous_agent_harness;
    #[cfg(not(target_arch = "wasm32"))]
    pub mod llm_agent;
    #[cfg(not(target_arch = "wasm32"))]
    pub mod runner;
    #[cfg(not(target_arch = "wasm32"))]
    pub mod turn_engine;
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod source_compiler_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "tests/mod.rs"]
mod simulator_tests;
