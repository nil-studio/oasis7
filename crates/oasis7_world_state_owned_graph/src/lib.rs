//! Bottom-closed paid RuleDecision JSON reader, typed storage-graph admission builders, and owned-graph state/industrial quote records.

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
    pub use oasis7_world_state_control::error::WorldError;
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
pub mod main_token {
    pub use oasis7_world_state_records::main_token::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod manifest {
    pub use oasis7_world_state_records::manifest::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod modules {
    pub use oasis7_world_state_records::modules::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod policy {
    pub use oasis7_world_state_records::policy::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod rules;
#[cfg(not(target_arch = "wasm32"))]
pub mod service_admission {
    pub use oasis7_client_api::legacy_world_service::*;
    pub use oasis7_client_api::world_service::*;
    pub(crate) use oasis7_client_api::world_service_wire::AgentSignerDelegationChangeV1;
    pub use oasis7_client_api::world_service_wire::SignedReadRequest;
    pub use oasis7_world_state_records::service_admission::{participant, participant_policy};
}
#[cfg(not(target_arch = "wasm32"))]
pub mod snapshot {
    pub use oasis7_world_state_records::rollback_records::{RollbackEvent, SnapshotMeta};
}
#[cfg(not(target_arch = "wasm32"))]
pub mod state;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod task_terminal_v2 {
    pub(crate) use oasis7_world_state_records::task_terminal_v2::TaskTerminalRecordV2;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod types {
    pub use oasis7_world_state_records::types::*;
}
#[cfg(not(target_arch = "wasm32"))]
mod util {
    pub(crate) use oasis7_world_state_control::util::hash_json;
    #[cfg(test)]
    pub(crate) use oasis7_world_state_control::util::to_canonical_cbor;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod world;
#[cfg(not(target_arch = "wasm32"))]
pub mod world_event {
    pub use oasis7_world_state_records::world_event::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod world_rules;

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
pub use modules::*;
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
