//! The World struct - core runtime implementation.
mod host_reads;
pub use host_reads::{JournalEventPosition, RecipeExecutionReadiness};

mod actions;
pub(crate) mod control_prepare;
pub(crate) use oasis7_world_state::world::{
    agent_claim_economic_publication, agent_claim_light_lifecycle_publication,
    agent_claim_terminal_publication, alliance_war_publication, economic_contract_publication,
    economy_data_publication, governance_meta_publication,
    main_token_governance_monetary_publication, main_token_monetary_publication,
    main_token_restricted_claim_publication, node_points_settlement_publication,
    power_redemption_publication, starter_oc_claim_publication,
};
mod agent_claims;
pub(crate) mod agent_delegation;
mod agent_intent;
mod provider_outcome;
mod source_compiler;
pub use provider_outcome::AgentIntentReference;
mod execution_identity;
#[cfg(test)]
pub(crate) use agent_intent::derive_agent_chat_request_digest;
pub use execution_identity::WorldExecutionStateIdentity;
pub(crate) mod agent_intent_publication;
mod agent_intent_terminal;
pub use agent_intent::{AgentIntentProviderFailureDisposition, AgentIntentRecordOutcome};
mod audit;
mod base_layer;
mod body;
mod bootstrap_gameplay;
mod bootstrap_power;
pub use crate::domains::industrial;
pub use industrial::{
    BatchPreset, BuiltinFactoryStartPreview, BuiltinRecipeDownstreamAffordability,
    BuiltinRecipePresetOptionQuote, BuiltinRecipeStartPreview, DIRECT_COLOCATED_QUOTE_PATH_PREFIX,
    FactoryDurabilityStepEvaluation, FactoryDurabilityTier, LogisticsTransferQuote,
    NativeBuiltinFactoryQuote, NativeBuiltinRecipeLiquidityQuote, NativeBuiltinRecipeQuote,
    ProductValidationQuote, ResolvedAgentOwnerV1, build_world_paced_builtin_recipe_plan,
    build_world_preset_builtin_recipe_plan, evaluate_world_downstream_affordability,
    evaluate_world_factory_durability_for_recipe, resolve_world_liquidity_preset_pacing_params,
    resolve_world_recipe_pacing_params,
};
pub(crate) use industrial::{
    bootstrap_economy, economy, economy_product_validation, factory_build_admission,
    factory_service_admission, industrial_control, industrial_factory_decision,
    industrial_product_decision, industrial_recipe_decision, logistics,
    material_transfer_admission, recipe_schedule_admission,
};
mod native_resource_basis;
pub use native_resource_basis::*;
pub(crate) mod capability_authorization;
mod capability_authorization_admin;
mod capability_authorization_command;
pub use capability_authorization_command::TrustedCommandFreeGateOutcome;
pub(crate) mod capability_authorization_command_stage;
pub(crate) mod capability_authorization_events;
pub(crate) mod capability_authorization_publication;
pub(crate) mod capability_authorization_state;
pub use crate::domains::capability_authz;
pub use capability_authz::WorldOwnerBudgetQuoteRequestV1;
mod provider_terminal_authority;
pub(crate) mod session_delegation;
// dark: #8600
#[cfg(test)]
mod session_delegation_tests;
pub(crate) mod stage_s1_paid_gameplay;
pub use provider_terminal_authority::ProviderCapabilityAvailability;
#[cfg(any(test, feature = "test_tier_required", feature = "test-support"))]
mod capability_test_fixture;
mod claim_acquisition_admission;
pub(crate) use oasis7_runtime_kernel::world::claim_due_decision;
mod claim_release_admission;
mod cognition_command;
pub(crate) use oasis7_runtime_kernel::world::cognition_economy;
mod cognition_expiry;
mod cognition_feedback;
mod cognition_gpd;
mod cognition_lifecycle_event;
mod cognition_orchestration;
mod cognition_persistence;
mod cognition_persistence_validation;
mod data_permission_admission;
pub(crate) use oasis7_runtime_kernel::world::gameplay_crisis_admission;
pub(crate) use oasis7_runtime_kernel::world::gameplay_policy_admission;
pub(in crate::world) use oasis7_runtime_paged_domain_steps::world::paid_cognition_json_image as paid_json_image;
pub(crate) use oasis7_runtime_paged_domain_steps::world::paid_diagnostic;
// dark: #8600
#[allow(dead_code)]
mod paid_rule_preparation;
// dark: #8600
pub mod durable_effect_outbox;
mod effect_publication;
pub mod institution_exemplar;
pub use durable_effect_outbox::{
    DurableOutboxDispatchReportV1, DurableOutboxGenerationRecoveryOutcomeV1,
    DurableOutboxSubmitOutcomeV1,
};
pub use institution_exemplar::InstitutionCommandOutcomeV1;
// dark: #8600 — ordinary Tick paid Rule worker integration.
#[allow(dead_code)]
mod paid_rule_worker;
// keep(dead_code): cross-target Linux wasmtime capability-gated RulePlan budget accounting
#[allow(dead_code)]
mod paid_rule_budget_scope;
// The sole paged Effects owner consumes this private stage.
pub(crate) mod effect_event_stage;
#[cfg(all(test, feature = "test_tier_full"))]
mod effect_publication_transaction_regressions;
mod effects;
pub(crate) mod event_processing;
mod formal_execution_tick;
mod formal_retention;
mod formal_tick_consensus;
pub use formal_tick_consensus::FormalTickConsensusArchivePlanV1;
mod formal_retention_candidate_restore;
mod formal_retention_tick;
mod formal_retention_tick_reads;
mod rolling_sequence;
mod runtime_support;
pub use formal_retention::FormalWorldRetentionPlanV1;
pub(crate) use oasis7_runtime_kernel::world::threat_heatmap;
#[cfg(all(test, feature = "test_tier_full"))]
use oasis7_wasm_router::PreparedSubscription;
use runtime_support::PreparedSubscriptionCacheEntry;
pub(crate) use runtime_support::SharedFormalHistoryReader;
mod activation_evidence;
mod gameplay_layer;
mod gameplay_loop;
pub(crate) mod governance;
pub(crate) use crate::domains::institutions::{
    governance_authorization, governance_proposal_transition, governance_publication,
    governance_registry_publication,
};
mod governance_bft_parent;
mod governance_bootstrap_finality_key_rotation;
mod governance_finality_key_rotation;
mod governance_history;
mod governance_history_snapshot;
#[cfg(all(test, feature = "test_tier_full"))]
mod governance_proposal_status_publication_transaction_regressions;
pub use governance_history_snapshot::publications::{
    Limits as ManifestHistoryLimits, Publication as ManifestPublication,
    Publications as ManifestPublications, collect as collect_manifest_publications,
};
pub use governance_history_snapshot::{
    GovernanceHistoryVerificationError, VerifiedGovernanceHistorySnapshot,
};
#[cfg(test)]
pub(crate) mod formal_parent_test_support;
#[cfg(test)]
pub(crate) mod governance_authorization_test_support;
#[cfg(all(test, feature = "test_tier_full"))]
mod governance_registry_publication_transaction_regressions;
#[cfg(test)]
mod governed_module_lifecycle_transaction_regressions;
#[cfg(all(test, feature = "test_tier_full"))]
mod module_artifact_deployment_transaction_regressions;
#[cfg(all(test, feature = "test_tier_full"))]
mod module_artifact_retirement_transaction_regressions;
#[cfg(all(test, feature = "test_tier_full"))]
mod module_change_batch_transaction_regressions;
#[cfg(all(test, feature = "test_tier_full"))]
mod module_instance_publication_transaction_regressions;
#[cfg(all(test, feature = "test_tier_full"))]
mod module_marketplace_transaction_regressions;
#[cfg(all(test, feature = "test_tier_full"))]
mod module_metadata_publication_transaction_regressions;
#[cfg(all(test, feature = "test_tier_full"))]
mod module_output_publication_transaction_regressions;
#[cfg(test)]
mod module_release_publication_transaction_regressions;
#[cfg(all(test, feature = "test_tier_full"))]
mod module_release_review_publication_transaction_regressions;
#[cfg(all(test, feature = "test_tier_full"))]
mod module_store_load_transaction_regressions;
#[cfg(all(test, feature = "test_tier_full"))]
mod module_visual_publication_transaction_regressions;
#[cfg(all(test, feature = "test_tier_full"))]
mod power_publication_transaction_regressions;
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "prepared_base_head_transaction_regressions.rs"]
mod prepared_base_head_transaction_regressions;
pub use crate::domains::institutions::WarDeclarationQuote;
pub(crate) use crate::domains::institutions::{
    economic_contract_admission, economic_contract_settlement, gameplay_alliance_admission,
    gameplay_meta_admission, gameplay_proposal_admission, gameplay_vote_admission,
    war_declaration_admission,
};
pub(crate) use crate::domains::module_lifecycle::{
    module_artifact_retirement, module_release_publication,
};
pub use crate::domains::monetary::{MarketQuoteDecisionPreview, MarketQuoteSupplyDelta};
pub(crate) use oasis7_runtime_kernel::world::war_settlement;
mod defaults;
mod local_test_provider_bootstrap;
mod module_actions;
mod module_routing_runtime;
mod module_runtime;
pub(crate) use oasis7_runtime_kernel::world::module_runtime_labels;
mod module_runtime_metering;
mod module_runtime_publication;
mod module_tick_runtime;
mod observer_identity;
mod operability_release_gate;
mod persistence;
pub(crate) mod prepared_base_head;
mod provider_backed_bootstrap;
pub use persistence::{
    AuthoritativeRecoveryCommitError, AuthoritativeRecoveryCommitStatus,
    CommittedAuthoritativeRecoveryGeneration,
};
#[cfg(not(target_arch = "wasm32"))]
pub use persistence::{ObserverLoadControl, ObserverLoadError, ObserverReadLimits};
mod policy;
#[allow(unused_imports)]
pub(crate) use oasis7_runtime_kernel::world::product_stack_admission;
mod release_manifest;
mod resources;
mod rollback;
pub use rollback::{rollback_affected_census_digest, rollback_journal_commitment};
pub mod governed_rule_plan_binding;
pub(crate) use oasis7_runtime_kernel::world::movement_plan;
pub(crate) use oasis7_runtime_paged_plan::world::rule_plan_activation_history;
mod rule_plan_candidate;
mod rule_plan_compile_candidate;
pub use governed_rule_plan_binding::*;
mod factory_wear_cutover;
mod rules;
mod scheduling;
mod snapshot;
pub(crate) use oasis7_runtime_kernel::world::starter_claim_admission;
mod action_execution_pipeline;
mod step;
pub(crate) mod step_staged_clock;
pub(crate) mod step_staged_driver;
#[cfg(test)]
mod step_staged_shared;
pub(crate) mod task_terminal_v2;
mod tick_consensus;
mod tick_consensus_state_root;
#[cfg(any(test, feature = "test-support"))]
mod tick_consensus_test_support;
pub(crate) mod transition;
mod world_service;
pub use cognition_economy::{
    COGNITION_ECONOMY_SCHEMA_VERSION, COGNITION_FIXED_UNIT_EXPERIMENTAL_POLICY_REVISION,
    COGNITION_LEASE_SCHEMA_VERSION, COGNITION_PROVISIONING_EVENT_SCHEMA_VERSION,
    COGNITION_PROVISIONING_RECEIPT_SCHEMA_VERSION, COGNITION_PROVISIONING_SCHEMA_VERSION,
    COGNITION_RECEIPT_SCHEMA_VERSION, COGNITION_RESOURCE_VERSION_V1, CognitionEconomyError,
    CognitionEconomyEventV1, CognitionEconomyIdempotencyRecordV1,
    CognitionEconomyOperationRecordV1, CognitionEconomyStateV1, CognitionEconomyV1, CognitionLease,
    CognitionLeaseQuoteV1, CognitionLeaseRequestV1, CognitionLeaseStatusV1, CognitionLeaseV1,
    CognitionProvisioningEventV1, CognitionProvisioningReceiptV1, CognitionProvisioningRecordV1,
    CognitionProvisioningRequestV1, CognitionQuoteV1, CognitionReceipt, CognitionReceiptV1,
    CognitionResourceBalanceV1,
};
pub use local_test_provider_bootstrap::{
    LOCAL_TEST_PROVIDER_GRANT_RENEWAL_THRESHOLD_TICKS, LOCAL_TEST_PROVIDER_GRANT_TTL_TICKS,
    LocalTestProviderAuthorityConfig, LocalTestProviderAuthorityMode, LocalTestProviderGrantStatus,
    LocalTestProviderModuleArtifact, LocalTestProviderProvisioning, LocalTestProviderSessionMode,
};
pub use provider_backed_bootstrap::ProviderBackedBootstrapAuthorityV1;
pub use transition::{
    BorrowedWorldView, DurableCommitConfirmation, ExecutionTransaction, PreparedCommit,
    PreparedStagedCommit, RootInstallContext, StagedRootTransaction, StagedSubtransactionSavepoint,
    StagedTransition, SubsystemDelta, TransitionBaseHead, TransitionBuffer, TransitionCommitError,
    TransitionContext, TransitionKernelEntriesView, TransitionKernelState, TransitionKernelView,
    TransitionPrepareError, TransitionReject, TransitionRollbackError, TransitionSavepoint,
};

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
    GovernanceExecutionPolicy, GovernanceFinalityEpochSnapshot, GovernanceFinalitySignerRegistry,
    GovernanceIdentityPenaltyMonitorStats, GovernanceIdentityPenaltyRecord,
    GovernanceMainTokenControllerRegistry, GovernanceValidatorAdmissionRecord, Proposal,
};
use super::main_token::main_token_account_id_from_node_public_key;
use super::manifest::Manifest;
use super::modules::{ModuleCache, ModuleLimits, ModuleRegistry};
use super::policy::PolicySet;
use super::signer::ReceiptSigner;
use super::snapshot::{Journal, SnapshotCatalog};
use super::state::WorldState;
use super::types::{ActionId, IntentSeq, ProposalId, WorldEventId, WorldTime};
#[cfg(all(test, feature = "wasmtime", feature = "test_tier_full"))]
pub(crate) use bootstrap_economy::m4_bootstrap_module_ids;
pub use bootstrap_power::M1ScenarioBootstrapConfig;
use module_tick_runtime::ModuleTickRoutingMetrics;
pub use module_tick_runtime::{
    ModuleTickRoutingDeterministicSnapshot, ModuleTickRoutingDurationBuckets,
    ModuleTickRoutingMetricsSnapshot,
};
use oasis7_agent_api::world_entity::ModuleVisualEntity;
use oasis7_agent_api::world_resource::{ChainResourceDelta, ChainResourceManifest};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::{cell::RefCell, path::PathBuf, sync::Arc};

pub(super) const BUILTIN_MODULE_SIGNER_NODE_ID: &str = "builtin.module.release.signer";
pub(super) const BUILTIN_MODULE_SIGNER_PUBLIC_KEY_HEX: &str =
    "4b97aa20b3abd613401d4f5778eab8b6c019bd2ea912d1ce2234868536389ebb";
#[cfg(any(
    test,
    feature = "test-support",
    feature = "test_tier_required",
    feature = "test_tier_full"
))]
pub(super) const TEST_MODULE_SIGNER_NODE_ID: &str = "test.module.release.signer";

#[cfg(any(
    test,
    feature = "test-support",
    feature = "test_tier_required",
    feature = "test_tier_full"
))]
use runtime_support::test_module_signer_public_key_hex;

fn default_next_governance_identity_penalty_id() -> u64 {
    1
}

fn default_tick_consensus_authority_source() -> String {
    BUILTIN_MODULE_SIGNER_NODE_ID.to_string()
}

pub use oasis7_world_state::world::runtime_values::*;

pub use crate::domains::industrial::LogisticsSlaMetrics;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseSecurityPolicy {
    #[serde(default = "default_allow_builtin_manifest_fallback")]
    pub allow_builtin_manifest_fallback: bool,
    #[serde(default = "default_allow_identity_hash_signature")]
    pub allow_identity_hash_signature: bool,
    #[serde(default = "default_allow_local_finality_signing")]
    pub allow_local_finality_signing: bool,
    #[serde(default = "default_allow_runtime_source_compile")]
    pub allow_runtime_source_compile: bool,
}

impl ReleaseSecurityPolicy {
    pub fn production_hardened() -> Self {
        Self {
            allow_builtin_manifest_fallback: false,
            allow_identity_hash_signature: false,
            allow_local_finality_signing: false,
            allow_runtime_source_compile: false,
        }
    }

    pub fn is_production_hardened(&self) -> bool {
        !self.allow_builtin_manifest_fallback
            && !self.allow_identity_hash_signature
            && !self.allow_local_finality_signing
            && !self.allow_runtime_source_compile
    }
}

impl Default for ReleaseSecurityPolicy {
    fn default() -> Self {
        Self {
            allow_builtin_manifest_fallback: default_allow_builtin_manifest_fallback(),
            allow_identity_hash_signature: default_allow_identity_hash_signature(),
            allow_local_finality_signing: default_allow_local_finality_signing(),
            allow_runtime_source_compile: default_allow_runtime_source_compile(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct BuiltinReleaseManifestEntry {
    #[serde(default)]
    pub hash_tokens: Vec<String>,
    #[serde(default)]
    pub artifact_identities: BTreeMap<String, crate::ModuleArtifactIdentity>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct BuiltinReleaseManifestState {
    #[serde(default)]
    pub module_sets: BTreeMap<String, BTreeMap<String, BuiltinReleaseManifestEntry>>,
}

fn default_allow_builtin_manifest_fallback() -> bool {
    true
}

fn default_allow_identity_hash_signature() -> bool {
    true
}

fn default_allow_local_finality_signing() -> bool {
    true
}

fn default_allow_runtime_source_compile() -> bool {
    true
}

/// The main World runtime that orchestrates the simulation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct World {
    #[serde(skip)]
    source_compiler: super::module_source_compiler::RuntimeSourceCompiler,
    pub(crate) manifest: Manifest,
    #[serde(default = "super::cognition_recovery::default_cognition_persistence_projection")]
    pub(crate) cognition: JsonValue,
    pub(crate) module_registry: ModuleRegistry,
    pub(crate) module_artifacts: BTreeSet<String>,
    #[serde(skip)]
    pub(crate) module_artifact_bytes: BTreeMap<String, Arc<[u8]>>,
    #[serde(skip)]
    pub(crate) module_cache: ModuleCache,
    #[serde(skip)]
    pub(crate) prepared_subscription_cache: BTreeMap<String, PreparedSubscriptionCacheEntry>,
    module_limits_max: ModuleLimits,
    snapshot_catalog: SnapshotCatalog,
    #[serde(default)]
    chain_resource_manifest: ChainResourceManifest,
    #[serde(default)]
    latest_chain_resource_delta: Option<ChainResourceDelta>,
    pub(crate) state: WorldState,
    /// Process-local authenticated CAS access. It is intentionally absent from
    /// snapshots and survives only in-memory World clones.
    #[serde(skip, default)]
    pub(crate) formal_history_reader: Option<formal_retention::AttachedFormalHistory>,
    /// Process-local BFT parent and execution phase, rebuilt from the driver's
    /// independently verified cursor; never restored from a Snapshot.
    /// Heap allocation bounds World construction and clone stack frames.
    #[serde(skip, default)]
    pub(crate) bft_governance_parent: Option<Box<governance_bft_parent::BftGovernanceParentV2>>,
    /// Process-local verified ActiveRuleBinding capability token, re-verified
    /// against `self.manifest` on every tick and cleared on manifest change.
    #[serde(skip, default)]
    pub(crate) active_rule_binding: Option<Arc<ActiveRuleBinding>>,
    pub(crate) journal: Journal,
    pub(crate) next_event_id: WorldEventId,
    #[serde(default)]
    pub(crate) next_event_id_era: u64,
    pub(crate) next_action_id: ActionId,
    #[serde(default)]
    pub(crate) next_action_id_era: u64,
    next_intent_id: IntentSeq,
    #[serde(default)]
    next_intent_id_era: u64,
    next_proposal_id: ProposalId,
    #[serde(default)]
    next_proposal_id_era: u64,
    pending_actions: VecDeque<ActionEnvelope>,
    pending_effects: VecDeque<EffectIntent>,
    inflight_effects: BTreeMap<String, EffectIntent>,
    #[serde(default)]
    pub(crate) module_tick_schedule: BTreeMap<String, u64>,
    #[serde(default)]
    module_tick_routing_metrics: ModuleTickRoutingMetrics,
    capabilities: BTreeMap<String, CapabilityGrant>,
    /// Immutable v2 grant bodies keyed by stable grant id.  The ABI owns the
    /// typed wire DTO; JSON here keeps snapshots forward-compatible with ABI
    /// additions while retaining the exact values used for authorization.
    #[serde(default)]
    pub(crate) capability_grants_v2: BTreeMap<String, JsonValue>,
    #[serde(default)]
    pub(crate) capability_revocation_state: CapabilityRevocationState,
    #[serde(default)]
    pub(crate) capability_nonce_records: BTreeMap<String, CapabilityAuthorizationNonceRecord>,
    #[serde(default)]
    pub(crate) capability_authorization_receipts:
        BTreeMap<String, CapabilityAuthorizationAuditReceipt>,
    #[serde(default)]
    pub(crate) capability_invocation_contexts: BTreeMap<String, CapabilityInvocationContext>,
    #[serde(default)]
    pub(crate) capability_authorization_root: String,
    #[serde(default)]
    pub(crate) capability_budget_accounts: BTreeMap<String, CapabilityBudgetAccount>,
    /// Pending provider receipt association for module effects.  This remains
    /// durable across restart and is resolved only by an actual receipt.
    #[serde(default)]
    capability_effect_receipt_links: BTreeMap<String, CapabilityEffectReceiptLink>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) durable_effect_outbox:
        BTreeMap<super::DurableEffectOutboxKeyV1, super::DurableEffectOutboxRecordV1>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) escrow_holds: BTreeMap<super::EscrowHoldKeyV1, super::EscrowSlotRecordV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sc32_pilot_activation: Option<super::GovernedSc32PilotActivationV1>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) institution_execution_receipts:
        BTreeMap<super::CommandOperationKeyV1, super::InstitutionExecutionReceiptV1>,
    pub(crate) policies: PolicySet,
    pub(crate) proposals: BTreeMap<ProposalId, Proposal>,
    scheduler_cursor: Option<String>,
    #[serde(skip)]
    receipt_signer: Option<ReceiptSigner>,
    #[serde(skip, default)]
    pub(crate) persistence_dir: RefCell<Option<PathBuf>>,
    #[serde(skip, default)]
    pub(crate) status_unknown_fenced_reason: Option<String>,
    #[serde(default)]
    pub(crate) runtime_memory_limits: WorldRuntimeMemoryLimits,
    #[serde(default)]
    pub(crate) runtime_backpressure_stats: WorldRuntimeBackpressureStats,
    #[serde(default)]
    pub(crate) logistics_sla_metrics: LogisticsSlaMetrics,
    #[serde(default)]
    threat_heatmap: BTreeMap<String, i64>,
    #[serde(default)]
    tick_consensus_records: Vec<TickConsensusRecord>,
    #[serde(skip)]
    formal_archived_tick_consensus_count: u64,
    #[serde(skip)]
    formal_execution_tick: Option<(super::RuntimeCommittedTickContext, bool)>,
    #[serde(skip)]
    pub(crate) governance_replaying: bool,
    #[serde(default = "default_tick_consensus_authority_source")]
    tick_consensus_authority_source: String,
    #[serde(default)]
    tick_consensus_rejection_audit_events: Vec<TickConsensusRejectionAuditEvent>,
    #[serde(default)]
    pub(crate) governance_execution_policy: GovernanceExecutionPolicy,
    #[serde(default)]
    governance_finality_epoch_snapshots: BTreeMap<u64, GovernanceFinalityEpochSnapshot>,
    #[serde(default)]
    pub(crate) governance_emergency_brake_until_tick: Option<WorldTime>,
    #[serde(default)]
    pub(crate) governance_identity_penalties: BTreeMap<u64, GovernanceIdentityPenaltyRecord>,
    #[serde(default = "default_next_governance_identity_penalty_id")]
    pub(crate) next_governance_identity_penalty_id: u64,
    #[serde(default)]
    builtin_release_manifest: BuiltinReleaseManifestState,
    #[serde(default)]
    release_security_policy: ReleaseSecurityPolicy,
    #[serde(skip, default)]
    pub(crate) devlocal_participant_authority: Option<DevLocalParticipantAuthority>,
    #[serde(default)]
    rollback_authority_registry: super::RollbackAuthorityRegistry,
    #[serde(default)]
    consumed_rollback_nonces: BTreeSet<String>,
    rollback_nonce_outcomes: BTreeMap<String, super::RollbackNonceOutcome>,
    #[cfg(test)]
    fail_next_append_after_reducer: bool,
    #[cfg(test)]
    fail_next_append_after_publication_prepare: bool,
    #[cfg(test)]
    fail_append_after_publication_prepare_countdown: Option<usize>,
}

impl World {
    pub fn new() -> Self {
        Self::new_with_state(WorldState::default())
    }

    pub fn new_with_release_security_policy(policy: ReleaseSecurityPolicy) -> Self {
        Self::new().with_release_security_policy(policy)
    }

    pub fn new_production_hardened() -> Self {
        Self::new_with_release_security_policy(ReleaseSecurityPolicy::production_hardened())
    }

    pub fn new_production_hardened_with_cognition_binding(
        world_id: impl Into<String>,
        branch_id: impl Into<String>,
        finality_epoch: u64,
        finality_block_hash: Option<String>,
        finality_status: impl Into<String>,
        reorg_epoch: u64,
    ) -> Result<Self, WorldError> {
        let mut world = Self::new_production_hardened();
        world.bind_cognition_runtime(
            world_id,
            branch_id,
            finality_epoch,
            finality_block_hash,
            finality_status,
            reorg_epoch,
        )?;
        Ok(world)
    }

    pub fn new_with_state(state: WorldState) -> Self {
        Self::assemble_with_state(state, true)
    }

    // A persisted state's identities belong to its sealed Tick commitment.
    // Keep existing compatibility hydration, but never add a fixture identity
    // just because the reader binary enables test support.
    fn new_with_state_for_restore(state: WorldState) -> Self {
        Self::assemble_with_state(state, false)
    }

    fn assemble_with_state(mut state: WorldState, fresh_fixture_identity: bool) -> Self {
        let _ = fresh_fixture_identity;
        state.migrate_compat_material_ledgers();
        state
            .node_identity_bindings
            .entry(BUILTIN_MODULE_SIGNER_NODE_ID.to_string())
            .or_insert_with(|| BUILTIN_MODULE_SIGNER_PUBLIC_KEY_HEX.to_string());
        if let Some(registry) = state.governance_finality_signer_registry.clone() {
            for (node_id, public_key_hex) in registry.signer_bindings {
                state
                    .node_identity_bindings
                    .entry(node_id)
                    .or_insert(public_key_hex);
            }
        }
        for record in state.governance_validator_admissions.values() {
            if record.node_id.trim().is_empty()
                || record.finality_signer_public_key.trim().is_empty()
            {
                continue;
            }
            state
                .node_identity_bindings
                .entry(record.node_id.clone())
                .or_insert(record.finality_signer_public_key.clone());
            state
                .node_main_token_account_bindings
                .entry(record.node_id.clone())
                .or_insert_with(|| {
                    main_token_account_id_from_node_public_key(
                        record.finality_signer_public_key.as_str(),
                    )
                });
        }
        #[cfg(any(
            test,
            feature = "test-support",
            feature = "test_tier_required",
            feature = "test_tier_full"
        ))]
        if fresh_fixture_identity {
            state
                .node_identity_bindings
                .entry(TEST_MODULE_SIGNER_NODE_ID.to_string())
                .or_insert_with(test_module_signer_public_key_hex);
        }
        if state.governance_finality_signer_registry.is_none() {
            for (node_id, public_key_hex) in
                governance::local_governance_finality_signer_public_keys()
            {
                state
                    .node_identity_bindings
                    .entry(node_id)
                    .or_insert(public_key_hex);
            }
        }
        let mut world = Self {
            source_compiler: super::module_source_compiler::RuntimeSourceCompiler::default(),
            manifest: Manifest::default(),
            cognition: default_cognition_persistence_projection(),
            module_registry: ModuleRegistry::default(),
            module_artifacts: BTreeSet::new(),
            module_artifact_bytes: BTreeMap::new(),
            module_cache: ModuleCache::default(),
            prepared_subscription_cache: BTreeMap::new(),
            module_limits_max: ModuleLimits::unbounded(),
            snapshot_catalog: SnapshotCatalog::default(),
            chain_resource_manifest: ChainResourceManifest::default(),
            latest_chain_resource_delta: None,
            state,
            formal_history_reader: None,
            bft_governance_parent: None,
            active_rule_binding: None,
            journal: Journal::new(),
            next_event_id: 1,
            next_event_id_era: 0,
            next_action_id: 1,
            next_action_id_era: 0,
            next_intent_id: 1,
            next_intent_id_era: 0,
            next_proposal_id: 1,
            next_proposal_id_era: 0,
            pending_actions: VecDeque::new(),
            pending_effects: VecDeque::new(),
            inflight_effects: BTreeMap::new(),
            module_tick_schedule: BTreeMap::new(),
            module_tick_routing_metrics: ModuleTickRoutingMetrics::default(),
            capabilities: BTreeMap::new(),
            capability_grants_v2: BTreeMap::new(),
            capability_revocation_state: CapabilityRevocationState::default(),
            capability_nonce_records: BTreeMap::new(),
            capability_authorization_receipts: BTreeMap::new(),
            capability_invocation_contexts: BTreeMap::new(),
            capability_authorization_root: String::new(),
            capability_budget_accounts: BTreeMap::new(),
            capability_effect_receipt_links: BTreeMap::new(),
            durable_effect_outbox: BTreeMap::new(),
            escrow_holds: BTreeMap::new(),
            sc32_pilot_activation: None,
            institution_execution_receipts: BTreeMap::new(),
            policies: PolicySet::default(),
            proposals: BTreeMap::new(),
            scheduler_cursor: None,
            receipt_signer: None,
            persistence_dir: RefCell::new(None),
            status_unknown_fenced_reason: None,
            runtime_memory_limits: WorldRuntimeMemoryLimits::default(),
            runtime_backpressure_stats: WorldRuntimeBackpressureStats::default(),
            logistics_sla_metrics: LogisticsSlaMetrics::default(),
            threat_heatmap: BTreeMap::new(),
            tick_consensus_records: Vec::new(),
            formal_archived_tick_consensus_count: 0,
            formal_execution_tick: None,
            governance_replaying: false,
            tick_consensus_authority_source: default_tick_consensus_authority_source(),
            tick_consensus_rejection_audit_events: Vec::new(),
            governance_execution_policy: GovernanceExecutionPolicy::default(),
            governance_finality_epoch_snapshots: BTreeMap::new(),
            governance_emergency_brake_until_tick: None,
            governance_identity_penalties: BTreeMap::new(),
            next_governance_identity_penalty_id: default_next_governance_identity_penalty_id(),
            builtin_release_manifest: BuiltinReleaseManifestState::default(),
            release_security_policy: ReleaseSecurityPolicy::default(),
            devlocal_participant_authority: None,
            rollback_authority_registry: super::RollbackAuthorityRegistry::default(),
            consumed_rollback_nonces: BTreeSet::new(),
            rollback_nonce_outcomes: BTreeMap::new(),
            #[cfg(test)]
            fail_next_append_after_reducer: false,
            #[cfg(test)]
            fail_next_append_after_publication_prepare: false,
            #[cfg(test)]
            fail_append_after_publication_prepare_countdown: None,
        };
        world
            .refresh_capability_authorization_root()
            .expect("empty capability authorization root is serializable");
        world
    }

    pub fn with_release_security_policy(mut self, policy: ReleaseSecurityPolicy) -> Self {
        self.release_security_policy = policy;
        self
    }

    pub fn state(&self) -> &WorldState {
        &self.state
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn module_registry(&self) -> &ModuleRegistry {
        &self.module_registry
    }

    pub fn module_limits_max(&self) -> &ModuleLimits {
        &self.module_limits_max
    }

    pub fn module_cache_len(&self) -> usize {
        self.module_cache.len()
    }

    pub fn snapshot_catalog(&self) -> &SnapshotCatalog {
        &self.snapshot_catalog
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    pub fn policies(&self) -> &PolicySet {
        &self.policies
    }

    pub fn capabilities(&self) -> &BTreeMap<String, CapabilityGrant> {
        &self.capabilities
    }

    pub fn capability_grants_v2(&self) -> &BTreeMap<String, JsonValue> {
        &self.capability_grants_v2
    }

    pub fn capability_revocation_state(&self) -> &CapabilityRevocationState {
        &self.capability_revocation_state
    }

    pub fn chain_resource_manifest(&self) -> &ChainResourceManifest {
        &self.chain_resource_manifest
    }

    pub fn capability_nonce_records(
        &self,
    ) -> &BTreeMap<String, CapabilityAuthorizationNonceRecord> {
        &self.capability_nonce_records
    }

    pub fn capability_authorization_receipts(
        &self,
    ) -> &BTreeMap<String, CapabilityAuthorizationAuditReceipt> {
        &self.capability_authorization_receipts
    }

    pub fn capability_invocation_contexts(&self) -> &BTreeMap<String, CapabilityInvocationContext> {
        &self.capability_invocation_contexts
    }

    pub fn capability_authorization_root(&self) -> &str {
        &self.capability_authorization_root
    }

    pub fn capability_budget_accounts(&self) -> &BTreeMap<String, CapabilityBudgetAccount> {
        &self.capability_budget_accounts
    }

    pub fn capability_effect_receipt_links(
        &self,
    ) -> &BTreeMap<String, CapabilityEffectReceiptLink> {
        &self.capability_effect_receipt_links
    }

    pub fn proposals(&self) -> &BTreeMap<ProposalId, Proposal> {
        &self.proposals
    }

    pub fn runtime_backpressure_stats(&self) -> &WorldRuntimeBackpressureStats {
        &self.runtime_backpressure_stats
    }

    pub fn logistics_sla_metrics(&self) -> &LogisticsSlaMetrics {
        &self.logistics_sla_metrics
    }

    pub fn threat_heatmap(&self) -> &BTreeMap<String, i64> {
        &self.threat_heatmap
    }

    pub fn tick_consensus_authority_source(&self) -> &str {
        self.tick_consensus_authority_source.as_str()
    }

    pub fn tick_consensus_rejection_audit_events(&self) -> &[TickConsensusRejectionAuditEvent] {
        self.tick_consensus_rejection_audit_events.as_slice()
    }

    pub fn governance_execution_policy(&self) -> &GovernanceExecutionPolicy {
        &self.governance_execution_policy
    }

    pub fn governance_finality_epoch_snapshots(
        &self,
    ) -> &BTreeMap<u64, GovernanceFinalityEpochSnapshot> {
        &self.governance_finality_epoch_snapshots
    }

    pub fn governance_finality_signer_registry(&self) -> Option<&GovernanceFinalitySignerRegistry> {
        self.state.governance_finality_signer_registry.as_ref()
    }

    pub fn governance_validator_admissions(
        &self,
    ) -> &BTreeMap<String, GovernanceValidatorAdmissionRecord> {
        &self.state.governance_validator_admissions
    }

    pub fn governance_main_token_controller_registry(
        &self,
    ) -> Option<&GovernanceMainTokenControllerRegistry> {
        self.state
            .governance_main_token_controller_registry
            .as_ref()
    }

    pub fn governance_emergency_brake_until_tick(&self) -> Option<WorldTime> {
        self.governance_emergency_brake_until_tick
    }

    pub fn governance_identity_penalties(&self) -> &BTreeMap<u64, GovernanceIdentityPenaltyRecord> {
        &self.governance_identity_penalties
    }

    pub fn governance_identity_penalty_monitor_stats(
        &self,
        high_risk_threshold: i64,
    ) -> GovernanceIdentityPenaltyMonitorStats {
        let mut stats = GovernanceIdentityPenaltyMonitorStats::default();
        for record in self.governance_identity_penalties.values() {
            stats.total_penalties = stats.total_penalties.saturating_add(1);
            if record.status != super::GovernanceIdentityPenaltyStatus::Applied {
                stats.appealed_penalties = stats.appealed_penalties.saturating_add(1);
            }
            if record.status == super::GovernanceIdentityPenaltyStatus::Appealed
                || record.status == super::GovernanceIdentityPenaltyStatus::AppealAccepted
                || record.status == super::GovernanceIdentityPenaltyStatus::AppealRejected
            {
                stats.resolved_appeals = stats.resolved_appeals.saturating_add(u64::from(
                    record.status != super::GovernanceIdentityPenaltyStatus::Appealed,
                ));
                if record.status == super::GovernanceIdentityPenaltyStatus::AppealAccepted {
                    stats.appeal_accepted_penalties =
                        stats.appeal_accepted_penalties.saturating_add(1);
                }
            }
            if record.status == super::GovernanceIdentityPenaltyStatus::Applied
                && record.detection_risk_score >= high_risk_threshold
            {
                stats.high_risk_open_penalties = stats.high_risk_open_penalties.saturating_add(1);
            }
        }
        if stats.resolved_appeals > 0 {
            stats.false_positive_rate_bps = (stats
                .appeal_accepted_penalties
                .saturating_mul(10_000)
                .checked_div(stats.resolved_appeals)
                .unwrap_or_default())
            .min(10_000) as u16;
        }
        stats
    }

    pub fn release_security_policy(&self) -> &ReleaseSecurityPolicy {
        &self.release_security_policy
    }

    pub fn set_release_security_policy(&mut self, policy: ReleaseSecurityPolicy) {
        self.release_security_policy = policy;
    }

    pub fn enable_production_release_policy(&mut self) {
        self.release_security_policy = ReleaseSecurityPolicy::production_hardened();
    }

    #[cfg(test)]
    pub(crate) fn fail_next_append_after_reducer_for_test(&mut self) {
        self.fail_next_append_after_reducer = true;
    }

    #[cfg(test)]
    fn take_fail_next_append_after_reducer_for_test(&mut self) -> bool {
        std::mem::take(&mut self.fail_next_append_after_reducer)
    }

    #[cfg(not(test))]
    fn take_fail_next_append_after_reducer_for_test(&mut self) -> bool {
        false
    }

    #[cfg(test)]
    pub(crate) fn fail_next_append_after_publication_prepare_for_test(&mut self) {
        self.fail_next_append_after_publication_prepare = true;
    }

    #[cfg(test)]
    pub(crate) fn fail_append_after_publication_prepare_on_nth_for_test(&mut self, nth: usize) {
        assert!(nth > 0);
        self.fail_append_after_publication_prepare_countdown = Some(nth);
    }

    #[cfg(test)]
    pub(crate) fn append_event_for_test(
        &mut self,
        body: crate::WorldEventBody,
        caused_by: Option<crate::CausedBy>,
    ) -> Result<WorldEventId, WorldError> {
        self.append_event(body, caused_by)
    }

    #[cfg(test)]
    pub(crate) fn seed_capability_grant_for_test(&mut self, grant_id: String, encoded: JsonValue) {
        self.capability_grants_v2.insert(grant_id, encoded);
    }

    #[cfg(test)]
    pub(crate) fn seed_capability_budget_account_for_test(
        &mut self,
        key: String,
        account: crate::CapabilityBudgetAccount,
    ) {
        self.capability_budget_accounts.insert(key, account);
    }

    #[cfg(test)]
    pub(crate) fn remove_module_release_mapping_for_test(&mut self, request_id: u64) {
        self.state
            .module_release_manifest_mappings
            .remove(&request_id);
    }

    #[cfg(test)]
    pub(crate) fn take_fail_next_append_after_publication_prepare_for_test(&mut self) -> bool {
        if std::mem::take(&mut self.fail_next_append_after_publication_prepare) {
            return true;
        }
        match self.fail_append_after_publication_prepare_countdown {
            Some(1) => {
                self.fail_append_after_publication_prepare_countdown = None;
                true
            }
            Some(remaining) => {
                self.fail_append_after_publication_prepare_countdown = Some(remaining - 1);
                false
            }
            None => false,
        }
    }

    #[cfg(not(test))]
    pub(crate) fn take_fail_next_append_after_publication_prepare_for_test(&mut self) -> bool {
        false
    }

    pub fn with_runtime_memory_limits(mut self, limits: WorldRuntimeMemoryLimits) -> Self {
        self.runtime_memory_limits = limits;
        self.enforce_runtime_memory_limits();
        self
    }

    pub(super) fn enforce_pending_action_limit(&mut self) {
        self.bound_control_actions_hot();
    }

    pub(super) fn push_pending_effect_bounded(
        &mut self,
        intent: EffectIntent,
    ) -> Result<(), WorldError> {
        self.push_control_effect_hot(intent)
    }

    pub(super) fn enforce_pending_effect_limit(&mut self) {
        self.bound_control_effects_hot();
    }

    pub(super) fn inflight_effect_capacity_reached(&self) -> bool {
        self.inflight_effects.len() >= self.runtime_memory_limits.max_inflight_effects.max(1)
    }

    pub(super) fn record_inflight_effect_dispatch_blocked(&mut self) {
        self.runtime_backpressure_stats
            .inflight_effect_dispatch_blocked = self
            .runtime_backpressure_stats
            .inflight_effect_dispatch_blocked
            .saturating_add(1);
    }

    pub(super) fn enforce_inflight_effect_limit(&mut self) {
        self.bound_control_inflight_hot();
    }

    pub(super) fn enforce_journal_event_limit(&mut self) {
        let max_len = self.runtime_memory_limits.max_journal_events.max(1);
        let overflow = self.journal.events.len().saturating_sub(max_len);
        if overflow > 0 {
            self.journal.events.drain(0..overflow);
            self.runtime_backpressure_stats.journal_events_evicted = self
                .runtime_backpressure_stats
                .journal_events_evicted
                .saturating_add(overflow as u64);
        }
    }

    pub(super) fn enforce_runtime_memory_limits(&mut self) {
        self.enforce_pending_action_limit();
        self.enforce_pending_effect_limit();
        self.enforce_inflight_effect_limit();
        self.enforce_journal_event_limit();
    }
}
mod effect_birth;

pub use observer_identity::ObserverAuthorityIdentity;

mod owner_control_admission;
pub(crate) mod owner_delegation_control;
pub use owner_control_admission::OwnerControlHostAuthority;
pub use owner_delegation_control::{
    DelegationControlDisposition, DelegationControlError, DelegationControlOperation,
    DelegationControlOutcome, DelegationControlStage, DelegationReplayMatch,
};

mod provider_causal_commit;
pub use provider_causal_commit::{ProviderCognitionCommitError, ProviderDecisionEvidenceV1};

mod world_rule_lifecycle;

pub mod safe_alternative;

mod participant;

#[cfg(test)]
pub(crate) mod participant_tests;

mod participant_policy;

mod game_starter;

#[cfg(all(test, feature = "test_tier_full"))]
mod game_starter_tests;

#[cfg(all(test, feature = "test_tier_full"))]
mod participant_devlocal_tests;

mod participant_devlocal;
pub use participant_devlocal::DevLocalParticipantAuthority;

#[cfg(all(test, feature = "test_tier_full"))]
mod persistence_fixture_identity_tests;

pub use oasis7_runtime_paged_plan::world::incremental_action_original;
pub use oasis7_runtime_paged_plan::world::incremental_action_physical;
pub mod incremental_body;
pub mod incremental_body_event;
pub(crate) use oasis7_runtime_kernel::world::incremental_module_fee;
pub(crate) mod incremental_module_fee_accounts;
pub(crate) use oasis7_runtime_paged_domain_steps::world::incremental_module_fee_contribution;
pub mod incremental_module_state;
pub use oasis7_runtime_paged_plan::world::incremental_module_state_family;
pub use oasis7_runtime_paged_plan::world::incremental_module_state_recovery;
pub mod incremental_step;

pub mod incremental_agent_genesis;
pub mod incremental_agent_verified_genesis;
pub mod incremental_scheduler;
pub(crate) use oasis7_runtime_paged_plan::world::incremental_scheduler_index;
pub use oasis7_runtime_paged_plan::world::incremental_scheduler_recovery;

pub mod incremental_projection;

pub(in crate::world) use oasis7_runtime_paged_domain_steps::world::incremental_agent_move;

#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_commit;

pub mod incremental_allocators;
pub mod incremental_controls;

pub(super) mod incremental_clock;

mod incremental_artifact_config;
pub mod incremental_artifact_content;
#[cfg(not(target_arch = "wasm32"))]
mod incremental_artifact_resources;
#[cfg(not(target_arch = "wasm32"))]
mod incremental_effect_records;

#[cfg(not(target_arch = "wasm32"))]
mod incremental_capability_records;
pub use oasis7_runtime_paged_plan::world::incremental_module_instance_change;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_runtime_paged_plan::world::incremental_module_instance_family;
pub mod incremental_module_instance_genesis;
pub(crate) use oasis7_runtime_paged_plan::world::incremental_module_instance_genesis_state;
#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_runtime_paged_plan::world::incremental_module_instance_receiver;
pub use oasis7_runtime_paged_plan::world::incremental_module_instance_recovery;
pub use oasis7_runtime_paged_plan::world::incremental_module_invocation;
pub use oasis7_runtime_paged_plan::world::incremental_module_read;
#[cfg(not(target_arch = "wasm32"))]
mod incremental_scheduler_controls;

#[cfg(all(test, feature = "test_tier_full"))]
mod incremental_module_instance_tests;

pub(crate) mod paged_actions;
#[cfg(not(target_arch = "wasm32"))]
#[path = "paged_stage_s1_batch.rs"]
pub mod stage_s1_batch;
#[cfg(not(target_arch = "wasm32"))]
pub use paged_actions::StageS1SessionAuthorityLoan;
pub use paged_actions::{
    PagedActionError, PagedActionOutcome, PagedActionRequest, PagedActionSnapshot,
    PagedActionWorld, PagedCommandLimits, PagedCommandRequest, PagedEffectFailure,
    PagedEffectOutcome, PagedEffectRequest, PagedRawCommandRequest, PagedReplayLimits,
    PreparedPagedActions, PreparedPagedCommand, PreparedPagedEffects, PreparedPagedReplay,
    ReadyPagedActionInstall, ReadyPagedCommandInstall, ReadyPagedEffectInstall, ReadyPagedReplay,
};
pub use paged_actions::{
    PagedMixedLimits, PagedMixedOutcome, PagedMixedRequest, PreparedPagedMixed, ReadyPagedMixed,
};

mod spatial_beacon_conflict_runtime;
mod spatial_storm_director;

#[cfg(all(test, unix))]
#[path = "incremental_action_physical_tests.rs"]
mod incremental_action_physical_tests;
