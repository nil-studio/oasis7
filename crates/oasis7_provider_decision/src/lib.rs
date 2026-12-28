//! Zero-feature L3 provider decision, cognition identity, request budget,
//! JSON admission, and loopback HTTP transport contracts free of `World` and `WorldService`.

#[cfg(not(target_arch = "wasm32"))]
type RuntimeWorldEvent = oasis7_world_state_records::WorldEvent;
#[cfg(target_arch = "wasm32")]
type RuntimeWorldEvent = serde_json::Value;

pub mod simulator_archive {
    pub mod archive {
        pub type WorldEvent =
            oasis7_simulator::CompositeWorldEvent<super::super::RuntimeWorldEvent>;
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub mod agent;
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_api_compat;
pub mod async_agent_runner_retry;
pub mod cognition_response_identity;
#[cfg(not(target_arch = "wasm32"))]
pub mod decision_provider;
pub mod llm_decision_field_identity;
pub mod llm_prompt_profile;
pub mod llm_request_budget;
#[cfg(not(target_arch = "wasm32"))]
pub mod provider_json_admission;
pub mod provider_json_shape;
#[cfg(not(target_arch = "wasm32"))]
pub mod provider_loopback_http;
#[cfg(not(target_arch = "wasm32"))]
pub mod provider_material_capture;
pub mod provider_transport_url;
