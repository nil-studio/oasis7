//! Authoritative native Runtime implementation and shared agent/body value model.
//! WASM exposes only the value model; execution and recovery remain native.

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_runtime_paged_domain_steps::builtin_wasm_identity_manifest;
#[cfg(not(target_arch = "wasm32"))]
mod cognition;
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_disposition;
#[cfg(not(target_arch = "wasm32"))]
mod cognition_validation;
#[cfg(not(target_arch = "wasm32"))]
pub mod domains;
#[cfg(all(not(target_arch = "wasm32"), test, feature = "test_tier_full"))]
mod env_mut;
#[cfg(not(target_arch = "wasm32"))]
mod events {
    pub use oasis7_world_state::events::*;
    #[cfg(test)]
    #[path = "recipe_origin_tests.rs"]
    pub(crate) mod recipe_origin_tests;
}
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
#[doc(hidden)]
pub mod formal_read_fixtures;
#[cfg(not(target_arch = "wasm32"))]
mod m1_builtin_wasm_artifact;
#[cfg(not(target_arch = "wasm32"))]
mod m4_builtin_wasm_artifact;
#[cfg(not(target_arch = "wasm32"))]
mod m5_builtin_wasm_artifact;
#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
mod native_task_context;
#[cfg(not(target_arch = "wasm32"))]
mod rule_builtin_wasm_artifact;
#[cfg(not(target_arch = "wasm32"))]
mod segmenter;
#[cfg(not(target_arch = "wasm32"))]
pub mod service_admission;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod service_context;
#[cfg(not(target_arch = "wasm32"))]
mod snapshot_delta;
#[cfg(not(target_arch = "wasm32"))]
pub mod stage_s1;
#[cfg(not(target_arch = "wasm32"))]
mod state {
    #[cfg(test)]
    use crate::*;
    pub use oasis7_world_state::state::*;
    #[cfg(test)]
    mod apply_domain_event_industry_history_tests;
}
#[cfg(all(not(target_arch = "wasm32"), test))]
mod tests;
#[cfg(all(not(target_arch = "wasm32"), test, feature = "test_tier_full"))]
pub(crate) use world::event_processing::MAIN_TOKEN_POLICY_UPDATE_DELAY_EPOCHS;
#[cfg(not(target_arch = "wasm32"))]
pub mod transaction;
#[cfg(not(target_arch = "wasm32"))]
mod world;
#[cfg(not(target_arch = "wasm32"))]
pub mod world_rules;

#[cfg(not(target_arch = "wasm32"))]
pub use native::*;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_runtime_kernel::{
    builtin_wasm_materializer, cognition_recovery, cognition_retention, cognition_scheduler,
    cognition_wake, gameplay, major_world_event, module_source_compiler, module_store, node_points,
    node_points_runtime, operability, rules, signer,
};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use builtin_wasm_materializer::load_builtin_wasm_with_fetch_fallback;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use formal_retained_history::{
    AgentChatIntentLookupV1, FeedbackPublicationLookupV1, GameTaskControlLookupV1,
    digest_text as retained_history_digest_text,
};
#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) use m1_builtin_wasm_artifact::m1_builtin_manifest_hash_tokens;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use m1_builtin_wasm_artifact::m1_builtin_module_artifact_identity;
#[cfg(all(
    not(target_arch = "wasm32"),
    test,
    feature = "wasmtime",
    feature = "test_tier_full"
))]
pub(crate) use m1_builtin_wasm_artifact::{
    m1_builtin_module_ids_manifest, register_m1_builtin_wasm_module_artifact,
};
#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) use m4_builtin_wasm_artifact::m4_builtin_manifest_hash_tokens;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use m4_builtin_wasm_artifact::m4_builtin_module_artifact_identity;
#[cfg(all(
    not(target_arch = "wasm32"),
    test,
    feature = "wasmtime",
    feature = "test_tier_full"
))]
pub(crate) use m4_builtin_wasm_artifact::m4_builtin_module_ids_manifest;
#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) use m5_builtin_wasm_artifact::m5_builtin_manifest_hash_tokens;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use m5_builtin_wasm_artifact::m5_builtin_module_artifact_identity;
#[cfg(all(
    not(target_arch = "wasm32"),
    test,
    feature = "wasmtime",
    feature = "test_tier_full"
))]
pub(crate) use m5_builtin_wasm_artifact::m5_builtin_module_ids_manifest;
#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) use major_world_event::project_major_world_events;
#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) use world::agent_delegation::AgentDelegationDecisionV1;
#[cfg(all(
    not(target_arch = "wasm32"),
    test,
    feature = "wasmtime",
    feature = "test_tier_full"
))]
pub(crate) use world::m4_bootstrap_module_ids;

#[cfg(target_arch = "wasm32")]
pub use oasis7_world_state::agent_state;
