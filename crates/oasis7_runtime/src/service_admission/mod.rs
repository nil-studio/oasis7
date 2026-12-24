//! Runtime-owned canonical admission and durable task/result validation.
//! Online execution, restore, replay and retained history use the same rules.
pub mod agent_authority;
pub mod agent_chat;
pub mod correlation;
pub mod game_task;
pub mod native_delegation;
pub(crate) mod retained_queries;
pub use correlation::derive_correlation;
use oasis7_client_api::world_service::private_goal as private_goal_prepare;
pub use oasis7_client_api::world_service::*;
pub use oasis7_runtime_paged_plan::service_admission::wire;
pub use wire::*;

pub mod safe_alternative;

pub mod participant;
pub mod participant_handover;
pub mod participant_write;

pub use oasis7_world_state::service_admission::participant_policy;

pub mod starter;
