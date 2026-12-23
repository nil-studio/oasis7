//! Persistent world values, sparse reducers, and concrete codecs.
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_cell;
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_claims;
#[cfg(not(target_arch = "wasm32"))]
pub mod agent_service_record;
pub mod agent_state;
#[cfg(not(target_arch = "wasm32"))]
pub mod audit;
#[cfg(not(target_arch = "wasm32"))]
pub mod capability_authorization;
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
pub mod effect;
#[cfg(not(target_arch = "wasm32"))]
pub mod error {
    pub use oasis7_world_state_control::error::{RetainedHistoryReadError, WorldError};
}
#[cfg(not(target_arch = "wasm32"))]
pub mod events;
#[cfg(not(target_arch = "wasm32"))]
pub mod formal_retained_history;
#[cfg(not(target_arch = "wasm32"))]
pub mod gameplay_capability;
#[cfg(not(target_arch = "wasm32"))]
pub mod gameplay_state;
#[cfg(not(target_arch = "wasm32"))]
pub mod governance;
#[cfg(not(target_arch = "wasm32"))]
pub mod main_token;
#[cfg(not(target_arch = "wasm32"))]
pub mod manifest;
#[cfg(not(target_arch = "wasm32"))]
pub mod modules;
#[cfg(not(target_arch = "wasm32"))]
pub mod node_points {
    pub use oasis7_agent_api::world_action::{EpochSettlementReport, NodeSettlement};
}
#[cfg(not(target_arch = "wasm32"))]
pub mod observation_projection;
#[cfg(not(target_arch = "wasm32"))]
pub mod policy;
#[cfg(not(target_arch = "wasm32"))]
pub mod reward_asset;
#[cfg(not(target_arch = "wasm32"))]
pub mod rules;
#[cfg(not(target_arch = "wasm32"))]
pub mod snapshot;
#[cfg(not(target_arch = "wasm32"))]
pub mod snapshot_delta;
#[cfg(not(target_arch = "wasm32"))]
pub mod spatial_beacon_conflict;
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
pub mod state;
#[cfg(not(target_arch = "wasm32"))]
pub mod subsurface_discovery;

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
pub mod service_admission;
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
pub mod world_event;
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
mod task_terminal_v2;
#[cfg(not(target_arch = "wasm32"))]
pub use task_terminal_v2::*;

#[cfg(not(target_arch = "wasm32"))]
pub mod snapshot_view {
    use crate::control_page_cbor::{ControlPageContext, ControlPageError};
    use oasis7_formal_protocol::{
        incremental_execution::{ExecutionError, RootSetV1},
        incremental_state::MerkleNodeReader,
        incremental_value::ValueNodeReader,
    };
    use oasis7_proto::memory_budget::ReservedValue;
    use oasis7_world_state_control::snapshot_view::SnapshotView as InnerSnapshotView;
    pub use oasis7_world_state_control::snapshot_view::{
        CheckpointNamespacePrefix, CheckpointNamespacePrefixWork,
    };
    use std::{
        ops::{Deref, DerefMut},
        sync::Arc,
    };

    #[repr(transparent)]
    pub struct SnapshotView<R>(#[doc(hidden)] pub InnerSnapshotView<R>);

    impl<R> Clone for SnapshotView<R> {
        fn clone(&self) -> Self {
            Self(self.0.clone())
        }
    }

    impl<R> Deref for SnapshotView<R> {
        type Target = InnerSnapshotView<R>;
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
            InnerSnapshotView::new(roots, source).map(Self)
        }

        pub fn new_bounded<C: FnMut() -> bool>(
            roots: Arc<ReservedValue<RootSetV1>>,
            source: Arc<R>,
            ctx: &mut ControlPageContext<'_, C>,
        ) -> Result<Self, ControlPageError> {
            InnerSnapshotView::new_bounded(roots, source, &mut ctx.0).map(Self)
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

#[cfg(test)]
mod module_output_wire_tests;
