//! Native L4 process-local World construction and recovery; no lower-layer reverse dependency.
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_provider_decision::agent;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_provider_decision::agent_api_compat;
pub use oasis7_provider_decision::async_agent_runner_retry;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_runtime_world_host::bootstrap;
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_policy;
pub use oasis7_provider_decision::cognition_response_identity;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_provider_decision::decision_provider;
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
#[cfg(not(target_arch = "wasm32"))]
pub mod hosted_service_cognition_primitives;
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test_tier_required")))]
#[doc(hidden)]
#[path = "hosted_service_probes_test_support.rs"]
pub mod hosted_service_probes;
#[cfg(not(target_arch = "wasm32"))]
pub mod hosted_service_reconciliation;
pub use oasis7_provider_decision::llm_prompt_profile;
pub use oasis7_provider_decision::llm_request_budget;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_provider_decision::provider_json_admission;
pub use oasis7_provider_decision::provider_json_shape;
#[cfg(not(target_arch = "wasm32"))]
pub mod provider_loopback_adapter;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_provider_decision::provider_loopback_http;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_provider_decision::provider_material_capture;
pub use oasis7_provider_decision::provider_transport_url;
#[cfg(not(target_arch = "wasm32"))]
pub mod runner;
pub use oasis7_runtime_world_host::simulator_archive;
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

pub use oasis7_provider_decision::llm_decision_field_identity;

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

#[cfg(not(target_arch = "wasm32"))]
pub mod session_worker;
pub(crate) mod geometry {
    pub use oasis7_agent_api::world_action::GeoPos;
    pub use oasis7_agent_api::world_geometry::space_distance_cm;
}
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) mod simulator {
    pub use crate::agent::*;
    pub use crate::agent_execution::async_agent_runner::*;
    pub use crate::agent_execution::continuous_agent_harness::*;
    pub use crate::agent_execution::continuous_agent_harness::{
        CONTINUOUS_AGENT_CONTEXT_DISCRIMINATOR, CONTINUOUS_AGENT_CONTEXT_VERSION,
        ContinuousAgentResponseContextV1,
    };
    pub use crate::agent_execution::llm_agent::*;
    pub use crate::agent_execution::runner::*;
    pub use crate::cognition_policy::*;
    pub use crate::decision_provider::*;
    pub use crate::decision_provider::{DecisionResponse, FeedbackEnvelope, ProviderDecision};
    pub use crate::provider_json_admission;
    pub use crate::provider_loopback_adapter::ProviderLoopbackAdapter;
    pub use crate::provider_loopback_http::*;
    pub use crate::provider_material_capture::*;
    pub use crate::simulator_archive::archive::WorldEvent;
    pub use crate::simulator_archive::kernel_host::{WorldKernel, initialize_kernel};
    pub use crate::simulator_archive::persist::{
        PlayerGameplayAction, PlayerGameplayCausalityKind, PlayerGameplayExecutionState,
        PlayerGameplayGoalKind, PlayerGameplayRecentFeedback, PlayerGameplaySnapshot,
        PlayerGameplayStageId, PlayerGameplayStageStatus, WorldJournal, WorldSnapshot,
    };
    pub use oasis7_agent_harness::{BudgetContractV1, cognition_response_digest};
    pub use oasis7_simulator::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_runtime as runtime;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use oasis7_runtime::agent_state as models;
pub use oasis7_simulator::GeoPos;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_service as world_service;
#[cfg(not(target_arch = "wasm32"))]
pub mod native_viewer_codec {
    pub use oasis7_runtime_world_host::viewer::native_viewer_codec::*;
    #[cfg(test)]
    mod tests;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod viewer;

#[cfg(all(test, not(target_arch = "wasm32"), feature = "test_tier_full"))]
#[path = "viewer/runtime_live/world_service_link/formal_read_fixtures.rs"]
pub(crate) mod formal_read_fixtures;

#[cfg(not(target_arch = "wasm32"))]
mod game_read_api;
#[cfg(not(target_arch = "wasm32"))]
mod web_session;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod web_session_tests;

#[cfg(test)]
mod native_geometry_owner_tests {
    #[test]
    fn viewer_geometry_types_and_units_are_the_original_l0_contract() {
        let origin = super::geometry::GeoPos {
            x_cm: 0,
            y_cm: 0,
            z_cm: 0,
        };
        let nearby = super::geometry::GeoPos {
            x_cm: 300,
            y_cm: 400,
            z_cm: 0,
        };
        assert_eq!(super::geometry::space_distance_cm(origin, nearby), 500);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod native_world_service_owner_tests {
    #[test]
    fn viewer_world_service_and_original_gameplay_qualification_use_native_owner() {
        let state = oasis7_runtime::WorldState::default();
        let result = super::world_service::gameplay::resolve_collect_data_collector(
            &state,
            "not-an-owner",
            "not-an-authorized-key",
        );
        assert_eq!(
            result.unwrap_err().code(),
            "collect_data_owner_claim_missing"
        );
    }
}
