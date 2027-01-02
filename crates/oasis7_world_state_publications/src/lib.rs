//! Bottom-closed domain publication reducers, replay validators, and pure world runtime helpers.

pub mod agent_state {
    pub use oasis7_world_state_records::agent_state::*;
}

#[cfg(not(target_arch = "wasm32"))]
pub mod agent_cell {
    pub use oasis7_world_state_records::agent_cell::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_claims {
    pub use oasis7_world_state_records::agent_claims::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod capability_authorization {
    pub use oasis7_world_state_records::capability_authorization::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod control_page_cbor;
#[cfg(not(target_arch = "wasm32"))]
pub mod effect {
    pub use oasis7_world_state_records::effect::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod error {
    pub use oasis7_world_state_control::error::{RetainedHistoryReadError, WorldError};
}
#[cfg(not(target_arch = "wasm32"))]
pub mod events {
    pub use oasis7_world_state_records::events::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod gameplay_state {
    pub use oasis7_world_state_records::gameplay_state::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod governance {
    pub use oasis7_world_state_records::governance::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod industrial_control {
    pub use oasis7_world_state_rules::industrial_control::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod main_token {
    pub use oasis7_world_state_records::main_token::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod manifest {
    pub use oasis7_world_state_records::manifest::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod merit_reputation_tracks {
    pub fn effective_claim_acquisition_reputation_score_at(
        state: &impl crate::AsPublicationWorldView,
        agent_id: &str,
        eval_tick: u64,
    ) -> i64 {
        state
            .as_publication_world_view()
            .effective_claim_acquisition_reputation_score_at(agent_id, eval_tick)
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub mod modules {
    pub use oasis7_world_state_records::modules::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod node_points {
    pub use oasis7_world_state_records::node_points::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod policy {
    pub use oasis7_world_state_records::policy::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod reward_asset {
    pub use oasis7_world_state_records::reward_asset::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod rules {
    pub use oasis7_world_state_owned_graph::rules::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod state {
    pub use oasis7_world_state_owned_graph::state::LastProductValidationState;
    pub use oasis7_world_state_rules::state::{TickMaterialCellEdit, TickMaterialLedgerEdits};
    pub mod apply_domain_event_main_token {
        pub mod helpers {
            pub use crate::world_view::main_token_helpers::*;
        }
    }
    pub mod support {
        pub use crate::world_view::{
            ensure_system_order_budget_caps_for_epoch, integer_sqrt_u64,
            verify_reward_mint_record_signature_with_state,
        };
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub mod types {
    pub use oasis7_world_state_records::types::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod util {
    pub use oasis7_world_state_control::util::{
        JsonHashWorkErrorV1, atomic_write_bytes_to_path, atomic_write_json_to_path,
        deserialize_btreemap_u64_keys, hash_json, hash_json_with_work_v1,
        measure_json_with_work_v1, read_json_from_path, sha256_hex, sync_directory,
        to_canonical_cbor, write_json_to_path,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod world;
#[cfg(not(target_arch = "wasm32"))]
pub mod world_event {
    pub use oasis7_world_state_records::world_event::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod world_rules {
    pub use crate::world_view::{
        manufacturing_capacity_guard_at, manufacturing_existing_targets,
        manufacturing_reserved_targets,
    };
    pub use oasis7_world_state_rules::world_rules::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod world_view;

#[cfg(not(target_arch = "wasm32"))]
pub use agent_cell::*;
#[cfg(not(target_arch = "wasm32"))]
pub use agent_claims::*;
#[cfg(not(target_arch = "wasm32"))]
pub use capability_authorization::*;
#[cfg(not(target_arch = "wasm32"))]
pub use effect::*;
#[cfg(not(target_arch = "wasm32"))]
pub use error::*;
#[cfg(not(target_arch = "wasm32"))]
pub use events::*;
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
pub use oasis7_agent_api::*;
#[cfg(not(target_arch = "wasm32"))]
pub use policy::*;
#[cfg(not(target_arch = "wasm32"))]
pub use reward_asset::*;
#[cfg(not(target_arch = "wasm32"))]
pub use rules::*;
#[cfg(not(target_arch = "wasm32"))]
pub use state::*;
#[cfg(not(target_arch = "wasm32"))]
pub use types::*;
#[cfg(not(target_arch = "wasm32"))]
pub use world_event::*;
#[cfg(not(target_arch = "wasm32"))]
pub use world_rules::*;
#[cfg(not(target_arch = "wasm32"))]
pub use world_view::{
    AsPublicationWorldMut, AsPublicationWorldView, PublicationWorldMut, PublicationWorldView,
};
