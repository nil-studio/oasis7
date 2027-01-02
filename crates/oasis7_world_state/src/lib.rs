//! Persistent world values, sparse reducers, and concrete codecs.
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_cell {
    pub use oasis7_world_state_records::agent_cell::{
        AGENT_INTENT_V2_SCHEMA_VERSION, AgentActivityStatus, AgentActivityV1, AgentCell,
        AgentIntentAuthorityContext, AgentIntentReplayDisposition, AgentIntentV2,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_claims {
    pub use oasis7_world_state_records::agent_claims::{
        AGENT_CLAIM_ACTIVATION_FEE_BURN_BPS, AGENT_CLAIM_BASE_ACTIVATION_FEE_AMOUNT,
        AGENT_CLAIM_BASE_BOND_AMOUNT, AGENT_CLAIM_BASE_UPKEEP_PER_EPOCH,
        AGENT_CLAIM_FORCED_RECLAIM_PENALTY_BPS, AGENT_CLAIM_GRACE_EPOCHS,
        AGENT_CLAIM_IDLE_FORCED_RECLAIM_EPOCHS, AGENT_CLAIM_IDLE_WARNING_EPOCHS,
        AGENT_CLAIM_RELEASE_COOLDOWN_EPOCHS, AGENT_CLAIM_TIER1_MIN_REPUTATION_SCORE,
        AGENT_CLAIM_TIER2_MIN_REPUTATION_SCORE, AgentClaimCostQuote, AgentClaimFundingSplit,
        AgentClaimUpfrontFundingBreakdown, agent_claim_cap_for_tier, agent_claim_eligible_balance,
        agent_claim_quote, agent_claim_reputation_tier, auto_restricted_starter_claim_amount,
        split_agent_claim_bond_refund, split_agent_claim_spend, split_agent_claim_upfront_funding,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_service_record;
pub mod agent_state {
    pub use oasis7_world_state_records::agent_state::{
        AgentBodyState, AgentState, BodyKernelView, BodyModuleSlot, BodySlotType, CargoEntityEntry,
        CargoEntityKind, DEFAULT_AGENT_HEIGHT_CM, DEFAULT_BODY_FRAME_KIND,
        DEFAULT_BODY_SLOT_CAPACITY, InterfaceConsumptionFailure, RobotBodySpec,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod audit {
    pub use oasis7_world_state_records::audit::{AuditCausedBy, AuditEventKind, AuditFilter};
}
#[cfg(not(target_arch = "wasm32"))]
pub mod capability_authorization {
    pub use oasis7_world_state_records::capability_authorization::{
        CapabilityAgentIdentity, CapabilityAuthorityFinalityBinding,
        CapabilityAuthorityFinalityProof, CapabilityAuthorityRecord,
        CapabilityAuthorizationAuditReceipt, CapabilityAuthorizationNonceRecord,
        CapabilityBudgetAccount, CapabilityEffectReceiptLink, CapabilityInvocationContext,
        CapabilityRevocationState,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod commitment_envelope;
#[cfg(not(target_arch = "wasm32"))]
pub mod consensus {
    pub use oasis7_world_state_control::consensus::{
        DEFAULT_TICK_CONSENSUS_AUTHORITY_SOURCE, RuntimeCommittedTickContext,
        TICK_BLOCK_HEADER_SCHEMA_V1, TICK_BLOCK_HEADER_SCHEMA_V2, TickBlock, TickBlockHeader,
        TickCertificate, TickConsensusDriftReport, TickConsensusRecord,
        TickConsensusRejectionAuditEvent, TickConsensusSubmissionRole, TickExecutionDigest,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod durable_effect_outbox {
    pub use oasis7_world_state_records::durable_effect_outbox::{
        DURABLE_EFFECT_ID_DOMAIN_V1, DURABLE_EFFECT_KEY_PREFIX_V1,
        DURABLE_EFFECT_OUTBOX_JOURNAL_COMMITTED_KEY_V1,
        DURABLE_EFFECT_OUTBOX_JOURNAL_KEY_PREFIX_V1,
        DURABLE_EFFECT_OUTBOX_JOURNAL_TRANSITIONED_KEY_V1, DurableEffectConflictAlertV1,
        DurableEffectDispatchStateV1, DurableEffectExternalAckReceiptV1, DurableEffectOutboxError,
        DurableEffectOutboxJournalEventV1, DurableEffectOutboxKeyV1, DurableEffectOutboxRecordV1,
        DurableEffectOutboxSpecV1, DurableEffectReconcileDecisionV1,
        MAX_DURABLE_OUTBOX_EFFECTS_PER_COMMAND, MAX_DURABLE_OUTBOX_IDENTIFIER_BYTES,
        MAX_DURABLE_OUTBOX_PAYLOAD_BYTES, MAX_DURABLE_OUTBOX_RECORDS, REASON_EFFECT_ID_CONFLICT,
        REASON_OUTBOX_CAPACITY_EXCEEDED, canonical_payload_blake3_hex, derive_durable_effect_id_v1,
        is_durable_outbox_journal_key, validate_hex_digest_64,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod institution_escrow {
    pub use oasis7_world_state_records::institution_escrow::*;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod effect {
    pub use oasis7_world_state_records::effect::{
        CapabilityGrant, EffectIntent, EffectOrigin, EffectReceipt, OriginKind,
        ReceiptParticipantSignature, ReceiptSignature, SignatureAlgorithm,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod error {
    pub use oasis7_world_state_control::error::{RetainedHistoryReadError, WorldError};
}
#[cfg(not(target_arch = "wasm32"))]
pub mod events {
    pub use oasis7_world_state_records::agent_claim_event_builder::AgentClaimedEventInput;
    pub use oasis7_world_state_records::events::{
        Action, ActionEnvelope, CausedBy, CommittedRecipeOrigin, DomainEvent,
        GameplaySubmissionOrigin, IndustryStage, LogisticsOwnerPayout, MainTokenFeeKind,
        MaterialMarketQuote, MaterialTransitPriority, ModuleProfileChanges, ModuleSourcePackage,
        Observation, ObservedAgent, RejectReason,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod formal_retained_history {
    pub use oasis7_world_state_records::formal_retained_history::{
        AgentChatIntentLookupV1, DistinctReorgEpochSummaryV1, FORMAL_RETAINED_HISTORY_SCHEMA_V1,
        FeedbackPublicationLookupV1, FormalRetainedHistoryIndexViewV1, FormalRetainedHistoryRootV1,
        GameTaskControlLookupV1, PaidRetainedTickOriginalV1, PaidRetainedTickReadErrorV1,
        RetainedAgentIntentV1, RetainedCapabilityInvocationContextV1, RetainedCapabilityNonceV1,
        RetainedHistoryLeafV1, RetainedHistoryReadError, RetainedJournalEventV1,
        RetainedJournalTickLocatorV1, RetainedOwnerChatNonceHighWaterV1, RetainedResultRefsV1,
        RetainedTaskChainLinkV1, RetainedTaskChainV1, RetainedWorldServiceResultV1,
        VerifiedFormalRetainedHistoryParentV1, agent_intent_replay_identity_digest,
        capability_invocation_context_key, chat_result_matches, digest_text, encode_retained_leaf,
        feedback_result_matches, game_task_result_lookup, game_task_result_matches,
        invocation_context_matches_receipt, is_correlation_key_digest, is_digest,
        is_terminal_agent_intent, retained_key_digest, retained_leaf,
        retained_tick_consensus_leaves, retained_tick_journal_leaf, validate_result_refs,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod gameplay_capability;
#[cfg(not(target_arch = "wasm32"))]
pub mod gameplay_state {
    pub use oasis7_world_state_records::gameplay_state::{
        AgentClaimControlSourceV1, AgentClaimState, AllianceState, CrisisState, CrisisStatus,
        EconomicContractFulfillmentKind, EconomicContractState, EconomicContractStatus,
        GOVERNANCE_IDENTITY_DEFAULT_MAX_VOTE_WEIGHT, GameplayPolicyState,
        GovernanceIdentityProfileState, GovernanceIdentityStatus, GovernanceProposalState,
        GovernanceProposalStatus, GovernanceVoteBallotState, GovernanceVoteState,
        GovernanceVoteWeightSnapshotState, MetaProgressState, StarterOcClaimState,
        WarParticipantOutcome, WarState,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod governance;
#[cfg(not(target_arch = "wasm32"))]
pub mod main_token {
    pub use oasis7_world_state_records::main_token::{
        DEFAULT_HARDENED_MAIN_TOKEN_MIN_ACCOUNT_EXISTENTIAL_DEPOSIT,
        DEFAULT_HARDENED_MAIN_TOKEN_TX_BASE_FEE, DEFAULT_HARDENED_MAX_AUTO_GRANT_PER_EPOCH,
        FROZEN_MAIN_TOKEN_INITIAL_SUPPLY, FeeGrantPriorityDeduction, MAIN_TOKEN_BPS_DENOMINATOR,
        MAIN_TOKEN_CHAIN_ID_MAX_LEN, MAIN_TOKEN_CONTROLLER_NONCE_KEY_PREFIX,
        MAIN_TOKEN_ED25519_PUBLIC_KEY_HEX_LEN, MAIN_TOKEN_LIVEOPS_EPOCH_AUTO_GRANT_KEY_PREFIX,
        MAIN_TOKEN_MULTISIG_ACCOUNT_PREFIX, MAIN_TOKEN_NODE_ACCOUNT_PREFIX,
        MAIN_TOKEN_PROTOCOL_ACCOUNT_PREFIX, MAIN_TOKEN_SCOPED_ACCOUNT_SUFFIX_MAX_LEN,
        MAIN_TOKEN_SYBIL_ATTESTATION_NONCE_KEY_PREFIX, MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
        MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE, MAIN_TOKEN_TREASURY_BUCKET_MODULE_FEE,
        MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD,
        MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
        MAIN_TOKEN_TREASURY_BUCKET_SECURITY_RESERVE, MAIN_TOKEN_TREASURY_BUCKET_SLASH,
        MAIN_TOKEN_TREASURY_BUCKET_STAKING_REWARD, MAIN_TOKEN_TREASURY_RECIPIENT_PREFIX,
        MainTokenAccountBalance, MainTokenAccountIdKind, MainTokenBurnPolicy, MainTokenConfig,
        MainTokenEconomyAnomalyAlert, MainTokenEconomyAuditReport, MainTokenEconomyAuditThresholds,
        MainTokenEpochIssuanceRecord, MainTokenGenesisAllocationBucketState,
        MainTokenGenesisAllocationPlan, MainTokenInflationPolicy, MainTokenIssuanceSplitPolicy,
        MainTokenNodePointsBridgeDistribution, MainTokenNodePointsBridgeEpochRecord,
        MainTokenScheduledPolicyUpdate, MainTokenSupplyState, MainTokenTreasuryDistribution,
        MainTokenTreasuryDistributionRecord, MainTokenTxFeeQuote,
        RESTRICTED_STARTER_CLAIM_GRANT_SPEND_SCOPE_SLOT_1_ONLY, RestrictedStarterClaimGrantState,
        RestrictedStarterClaimGrantStatus, RestrictedStarterClaimLiveopsPoolTopUpRecord,
        RestrictedStarterClaimRefundSink, STARTER_SYBIL_ATTESTATION_SIGNATURE_V1_PREFIX,
        StarterSybilAttestationRecordV1, StarterSybilAttestationScopeV1,
        canonical_main_token_user_account_id_from_public_key, checked_add_liveops_epoch_auto_grant,
        classify_canonical_main_token_account_id, combine_liveops_epoch_auto_grant_u128,
        compute_main_token_base_fee_burn_amount, deduct_fee_from_grant_then_liquid,
        is_allowed_main_token_protocol_byte, is_authorized_starter_sybil_attester_public_key,
        is_main_token_genesis_direct_treasury_bucket, is_main_token_treasury_distribution_bucket,
        is_reserved_main_token_controller_nonce_key, is_zero_balance_ordinary_main_token_account,
        liveops_epoch_auto_grant_hi_key, liveops_epoch_auto_grant_lo_key,
        main_token_account_id_from_node_public_key, main_token_account_total_balance,
        main_token_bucket_unlocked_amount, main_token_controller_nonce_key,
        normalize_ed25519_public_key_hex, parse_canonical_main_token_user_account_pubkey,
        parse_main_token_treasury_recipient, production_hardened_main_token_config,
        quote_main_token_tx_fee, read_liveops_epoch_auto_grant_from_nonces,
        sign_starter_sybil_attestation_v1, split_liveops_epoch_auto_grant_u128,
        starter_sybil_attestation_signing_payload_v1, starter_sybil_consumed_nonce_key,
        validate_canonical_ed25519_public_key_hex, validate_canonical_main_token_account_id,
        validate_main_token_chain_id_binding, validate_main_token_chain_id_format,
        validate_main_token_config_bounds, validate_main_token_deterministic_expiry,
        validate_main_token_recipient_existential_deposit,
        validate_next_main_token_controller_nonce, verify_starter_sybil_attestation_v1,
        write_liveops_epoch_auto_grant_to_nonces,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod manifest {
    pub use oasis7_world_state_records::manifest::{
        ConflictKind, Manifest, ManifestPatch, ManifestPatchOp, ManifestUpdate, PatchConflict,
        PatchMergeResult, PatchOpKind, PatchOpSummary, apply_manifest_patch,
        apply_manifest_patch_ops, diff_manifest, merge_manifest_patches,
        merge_manifest_patches_with_conflicts,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod modules {
    pub use oasis7_world_state_records::modules::{
        EconomyModuleKind, FactoryBuildDecision, FactoryBuildRequest, FactoryModuleApi,
        FactoryModuleSpec, FactoryProfileV1, GameplayContract, GameplayModuleKind,
        MaterialDefaultPriority, MaterialProfileV1, MaterialStack, MaterialTransportLossClass,
        ModuleAbiContract, ModuleActivation, ModuleArtifact, ModuleArtifactIdentity, ModuleCache,
        ModuleChangeSet, ModuleCommandCatalogEntry, ModuleDeactivation, ModuleEvent,
        ModuleEventKind, ModuleKind, ModuleLimits, ModuleManifest, ModuleRecord, ModuleRegistry,
        ModuleRole, ModuleSubscription, ModuleSubscriptionStage, ModuleUpgrade, ProductModuleApi,
        ProductModuleSpec, ProductProfileV1, ProductValidationDecision, ProductValidationRequest,
        RecipeExecutionPlan, RecipeExecutionRequest, RecipeModuleApi, RecipeModuleSpec,
        RecipeProfileV1, module_command_catalog,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod node_points {
    pub use oasis7_agent_api::world_action::{EpochSettlementReport, NodeSettlement};
}
#[cfg(not(target_arch = "wasm32"))]
pub mod observation_projection;
#[cfg(not(target_arch = "wasm32"))]
pub mod owner_budget_quote;
#[cfg(not(target_arch = "wasm32"))]
pub mod policy {
    pub use oasis7_world_state_records::policy::{
        BorrowedPolicyDecision, PolicyDecision, PolicyDecisionRecord, PolicyRule, PolicySet,
        PolicyWhen,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod reward_asset {
    pub use oasis7_world_state_records::reward_asset::{
        NodeAssetBalance, NodeRewardMintRecord, ProtocolPowerReserve,
        REWARD_MINT_SIGNATURE_V1_PREFIX, REWARD_MINT_SIGNATURE_V2_PREFIX,
        REWARD_REDEEM_SIGNATURE_V1_PREFIX, RewardAssetConfig, RewardAssetInvariantReport,
        RewardAssetInvariantViolation, RewardSignatureGovernancePolicy, SystemOrderPoolBudget,
        reward_mint_signature_v1, reward_mint_signature_v2, reward_redeem_signature_v1,
        verify_reward_mint_signature_v2, verify_reward_redeem_signature_v1,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod rules;
#[cfg(not(target_arch = "wasm32"))]
pub mod snapshot;
#[cfg(not(target_arch = "wasm32"))]
pub mod snapshot_delta;
#[cfg(not(target_arch = "wasm32"))]
pub mod spatial_beacon_conflict;
#[cfg(not(target_arch = "wasm32"))]
pub mod spatial_storm_upside;
#[cfg(not(target_arch = "wasm32"))]
pub mod standing_policy {
    pub use oasis7_agent_api::dilemma_projection::*;
    pub use oasis7_agent_api::standing_policy::*;
    pub use oasis7_world_state_control::standing_policy::{
        StandingPolicyAdmissionInputV1, StandingPolicyAdmissionOutcomeV1,
        StandingPolicyAgencyControlRequestV1, StandingPolicyControlContextV1,
        StandingPolicyControlOutcomeV1, StandingPolicyReconciliationReportV1,
        StandingPolicyRejectionV1, StandingPolicySettlementOutcomeV1,
        apply_standing_policy_owner_operation, evaluate_standing_policy_submission,
        settle_standing_policy_request,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod duo_rd_fast_track;
#[cfg(not(target_arch = "wasm32"))]
pub mod frontier_survey_ledger;
#[cfg(not(target_arch = "wasm32"))]
pub mod merit_reputation_tracks;
#[cfg(not(target_arch = "wasm32"))]
pub mod peacetime_coordination_and_season;
#[cfg(not(target_arch = "wasm32"))]
pub mod phase4_wave2_tactical_digest;
#[cfg(not(target_arch = "wasm32"))]
pub mod pitstop_and_regional_recognition;
#[cfg(not(target_arch = "wasm32"))]
pub mod regional_charter_sink;
#[cfg(not(target_arch = "wasm32"))]
pub mod spatial_tradeoff_and_substitution;
#[cfg(not(target_arch = "wasm32"))]
pub mod state;
#[cfg(not(target_arch = "wasm32"))]
pub mod subsurface_discovery;
#[cfg(not(target_arch = "wasm32"))]
pub mod veteran_doctrine_and_corridor;

#[cfg(not(target_arch = "wasm32"))]
pub mod builtin_factory_catalog {
    pub use oasis7_agent_api::world_quote::{
        builtin_factory_spec, builtin_or_progression_factory_spec, progression_factory_spec,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod builtin_recipe_catalog {
    pub use oasis7_agent_api::world_quote::{
        builtin_or_progression_recipe_plan, builtin_recipe_plan, progression_mining_recipe_plan,
        supply_chain_progression_recipe_plan,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_feedback_contract {
    pub use oasis7_world_state_control::cognition_feedback_contract::{
        RuntimeFeedbackOutboxRecordV1, RuntimeFeedbackProjectionV1, RuntimeFeedbackRequestV1,
        validate_runtime_feedback_disposition,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_recovery {
    pub use oasis7_agent_api::world_cognition::{
        CognitionRecoveryError, RuntimeCognitionBaseBindingV1, RuntimeCognitionCommitRequestV1,
        RuntimeCognitionResponseArtifactV1, cognition_digest_v1,
    };
    pub use oasis7_world_state_control::cognition_feedback_contract::{
        RuntimeFeedbackOutboxRecordV1, RuntimeFeedbackProjectionV1, RuntimeFeedbackRequestV1,
    };
    pub use oasis7_world_state_control::cognition_recovery::{
        CognitionCrashPrefix, CognitionReceiptViewV1, CognitionResponseRecordV1,
        CognitionSnapshotV1, RuntimeReceiptLineageV1, WorldCommitRecordV1, WorldRootViewV1,
        default_cognition_persistence_projection, response_artifact_digest,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_scheduler {
    pub use oasis7_world_state_control::cognition_scheduler::{
        SchedulerCursorV1, SchedulerEnqueueOutcome, SchedulerError, SchedulerExecutionMetrics,
        SchedulerPolicyV1, SchedulerWakeV1,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition_wake {
    pub use oasis7_agent_api::legacy_scheduler::{
        CognitionContextDigestsV1, CognitionContinuationProposalV1,
        CognitionContinuationResumeRequestV1, CognitionWakeDispositionV1, ContinuationBudgetV1,
        ContinuationStatusV1, WakeConditionError, WakeConditionV1, WakeConditionValidator,
        WakeEvaluation, WakeEvaluationContext,
    };
    pub use oasis7_world_state_control::cognition_wake::{
        AgentContinuation, CognitionBudgetConsumptionV1, CognitionWakeHandoffResultV1,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod service_admission {
    pub use oasis7_client_api::legacy_world_service::*;
    pub use oasis7_client_api::world_service::*;
    pub use oasis7_client_api::world_service_wire::{
        AgentSignerDelegationChangeV1, FeedbackAckIntentV1, SignedReadRequest,
    };
    pub use oasis7_world_state_records::service_admission::correlation;
    pub mod participant {
        pub use oasis7_world_state_records::service_admission::participant::{
            ParticipantEntryPolicyV1, ParticipantOperationV1, ParticipantRegistryV1, account_key,
            business_digest, operation_key,
        };
    }
    pub mod participant_control {
        pub use oasis7_world_state_records::service_admission::participant_control::{
            ApprovalV1, ControlChangeV1, ControlOutcomeV1, ControlRequestV1, CurrentProduction,
            Fingerprint, HandoverOffer, ParticipantControlV1, ProductionGrantV1, binding_digest,
            proof, transaction,
        };
    }
    pub mod participant_policy {
        pub use oasis7_world_state_records::service_admission::participant_policy::{
            DevLocalParticipantPolicyAuthorizationV1, PARTICIPANT_DEVLOCAL_POLICY_INSTALL_DOMAIN,
            PARTICIPANT_DEVLOCAL_POLICY_UPDATE_DOMAIN, PARTICIPANT_MIGRATION_MANIFEST_DOMAIN,
            PARTICIPANT_MIGRATION_OWNER_DOMAIN, PARTICIPANT_POLICY_INSTALL_DOMAIN,
            PARTICIPANT_POLICY_UPDATE_DOMAIN, ParticipantMigrationBindingV1,
            ParticipantMigrationManifestV1, ParticipantPolicyAuthorizationV1,
            ParticipantPolicyProofV1, devlocal_policy_signing_domain, migration_receipt,
            policy_digest, policy_proposal_commitment, policy_signing_payload,
        };
    }
}
#[cfg(not(target_arch = "wasm32"))]
pub mod types {
    pub use oasis7_agent_api::world_action::MaterialLedgerId;

    pub type WorldTime = u64;
    pub type WorldEventId = u64;
    pub type ActionId = u64;
    pub type IntentSeq = u64;
    pub type ProposalId = u64;
    pub type PatchPath = Vec<String>;
}
#[cfg(not(target_arch = "wasm32"))]
pub mod util {
    pub use oasis7_world_state_control::util::{
        JsonHashWorkErrorV1, atomic_write_bytes_to_path, atomic_write_json_to_path,
        deserialize_btreemap_u64_keys, hash_json, hash_json_with_work_v1,
        measure_json_with_work_v1, read_json_from_path, sha256_hex, sync_directory,
        to_canonical_cbor, write_json_to_path,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod world;
#[cfg(not(target_arch = "wasm32"))]
pub mod world_event {
    pub use oasis7_world_state_records::world_event::{
        CapabilityAuthorizationEvent, ModuleRuntimeChargeEvent, WorldEvent, WorldEventBody,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod world_rules;
#[cfg(not(target_arch = "wasm32"))]
pub use agent_cell::*;
#[cfg(not(target_arch = "wasm32"))]
pub use agent_claims::*;
#[cfg(not(target_arch = "wasm32"))]
pub use agent_state::*;
#[cfg(not(target_arch = "wasm32"))]
pub use audit::*;
#[cfg(not(target_arch = "wasm32"))]
pub use builtin_factory_catalog::*;
#[cfg(not(target_arch = "wasm32"))]
pub use builtin_recipe_catalog::*;
#[cfg(not(target_arch = "wasm32"))]
pub use capability_authorization::*;
#[cfg(not(target_arch = "wasm32"))]
pub use cognition_feedback_contract::*;
#[cfg(not(target_arch = "wasm32"))]
pub use cognition_recovery::*;
#[cfg(not(target_arch = "wasm32"))]
pub use cognition_scheduler::*;
#[cfg(not(target_arch = "wasm32"))]
pub use cognition_wake::*;
#[cfg(not(target_arch = "wasm32"))]
pub use commitment_envelope::*;
#[cfg(not(target_arch = "wasm32"))]
pub use consensus::*;
#[cfg(not(target_arch = "wasm32"))]
pub use durable_effect_outbox::*;
#[cfg(not(target_arch = "wasm32"))]
pub use effect::*;
#[cfg(not(target_arch = "wasm32"))]
pub use error::*;
#[cfg(not(target_arch = "wasm32"))]
pub use events::*;
#[cfg(not(target_arch = "wasm32"))]
pub use formal_retained_history::*;
#[cfg(not(target_arch = "wasm32"))]
pub use gameplay_state::*;
#[cfg(not(target_arch = "wasm32"))]
pub use governance::*;
#[cfg(not(target_arch = "wasm32"))]
pub use institution_escrow::*;
#[cfg(not(target_arch = "wasm32"))]
pub use main_token::*;
#[cfg(not(target_arch = "wasm32"))]
pub use manifest::*;
#[cfg(not(target_arch = "wasm32"))]
pub use modules::*;
#[cfg(not(target_arch = "wasm32"))]
pub use node_points::*;
#[cfg(not(target_arch = "wasm32"))]
pub use policy::*;
#[cfg(not(target_arch = "wasm32"))]
pub use reward_asset::*;
#[cfg(not(target_arch = "wasm32"))]
pub use rules::*;
#[cfg(not(target_arch = "wasm32"))]
pub use snapshot::*;
#[cfg(not(target_arch = "wasm32"))]
pub use snapshot_delta::*;
#[cfg(not(target_arch = "wasm32"))]
pub use spatial_beacon_conflict::*;
#[cfg(not(target_arch = "wasm32"))]
pub use standing_policy::*;
#[cfg(not(target_arch = "wasm32"))]
pub use state::*;
#[cfg(not(target_arch = "wasm32"))]
pub use types::*;
#[cfg(not(target_arch = "wasm32"))]
pub use world::*;
#[cfg(not(target_arch = "wasm32"))]
pub use world_event::*;
#[cfg(not(target_arch = "wasm32"))]
pub use world_rules::*;
#[cfg(not(target_arch = "wasm32"))]
pub mod codec;
#[cfg(not(target_arch = "wasm32"))]
pub mod cognition {
    pub use oasis7_agent_api::world_cognition::finality_binding_is_legal;
    pub use oasis7_world_state_control::cognition::{
        WorldStateHashInput, cognition_digest_with_control, is_canonical_identifier,
        world_state_binding_digest_v1,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub mod segmentation;

#[cfg(not(target_arch = "wasm32"))]
mod task_terminal_v2 {
    pub use oasis7_world_state_records::task_terminal_v2::{
        TaskTerminalIndexV2, TaskTerminalRecordV2,
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub use task_terminal_v2::{TaskTerminalIndexV2, TaskTerminalRecordV2};

#[cfg(not(target_arch = "wasm32"))]
pub mod snapshot_view {
    use crate::{
        commitment_envelope::AuthorizationRootCommitmentView,
        control_page_cbor::{
            ControlFamilyV1, ControlPageContext, ControlPageData, ControlPageError,
            ControlQueueCursor, ControlQueueInfo, ControlQueueLocator, ControlQueuePage,
            ControlRecordDataCompletion, IndexedActionSnapshot, IndexedEffectSnapshot,
        },
        effect::EffectIntent,
        events::ActionEnvelope,
    };
    use oasis7_formal_protocol::{
        incremental_execution::{ExecutionError, RootSetV1},
        incremental_state::MerkleNodeReader,
        incremental_value::ValueNodeReader,
    };
    use oasis7_proto::memory_budget::ReservedValue;
    use oasis7_world_state_effects::snapshot_view::SnapshotView as EffectsSnapshotView;
    pub use oasis7_world_state_effects::snapshot_view::{
        CheckpointNamespacePrefix, CheckpointNamespacePrefixWork,
    };
    use std::{
        io::Write,
        ops::{Deref, DerefMut},
        sync::Arc,
    };

    #[repr(transparent)]
    pub struct SnapshotView<R>(#[doc(hidden)] pub EffectsSnapshotView<R>);

    impl<R> Clone for SnapshotView<R> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    impl<R> Deref for SnapshotView<R> {
        type Target = EffectsSnapshotView<R>;
        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    impl<R> DerefMut for SnapshotView<R> {
        fn deref_mut(&mut self) -> &mut Self::Target {
            &mut self.0
        }
    }

    impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> SnapshotView<R> {
        pub fn new(roots: Arc<RootSetV1>, source: Arc<R>) -> Result<Self, ExecutionError> {
            EffectsSnapshotView::new(roots, source).map(Self)
        }

        pub fn new_bounded<C: FnMut() -> bool>(
            roots: Arc<ReservedValue<RootSetV1>>,
            source: Arc<R>,
            ctx: &mut ControlPageContext<'_, C>,
        ) -> Result<Self, ControlPageError> {
            EffectsSnapshotView::new_bounded(roots, source, &mut ctx.0.0.0.0).map(Self)
        }

        pub fn read_control_page<C: FnMut() -> bool>(
            &self,
            family: ControlFamilyV1,
            index: u64,
            ctx: &mut ControlPageContext<'_, C>,
        ) -> Result<ReservedValue<ControlPageData>, ControlPageError> {
            self.0.read_control_page(family, index, &mut ctx.0.0.0.0)
        }

        pub fn read_action_original<C: FnMut() -> bool>(
            &self,
            page: &ReservedValue<ControlPageData>,
            slot: usize,
            max_original_bytes: usize,
            ctx: &mut ControlPageContext<'_, C>,
        ) -> Result<ReservedValue<ActionEnvelope>, ControlPageError> {
            self.0
                .read_action_original(page, slot, max_original_bytes, &mut ctx.0.0.0.0)
        }

        pub fn read_effect_original<C: FnMut() -> bool>(
            &self,
            page: &ReservedValue<ControlPageData>,
            slot: usize,
            max_original_bytes: usize,
            ctx: &mut ControlPageContext<'_, C>,
        ) -> Result<ReservedValue<EffectIntent>, ControlPageError> {
            self.0
                .read_effect_original(page, slot, max_original_bytes, &mut ctx.0.0.0.0)
        }

        pub fn stream_control_record<C: FnMut() -> bool>(
            &self,
            page: &ReservedValue<ControlPageData>,
            slot: usize,
            ctx: &mut ControlPageContext<'_, C>,
            out: &mut impl Write,
        ) -> Result<ControlRecordDataCompletion, ControlPageError> {
            self.0
                .stream_control_record(page, slot, &mut ctx.0.0.0.0, out)
        }

        pub fn control_queue_info<C: FnMut() -> bool>(
            &self,
            f: ControlFamilyV1,
            ctx: &mut ControlPageContext<'_, C>,
        ) -> Result<ControlQueueInfo, ControlPageError> {
            self.0.control_queue_info(f, &mut ctx.0.0.0.0)
        }

        pub fn read_control_queue_page<C: FnMut() -> bool>(
            &self,
            f: ControlFamilyV1,
            page: u64,
            ctx: &mut ControlPageContext<'_, C>,
        ) -> Result<ReservedValue<ControlQueuePage>, ControlPageError> {
            self.0.read_control_queue_page(f, page, &mut ctx.0.0.0.0)
        }

        pub fn stream_control_queue_record<C: FnMut() -> bool>(
            &self,
            page: &ReservedValue<ControlQueuePage>,
            locator: &ControlQueueLocator,
            ctx: &mut ControlPageContext<'_, C>,
            out: &mut impl Write,
        ) -> Result<ControlRecordDataCompletion, ControlPageError> {
            self.0
                .stream_control_queue_record(page, locator, &mut ctx.0.0.0.0, out)
        }

        pub fn open_control_queue<C: FnMut() -> bool>(
            &self,
            f: ControlFamilyV1,
            ctx: &mut ControlPageContext<'_, C>,
        ) -> Result<ControlQueueCursor, ControlPageError> {
            self.0.open_control_queue(f, &mut ctx.0.0.0.0)
        }

        pub fn next_control_queue_page<C: FnMut() -> bool>(
            &self,
            cursor: &mut ControlQueueCursor,
            ctx: &mut ControlPageContext<'_, C>,
        ) -> Result<Option<ReservedValue<ControlQueuePage>>, ControlPageError> {
            self.0.next_control_queue_page(cursor, &mut ctx.0.0.0.0)
        }

        pub fn indexed_effect_snapshot<C: FnMut() -> bool>(
            &self,
            ctx: &mut ControlPageContext<'_, C>,
            maximum: usize,
        ) -> Result<IndexedEffectSnapshot, ControlPageError> {
            self.0.indexed_effect_snapshot(&mut ctx.0.0.0.0, maximum)
        }

        pub fn effect_authorization_root_data<C: FnMut() -> bool>(
            &self,
            view: &AuthorizationRootCommitmentView<'_>,
            ctx: &mut ControlPageContext<'_, C>,
            maximum: usize,
        ) -> Result<[u8; 32], ControlPageError> {
            self.0
                .effect_authorization_root_data(view, &mut ctx.0.0.0.0, maximum)
        }

        pub fn indexed_action_snapshot<C: FnMut() -> bool>(
            &self,
            ctx: &mut ControlPageContext<'_, C>,
            max_output_bytes: usize,
        ) -> Result<IndexedActionSnapshot, ControlPageError> {
            self.0
                .indexed_action_snapshot(&mut ctx.0.0.0.0, max_output_bytes)
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub mod session_delegation {
    pub use oasis7_world_state_control::session_delegation::{
        AuthorityOutcome, PaidSessionAuthorityStep, PreparedSessionRegistryInstall,
        ReadySessionRegistryInstall, SessionActorInstallAllocations, SessionAuthorityChange,
        SessionAuthorityError, SessionAuthorityOriginal, SessionAuthorityPrefix,
        SessionAuthorityView, SessionDelegationRegistry, SessionDelegationRow,
        SessionHistoryInstallAllocations, SessionProofInstallAllocation, SessionQuotaSpend,
        SessionRegistryCommitment, SessionRegistryInstallAllocations, SessionRevocationRecord,
        prepare_registry_commitment,
    };
}

#[cfg(not(target_arch = "wasm32"))]
pub mod control_page_cbor;

#[cfg(not(target_arch = "wasm32"))]
pub use oasis7_world_state_publications::{
    AsPublicationWorldMut, AsPublicationWorldView, PublicationWorldMut, PublicationWorldView,
};

#[cfg(not(target_arch = "wasm32"))]
fn wave2_reputation_hook(any: &dyn std::any::Any, agent_id: &str, eval_tick: u64) -> Option<i64> {
    let world = any.downcast_ref::<WorldState>()?;
    Some(
        crate::merit_reputation_tracks::effective_claim_acquisition_reputation_score_at(
            world, agent_id, eval_tick,
        ),
    )
}

#[cfg(not(target_arch = "wasm32"))]
impl AsPublicationWorldView for WorldState {
    fn as_publication_world_view(&self) -> PublicationWorldView<'_> {
        PublicationWorldView {
            world_rules: &self.world_rules,
            time: self.time,
            agents: &self.agents,
            agent_intent_ledger: &self.agent_intent_ledger,
            resources: &self.resources,
            materials: &self.materials,
            material_ledgers: &self.material_ledgers,
            material_profiles: &self.material_profiles,
            pending_material_transits_len: self.pending_material_transits.len(),
            latest_product_validation: &self.latest_product_validation,
            alliances: &self.alliances,
            data_access_permissions: &self.data_access_permissions,
            economic_contracts: &self.economic_contracts,
            agent_claims: &self.agent_claims,
            agent_claim_acquisition_sequences: &self.agent_claim_acquisition_sequences,
            starter_oc_claims: &self.starter_oc_claims,
            authenticated_collect_data_last_nonces: &self.authenticated_collect_data_last_nonces,
            agent_claim_last_processed_epoch: self.agent_claim_last_processed_epoch,
            contract_pair_last_success_settled_at: &self.contract_pair_last_success_settled_at,
            reputation_reward_window_started_at: &self.reputation_reward_window_started_at,
            reputation_reward_window_accumulated: &self.reputation_reward_window_accumulated,
            reputation_scores: &self.reputation_scores,
            wars: &self.wars,
            governance_votes: &self.governance_votes,
            governance_proposals: &self.governance_proposals,
            governance_identity_profiles: &self.governance_identity_profiles,
            crises: &self.crises,
            meta_progress: &self.meta_progress,
            gameplay_policy: &self.gameplay_policy,
            governance_finality_signer_registry: self.governance_finality_signer_registry.as_ref(),
            agent_location_authorities: &self.agent_location_authorities,
            location_anchors: &self.location_anchors,
            factories: &self.factories,
            retired_factory_ids: &self.retired_factory_ids,
            main_token_config: &self.main_token_config,
            main_token_supply: &self.main_token_supply,
            main_token_balances: &self.main_token_balances,
            restricted_starter_claim_grants: &self.restricted_starter_claim_grants,
            main_token_genesis_buckets: &self.main_token_genesis_buckets,
            main_token_epoch_issuance_records: &self.main_token_epoch_issuance_records,
            main_token_treasury_balances: &self.main_token_treasury_balances,
            main_token_claim_nonces: &self.main_token_claim_nonces,
            main_token_transfer_nonces: &self.main_token_transfer_nonces,
            main_token_scheduled_policy_updates: &self.main_token_scheduled_policy_updates,
            main_token_node_points_bridge_records: &self.main_token_node_points_bridge_records,
            main_token_treasury_distribution_records: &self
                .main_token_treasury_distribution_records,
            restricted_starter_claim_liveops_pool_top_up_records: &self
                .restricted_starter_claim_liveops_pool_top_up_records,
            reward_asset_config: &self.reward_asset_config,
            node_asset_balances: &self.node_asset_balances,
            protocol_power_reserve: &self.protocol_power_reserve,
            reward_mint_records: &self.reward_mint_records,
            node_redeem_nonces: &self.node_redeem_nonces,
            system_order_pool_budgets: &self.system_order_pool_budgets,
            node_identity_bindings: &self.node_identity_bindings,
            node_main_token_account_bindings: &self.node_main_token_account_bindings,
            governance_validator_admissions: &self.governance_validator_admissions,
            governance_finality_key_rotations: &self.governance_finality_key_rotations,
            governance_bootstrap_finality_key_rotations: &self
                .governance_bootstrap_finality_key_rotations,
            governance_main_token_controller_registry: &self
                .governance_main_token_controller_registry,
            governance_authorization_nonces: &self.governance_authorization_nonces,
            reward_signature_governance_policy: &self.reward_signature_governance_policy,
            host_world: Some(self),
            wave2_acquisition_reputation_hook: Some(wave2_reputation_hook),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl AsPublicationWorldMut for WorldState {
    fn as_publication_world_mut(&mut self) -> PublicationWorldMut<'_> {
        PublicationWorldMut {
            world_rules: &mut self.world_rules,
            agents: &mut self.agents,
            agent_intent_ledger: &mut self.agent_intent_ledger,
            resources: &mut self.resources,
            materials: &mut self.materials,
            material_ledgers: &mut self.material_ledgers,
            latest_product_validation: &mut self.latest_product_validation,
            alliances: &mut self.alliances,
            data_access_permissions: &mut self.data_access_permissions,
            economic_contracts: &mut self.economic_contracts,
            agent_claims: &mut self.agent_claims,
            agent_claim_acquisition_sequences: &mut self.agent_claim_acquisition_sequences,
            starter_oc_claims: &mut self.starter_oc_claims,
            authenticated_collect_data_last_nonces: &mut self
                .authenticated_collect_data_last_nonces,
            agent_claim_last_processed_epoch: &mut self.agent_claim_last_processed_epoch,
            contract_pair_last_success_settled_at: &mut self.contract_pair_last_success_settled_at,
            reputation_reward_window_started_at: &mut self.reputation_reward_window_started_at,
            reputation_reward_window_accumulated: &mut self.reputation_reward_window_accumulated,
            reputation_scores: &mut self.reputation_scores,
            wars: &mut self.wars,
            governance_votes: &mut self.governance_votes,
            governance_proposals: &mut self.governance_proposals,
            crises: &mut self.crises,
            meta_progress: &mut self.meta_progress,
            main_token_supply: &mut self.main_token_supply,
            main_token_balances: &mut self.main_token_balances,
            restricted_starter_claim_grants: &mut self.restricted_starter_claim_grants,
            main_token_genesis_buckets: &mut self.main_token_genesis_buckets,
            main_token_epoch_issuance_records: &mut self.main_token_epoch_issuance_records,
            main_token_treasury_balances: &mut self.main_token_treasury_balances,
            main_token_claim_nonces: &mut self.main_token_claim_nonces,
            main_token_transfer_nonces: &mut self.main_token_transfer_nonces,
            main_token_scheduled_policy_updates: &mut self.main_token_scheduled_policy_updates,
            main_token_node_points_bridge_records: &mut self.main_token_node_points_bridge_records,
            main_token_treasury_distribution_records: &mut self
                .main_token_treasury_distribution_records,
            restricted_starter_claim_liveops_pool_top_up_records: &mut self
                .restricted_starter_claim_liveops_pool_top_up_records,
            node_asset_balances: &mut self.node_asset_balances,
            protocol_power_reserve: &mut self.protocol_power_reserve,
            reward_mint_records: &mut self.reward_mint_records,
            node_redeem_nonces: &mut self.node_redeem_nonces,
            system_order_pool_budgets: &mut self.system_order_pool_budgets,
            node_identity_bindings: &mut self.node_identity_bindings,
            node_main_token_account_bindings: &mut self.node_main_token_account_bindings,
            governance_validator_admissions: &mut self.governance_validator_admissions,
            governance_finality_key_rotations: &mut self.governance_finality_key_rotations,
            governance_bootstrap_finality_key_rotations: &mut self
                .governance_bootstrap_finality_key_rotations,
            governance_main_token_controller_registry: &mut self
                .governance_main_token_controller_registry,
            governance_authorization_nonces: &mut self.governance_authorization_nonces,
        }
    }
}
