// Runtime module - the core world execution engine.
//
// This module contains the World struct and all supporting types for:
// - World state management
// - Event processing and journaling
// - Snapshot persistence and recovery
// - Effect system with capabilities and policies
// - Governance and manifest management
// - Agent scheduling

use crate::{
    cognition, cognition_recovery, cognition_retention, cognition_scheduler, cognition_wake,
    domains, events, gameplay, major_world_event, module_store, node_points, node_points_runtime,
    operability, rule_builtin_wasm_artifact, rules, segmenter, signer, snapshot_delta, state,
    world,
};

pub use oasis7_world_state::agent_cell;
pub use oasis7_world_state::agent_claims;
pub use oasis7_world_state::audit;
pub use oasis7_world_state::builtin_factory_catalog;
pub use oasis7_world_state::builtin_recipe_catalog;
pub use oasis7_world_state::capability_authorization;
pub use oasis7_world_state::cognition_feedback_contract;

pub use oasis7_world_state::codec;
pub use oasis7_world_state::commitment_envelope;
pub use oasis7_world_state::commitment_envelope::{
    CONTROL_CONTINUATION_COMMITMENT_V2_DOMAIN, ControlContinuationCommitmentView, Digest32,
    GOVERNANCE_SIDECAR_COMMITMENT_V2_DOMAIN, GovernanceSidecarCommitmentView,
    INCREMENTAL_COMMITMENT_BINDING_V2_DOMAIN, IncrementalWorldCommitmentBindingV2,
    WORLD_COMMITMENT_ENVELOPE_FILE, WORLD_COMMITMENT_ENVELOPE_SCHEMA_V1,
    WORLD_COMMITMENT_ENVELOPE_SCHEMA_V2, WORLD_COMMITMENT_ENVELOPE_V2_DOMAIN,
    WorldCommitmentEnvelope, WorldCommitmentRecoveryProfile, digest32_from_hex, digest32_to_hex,
};
pub use oasis7_world_state::consensus;
pub use oasis7_world_state::effect;
pub use oasis7_world_state::error;
pub use oasis7_world_state::formal_retained_history;
pub use oasis7_world_state::gameplay_state;
pub use oasis7_world_state::governance;

pub use oasis7_world_incremental::incremental_cognition_control_overlay;
pub use oasis7_world_incremental::incremental_cognition_family;
pub use oasis7_world_incremental::incremental_cognition_groups;
pub use oasis7_world_incremental::incremental_cognition_json_overlay;
pub use oasis7_world_incremental::incremental_cognition_json_receiver;
pub use oasis7_world_incremental::incremental_field_member;
pub use oasis7_world_incremental::incremental_field_presence;
pub use oasis7_world_incremental::incremental_inventory_change;
pub use oasis7_world_incremental::incremental_inventory_genesis;
pub use oasis7_world_incremental::incremental_inventory_overlay_change;
pub use oasis7_world_incremental::incremental_inventory_overlay_read;
pub use oasis7_world_incremental::incremental_inventory_read;
pub use oasis7_world_incremental::incremental_inventory_transaction;
pub use oasis7_world_incremental::incremental_ledger_value;
pub use oasis7_world_incremental::{
    incremental_cognition_fields, incremental_cognition_genesis, incremental_cognition_json,
    incremental_cognition_json_read, incremental_cognition_read,
};
pub use oasis7_world_state::main_token;
pub use oasis7_world_state::manifest;
pub use oasis7_world_state::modules;
pub use oasis7_world_state::policy;
pub use oasis7_world_state::reward_asset;
pub use oasis7_world_state::snapshot;
pub use oasis7_world_state::types;
pub use oasis7_world_state::util;
pub use oasis7_world_state::world_event;
pub use snapshot_delta::{
    MAX_SNAPSHOT_CHAIN_BYTES, MAX_SNAPSHOT_DELTA_BYTES, MAX_SNAPSHOT_DELTA_DEPTH,
    SnapshotArtifactV1, SnapshotDeltaV1, resolve_snapshot_artifact,
    resolve_snapshot_artifact_with_depth,
};

pub use builtin_factory_catalog::{
    builtin_factory_spec, builtin_or_progression_factory_spec, progression_factory_spec,
};
pub use builtin_recipe_catalog::{
    builtin_or_progression_recipe_plan, builtin_recipe_plan, progression_mining_recipe_plan,
    supply_chain_progression_recipe_plan,
};

// Re-export all public types
pub use oasis7_agent_api::CognitionLeaseConsumptionViewV1;

// Types
pub use types::{
    ActionId, IntentSeq, MaterialLedgerId, PatchPath, ProposalId, WorldEventId, WorldTime,
};

// Agent cell
pub use agent_cell::{
    AGENT_INTENT_V2_SCHEMA_VERSION, AgentActivityStatus, AgentActivityV1, AgentCell,
    AgentIntentAuthorityContext, AgentIntentReplayDisposition, AgentIntentV2,
};

// Chain resource schema
pub use oasis7_agent_api::world_resource::{
    CHAIN_RESOURCE_DELTA_SCHEMA_V1, CHAIN_RESOURCE_MANIFEST_SCHEMA_V1, CHUNK_GENERATION_SCHEMA_V1,
    ChainChunkResourceManifestEntry, ChainChunkResourceStatus, ChainFragmentResourceRef,
    ChainResourceCommitRef, ChainResourceDelta, ChainResourceDeltaEntry, ChainResourceDeltaSource,
    ChainResourceDerivationContext, ChainResourceManifest, ChainResourceOrderingKey,
    ChainResourceReplayStatus,
};

// Audit
pub use audit::{AuditCausedBy, AuditEventKind, AuditFilter};

// Trusted module authorization (v2)
pub use capability_authorization::{
    CapabilityAgentIdentity, CapabilityAuthorityFinalityBinding, CapabilityAuthorityFinalityProof,
    CapabilityAuthorityRecord, CapabilityAuthorizationAuditReceipt,
    CapabilityAuthorizationNonceRecord, CapabilityBudgetAccount, CapabilityEffectReceiptLink,
    CapabilityInvocationContext, CapabilityRevocationState,
};
pub use oasis7_agent_api::owner_budget_quote::{
    BudgetAffordabilityV1, OWNER_BUDGET_QUOTE_SCHEMA_V1, OwnerBudgetQuoteViewV1,
};
pub use oasis7_world_incremental::{
    incremental_durable_effect_outbox, incremental_escrow_holds, incremental_sparse_table,
};
pub use oasis7_world_state::durable_effect_outbox;
pub use oasis7_world_state::durable_effect_outbox::{
    DURABLE_EFFECT_ID_DOMAIN_V1, DURABLE_EFFECT_KEY_PREFIX_V1,
    DURABLE_EFFECT_OUTBOX_JOURNAL_COMMITTED_KEY_V1, DURABLE_EFFECT_OUTBOX_JOURNAL_KEY_PREFIX_V1,
    DURABLE_EFFECT_OUTBOX_JOURNAL_TRANSITIONED_KEY_V1, DurableEffectConflictAlertV1,
    DurableEffectDispatchStateV1, DurableEffectExternalAckReceiptV1, DurableEffectOutboxError,
    DurableEffectOutboxJournalEventV1, DurableEffectOutboxKeyV1, DurableEffectOutboxRecordV1,
    DurableEffectOutboxSpecV1, DurableEffectReconcileDecisionV1,
    MAX_DURABLE_OUTBOX_EFFECTS_PER_COMMAND, MAX_DURABLE_OUTBOX_IDENTIFIER_BYTES,
    MAX_DURABLE_OUTBOX_PAYLOAD_BYTES, MAX_DURABLE_OUTBOX_RECORDS, REASON_EFFECT_ID_CONFLICT,
    REASON_OUTBOX_CAPACITY_EXCEEDED, canonical_payload_blake3_hex, derive_durable_effect_id_v1,
    is_durable_outbox_journal_key, validate_hex_digest_64,
};
pub use oasis7_world_state::institution_escrow;
pub use oasis7_world_state::institution_escrow::{
    AgentEscrowResourceDeltaV1, COMMAND_OPERATION_KEY_PREFIX_V1, CommandOperationKeyV1,
    ESCROW_HOLD_KEY_PREFIX_V1, EscrowAccountEndpointV1, EscrowHoldEffectIntentV1, EscrowHoldKeyV1,
    EscrowLegV1, EscrowOperationKindV1, EscrowSlotRecordV1, GovernedSc32PilotActivationV1,
    INSTITUTION_ESCROW_DIGEST_DOMAIN_V1, INSTITUTION_EXECUTION_RECEIPT_DOMAIN_V1,
    INSTITUTION_MIGRATION_CONTRACT_ID_V1, INSTITUTION_MIGRATION_JOURNAL_COMMAND_SETTLED_KEY_V1,
    INSTITUTION_MIGRATION_JOURNAL_KEY_PREFIX_V1,
    INSTITUTION_MIGRATION_JOURNAL_PILOT_ACTIVATED_KEY_V1,
    INSTITUTION_MIGRATION_JOURNAL_PILOT_FREEZE_UPDATED_KEY_V1, InstitutionEscrowError,
    InstitutionExecutionReceiptV1, InstitutionJournalEventV1, InstitutionMigrationReportV1,
    MAX_ESCROW_AUTHORIZED_PARTIES, MAX_ESCROW_HOLDS_RECORDS, MAX_ESCROW_IDENTIFIER_BYTES,
    MAX_ESCROW_INTENTS_PER_COMMAND, MAX_ESCROW_LEGS_PER_INTENT, MAX_INSTITUTION_EXECUTION_RECEIPTS,
    ModuleInstanceCommandTargetV1, REASON_ARTIFACT_OR_EPOCH_MISMATCH,
    REASON_ESCROW_CAPACITY_EXCEEDED, REASON_ESCROW_CONSERVATION_VIOLATION,
    REASON_ESCROW_INSUFFICIENT_BALANCE, REASON_ESCROW_UNAUTHORIZED_PARTY,
    REASON_IDEMPOTENCY_CONFLICT, REASON_PILOT_ADMISSION_FROZEN, REASON_PILOT_EXCLUSIVITY_VIOLATION,
    REASON_PILOT_NOT_ACTIVATED, REASON_TARGET_INSTANCE_MISMATCH, REASON_TARGET_INSTANCE_MISSING,
    Sc32ClassificationDispositionV1, Sc32InstitutionClassV1, Sc32PilotKindV1,
    derive_escrow_updates_digest_v1, derive_institution_execution_receipt_id_v1,
    is_institution_migration_journal_key, sc32_authoritative_disposition,
};
pub use world::{
    DurableOutboxDispatchReportV1, DurableOutboxGenerationRecoveryOutcomeV1,
    DurableOutboxSubmitOutcomeV1, InstitutionCommandOutcomeV1, TrustedCommandFreeGateOutcome,
    WorldOwnerBudgetQuoteRequestV1,
};

// Effect system
pub use effect::{
    CapabilityGrant, EffectIntent, EffectOrigin, EffectReceipt, OriginKind,
    ReceiptParticipantSignature, ReceiptSignature, SignatureAlgorithm,
};

// Error
pub use error::WorldError;

// Authenticated compacted history committed by an anchored Snapshot.
pub use formal_retained_history::{
    FormalRetainedHistoryRootV1, RetainedHistoryReadError, VerifiedFormalRetainedHistoryParentV1,
};
pub use oasis7_world_incremental::incremental_agent_body;
pub use oasis7_world_incremental::{incremental_agent_fields, incremental_event_fields};
pub use world::incremental_action_original::{
    ActionOriginalReceiptV1, ActionOriginalSinkV1, ActionOriginalStreamV1,
    persist_action_original_v1,
};
pub use world::incremental_action_physical::{
    PendingActionOriginalDataV1, RootedPendingActionOriginalDataV1,
    RootedPendingActionRecordDataV1, persist_action_original_to_physical_v1,
    read_pending_action_original_data_v1, read_rooted_pending_action_original_data_v1,
    read_rooted_pending_action_record_data_v1,
};
pub use world::incremental_agent_genesis;
pub use world::incremental_agent_verified_genesis;
pub use world::incremental_body::{BodyMutationContext, BodyMutationError};
pub use world::incremental_body_event::{
    AgentEventContext, AgentEventOriginalSinkV1, AgentEventOriginalStreamV1, AgentEventOriginalV1,
};
pub use world::incremental_module_state::{ModuleStateContentBudgetV1, read_iws_module_state};
pub use world::incremental_module_state_recovery::{
    ModuleStateRecoveryContextV1, VerifiedModuleStateContentV1,
};
pub use world::incremental_scheduler::{DueModuleBatchLimitsV1, DueModuleBatchV1};
pub use world::incremental_step::IwsStepContext;
pub use world::{
    DevLocalParticipantAuthority, FormalTickConsensusArchivePlanV1, FormalWorldRetentionPlanV1,
};

// Consensus
pub use consensus::{
    RuntimeCommittedTickContext, TICK_BLOCK_HEADER_SCHEMA_V1, TICK_BLOCK_HEADER_SCHEMA_V2,
    TickBlock, TickBlockHeader, TickCertificate, TickConsensusDriftReport, TickConsensusRecord,
    TickConsensusRejectionAuditEvent, TickConsensusSubmissionRole, TickExecutionDigest,
};

// Agent cognition admission boundary
pub use cognition::{
    AGENT_DECISION_ENVELOPE_V1_SCHEMA, AgentCognitionDisposition, AgentCognitionMailbox,
    AgentDecisionEnvelopeV1, CognitionCommitRejectReasonV1, CognitionValidationError,
    MvccValidator, PreconditionSubjectV1, PreconditionV1, classify_cognition_commit_error,
};

// Durable cognition commit/recovery boundary
pub use cognition_recovery::{
    CognitionCrashPrefix, CognitionReceiptViewV1, CognitionRecovery, CognitionRecoveryError,
    CognitionRecoveryFixture, CognitionRecoveryProbe, CognitionRecoveryReport,
    CognitionResponseRecordV1, CognitionSnapshotV1, RuntimeCognitionBaseBindingV1,
    RuntimeCognitionCommitRequestV1, RuntimeCognitionResponseArtifactV1,
    RuntimeFeedbackOutboxRecordV1, RuntimeFeedbackProjectionV1, RuntimeFeedbackRequestV1,
    RuntimeReceiptLineageV1, WorldCommitRecordV1, WorldRootViewV1,
};
pub use world::{
    BatchPreset, BuiltinFactoryStartPreview, BuiltinRecipeDownstreamAffordability,
    BuiltinRecipePresetOptionQuote, BuiltinRecipeStartPreview, COGNITION_ECONOMY_SCHEMA_VERSION,
    COGNITION_FIXED_UNIT_EXPERIMENTAL_POLICY_REVISION, COGNITION_LEASE_SCHEMA_VERSION,
    COGNITION_PROVISIONING_EVENT_SCHEMA_VERSION, COGNITION_PROVISIONING_RECEIPT_SCHEMA_VERSION,
    COGNITION_PROVISIONING_SCHEMA_VERSION, COGNITION_RECEIPT_SCHEMA_VERSION,
    COGNITION_RESOURCE_VERSION_V1, CognitionEconomyError, CognitionEconomyEventV1,
    CognitionEconomyIdempotencyRecordV1, CognitionEconomyOperationRecordV1,
    CognitionEconomyStateV1, CognitionEconomyV1, CognitionLease, CognitionLeaseQuoteV1,
    CognitionLeaseRequestV1, CognitionLeaseStatusV1, CognitionLeaseV1,
    CognitionProvisioningEventV1, CognitionProvisioningReceiptV1, CognitionProvisioningRecordV1,
    CognitionProvisioningRequestV1, CognitionQuoteV1, CognitionReceipt, CognitionReceiptV1,
    CognitionResourceBalanceV1, FactoryDurabilityStepEvaluation, FactoryDurabilityTier,
    LOCAL_TEST_PROVIDER_GRANT_RENEWAL_THRESHOLD_TICKS, LOCAL_TEST_PROVIDER_GRANT_TTL_TICKS,
    LocalTestProviderAuthorityConfig, LocalTestProviderAuthorityMode, LocalTestProviderGrantStatus,
    LocalTestProviderModuleArtifact, LocalTestProviderProvisioning, LocalTestProviderSessionMode,
    NativeBuiltinFactoryQuote, NativeBuiltinRecipeLiquidityQuote, NativeBuiltinRecipeQuote,
    ProviderBackedBootstrapAuthorityV1, ProviderCapabilityAvailability,
    build_world_paced_builtin_recipe_plan, build_world_preset_builtin_recipe_plan,
    evaluate_world_downstream_affordability, evaluate_world_factory_durability_for_recipe,
    resolve_world_liquidity_preset_pacing_params, resolve_world_recipe_pacing_params,
};

// Durable cognition scheduler, wake and continuation projections
pub use cognition_retention::{
    CognitionRetentionStore, RetentionError, RetentionExecutionProbe, RetentionGcReport,
    RetentionRecordV1, RetentionReplayRequestV1, RetentionReplayResult,
};
pub use cognition_scheduler::{
    CognitionScheduler, SchedulerCrashPoint, SchedulerCursorRecoveryFixture,
    SchedulerCursorRecoveryReport, SchedulerCursorV1, SchedulerEnqueueOutcome, SchedulerError,
    SchedulerExecutionMetrics, SchedulerPolicyV1, SchedulerWakeV1,
};
pub use cognition_wake::{
    AgentContinuation, CognitionBudgetConsumptionV1, CognitionContextDigestsV1,
    CognitionContinuationProposalV1, CognitionContinuationResumeRequestV1,
    CognitionWakeDispositionV1, CognitionWakeHandoffResultV1, ContinuationBudgetV1,
    ContinuationReorgReport, ContinuationStatusV1, ContinuationTransition, WakeConditionError,
    WakeConditionV1, WakeConditionValidator, WakeEvaluation, WakeEvaluationContext,
};

// Events
pub use events::{
    Action, ActionEnvelope, CausedBy, CommittedRecipeOrigin, DomainEvent, GameplaySubmissionOrigin,
    IndustryStage, MainTokenFeeKind, MaterialMarketQuote, MaterialTransitPriority,
    ModuleProfileChanges, ModuleSourcePackage, RejectReason,
};

// Governance
pub use governance::{
    AgentSchedule, GovernanceEvent, GovernanceExecutionPolicy, GovernanceFinalityCertificate,
    GovernanceFinalityEpochSnapshot, GovernanceFinalitySignerRegistry,
    GovernanceIdentityPenaltyMonitorStats, GovernanceIdentityPenaltyRecord,
    GovernanceIdentityPenaltyStatus, GovernanceMainTokenControllerRegistry,
    GovernanceThresholdSignerPolicy, GovernanceValidatorAdmissionRecord,
    GovernanceValidatorAdmissionStatus, Proposal, ProposalDecision, ProposalStatus,
};

// Manifest
pub use manifest::{
    ConflictKind, Manifest, ManifestPatch, ManifestPatchOp, ManifestUpdate, PatchConflict,
    PatchMergeResult, PatchOpKind, PatchOpSummary, apply_manifest_patch, diff_manifest,
    merge_manifest_patches, merge_manifest_patches_with_conflicts,
};

// Modules
pub use agent_claims::{
    AgentClaimCostQuote, agent_claim_cap_for_tier, agent_claim_quote, agent_claim_reputation_tier,
};
pub use gameplay::{
    ActiveGameplayModule, GAMEPLAY_BASELINE_KINDS, GameplayKindCoverage, GameplayModeReadiness,
};
pub use gameplay_state::{
    AgentClaimControlSourceV1, AgentClaimState, AllianceState, CrisisState, CrisisStatus,
    EconomicContractFulfillmentKind, EconomicContractState, EconomicContractStatus,
    GOVERNANCE_IDENTITY_DEFAULT_MAX_VOTE_WEIGHT, GameplayPolicyState,
    GovernanceIdentityProfileState, GovernanceIdentityStatus, GovernanceProposalState,
    GovernanceProposalStatus, GovernanceVoteBallotState, GovernanceVoteState,
    GovernanceVoteWeightSnapshotState, MetaProgressState, WarParticipantOutcome, WarState,
};
pub use modules::{
    EconomyModuleKind, FactoryBuildDecision, FactoryBuildRequest, FactoryModuleApi,
    FactoryModuleSpec, FactoryProfileV1, GameplayContract, GameplayModuleKind,
    MaterialDefaultPriority, MaterialProfileV1, MaterialStack, MaterialTransportLossClass,
    ModuleAbiContract, ModuleActivation, ModuleArtifact, ModuleArtifactIdentity, ModuleCache,
    ModuleChangeSet, ModuleCommandCatalogEntry, ModuleDeactivation, ModuleEvent, ModuleEventKind,
    ModuleKind, ModuleLimits, ModuleManifest, ModuleRecord, ModuleRegistry, ModuleRole,
    ModuleSubscription, ModuleSubscriptionStage, ModuleUpgrade, ProductModuleApi,
    ProductModuleSpec, ProductProfileV1, ProductValidationDecision, ProductValidationRequest,
    RecipeExecutionPlan, RecipeExecutionRequest, RecipeModuleApi, RecipeModuleSpec,
    RecipeProfileV1, module_command_catalog,
};

// Node points
pub use main_token::{
    FROZEN_MAIN_TOKEN_INITIAL_SUPPLY, MAIN_TOKEN_CHAIN_ID_MAX_LEN,
    MAIN_TOKEN_CONTROLLER_NONCE_KEY_PREFIX, MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
    MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE, MAIN_TOKEN_TREASURY_BUCKET_MODULE_FEE,
    MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD,
    MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
    MAIN_TOKEN_TREASURY_BUCKET_SECURITY_RESERVE, MAIN_TOKEN_TREASURY_BUCKET_SLASH,
    MAIN_TOKEN_TREASURY_BUCKET_STAKING_REWARD, MAIN_TOKEN_TREASURY_RECIPIENT_PREFIX,
    MainTokenAccountBalance, MainTokenBurnPolicy, MainTokenConfig, MainTokenEconomyAnomalyAlert,
    MainTokenEconomyAuditReport, MainTokenEconomyAuditThresholds, MainTokenEpochIssuanceRecord,
    MainTokenGenesisAllocationBucketState, MainTokenGenesisAllocationPlan,
    MainTokenInflationPolicy, MainTokenIssuanceSplitPolicy, MainTokenNodePointsBridgeDistribution,
    MainTokenNodePointsBridgeEpochRecord, MainTokenScheduledPolicyUpdate, MainTokenSupplyState,
    MainTokenTreasuryDistribution, MainTokenTreasuryDistributionRecord,
    RESTRICTED_STARTER_CLAIM_GRANT_SPEND_SCOPE_SLOT_1_ONLY, RestrictedStarterClaimGrantState,
    RestrictedStarterClaimGrantStatus, RestrictedStarterClaimLiveopsPoolTopUpRecord,
    RestrictedStarterClaimRefundSink, is_main_token_genesis_direct_treasury_bucket,
    is_reserved_main_token_controller_nonce_key, main_token_account_id_from_node_public_key,
    main_token_bucket_unlocked_amount, main_token_controller_nonce_key,
    parse_main_token_treasury_recipient, production_hardened_main_token_config,
    validate_main_token_chain_id_binding, validate_main_token_chain_id_format,
    validate_main_token_deterministic_expiry, validate_next_main_token_controller_nonce,
};
pub use node_points::{
    EpochSettlementReport, NodeContributionSample, NodePointsConfig, NodePointsError,
    NodePointsLedger, NodePointsLedgerSnapshot, NodeSettlement,
};
pub use node_points_runtime::{
    NodePointsRole, NodePointsRuntimeAccumulatorSnapshot, NodePointsRuntimeCollector,
    NodePointsRuntimeCollectorSnapshot, NodePointsRuntimeCursorSnapshot,
    NodePointsRuntimeHeuristics, NodePointsRuntimeObservation,
};
pub use operability::{
    LongRunOperabilityGateViolation, LongRunOperabilityReleaseGateReport,
    LongRunOperabilityReleaseGateThresholds, LongRunReleaseStage,
};
pub use reward_asset::{
    NodeAssetBalance, NodeRewardMintRecord, ProtocolPowerReserve, RewardAssetConfig,
    RewardAssetInvariantReport, RewardAssetInvariantViolation, RewardSignatureGovernancePolicy,
    SystemOrderPoolBudget, reward_redeem_signature_v1,
};

// Blob store
pub use oasis7_cas::{BlobStore, HashAlgorithm, LocalCasStore, blake3_hex};

pub use rule_builtin_wasm_artifact::{
    RULE_FACTORY_WEAR_RELEASE_SIGNER_NODE_ID, RULE_FACTORY_WEAR_RELEASE_SIGNER_PUBLIC_KEY_HEX,
    RULE_FACTORY_WEAR_V0_1_0_VERSION, RULE_FACTORY_WEAR_V1_MODULE_ID, RULE_PLAN_BUILTIN_MODULE_SET,
    RuleBuiltinDistfsReport, build_rule_factory_wear_v0_1_0_module_manifest,
    hydrate_rule_factory_wear_v0_1_0_to_distfs, register_rule_factory_wear_v0_1_0_inactive,
    register_rule_factory_wear_v0_1_0_inactive_with_finality, rule_builtin_manifest_hash_tokens,
    rule_builtin_module_artifact_identity, rule_factory_wear_v0_1_0_expected_sha256,
    rule_factory_wear_v0_1_0_module_ids, stage_rule_factory_wear_v0_1_0_inactive_proposal,
    verify_rule_factory_wear_v0_1_0_in_distfs,
};

// Built-in module constants
pub use oasis7_wasm_store::{
    M1_AGENT_DEFAULT_MODULE_VERSION, M1_BODY_ACTION_COST_ELECTRICITY, M1_BODY_MODULE_ID,
    M1_MEMORY_MAX_ENTRIES, M1_MEMORY_MODULE_ID, M1_MOBILITY_MODULE_ID, M1_MOVE_RULE_MODULE_ID,
    M1_POWER_HARVEST_BASE_PER_TICK, M1_POWER_HARVEST_DISTANCE_BONUS_CAP,
    M1_POWER_HARVEST_DISTANCE_STEP_CM, M1_POWER_MODULE_VERSION, M1_POWER_STORAGE_CAPACITY,
    M1_POWER_STORAGE_INITIAL_LEVEL, M1_POWER_STORAGE_MOVE_COST_PER_KM,
    M1_RADIATION_POWER_MODULE_ID, M1_SENSOR_MODULE_ID, M1_STORAGE_CARGO_MODULE_ID,
    M1_STORAGE_POWER_MODULE_ID, M1_STORAGE_POWER_MODULE_VERSION, M1_TRANSFER_RULE_MODULE_ID,
    M1_VISIBILITY_RULE_MODULE_ID, M4_ECONOMY_MODULE_VERSION, M4_FACTORY_ASSEMBLER_MODULE_ID,
    M4_FACTORY_MINER_MODULE_ID, M4_FACTORY_SMELTER_MODULE_ID, M4_PRODUCT_ALLOY_PLATE_MODULE_ID,
    M4_PRODUCT_CONTROL_CHIP_MODULE_ID, M4_PRODUCT_FACTORY_CORE_MODULE_ID,
    M4_PRODUCT_IRON_INGOT_MODULE_ID, M4_PRODUCT_LOGISTICS_DRONE_MODULE_ID,
    M4_PRODUCT_MODULE_RACK_MODULE_ID, M4_PRODUCT_MOTOR_MODULE_ID, M4_PRODUCT_SENSOR_PACK_MODULE_ID,
    M4_RECIPE_ASSEMBLE_CONTROL_CHIP_MODULE_ID, M4_RECIPE_ASSEMBLE_DRONE_MODULE_ID,
    M4_RECIPE_ASSEMBLE_FACTORY_CORE_MODULE_ID, M4_RECIPE_ASSEMBLE_GEAR_MODULE_ID,
    M4_RECIPE_ASSEMBLE_MODULE_RACK_MODULE_ID, M4_RECIPE_ASSEMBLE_MOTOR_MODULE_ID,
    M4_RECIPE_ASSEMBLE_SENSOR_PACK_MODULE_ID, M4_RECIPE_SMELT_ALLOY_PLATE_MODULE_ID,
    M4_RECIPE_SMELT_COPPER_WIRE_MODULE_ID, M4_RECIPE_SMELT_IRON_MODULE_ID,
    M4_RECIPE_SMELT_POLYMER_RESIN_MODULE_ID, M5_GAMEPLAY_CRISIS_MODULE_ID,
    M5_GAMEPLAY_ECONOMIC_MODULE_ID, M5_GAMEPLAY_GOVERNANCE_MODULE_ID, M5_GAMEPLAY_META_MODULE_ID,
    M5_GAMEPLAY_MODULE_VERSION, M5_GAMEPLAY_WAR_MODULE_ID,
};

// Module store
pub use module_store::ModuleStore;

// Segmenter
pub use segmenter::{JournalSegmentRef, SegmentConfig, segment_journal, segment_snapshot};

// Policy
pub use policy::{PolicyDecision, PolicyDecisionRecord, PolicyRule, PolicySet, PolicyWhen};

// Rules
pub use rules::{
    ActionOverrideRecord, ResourceBalanceError, ResourceDelta, RuleDecision,
    RuleDecisionMergeError, RuleDecisionRecord, RuleVerdict, merge_rule_decisions,
};

// Signer
pub use signer::ReceiptSigner;

// Snapshot
pub use snapshot::{
    Journal, RollbackApprovalSignature, RollbackAuthorityRecord, RollbackAuthorityRegistry,
    RollbackAuthorityRole, RollbackAuthorizationEnvelope, RollbackCompensationCaseRef,
    RollbackCompensationState, RollbackDispositionStatus, RollbackEvent, RollbackEventDisposition,
    RollbackIntent, RollbackNonceOutcome, RollbackOutcomeRecoveryMetadata, RollbackReadiness,
    RollbackReadinessEvidence, RollbackReceiptProjection, RollbackSourceEventIdentity, Snapshot,
    SnapshotCatalog, SnapshotMeta, SnapshotRecord, SnapshotRetentionPolicy,
};

// State
pub use state::{
    AgentLocationAuthorityV1, BodyOverlay, FACTORY_BUILD_STARTED_MODERN_VERSION,
    FactoryBuildJobState, FactoryBuildPowerObligationV1, FactoryConstructionPowerMode,
    FactoryConstructionPowerProfileV1, FactoryProductionFailureDispositionV1,
    FactoryProductionState, FactoryProductionStatus, FactoryRecycleReceiptV1,
    FactorySiteAuthorityV1, FactoryState, IndustryProgressState, LocationAnchorV1,
    LogisticsRouteV1, MaterialTransferReceiptV1, MaterialTransitJobState, ModuleInstanceState,
    ModuleReleaseAttestationState, ModuleReleaseManifestMappingState,
    POWER_PLANT_DEPRECIATION_SETTLEMENT_REASON, PowerPlantFuelDebitV1, PowerPlantTickCreditV1,
    PowerPlantTickSettlementOutcome, ProductValidationAttemptV1, ProductValidationDeliveryCursor,
    ProductValidationReceiptV1, RecipeCompletionReceiptV1, RecipeJobState,
    STARTER_ASSEMBLER_FACTORY_ID, STARTER_INDUSTRIAL_COMPLETION_BOUNDARY,
    STARTER_INDUSTRIAL_PROFILE_ID, STARTER_INDUSTRIAL_PROFILE_REVISION, STARTER_SMELTER_FACTORY_ID,
    STARTER_SMELTER_RECIPE_ID, StarterIndustrialFeasibilityResult,
    StarterIndustrialFeasibilityStatus, StarterIndustrialMilestoneV1,
    StarterIndustrialSettlementSummaryV1, WorldState, WorldStateProjection,
    default_progression_construction_power_profiles, default_progression_factory_profiles,
    default_progression_mining_recipe_profiles, default_progression_supply_chain_material_profiles,
    default_progression_supply_chain_recipe_profiles, default_progression_vein_material_profiles,
};

// World
pub use world::agent_delegation::standing_policy_runtime::{
    FleetRelayPriorityDecisionV1, SiblingFleetReserveV1, StandingPolicyControlDispositionV1,
    StandingPolicyControlErrorV1, StandingPolicyControlStageV1, StandingPolicyPersistedOutcomeV1,
    StandingPolicyReplayMatchV1, StandingPolicyRuntimeControlResultV1,
    evaluate_fleet_relay_priority,
};
pub use world::agent_delegation::{
    AgentCausalReceiptV1, AgentDecisionCausalContextV1, AgentDelegationAuthorizationV1,
    AgentDelegationGrantV1, AgentOwnerControlKindV1, AgentOwnerControlV1,
};
pub use world::{
    AgentIntentProviderFailureDisposition, AgentIntentRecordOutcome, AgentIntentReference,
    AuthoritativeRecoveryCommitError, AuthoritativeRecoveryCommitStatus, BorrowedWorldView,
    BuiltinReleaseManifestEntry, BuiltinReleaseManifestState,
    CommittedAuthoritativeRecoveryGeneration, DIRECT_COLOCATED_QUOTE_PATH_PREFIX,
    DurableCommitConfirmation, ExecutionTransaction, LogisticsTransferQuote,
    M1ScenarioBootstrapConfig, MarketQuoteDecisionPreview, MarketQuoteSupplyDelta,
    ModuleTickRoutingDeterministicSnapshot, ModuleTickRoutingDurationBuckets,
    ModuleTickRoutingMetricsSnapshot, PreparedCommit, PreparedStagedCommit, ProductValidationQuote,
    ReleaseSecurityPolicy, RootInstallContext, StagedRootTransaction,
    StagedSubtransactionSavepoint, StagedTransition, SubsystemDelta, TransitionBaseHead,
    TransitionBuffer, TransitionCommitError, TransitionContext, TransitionKernelEntriesView,
    TransitionKernelState, TransitionKernelView, TransitionPrepareError, TransitionReject,
    TransitionRollbackError, TransitionSavepoint, WarDeclarationQuote, World,
    WorldExecutionStateIdentity, WorldRuntimeBackpressureStats, WorldRuntimeMemoryLimits,
};
#[cfg(not(target_arch = "wasm32"))]
pub use world::{ObserverLoadControl, ObserverLoadError, ObserverReadLimits};
pub use world::{rollback_affected_census_digest, rollback_journal_commitment};

// World event
pub use major_world_event::{
    MAJOR_WORLD_EVENT_PROJECTION_SCHEMA_VERSION, MajorWorldEventAnchor, MajorWorldEventAnchorScope,
    MajorWorldEventCategory, MajorWorldEventCausalReference, MajorWorldEventFreshness,
    MajorWorldEventIdentity, MajorWorldEventLifecycle, MajorWorldEventProjection,
    MajorWorldEventProjectionContext, MajorWorldEventSource, MajorWorldEventSourceAuthority,
    MajorWorldEventStreamState, MajorWorldEventVisibilityPermission,
    project_major_world_events_with_canonical_state,
};
pub use world_event::{
    CapabilityAuthorizationEvent, ModuleRuntimeChargeEvent, WorldEvent, WorldEventBody,
};

// Committed governance queries and explicit runtime adoption status.
pub use domains::institutions::{
    RuntimeMembershipApplicationView, WorldGovernanceCandidateRegistryProjectionV2,
    WorldGovernanceFinalityRegistryProjectionV1, WorldGovernanceMembershipView,
};

pub use oasis7_runtime_kernel::chain_resource;

pub use oasis7_world_state::agent_state;

pub use world::{JournalEventPosition, RecipeExecutionReadiness};

pub use world::ObserverAuthorityIdentity;

pub use world::OwnerControlHostAuthority;

pub use world::{ProviderCognitionCommitError, ProviderDecisionEvidenceV1};

pub use world::ResolvedAgentOwnerV1;
pub use world::{
    NativeResourceBasisFactV1, ResourceActorOwnerV1, ResourceBasisBlockerV1, ResourceBasisQuoteV1,
    ResourceBasisRoutingV1, ResourceBasisSelectionV1, ResourceLedgerFactV1, ResourceLedgerOwnerV1,
    ResourceMaterialBalanceV1, ResourceObjectFactV1, ResourceTransferQuoteV1,
};

pub use oasis7_agent_api::world_action::{
    ColocatedHandoffScopeV1, ColocatedTransferReceiptViewV1, GovernanceAuthorizationV1,
    HandoffMode, STARTER_CAUSAL_HANDOFF_PROFILE_ID, StarterBootstrapLedgerMode,
    StarterCausalLedgerSeedPlanV1,
};

pub use world::{
    GovernanceHistoryVerificationError, ManifestHistoryLimits, ManifestPublication,
    ManifestPublications, VerifiedGovernanceHistorySnapshot, collect_manifest_publications,
};

pub use world::{
    DelegationControlDisposition, DelegationControlError, DelegationControlOperation,
    DelegationControlOutcome, DelegationControlStage, DelegationReplayMatch,
};

pub use oasis7_world_incremental::{incremental_field_read, incremental_world_u64};

pub use oasis7_world_incremental::incremental_field_overlay;

pub use oasis7_world_incremental::incremental_delivery_cursor;

pub use oasis7_world_incremental::incremental_world_id_sets;

pub use oasis7_world_incremental::incremental_world_number_maps;

pub use oasis7_world_incremental::incremental_authenticated_nonces;

pub use oasis7_world_incremental::incremental_authorization_mapsets;

pub use world::incremental_commit::{
    CommitPreparationRequest, ParentCommitView, PreparedRuntimeCommit,
};

pub use oasis7_world_incremental::incremental_factory_authority_records;
pub use oasis7_world_incremental::incremental_factory_records;
pub use oasis7_world_incremental::incremental_industry_jobs;
pub use oasis7_world_incremental::incremental_installed_module_targets;
pub use oasis7_world_incremental::incremental_logistics_records;
pub use oasis7_world_incremental::incremental_material_records;
pub use oasis7_world_incremental::incremental_world_balances;
pub use oasis7_world_incremental::incremental_world_text_maps;
pub use world::incremental_allocators::{RuntimeAllocatorV1, RuntimeSequenceV1};

pub use oasis7_world_incremental::incremental_fixed_economy_records;
pub use oasis7_world_incremental::incremental_runtime_artifact_resources;

pub use oasis7_world_incremental::incremental_agent_authority_records;
pub use oasis7_world_incremental::incremental_runtime_controls;
pub use oasis7_world_incremental::incremental_runtime_effect_records;

pub use oasis7_world_incremental::incremental_json_records;
pub use oasis7_world_incremental::incremental_runtime_artifact_config;

pub use oasis7_world_incremental::incremental_agent_subtree;

pub use oasis7_world_incremental::incremental_reward_budget_records;
pub use oasis7_world_incremental::incremental_runtime_artifact_content;

pub use oasis7_world_incremental::incremental_governance_records;

pub use oasis7_world_incremental::incremental_main_token_policy_records;

pub use oasis7_world_incremental::incremental_runtime_capability_records;
pub use oasis7_world_incremental::incremental_runtime_scheduler_controls;
pub use oasis7_world_incremental::incremental_world_rule_effects;
pub use oasis7_world_incremental::incremental_world_rule_lineages;
pub use oasis7_world_incremental::incremental_world_rule_organization;
pub use oasis7_world_incremental::incremental_world_rule_shipments;
pub use oasis7_world_incremental::incremental_world_rule_supply_root;

pub use oasis7_world_incremental::incremental_diplomacy;
pub use world::incremental_module_instance_change::contribute_module_instance_change;
pub use world::incremental_module_instance_change::{
    ModuleInstanceFieldChangeV1, change_module_instance_field_v1,
};
pub use world::incremental_module_instance_family::{
    ModuleInstanceFamilyQualificationV1, readmit_module_instance_family_ordinary_v1,
};
pub use world::incremental_module_instance_receiver::accept_module_instance_transition_v1;
pub use world::incremental_module_instance_recovery::{
    InstanceScratchBudget, ModuleInstanceRecoveryContext, VerifiedModuleInstanceContent,
};
pub use world::incremental_module_invocation::*;
pub use world::incremental_module_read::{ModuleReadContext, PreparedModuleInstanceFields};

pub use oasis7_world_incremental::incremental_module_fields;

pub use world::incremental_module_state_family::{
    ModuleStateFamilyQualificationV1, accept_module_state_transition_v1,
    readmit_module_state_family_ordinary_v1,
};

pub use world::incremental_module_fee_accounts::{
    PreparedRootModuleFeeV1, RootModuleFeeErrorV1, RootModuleFeeOutcomeV1, RootModuleFeeRequestV1,
    check_root_module_fee_resources_v1, prepare_root_module_fee_v1,
};
pub use world::incremental_module_fee_contribution::{
    RootModuleFeeWriteContextV1, contribute_root_module_fee_v1,
};
pub use world::incremental_scheduler_recovery::{
    ModuleScheduleReadContext, VerifiedModuleScheduleContent,
};

pub use oasis7_world_incremental::incremental_cognition_history;

pub use world::StageS1SessionAuthorityLoan;
pub use world::stage_s1_batch;

pub use world::{
    PagedActionError, PagedActionOutcome, PagedActionRequest, PagedActionSnapshot,
    PagedActionWorld, PagedEffectFailure, PagedEffectOutcome, PagedEffectRequest,
    PagedReplayLimits, PreparedPagedActions, PreparedPagedEffects, PreparedPagedReplay,
    ReadyPagedActionInstall, ReadyPagedEffectInstall, ReadyPagedReplay,
};
pub use world::{
    PagedMixedLimits, PagedMixedOutcome, PagedMixedRequest, PreparedPagedMixed, ReadyPagedMixed,
};

pub use world::{
    PagedCommandLimits, PagedCommandRequest, PagedRawCommandRequest, PreparedPagedCommand,
    ReadyPagedCommandInstall,
};

pub use world::{
    ActiveRuleBinding, CandidatePublicationInput, CandidateRulePublicationReport,
    GovernedActivationInput, GovernedActivationLimits, GovernedAnchorOrigin,
    GovernedCompileContracts, GovernedNodeContract, GovernedNodeLimits, GovernedNodeSummary,
    GovernedRuleBindingError, GovernedRuleCut, GovernedRuleResolutionRequest, GovernedRuleScope,
    VerifiedActiveRulePlan,
};

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime",
    any(test, feature = "test-support")
))]
pub use world::paged_actions::{RulePlanBenchRunConfig, run_full_tick_rule_plan_benchmark_to_json};

pub fn new_claim_agent_action(
    claimer_agent_id: impl Into<String>,
    target_agent_id: impl Into<String>,
) -> events::Action {
    events::Action::ClaimAgent {
        claimer_agent_id: claimer_agent_id.into(),
        target_agent_id: target_agent_id.into(),
        owner_account_id: None,
        chain_id: None,
        nonce: None,
        public_key: None,
        signature: None,
        max_fee: None,
        sybil_attestation: None,
    }
}

pub fn new_release_agent_claim_action(
    claimer_agent_id: impl Into<String>,
    target_agent_id: impl Into<String>,
) -> events::Action {
    events::Action::ReleaseAgentClaim {
        claimer_agent_id: claimer_agent_id.into(),
        target_agent_id: target_agent_id.into(),
        owner_account_id: None,
        chain_id: None,
        nonce: None,
        public_key: None,
        signature: None,
    }
}
