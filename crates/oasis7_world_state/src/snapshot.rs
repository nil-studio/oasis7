//! Snapshot and journal types for world state persistence.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::capability_authorization::{
    CapabilityAuthorizationAuditReceipt, CapabilityAuthorizationNonceRecord,
    CapabilityBudgetAccount, CapabilityEffectReceiptLink, CapabilityInvocationContext,
    CapabilityRevocationState,
};
use super::cognition_recovery::default_cognition_persistence_projection;
use super::consensus::{TickConsensusRecord, TickConsensusRejectionAuditEvent};
use super::effect::{CapabilityGrant, EffectIntent};
use super::error::WorldError;
use super::events::ActionEnvelope;
use super::governance::{
    GovernanceExecutionPolicy, GovernanceFinalityEpochSnapshot, GovernanceIdentityPenaltyRecord,
    Proposal,
};
use super::manifest::Manifest;
use super::modules::{ModuleLimits, ModuleRegistry};
use super::policy::PolicySet;
use super::state::WorldState;
use super::types::{ActionId, IntentSeq, ProposalId, WorldEventId, WorldTime};
use super::util::deserialize_btreemap_u64_keys;
use super::world::{
    ModuleTickRoutingDeterministicSnapshot, WorldRuntimeBackpressureStats, WorldRuntimeMemoryLimits,
};
use super::world_event::WorldEvent;
use oasis7_agent_api::world_resource::{ChainResourceDelta, ChainResourceManifest};

/// Policy for how many snapshots to retain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotRetentionPolicy {
    pub max_snapshots: usize,
}

impl Default for SnapshotRetentionPolicy {
    fn default() -> Self {
        Self { max_snapshots: 10 }
    }
}

/// A record of a saved snapshot for catalog purposes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotRecord {
    pub snapshot_hash: String,
    pub journal_len: usize,
    pub created_at: WorldTime,
    pub manifest_hash: String,
}

/// Catalog of all recorded snapshots with retention policy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SnapshotCatalog {
    pub records: Vec<SnapshotRecord>,
    pub retention: SnapshotRetentionPolicy,
}

/// A complete snapshot of the world state at a point in time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub snapshot_catalog: SnapshotCatalog,
    pub manifest: Manifest,
    /// Additive durable cognition projection.  `default` keeps snapshots
    /// written before the cognition protocol readable while making the
    /// compatibility state explicit on the next save.
    #[serde(default = "default_cognition_persistence_projection")]
    pub cognition: serde_json::Value,
    #[serde(default)]
    pub chain_resource_manifest: ChainResourceManifest,
    #[serde(default)]
    pub latest_chain_resource_delta: Option<ChainResourceDelta>,
    #[serde(default)]
    pub module_registry: ModuleRegistry,
    #[serde(default)]
    pub module_artifacts: BTreeSet<String>,
    /// Artifact bytes are part of the canonical snapshot payload.  The
    /// on-disk module store remains a convenient hot cache, but recovery must
    /// never combine an historical state snapshot with a newer cache.
    #[serde(default)]
    pub module_artifact_bytes: BTreeMap<String, Vec<u8>>,
    #[serde(default = "module_limits_unbounded")]
    pub module_limits_max: ModuleLimits,
    pub state: WorldState,
    pub journal_len: usize,
    pub last_event_id: WorldEventId,
    /// Canonical commitment to the journal prefix represented by this
    /// checkpoint.  Older snapshots may omit it and are accepted only for
    /// compatibility; newly written checkpoints always include it.
    #[serde(default)]
    pub journal_commitment: String,
    #[serde(default)]
    pub event_id_era: u64,
    pub next_action_id: ActionId,
    #[serde(default)]
    pub action_id_era: u64,
    pub next_intent_id: IntentSeq,
    #[serde(default)]
    pub intent_id_era: u64,
    pub next_proposal_id: ProposalId,
    #[serde(default)]
    pub proposal_id_era: u64,
    pub pending_actions: Vec<ActionEnvelope>,
    pub pending_effects: Vec<EffectIntent>,
    pub inflight_effects: BTreeMap<String, EffectIntent>,
    #[serde(default)]
    pub module_tick_schedule: BTreeMap<String, WorldTime>,
    #[serde(default)]
    pub module_tick_routing_metrics: ModuleTickRoutingDeterministicSnapshot,
    pub capabilities: BTreeMap<String, CapabilityGrant>,
    /// Versioned trusted-module authorization state.  All fields default to
    /// empty for snapshots written before CapabilityGrantV2 existed.
    #[serde(default)]
    pub capability_grants_v2: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub capability_revocation_state: CapabilityRevocationState,
    #[serde(default)]
    pub capability_nonce_records: BTreeMap<String, CapabilityAuthorizationNonceRecord>,
    #[serde(default)]
    pub capability_authorization_receipts: BTreeMap<String, CapabilityAuthorizationAuditReceipt>,
    #[serde(default)]
    pub capability_invocation_contexts: BTreeMap<String, CapabilityInvocationContext>,
    #[serde(default)]
    pub capability_authorization_root: String,
    #[serde(default)]
    pub capability_budget_accounts: BTreeMap<String, CapabilityBudgetAccount>,
    #[serde(default)]
    pub capability_effect_receipt_links: BTreeMap<String, CapabilityEffectReceiptLink>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub durable_effect_outbox: BTreeMap<
        crate::durable_effect_outbox::DurableEffectOutboxKeyV1,
        crate::durable_effect_outbox::DurableEffectOutboxRecordV1,
    >,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub escrow_holds: BTreeMap<
        crate::institution_escrow::EscrowHoldKeyV1,
        crate::institution_escrow::EscrowSlotRecordV1,
    >,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sc32_pilot_activation: Option<crate::institution_escrow::GovernedSc32PilotActivationV1>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub institution_execution_receipts: BTreeMap<
        crate::institution_escrow::CommandOperationKeyV1,
        crate::institution_escrow::InstitutionExecutionReceiptV1,
    >,
    pub policies: PolicySet,
    #[serde(deserialize_with = "deserialize_btreemap_u64_keys")]
    pub proposals: BTreeMap<ProposalId, Proposal>,
    pub scheduler_cursor: Option<String>,
    #[serde(default)]
    pub runtime_memory_limits: WorldRuntimeMemoryLimits,
    #[serde(default)]
    pub runtime_backpressure_stats: WorldRuntimeBackpressureStats,
    #[serde(default)]
    pub tick_consensus_records: Vec<TickConsensusRecord>,
    #[serde(default)]
    pub tick_consensus_total_record_count: u64,
    #[serde(default)]
    pub tick_consensus_archived_record_count: u64,
    #[serde(default)]
    pub tick_consensus_hot_from_tick: Option<WorldTime>,
    #[serde(default)]
    pub tick_consensus_hot_to_tick: Option<WorldTime>,
    #[serde(default = "default_tick_consensus_authority_source")]
    pub tick_consensus_authority_source: String,
    #[serde(default)]
    pub tick_consensus_rejection_audit_events: Vec<TickConsensusRejectionAuditEvent>,
    #[serde(default)]
    pub governance_execution_policy: GovernanceExecutionPolicy,
    #[serde(default)]
    pub governance_finality_epoch_snapshots: BTreeMap<u64, GovernanceFinalityEpochSnapshot>,
    #[serde(default)]
    pub governance_emergency_brake_until_tick: Option<WorldTime>,
    #[serde(default, deserialize_with = "deserialize_btreemap_u64_keys")]
    pub governance_identity_penalties: BTreeMap<u64, GovernanceIdentityPenaltyRecord>,
    #[serde(default = "default_next_governance_identity_penalty_id")]
    pub next_governance_identity_penalty_id: u64,
    #[serde(default)]
    pub rollback_authority_registry: RollbackAuthorityRegistry,
    #[serde(default)]
    pub consumed_rollback_nonces: BTreeSet<String>,
    #[serde(default)]
    pub rollback_nonce_outcomes: BTreeMap<String, RollbackNonceOutcome>,
}

fn module_limits_unbounded() -> ModuleLimits {
    ModuleLimits::unbounded()
}

fn default_next_governance_identity_penalty_id() -> u64 {
    1
}

fn default_tick_consensus_authority_source() -> String {
    super::consensus::DEFAULT_TICK_CONSENSUS_AUTHORITY_SOURCE.to_string()
}

impl Snapshot {
    pub fn to_json(&self) -> Result<String, WorldError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn from_json(input: &str) -> Result<Self, WorldError> {
        Ok(serde_json::from_str(input)?)
    }

    pub fn save_json(&self, path: impl AsRef<Path>) -> Result<(), WorldError> {
        crate::codec::snapshot_save_json(self, path.as_ref())
    }

    pub fn load_json(path: impl AsRef<Path>) -> Result<Self, WorldError> {
        crate::codec::snapshot_load_json(path.as_ref())
    }
}

pub use oasis7_world_state_records::rollback_records::{
    RollbackApprovalSignature, RollbackAuthorityRecord, RollbackAuthorityRegistry,
    RollbackAuthorityRole, RollbackAuthorizationEnvelope, RollbackCompensationCaseRef,
    RollbackCompensationState, RollbackDispositionStatus, RollbackEvent, RollbackEventDisposition,
    RollbackIntent, RollbackNonceOutcome, RollbackOutcomeRecoveryMetadata, RollbackReadiness,
    RollbackReadinessEvidence, RollbackReceiptProjection, RollbackSourceEventIdentity,
    SnapshotMeta,
};

/// The journal containing all world events since the last snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Journal {
    pub events: Vec<WorldEvent>,
}

impl Journal {
    pub fn new() -> Self {
        Self { events: Vec::new() }
    }

    pub fn append(&mut self, event: WorldEvent) {
        self.events.push(event);
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Return the canonical commitment for this journal's event sequence.
    ///
    /// Snapshots use the commitment of their represented journal prefix, so
    /// callers that intentionally replace that prefix can recompute the
    /// commitment without duplicating the hashing convention.
    pub fn commitment(&self) -> Result<String, WorldError> {
        super::util::hash_json(&self.events)
    }

    pub fn to_json(&self) -> Result<String, WorldError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn from_json(input: &str) -> Result<Self, WorldError> {
        Ok(serde_json::from_str(input)?)
    }

    pub fn save_json(&self, path: impl AsRef<Path>) -> Result<(), WorldError> {
        crate::codec::journal_save_json(self, path.as_ref())
    }

    pub fn load_json(path: impl AsRef<Path>) -> Result<Self, WorldError> {
        crate::codec::journal_load_json(path.as_ref())
    }
}

impl Default for Journal {
    fn default() -> Self {
        Self::new()
    }
}
