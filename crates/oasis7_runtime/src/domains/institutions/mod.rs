//! Institutions bounded context: verified governance membership projections.
//!
//! Only read-only, provenance-binding views are moved in this increment.
//! Governance mutations still belong to the root World transaction until
//! the #6136 commitment mapping and #6141 staged-install acceptance close.

pub(crate) mod economic_contract_admission;
pub(crate) use oasis7_runtime_paged_domain_steps::domains::institutions::economic_contract_settlement;
pub use oasis7_runtime_paged_domain_steps::domains::institutions::escrow_adapter;
pub(crate) mod gameplay_alliance_admission;
pub(crate) mod gameplay_meta_admission;
pub(crate) mod gameplay_proposal_admission;
pub(crate) mod gameplay_vote_admission;
pub(crate) mod governance_authorization;
mod governance_candidate_projection;
mod governance_identity_penalty;
mod governance_membership;
mod governance_projection;
pub(crate) use oasis7_runtime_paged_domain_steps::domains::institutions::governance_proposal_transition;
pub(crate) mod governance_publication;
mod governance_quote;
pub(crate) mod governance_registry_publication;
pub(crate) mod governance_state_validation;
mod governance_validator_admission;
mod organization_activity_lifecycle;
mod organization_continuity_lifecycle;
pub mod pilot_gate;
pub(crate) mod staged_governance;
pub(crate) mod staged_publication;
pub(crate) mod war_declaration_admission;
mod war_declaration_quote;

pub use escrow_adapter::{EscrowPlanningContext, KernelEscrowAdapter, PlannedEscrowSettlement};
pub use governance_candidate_projection::WorldGovernanceCandidateRegistryProjectionV2;
pub use governance_membership::{
    RuntimeMembershipApplicationView, WorldGovernanceFinalityRegistryProjectionV1,
    WorldGovernanceMembershipView,
};
pub use pilot_gate::{
    resolve_sc32_command_target, sc32_classification_matrix, validate_governed_pilot_activation,
};
pub use war_declaration_quote::WarDeclarationQuote;
