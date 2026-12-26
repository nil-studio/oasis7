//! Native L4 process-local World construction and recovery; no lower-layer reverse dependency.
#[cfg(not(target_arch = "wasm32"))]
pub mod agent;
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_api_compat;
#[path = "agent_execution/async_agent_runner_retry.rs"]
pub mod async_agent_runner_retry;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_runtime_world_host::bootstrap;
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_policy;
pub mod cognition_response_identity;
#[cfg(not(target_arch = "wasm32"))]
pub mod decision_provider;
#[cfg(not(target_arch = "wasm32"))]
pub mod feedback;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_runtime_world_host::flywheel_projection;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_runtime_world_host::gameplay_actions;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_runtime_world_host::gameplay_service;
#[cfg(not(target_arch = "wasm32"))]
pub mod harness_authority;
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test_tier_required")))]
#[doc(hidden)]
#[path = "hosted_service_probes_test_support.rs"]
pub mod hosted_service_probes;
#[cfg(not(target_arch = "wasm32"))]
pub mod hosted_service_reconciliation;
pub mod llm_prompt_profile;
pub mod llm_request_budget;
#[cfg(not(target_arch = "wasm32"))]
pub mod provider_json_admission;
pub mod provider_json_shape;
#[cfg(not(target_arch = "wasm32"))]
pub mod provider_loopback_adapter;
#[cfg(not(target_arch = "wasm32"))]
pub mod provider_loopback_http;
#[cfg(not(target_arch = "wasm32"))]
#[path = "agent_execution/provider_material_capture.rs"]
pub mod provider_material_capture;
pub mod provider_transport_url;
#[cfg(not(target_arch = "wasm32"))]
pub mod runner;
pub use oasis7_runtime_world_host::simulator_archive;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_runtime_world_host::viewer;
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

#[path = "agent_execution/llm_agent/decision_flow/field_identity.rs"]
pub mod llm_decision_field_identity;

#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_runtime_world_host::{install_runtime_capabilities, world};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod agent_chat_projection_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod game_task_projection_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod ordinary_starter_legacy_claim_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod source_compiler_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "tests/mod.rs"]
mod simulator_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod world_view_spatial_tests;
