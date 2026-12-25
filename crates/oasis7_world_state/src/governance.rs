//! Governance record re-exports and WorldState/Snapshot persistence tests (`P4-D`).

pub use oasis7_world_state_records::governance::{
    AgentSchedule, BootstrapFinalityKeyRotationRecordV1, FinalityKeyRotationRecordV1,
    GovernanceEvent, GovernanceExecutionPolicy, GovernanceFinalityCertificate,
    GovernanceFinalityEpochSnapshot, GovernanceFinalitySignerRegistry,
    GovernanceIdentityPenaltyMonitorStats, GovernanceIdentityPenaltyRecord,
    GovernanceIdentityPenaltyStatus, GovernanceMainTokenControllerRegistry,
    GovernanceThresholdSignerPolicy, GovernanceValidatorAdmissionRecord,
    GovernanceValidatorAdmissionStatus, MAX_FINALITY_KEY_ROTATION_RECORDS_V1, Proposal,
    ProposalDecision, ProposalStatus, bootstrap_finality_registry_digest_v1,
    validate_finality_key_rotation_history_capacity,
};
pub(crate) use oasis7_world_state_records::governance::{
    BootstrapFinalityKeyRotationHistoryRef, FinalityKeyRotationHistoryRef,
    deserialize_bootstrap_finality_key_rotations, deserialize_finality_key_rotations,
};

#[cfg(test)]
#[allow(unused_imports)]
use oasis7_agent_api::world_action::{
    Action, BOOTSTRAP_FINALITY_SOURCE_DOMAIN_V1, BootstrapFinalityKeyRotationBodyV1,
    BootstrapFinalityKeyRotationProofV1, BootstrapFinalityKeyRotationRoleV1,
    FinalityKeyRotationBodyV1, FinalityKeyRotationProofV1, FinalityKeyRotationRoleV1,
    GovernanceAuthorizedActionV1,
};
#[cfg(test)]
#[allow(unused_imports)]
use serde::{Deserialize, Serialize, de};
#[cfg(test)]
#[allow(unused_imports)]
use std::collections::BTreeMap;

#[cfg(test)]
#[path = "governance_finality_rotation_tests.rs"]
pub(crate) mod finality_rotation_tests;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "governance_bootstrap_finality_rotation_tests.rs"]
mod bootstrap_finality_rotation_tests;
