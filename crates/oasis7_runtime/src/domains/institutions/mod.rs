//! Institutions bounded context: verified governance membership projections.
//!
//! Only read-only, provenance-binding views are moved in this increment.
//! Governance mutations still belong to the root World transaction until
//! the #6136 commitment mapping and #6141 staged-install acceptance close.

pub(crate) mod economic_contract_admission;
// dark: #11649
#[allow(dead_code)]
pub(crate) mod economic_contract_expiry;
pub(crate) use oasis7_runtime_paged_domain_steps::domains::institutions::economic_contract_settlement;
pub use oasis7_runtime_paged_domain_steps::domains::institutions::escrow_adapter;
pub(crate) mod gameplay_alliance_admission;
pub(crate) mod gameplay_meta_admission;
pub(crate) mod gameplay_proposal_admission;
pub(crate) mod gameplay_tally;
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
pub mod storm_receipt_verifier;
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
pub use storm_receipt_verifier::{
    ConsumedStormClaimReceiptsLedgerV1, EFFECT_KIND_STORM_RECEIPT_VERIFY_V1,
    KernelStormReceiptVerifier, REASON_STORM_RECEIPT_ALREADY_CONSUMED,
    REASON_STORM_RECEIPT_INVALID, SC32_CONSUMED_STORM_CLAIM_RECEIPTS_KEY,
    StormReceiptVerifyEffectIntentV1,
};
pub use war_declaration_quote::WarDeclarationQuote;

/// Static input bounds shared with action adapters. Current authorization,
/// proposal snapshots and resource checks remain part of admission.
pub mod action_input_limits {
    pub use oasis7_runtime_paged_domain_steps::domains::institutions::constants::{
        GOVERNANCE_MAX_PASS_THRESHOLD_BPS, GOVERNANCE_MAX_VOTING_WINDOW_TICKS,
        GOVERNANCE_MIN_PASS_THRESHOLD_BPS, GOVERNANCE_MIN_VOTING_WINDOW_TICKS, WAR_MAX_INTENSITY,
    };
    pub use oasis7_runtime_paged_domain_steps::domains::institutions::gameplay_vote_admission::GOVERNANCE_MAX_VOTE_WEIGHT;
}
