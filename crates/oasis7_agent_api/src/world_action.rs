//! Canonical typed world action contract shared by clients and execution adapters.
mod action;
mod bootstrap_finality_key_rotation;
pub mod capability_backpressure;
mod colocated_handoff;
mod finality_key_rotation;
mod governance_authorization;
mod main_token;
mod ordinary_starter;
pub use ordinary_starter::*;
mod starter_sybil_attestation;
pub use starter_sybil_attestation::*;
mod support;
pub use action::*;
pub use bootstrap_finality_key_rotation::*;
pub use capability_backpressure::*;
pub use colocated_handoff::*;
pub use finality_key_rotation::*;
pub use governance_authorization::*;
pub use main_token::*;
pub use oasis7_domain_types::geometry::GeoPos;
pub use oasis7_domain_types::ledger::MaterialLedgerId;
pub use support::*;
type ProposalId = u64;
type WorldTime = u64;

/// Whether an action requires the existing main-token authorization path.
pub fn main_token_action_auth_required(action: &Action) -> bool {
    matches!(
        action,
        Action::TransferMainToken { .. }
            | Action::FundMainTokenTreasury { .. }
            | Action::ClaimMainTokenVesting { .. }
            | Action::InitializeMainTokenGenesis { .. }
            | Action::DistributeMainTokenTreasury { .. }
            | Action::TopUpRestrictedStarterClaimLiveopsPool { .. }
            | Action::UpdateRestrictedStarterClaimAdminRegistry { .. }
            | Action::ClaimAgent { .. }
            | Action::ReleaseAgentClaim { .. }
    )
}

mod world_rule;
pub use world_rule::*;

mod world_rule_organization;
pub use world_rule_organization::*;

mod world_rule_supply;
pub use world_rule_supply::*;

mod world_rule_minimum_service;
pub use world_rule_minimum_service::*;

mod industrial_work;
pub use industrial_work::*;

mod industrial_work_command;
pub use industrial_work_command::*;
mod recipe_substitution;
pub use recipe_substitution::*;
