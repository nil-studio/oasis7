//! Process-local execution driver state; no serialized authority.
use super::*;

pub struct NodeRuntimeExecutionDriver {
    pub state_path: std::path::PathBuf,
    pub world_dir: std::path::PathBuf,
    pub records_dir: std::path::PathBuf,
    pub simulator_world_dir: std::path::PathBuf,
    pub execution_store: LocalCasStore,
    pub state: ExecutionBridgeState,
    pub execution_world: RuntimeWorld,
    pub simulator_mirror: WorldKernel,
    pub execution_sandbox: Box<dyn ModuleSandbox + Send>,
    pub hot_window_heights: u64,
    pub checkpoint_interval_heights: u64,
    pub checkpoint_keep_latest: usize,
    pub retention_reconcile_pending: bool,
    pub retention_reconcile_next_height: Option<u64>,
    /// Host-side continuation marker for a staged product-validation intent.
    /// It is deliberately outside the runtime state root and is cleared after
    /// the authoritative per-height record is published.
    pub(crate) pending_product_validation_intent: Option<ProductValidationIntentMarkerV1>,
    pub devlocal_participant: crate::execution_config::DevLocalParticipantConfig,
    pub staged_governed_policy_bundle:
        Option<Box<oasis7_chain_node_ops::governed_participant_policy::GovernedParticipantPolicyBundleV1>>,
    pub local_execution_bootstrap: Option<NodeExecutionBootstrap>,
    pub controlled_capture_enabled: bool,
    /// Enabled only by the formal executor after qualified-parent attachment.
    pub formal_retention_enabled: bool,
    pub participant_input: Option<Box<oasis7_runtime::service_admission::participant_handover::transaction::retained::Batch>>,
    pub participant_output: Option<Box<oasis7_runtime::service_admission::participant_handover::transaction::retained::Evidence>>,
    pub formal_retention_delta:
        Option<oasis7_distfs::controlled_authority::formal::business_index::BusinessIndexDeltaV1>,
    pub formal_new_results: Vec<oasis7_world_service::CanonicalIntentResultV1>,
    pub formal_event_root: Option<String>,
    pub formal_unpruned_journal: Option<oasis7_runtime::Journal>,
    pub formal_journal_cursors: Vec<(u64, u64)>,
    /// Diagnostic resource identity only; this field grants no write authority.
    pub resource_identity: Option<ExecutionResourceIdentity>,
    pub(crate) bft_execution: Option<super::bft_execution::BftExecutionState>,
    // Keep inactive V2 state pointer-sized for the existing non-BFT stack paths.
    pub(crate) bft_execution_v2: Option<Box<super::bft_execution::BftExecutionStateV2>>,
    /// Set when a BFT sidecar exists so legacy restore cannot consume it as a Pos history.
    pub bft_mode_required: bool,
}

pub struct ExecutionResourceIdentity {
    pub chain_id: String,
    pub genesis_ref: String,
}
