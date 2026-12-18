//! Persistent world values, sparse reducers, and concrete codecs.
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_cell;
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_claims;
pub mod agent_state;
#[cfg(not(target_arch = "wasm32"))]
pub mod audit;
#[cfg(not(target_arch = "wasm32"))]
pub mod capability_authorization;
#[cfg(not(target_arch = "wasm32"))]
pub mod commitment_envelope;
#[cfg(not(target_arch = "wasm32"))]
pub mod consensus;
#[cfg(not(target_arch = "wasm32"))]
pub mod effect;
#[cfg(not(target_arch = "wasm32"))]
pub mod error;
#[cfg(not(target_arch = "wasm32"))]
pub mod events;
#[cfg(not(target_arch = "wasm32"))]
pub mod formal_retained_history;
#[cfg(not(target_arch = "wasm32"))]
pub mod gameplay_capability;
#[cfg(not(target_arch = "wasm32"))]
pub mod gameplay_state;
#[cfg(not(target_arch = "wasm32"))]
pub mod governance;
#[cfg(not(target_arch = "wasm32"))]
pub mod main_token;
#[cfg(not(target_arch = "wasm32"))]
pub mod manifest;
#[cfg(not(target_arch = "wasm32"))]
pub mod modules;
#[cfg(not(target_arch = "wasm32"))]
pub mod node_points {
    pub use oasis7_agent_api::world_action::{EpochSettlementReport, NodeSettlement};
}
#[cfg(not(target_arch = "wasm32"))]
pub mod observation_projection;
#[cfg(not(target_arch = "wasm32"))]
pub mod policy;
#[cfg(not(target_arch = "wasm32"))]
pub mod reward_asset;
#[cfg(not(target_arch = "wasm32"))]
pub mod rules;
#[cfg(not(target_arch = "wasm32"))]
pub mod snapshot;
#[cfg(not(target_arch = "wasm32"))]
pub mod snapshot_delta;
// dark: #9840
#[cfg(not(target_arch = "wasm32"))]
pub mod spatial_beacon_conflict;
// dark: #9838
#[cfg(not(target_arch = "wasm32"))]
pub mod standing_policy;
#[cfg(not(target_arch = "wasm32"))]
pub mod state;

#[cfg(not(target_arch = "wasm32"))]
pub mod builtin_factory_catalog {
    pub use oasis7_agent_api::world_quote::{
        builtin_factory_spec, builtin_or_progression_factory_spec, progression_factory_spec,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod builtin_recipe_catalog {
    pub use oasis7_agent_api::world_quote::{
        builtin_or_progression_recipe_plan, builtin_recipe_plan, progression_mining_recipe_plan,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_feedback_contract;
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_recovery;
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_scheduler;
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_wake;
#[cfg(not(target_arch = "wasm32"))]
pub mod service_admission;
#[cfg(not(target_arch = "wasm32"))]
pub mod types {
    pub use oasis7_agent_api::world_action::MaterialLedgerId;

    pub type WorldTime = u64;
    pub type WorldEventId = u64;
    pub type ActionId = u64;
    pub type IntentSeq = u64;
    pub type ProposalId = u64;
    pub type PatchPath = Vec<String>;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod util;
#[cfg(not(target_arch = "wasm32"))]
pub mod world;
#[cfg(not(target_arch = "wasm32"))]
pub mod world_event;
#[cfg(not(target_arch = "wasm32"))]
pub mod world_rules;
#[cfg(not(target_arch = "wasm32"))]
pub use agent_cell::*;
#[cfg(not(target_arch = "wasm32"))]
pub use agent_claims::*;
#[cfg(not(target_arch = "wasm32"))]
pub use agent_state::*;
#[cfg(not(target_arch = "wasm32"))]
pub use audit::*;
#[cfg(not(target_arch = "wasm32"))]
pub use builtin_factory_catalog::*;
#[cfg(not(target_arch = "wasm32"))]
pub use builtin_recipe_catalog::*;
#[cfg(not(target_arch = "wasm32"))]
pub use capability_authorization::*;
#[cfg(not(target_arch = "wasm32"))]
pub use cognition_feedback_contract::*;
#[cfg(not(target_arch = "wasm32"))]
pub use cognition_recovery::*;
#[cfg(not(target_arch = "wasm32"))]
pub use cognition_scheduler::*;
#[cfg(not(target_arch = "wasm32"))]
pub use cognition_wake::*;
#[cfg(not(target_arch = "wasm32"))]
pub use commitment_envelope::*;
#[cfg(not(target_arch = "wasm32"))]
pub use consensus::*;
#[cfg(not(target_arch = "wasm32"))]
pub use effect::*;
#[cfg(not(target_arch = "wasm32"))]
pub use error::*;
#[cfg(not(target_arch = "wasm32"))]
pub use events::*;
#[cfg(not(target_arch = "wasm32"))]
pub use formal_retained_history::*;
#[cfg(not(target_arch = "wasm32"))]
pub use gameplay_state::*;
#[cfg(not(target_arch = "wasm32"))]
pub use governance::*;
#[cfg(not(target_arch = "wasm32"))]
pub use main_token::*;
#[cfg(not(target_arch = "wasm32"))]
pub use manifest::*;
#[cfg(not(target_arch = "wasm32"))]
pub use modules::*;
#[cfg(not(target_arch = "wasm32"))]
pub use node_points::*;
#[cfg(not(target_arch = "wasm32"))]
pub use policy::*;
#[cfg(not(target_arch = "wasm32"))]
pub use reward_asset::*;
#[cfg(not(target_arch = "wasm32"))]
pub use rules::*;
#[cfg(not(target_arch = "wasm32"))]
pub use snapshot::*;
#[cfg(not(target_arch = "wasm32"))]
pub use snapshot_delta::*;
// dark: #9840
#[cfg(not(target_arch = "wasm32"))]
pub use spatial_beacon_conflict::*;
// dark: #9838
#[cfg(not(target_arch = "wasm32"))]
pub use standing_policy::*;
#[cfg(not(target_arch = "wasm32"))]
pub use state::*;
#[cfg(not(target_arch = "wasm32"))]
pub use types::*;
#[cfg(not(target_arch = "wasm32"))]
pub use world::*;
#[cfg(not(target_arch = "wasm32"))]
pub use world_event::*;
#[cfg(not(target_arch = "wasm32"))]
pub use world_rules::*;
#[cfg(not(target_arch = "wasm32"))]
pub mod codec;
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition;
#[cfg(not(target_arch = "wasm32"))]
mod cognition_receipt_binding;
#[cfg(not(target_arch = "wasm32"))]
pub mod segmentation;

#[cfg(not(target_arch = "wasm32"))]
mod task_terminal_v2;
#[cfg(not(target_arch = "wasm32"))]
pub use task_terminal_v2::*;

#[cfg(not(target_arch = "wasm32"))]
pub mod snapshot_view;

#[cfg(not(target_arch = "wasm32"))]
pub mod session_delegation;

#[cfg(not(target_arch = "wasm32"))]
pub mod control_page_cbor;

#[cfg(test)]
mod module_output_wire_tests;
