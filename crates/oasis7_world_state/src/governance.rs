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
