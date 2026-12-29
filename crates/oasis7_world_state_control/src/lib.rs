//! Bottom-closed control-page CBOR core, snapshot view, session delegation, cognition contracts, standing policy, and work primitives.

pub mod types {
    pub use oasis7_agent_api::world_action::MaterialLedgerId;

    pub type WorldTime = u64;
    pub type WorldEventId = u64;
    pub type ActionId = u64;
    pub type IntentSeq = u64;
    pub type ProposalId = u64;
    pub type PatchPath = String;
}

#[doc(hidden)]
pub mod availability_work;
pub mod cognition;
pub mod cognition_feedback_contract;
mod cognition_receipt_binding;
pub mod cognition_recovery;
pub mod cognition_scheduler;
pub mod cognition_wake;
pub mod consensus;
pub mod control_page_cbor;
#[cfg(test)]
pub(crate) mod control_page_test_support;
pub mod error;
pub mod fleet_relay_arbitration;
pub mod industrial_work;
pub mod session_delegation;
pub mod snapshot_view;
pub mod standing_policy;
pub mod util;

pub use error::{RetainedHistoryReadError, WorldError};
pub use types::{
    ActionId, IntentSeq, MaterialLedgerId, PatchPath, ProposalId, WorldEventId, WorldTime,
};
