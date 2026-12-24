//! Portable contracts for `StandingPolicyV1`, hard guardrails, owner control
//! operations, and lifecycle events (`DES-WR-IA-013`, `DES-ADOPT-007`).

use crate::world_quote::AgentDelegationGrantV1;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use unicode_normalization::UnicodeNormalization;

pub const STANDING_POLICY_SCHEMA_VERSION: u32 = 1;
pub const GAME_STANDING_POLICY_DOMAIN: &str = "game_standing_policy/v1";

pub fn is_valid_standing_policy_identifier(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 256
        && !value.chars().any(char::is_control)
        && value.nfc().collect::<String>() == value
}

pub fn is_supported_standing_policy_action_kind(kind: &str) -> bool {
    matches!(
        kind,
        "MoveAgent" | "TransferMaterial" | "BuildFactory" | "ScheduleRecipe" | "WorldRule"
    )
}

/// Unique index tuple `(world_id, owner_id, agent_id, policy_id)` for a `StandingPolicyV1`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandingPolicyKeyV1 {
    pub world_id: String,
    pub owner_id: String,
    pub agent_id: String,
    pub policy_id: String,
}

impl StandingPolicyKeyV1 {
    pub fn new(
        world_id: impl Into<String>,
        owner_id: impl Into<String>,
        agent_id: impl Into<String>,
        policy_id: impl Into<String>,
    ) -> Self {
        Self {
            world_id: world_id.into(),
            owner_id: owner_id.into(),
            agent_id: agent_id.into(),
            policy_id: policy_id.into(),
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if ![
            self.world_id.as_str(),
            self.owner_id.as_str(),
            self.agent_id.as_str(),
            self.policy_id.as_str(),
        ]
        .into_iter()
        .all(is_valid_standing_policy_identifier)
        {
            return Err("invalid standing policy key identifier");
        }
        Ok(())
    }

    /// Collision-free canonical map key safe against delimiter characters inside IDs.
    pub fn canonical_storage_key(&self) -> Result<String, String> {
        self.validate().map_err(str::to_string)?;
        let tuple_json = serde_json::to_string(&(
            &self.world_id,
            &self.owner_id,
            &self.agent_id,
            &self.policy_id,
        ))
        .map_err(|err| err.to_string())?;
        Ok(format!("standing_policy:{tuple_json}"))
    }
}

/// Exact factory/site target and allowed action subset bound to a grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandingPolicyTargetScopeV1 {
    pub object_id: String,
    pub allowed_action_kinds: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe_id: Option<String>,
}

impl StandingPolicyTargetScopeV1 {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !is_valid_standing_policy_identifier(&self.object_id) {
            return Err("invalid standing policy target object_id");
        }
        if self.allowed_action_kinds.is_empty() || self.allowed_action_kinds.len() > 5 {
            return Err("standing policy allowed_action_kinds must contain 1..=5 entries");
        }
        let unique: BTreeSet<&str> = self
            .allowed_action_kinds
            .iter()
            .map(String::as_str)
            .collect();
        if unique.len() != self.allowed_action_kinds.len()
            || !self
                .allowed_action_kinds
                .iter()
                .all(|kind| is_supported_standing_policy_action_kind(kind))
        {
            return Err(
                "standing policy allowed_action_kinds contains unsupported or duplicate entry",
            );
        }
        if let Some(recipe_id) = &self.recipe_id
            && !is_valid_standing_policy_identifier(recipe_id)
        {
            return Err("invalid standing policy recipe_id");
        }
        Ok(())
    }

    /// Must remain a strict or equal subset of the bound delegation grant scope.
    pub fn is_subset_of_grant(&self, grant: &AgentDelegationGrantV1) -> bool {
        self.object_id == grant.object_id
            && self
                .allowed_action_kinds
                .iter()
                .all(|kind| grant.action_kinds.contains(kind))
    }

    pub fn admits_action(
        &self,
        action_kind: &str,
        action_object_id: &str,
        recipe_id: Option<&str>,
    ) -> bool {
        if self.object_id != action_object_id
            || !self.allowed_action_kinds.iter().any(|k| k == action_kind)
        {
            return false;
        }
        match (&self.recipe_id, recipe_id) {
            (Some(expected), Some(actual)) => expected == actual,
            (Some(_), None) => action_kind != "ScheduleRecipe",
            (None, _) => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandingPolicyStopKindV1 {
    CumulativeOutputUnits,
    CompletedCycles,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandingPolicyStopConditionV1 {
    pub kind: StandingPolicyStopKindV1,
    pub cap: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_material_kind: Option<String>,
}

impl StandingPolicyStopConditionV1 {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.cap == 0 {
            return Err("standing policy stop_condition cap must be positive");
        }
        if let Some(kind) = &self.target_material_kind
            && !is_valid_standing_policy_identifier(kind)
        {
            return Err("invalid standing policy stop_condition target_material_kind");
        }
        Ok(())
    }
}

/// Runtime-enforced hard guardrails evaluated atomically at every submission cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyHardGuardrails {
    pub electricity_floor: u64,
    pub max_batch_per_job: u32,
    pub max_transit_loss_bps: u32,
    pub min_durability_ppm: u32,
}

impl PolicyHardGuardrails {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.max_batch_per_job == 0 {
            return Err("max_batch_per_job must be >= 1");
        }
        if self.max_transit_loss_bps > 10_000 {
            return Err("max_transit_loss_bps must be <= 10_000");
        }
        if self.min_durability_ppm > 1_000_000 {
            return Err("min_durability_ppm must be <= 1_000_000");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum StandingPolicyRequestDispositionV1 {
    Pending,
    OutcomeUnknown,
    Applied { receipt_id: String },
    RejectedNoEffect { reason: String },
}

impl StandingPolicyRequestDispositionV1 {
    pub fn blocks_new_submission(&self) -> bool {
        matches!(self, Self::Pending | Self::OutcomeUnknown)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandingPolicySubmittedRequestV1 {
    pub request_id: String,
    pub request_digest: String,
    pub submitted_at_tick: u64,
    pub planned_delta: u64,
    pub disposition: StandingPolicyRequestDispositionV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandingPolicyEscalationTriggerKindV1 {
    PriorOutcomeUnknown,
    RemainingCapBelowMinQuantum,
    ElectricityFloorBreached,
    BatchPerJobExceeded,
    TransitLossExceeded,
    DurabilityBelowThreshold,
    GrantBudgetExhausted,
    GrantInvalidOrRevoked,
    InputBelowMinBatch,
}

impl StandingPolicyEscalationTriggerKindV1 {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PriorOutcomeUnknown => "prior_outcome_unknown",
            Self::RemainingCapBelowMinQuantum => "remaining_cap_below_min_quantum",
            Self::ElectricityFloorBreached => "electricity_floor_breached",
            Self::BatchPerJobExceeded => "batch_per_job_exceeded",
            Self::TransitLossExceeded => "transit_loss_exceeded",
            Self::DurabilityBelowThreshold => "durability_below_threshold",
            Self::GrantBudgetExhausted => "grant_budget_exhausted",
            Self::GrantInvalidOrRevoked => "grant_invalid_or_revoked",
            Self::InputBelowMinBatch => "input_below_min_batch",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandingPolicyEscalationRecordV1 {
    pub trigger_kind: StandingPolicyEscalationTriggerKindV1,
    pub observed_value: u64,
    pub threshold_value: u64,
    pub blocking_cut_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking_request_id: Option<String>,
    pub detail: String,
}

pub type EscalationRecord = StandingPolicyEscalationRecordV1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", content = "escalation", rename_all = "snake_case")]
pub enum StandingPolicyStatusV1 {
    Active,
    PausedByOwner,
    Escalated(StandingPolicyEscalationRecordV1),
    Completed,
    Revoked,
}

impl StandingPolicyStatusV1 {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active)
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::PausedByOwner => "paused_by_owner",
            Self::Escalated(_) => "escalated",
            Self::Completed => "completed",
            Self::Revoked => "revoked",
        }
    }
}

/// Authoritative runtime standing policy state (`DES-WR-IA-013`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandingPolicyV1 {
    pub schema_version: u32,
    pub world_id: String,
    pub owner_id: String,
    pub agent_id: String,
    pub policy_id: String,
    pub revision: u64,
    pub bound_grant_id: String,
    pub grant_source: String,
    pub bound_grant_revision: u64,
    pub target_scope: StandingPolicyTargetScopeV1,
    pub stop_condition: StandingPolicyStopConditionV1,
    pub guardrails: PolicyHardGuardrails,
    pub status: StandingPolicyStatusV1,
    pub settled_progress: u64,
    pub in_flight_reserved_progress: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_submitted_request: Option<StandingPolicySubmittedRequestV1>,
    pub created_at_tick: u64,
    pub updated_at_tick: u64,
    pub last_event_seq: u64,
}

impl StandingPolicyV1 {
    pub fn key(&self) -> StandingPolicyKeyV1 {
        StandingPolicyKeyV1::new(
            self.world_id.clone(),
            self.owner_id.clone(),
            self.agent_id.clone(),
            self.policy_id.clone(),
        )
    }

    pub fn committed_progress(&self) -> Option<u64> {
        self.settled_progress
            .checked_add(self.in_flight_reserved_progress)
    }
}

/// Owner-signed control commands and read-only original-request reconciliation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum StandingPolicyControlOperationV1 {
    CreateStandingPolicy {
        policy_id: String,
        bound_grant_id: String,
        expected_grant_revision: u64,
        target_scope: StandingPolicyTargetScopeV1,
        stop_condition: StandingPolicyStopConditionV1,
        guardrails: PolicyHardGuardrails,
    },
    PauseStandingPolicy {
        policy_id: String,
        expected_policy_revision: u64,
    },
    ResumeStandingPolicy {
        policy_id: String,
        expected_policy_revision: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        updated_guardrails: Option<PolicyHardGuardrails>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        updated_bound_grant_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_grant_revision: Option<u64>,
        #[serde(default)]
        blocker_cleared_ack: bool,
    },
    RevokeStandingPolicy {
        policy_id: String,
        expected_policy_revision: u64,
    },
    ReconcileOriginalRequest {
        policy_id: String,
        request_id: String,
    },
}

impl StandingPolicyControlOperationV1 {
    pub fn policy_id(&self) -> &str {
        match self {
            Self::CreateStandingPolicy { policy_id, .. }
            | Self::PauseStandingPolicy { policy_id, .. }
            | Self::ResumeStandingPolicy { policy_id, .. }
            | Self::RevokeStandingPolicy { policy_id, .. }
            | Self::ReconcileOriginalRequest { policy_id, .. } => policy_id.as_str(),
        }
    }

    pub fn is_read_only(&self) -> bool {
        matches!(self, Self::ReconcileOriginalRequest { .. })
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !is_valid_standing_policy_identifier(self.policy_id()) {
            return Err("invalid standing policy_id");
        }
        match self {
            Self::CreateStandingPolicy {
                bound_grant_id,
                expected_grant_revision,
                target_scope,
                stop_condition,
                guardrails,
                ..
            } => {
                if !is_valid_standing_policy_identifier(bound_grant_id)
                    || *expected_grant_revision == 0
                {
                    return Err("invalid bound grant identity or revision");
                }
                target_scope.validate()?;
                stop_condition.validate()?;
                guardrails.validate()?;
            }
            Self::PauseStandingPolicy {
                expected_policy_revision,
                ..
            }
            | Self::RevokeStandingPolicy {
                expected_policy_revision,
                ..
            } => {
                if *expected_policy_revision == 0 {
                    return Err("expected_policy_revision must be >= 1");
                }
            }
            Self::ResumeStandingPolicy {
                expected_policy_revision,
                updated_guardrails,
                updated_bound_grant_id,
                expected_grant_revision,
                blocker_cleared_ack,
                ..
            } => {
                if *expected_policy_revision == 0 {
                    return Err("expected_policy_revision must be >= 1");
                }
                if updated_bound_grant_id.is_some() != expected_grant_revision.is_some() {
                    return Err(
                        "updated_bound_grant_id and expected_grant_revision must be paired",
                    );
                }
                if let Some(grant_id) = updated_bound_grant_id
                    && (!is_valid_standing_policy_identifier(grant_id)
                        || expected_grant_revision.unwrap_or(0) == 0)
                {
                    return Err("invalid updated bound grant identity or revision");
                }
                if let Some(guardrails) = updated_guardrails {
                    guardrails.validate()?;
                }
                if updated_guardrails.is_none()
                    && updated_bound_grant_id.is_none()
                    && !blocker_cleared_ack
                {
                    return Err(
                        "resume requires updated guardrails, updated grant, or explicit blocker_cleared_ack",
                    );
                }
            }
            Self::ReconcileOriginalRequest { request_id, .. } => {
                if !is_valid_standing_policy_identifier(request_id) {
                    return Err("invalid reconcile request_id");
                }
            }
        }
        Ok(())
    }
}

/// Durable lifecycle event records emitted on standing policy transitions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum StandingPolicyLifecycleEventV1 {
    StandingPolicyCreated {
        policy_id: String,
        agent_id: String,
        owner_id: String,
        bound_grant_id: String,
        revision: u64,
        event_seq: u64,
        tick: u64,
    },
    StandingPolicyPaused {
        policy_id: String,
        revision: u64,
        event_seq: u64,
        tick: u64,
    },
    StandingPolicyResumed {
        policy_id: String,
        revision: u64,
        bound_grant_id: String,
        guardrails: PolicyHardGuardrails,
        event_seq: u64,
        tick: u64,
    },
    StandingPolicyEscalated {
        policy_id: String,
        revision: u64,
        trigger_kind: StandingPolicyEscalationTriggerKindV1,
        observed_value: u64,
        threshold_value: u64,
        blocking_cut_seq: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocking_request_id: Option<String>,
        tick: u64,
    },
    StandingPolicyCompleted {
        policy_id: String,
        revision: u64,
        committed_progress: u64,
        stop_cap: u64,
        event_seq: u64,
        tick: u64,
    },
    StandingPolicyRevoked {
        policy_id: String,
        revision: u64,
        event_seq: u64,
        tick: u64,
    },
}

pub const FLEET_PRIORITY_TIER_CRITICAL_POWER_RELIEF: u8 = 0;
pub const FLEET_PRIORITY_TIER_CORE_PRODUCTION: u8 = 1;
pub const FLEET_PRIORITY_TIER_EXTRACTION_HAUL_CLEANUP: u8 = 2;

pub const fn default_fleet_priority_tier() -> u8 {
    FLEET_PRIORITY_TIER_CORE_PRODUCTION
}

pub const fn validate_fleet_priority_tier(tier: u8) -> bool {
    tier <= FLEET_PRIORITY_TIER_EXTRACTION_HAUL_CLEANUP
}

/// Optional deterministic downstream relay edge attached to a fleet standing policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandingPolicyRelayEdgeV1 {
    pub destination_site_id: String,
    pub material_kind: String,
    pub min_batch: u64,
    pub max_transit_loss_bps: u32,
}

impl StandingPolicyRelayEdgeV1 {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !is_valid_standing_policy_identifier(&self.destination_site_id) {
            return Err("invalid relay destination_site_id");
        }
        if !is_valid_standing_policy_identifier(&self.material_kind) {
            return Err("invalid relay material_kind");
        }
        if self.min_batch == 0 {
            return Err("relay min_batch must be >= 1");
        }
        if self.max_transit_loss_bps > 10_000 {
            return Err("relay max_transit_loss_bps must be <= 10_000");
        }
        Ok(())
    }
}

/// Additive fleet extension keeping `StandingPolicyV1` wire/struct literals unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandingPolicyFleetExtensionV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_edge: Option<StandingPolicyRelayEdgeV1>,
    #[serde(default = "default_fleet_priority_tier")]
    pub fleet_priority_tier: u8,
}

impl Default for StandingPolicyFleetExtensionV1 {
    fn default() -> Self {
        Self {
            relay_edge: None,
            fleet_priority_tier: default_fleet_priority_tier(),
        }
    }
}

impl StandingPolicyFleetExtensionV1 {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !validate_fleet_priority_tier(self.fleet_priority_tier) {
            return Err("fleet_priority_tier must be 0, 1, or 2");
        }
        if let Some(edge) = &self.relay_edge {
            edge.validate()?;
        }
        Ok(())
    }
}

/// Slot-derived fleet role label (`SensorPack > LogisticsDrone > ModuleRack > Command`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DerivedFleetRoleV1 {
    Scout,
    Hauler,
    Operator,
    Command,
}

impl DerivedFleetRoleV1 {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Scout => "scout",
            Self::Hauler => "hauler",
            Self::Operator => "operator",
            Self::Command => "command",
        }
    }
}

/// Lightweight badge metadata for an active capability slot mounted on a fleet agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetSlotHealthBadgeV1 {
    pub kind: crate::world_action::capability_backpressure::CapabilityItemKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_service_units: Option<u32>,
}

/// Projected fleet role derived strictly from authoritative mounted capability slots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetRoleProjectionV1 {
    pub agent_id: String,
    pub role: DerivedFleetRoleV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_capability_kind:
        Option<crate::world_action::capability_backpressure::CapabilityItemKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_service_units: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_storage_key_prevents_delimiter_collision() {
        let left = StandingPolicyKeyV1::new("world:a", "owner", "agent", "p1");
        let right = StandingPolicyKeyV1::new("world", "a:owner", "agent", "p1");
        assert_ne!(
            left.canonical_storage_key().unwrap(),
            right.canonical_storage_key().unwrap()
        );
    }

    #[test]
    fn resume_validation_requires_explicit_unblock_evidence() {
        let invalid = StandingPolicyControlOperationV1::ResumeStandingPolicy {
            policy_id: "policy-1".into(),
            expected_policy_revision: 1,
            updated_guardrails: None,
            updated_bound_grant_id: None,
            expected_grant_revision: None,
            blocker_cleared_ack: false,
        };
        assert!(invalid.validate().is_err());

        let valid = StandingPolicyControlOperationV1::ResumeStandingPolicy {
            policy_id: "policy-1".into(),
            expected_policy_revision: 1,
            updated_guardrails: Some(PolicyHardGuardrails {
                electricity_floor: 16,
                max_batch_per_job: 4,
                max_transit_loss_bps: 500,
                min_durability_ppm: 200_000,
            }),
            updated_bound_grant_id: None,
            expected_grant_revision: None,
            blocker_cleared_ack: false,
        };
        assert!(valid.validate().is_ok());
    }
}
