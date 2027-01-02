use super::*;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
// tier_full(slow): Multi-tick organization replay conformance suite helper
#[cfg(feature = "test_tier_full")]
use crate::world_rules::availability_work::{Failure, Meter};
// tier_full(slow): Multi-tick organization replay conformance suite helper
#[cfg(feature = "test_tier_full")]
use crate::EconomicContractState;
use crate::WorldEvent;
use oasis7_agent_api::world_action::{
    GovernanceFinalityCertificate, OrganizationContinuityCommandV1 as Command,
    OrganizationVoluntaryCaseKindV1 as VoluntaryKind,
};
// tier_full(slow): Multi-tick organization replay conformance suite helper
#[cfg(feature = "test_tier_full")]
use oasis7_agent_api::world_action::{
    OrganizationEstateOperationV1 as EstateOperation, OrganizationRemedyKindV1 as RemedyKind,
    OrganizationRemedyOutcomeV1 as RemedyOutcome,
};
use oasis7_proto::memory_budget::MemoryClass;
// tier_full(slow): Multi-tick organization replay conformance suite helper
#[cfg(feature = "test_tier_full")]
use oasis7_world_state_rules::world_rules::organization::{
    DepositFields, ORGANIZATION_ATOMIC_SETTLEMENT_PAUSE as PAUSE, availability_manifest_root,
};
use oasis7_world_state_rules::world_rules::organization::{
    apply_availability_change, default_notice_allowed_actions, default_notice_restricted_actions,
    manifest_commitment_root, manifest_for_organization, new_case, parse_charter, short_id,
};

#[path = "organization_registration_tests.rs"]
pub(super) mod registration_tests;
pub(super) mod registration {
    pub(super) use super::registration_tests as tests;
}

#[path = "organization_availability_tests.rs"]
pub(super) mod availability_tests;
pub(super) mod availability {
    pub(super) use super::availability_tests as tests;
}

// tier_full(slow): Multi-tick organization latest-input overlay conformance replay suite
#[cfg(feature = "test_tier_full")]
#[path = "organization_latest_input_tests.rs"]
mod latest_input_tests;

#[path = "organization_activity_close_tests.rs"]
pub(super) mod activity_close_tests;
pub(super) mod activity_close {
    pub(super) use super::activity_close_tests as tests;
}

#[path = "organization_activity_close_producer_tests.rs"]
mod activity_close_producer_tests;

#[path = "organization_alliance_protection_tests.rs"]
mod alliance_protection_tests;

#[path = "organization_membership_tests.rs"]
mod membership_tests;

#[path = "organization_successor_tests.rs"]
pub(super) mod successor_tests;
#[path = "organization_cases_tests.rs"]
mod tests;
// tier_full(slow): Multi-tick organization replay conformance suite helper
#[cfg(feature = "test_tier_full")]
pub(super) mod cases {
    pub(super) use super::successor_tests;
}

// tier_full(slow): Multi-tick organization remedy replay conformance suite
#[cfg(feature = "test_tier_full")]
#[path = "organization_remedy_tests.rs"]
mod remedy_tests;

// tier_full(slow): Multi-tick organization estate replay conformance suite
#[cfg(feature = "test_tier_full")]
#[path = "organization_estate_tests.rs"]
mod estate_tests;

// tier_full(slow): Multi-tick organization atomic settlement replay conformance suite
#[cfg(feature = "test_tier_full")]
#[path = "organization_atomic_settlement_tests.rs"]
mod atomic_settlement_tests;

// tier_full(slow): Multi-tick organization direct estate deposit replay conformance suite
#[cfg(feature = "test_tier_full")]
#[path = "organization_deposit_tests.rs"]
mod deposit_tests;
