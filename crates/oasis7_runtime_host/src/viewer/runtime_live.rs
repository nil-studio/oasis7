use self::periodic_connection_diagnostic::TraceSink;
use super::ViewerLiveDecisionMode;
use super::auth::verify_session_register_auth_proof_for_recovery;
use super::protocol::{
    AuthoritativeBatchFinality, AuthoritativeChallengeAck, AuthoritativeChallengeCommand,
    AuthoritativeChallengeError, AuthoritativeChallengeResolveRequest,
    AuthoritativeChallengeStatus, AuthoritativeChallengeSubmitRequest, AuthoritativeFinalityState,
    AuthoritativeReconnectSyncRequest, AuthoritativeRecoveryAck, AuthoritativeRecoveryCommand,
    AuthoritativeRecoveryError, AuthoritativeRecoveryStatus, AuthoritativeRollbackReceipt,
    AuthoritativeRollbackV2Request, AuthoritativeSessionRegisterRequest,
    AuthoritativeSessionRevokeRequest, AuthoritativeSessionRotateRequest, ControlCompletionAck,
    ControlCompletionStatus, GameplayActionError, LiveControl, PROMPT_CONTROL_RESULT_CAPABILITY,
    PlaybackControl, REVOKE_SOCIAL_FACT_QUOTE_CAPABILITY, VIEWER_PROTOCOL_VERSION,
    ViewerControlProfile, ViewerEventKind, ViewerRequest, ViewerResponse, ViewerStream,
    viewer_event_kind_matches, viewer_protocol_supports_prompt_control_result,
    viewer_protocol_supports_revoke_social_fact_quote,
};
use crate::geometry::GeoPos;
use crate::runtime::{
    Action as RuntimeAction, DomainEvent as RuntimeDomainEvent, Journal as RuntimeJournal,
    Snapshot as RuntimeSnapshot, World as RuntimeWorld, WorldError as RuntimeWorldError,
    WorldEventBody as RuntimeWorldEventBody, blake3_hex,
};
use crate::simulator::{PlayerGameplayRecentFeedback, RunnerMetrics, WorldEvent, WorldSnapshot};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_hosted_access::viewer_build::ViewerBuild;
use oasis7_observability::emit_stderr_or_event;
#[cfg(test)]
use oasis7_simulator::WorldInitConfig;
use oasis7_simulator::{
    AgentDecisionTrace, CHUNK_GENERATION_SCHEMA_VERSION, RejectReason as SimulatorRejectReason,
    SNAPSHOT_VERSION, WorldConfig, WorldModel, WorldScenario,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
#[cfg(test)]
use std::io::Read;
use std::io::{BufReader, Write};
use std::net::{TcpListener, TcpStream};
#[cfg(test)]
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};
mod agent_service_io;
#[cfg(any(test, feature = "test_tier_required"))]
mod agent_service_io_diagnostics;
mod agent_service_phase;
mod agent_service_pump;
mod agent_service_result;
#[cfg(any(test, feature = "test_tier_required"))]
mod agent_service_worker_cleanup;
mod periodic_connection_diagnostic;
mod periodic_service_io;
mod request_frame;
mod response_outbox;
mod stream_budget_diagnostics;
mod world_backing;
mod world_service_client_cache;
use tracing::Level;

#[cfg(test)]
pub(super) fn canonical_runtime_provider_env_lock() -> &'static Mutex<()> {
    oasis7_hosted_access::process_env::process_env_lock()
}

#[path = "runtime_live/advance_runtime_server.rs"]
mod advance_runtime_server;
#[path = "runtime_live/advance_tick.rs"]
mod advance_tick;
mod agency_control;
mod authoritative;
mod auto_play;
mod branch_commitment;
#[path = "runtime_live/chain_link.rs"]
mod chain_link;
mod claim_snapshot;
mod collect_data;
#[path = "runtime_live/config.rs"]
mod config;
mod constants;
#[path = "runtime_live/control_blocking.rs"]
mod control_blocking;
#[path = "runtime_live/control_feedback.rs"]
mod control_feedback;
#[path = "runtime_live/control_mode.rs"]
mod control_mode;
#[path = "runtime_live/control_plane.rs"]
mod control_plane;
mod control_state;
#[path = "runtime_live/control_utils.rs"]
mod control_utils;
#[path = "runtime_live/decision_trace.rs"]
mod decision_trace;
mod flywheel_cliffhanger_relief;
mod flywheel_counterfactual_context;
mod flywheel_service_record;
mod flywheel_snapshot_projection;
mod flywheel_subsurface_projection;
mod fragment_refill_preview;
mod gameplay_feedback_scope;
mod gameplay_result_lookup;
mod gameplay_snapshot;
mod gameplay_snapshot_feedback;
mod gameplay_snapshot_helpers;
mod gameplay_snapshot_lane;
mod gameplay_validation_preview;
#[cfg(any(test, feature = "test_tier_required"))]
mod generated_world_writer;
mod governance_vote_quote;
#[cfg(not(target_arch = "wasm32"))]
#[path = "runtime_live/llm_sidecar_feedback_recovery.rs"]
mod llm_sidecar_feedback_recovery;
mod mapping;
mod market_quote_decision;
#[cfg(test)]
mod module_visual_driver;
mod owner_read;
pub(crate) mod phase4_wave1_host;
mod player_agency_projection;
mod player_gameplay;
mod player_snapshot;
#[path = "runtime_live/power_projection.rs"]
mod power_projection;
mod power_sale_quote;
mod prompt_control_result;
#[cfg(all(unix, not(target_arch = "wasm32")))]
#[path = "runtime_live/provider_original_store.rs"]
mod provider_original_store;
#[cfg(all(unix, not(target_arch = "wasm32")))]
#[path = "runtime_live/provider_original_store_codec.rs"]
mod provider_original_store_codec;
#[cfg(all(unix, not(target_arch = "wasm32")))]
#[path = "runtime_live/provider_original_store_fs.rs"]
mod provider_original_store_fs;
mod quote_presentation;
mod recovery;
mod recovery_audit;
mod recovery_compensation;
mod recovery_persistence;
mod recovery_receipt;
mod recovery_rollback_v2;
mod recovery_session;
mod request_dispatch;
mod request_prime;
mod runtime_script;
mod safe_alternative;
mod schedule_recipe_quote;
mod session_policy;
mod snapshot_privacy;
#[path = "runtime_live/social_quote.rs"]
mod social_quote;
#[path = "runtime_live/spatial_beacon_host.rs"]
mod spatial_beacon_host;
pub use spatial_beacon_host::{
    MICRO_DEPOT_SERVICE_ACTION_PREFIX, is_micro_depot_service_action_id,
    try_build_micro_depot_service_action,
};
pub use world_feed::{SectorPulseSummary, project_peacetime_sector_pulse};
mod starter_industrial_outcome;
mod support;
#[cfg(test)]
mod tests;
mod transfer_material_quote;
#[path = "runtime_live/wake_dispatch.rs"]
mod wake_dispatch;
#[path = "runtime_live/war_declaration_quote.rs"]
mod war_declaration_quote;
mod world_feed;
mod world_service_link;
mod world_view_source;
pub use crate::runtime::ProviderBackedBootstrapAuthorityV1;
use authoritative::{
    RuntimeAuthoritativeBatchRecord, RuntimeAuthoritativeChallengeRecord,
    RuntimeSettlementRankingGate, RuntimeStableCheckpoint,
};
use claim_snapshot::build_player_agent_claim_snapshot;
pub use config::{ViewerRuntimeLiveServerConfig, ViewerRuntimeLiveServerError};
use constants::*;
pub use control_plane::runtime_agent_chat_echo_enabled_from_env;
use control_plane::{RuntimeLlmSidecar, RuntimePlayerBindingPlan};
use control_utils::{
    control_mode_for_action, control_mode_label, runtime_control_error_details,
    should_emit_runtime_advance_snapshot,
};
use decision_trace::{append_decision_upstream_trace, decision_trace_provider_error_retryable};
use gameplay_snapshot::{
    apply_runtime_snapshot_empty_entities_blocker, build_player_gameplay_snapshot,
    player_gameplay_feedback_from_control_ack,
};
use mapping::{map_runtime_event, runtime_state_to_simulator_model};
use player_agency_projection::{
    PlayerGameplayCausalitySignal, player_gameplay_causality_from_runtime_events,
};
use prompt_control_result::PromptControlRuntimeAuthority;
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub use provider_original_store::{
    ProviderOriginalMaterialOwnerV1, install_provider_original_material_owner,
};
use runtime_script::RuntimeLiveScript;
use session_policy::{
    RuntimeSessionPolicy, RuntimeSessionRevokeMetadata, location_id_for_pos,
    map_session_policy_error_code, normalize_optional_string, session_revoke_metadata_key,
};
use support::{
    FORMAL_RELEASE_DEFAULT_WORLD_ID, RuntimeLiveSession, bootstrap_runtime_live_world,
    is_expected_disconnect_error, is_timeout_error, latest_runtime_event_seq, lock_shared_server,
    runtime_metrics, send_correlated_response, send_response,
};

const VIEWER_BUILD: ViewerBuild =
    ViewerBuild::current(cfg!(any(test, feature = "test_tier_required")));

pub const VIEWER_FORMAL_RELEASE_DEFAULT_WORLD_ID: &str = FORMAL_RELEASE_DEFAULT_WORLD_ID;
enum SessionSocket {
    Native(BufReader<TcpStream>),
    Web(Box<crate::web_session::WebSession>),
}

impl SessionSocket {
    fn native(stream: TcpStream) -> std::io::Result<Self> {
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(Duration::from_millis(50)))?;
        Ok(Self::Native(BufReader::new(stream)))
    }

    fn read_request(
        &mut self,
        frame: &mut request_frame::RequestFrame,
    ) -> std::io::Result<Option<String>> {
        match self {
            Self::Native(reader) => frame.read(reader),
            Self::Web(web) => match web.input()? {
                None => Ok(None),
                Some(reader) => frame.read(reader),
            },
        }
    }
}

pub struct ViewerRuntimeLiveServer {
    config: ViewerRuntimeLiveServerConfig,
    world: world_backing::RuntimeWorldBacking,
    initial_world_time: u64,
    auto_play_paused: bool,
    control_state: control_state::ControlStatePublisher,
    next_auto_play_step_at: Option<Instant>,
    last_chain_committed_height: u64,
    published_recovery_projection: Option<chain_link::PublishedRecoveryProjection>,
    verified_world_view: Option<crate::world_service::verified_view::VerifiedWorldView>,
    world_service_participant_admission_active: Option<bool>,
    world_service_participant_policy_commit: Option<oasis7_client_api::world_service::CommitRef>,
    world_service_query_state: crate::world_service::client::WorldServiceQueryState,
    world_service_clients: world_service_client_cache::ClientCache,
    periodic_service_executor: Option<Arc<periodic_service_io::Executor>>,
    prepared_owner_read: Option<Box<owner_read::PreparedOwnerRead>>,
    prepared_safe_alternative: Option<Result<serde_json::Value, String>>,
    prepared_gameplay_lookup: Option<gameplay_result_lookup::PreparedGameplayLookup>,
    prepared_world_service_submission: Option<chain_link::PreparedWorldServiceSubmission>,
    pending_world_service_gameplay: Vec<(
        oasis7_client_api::world_service::RequestCorrelation,
        crate::world_service::wire::WorldServicePayloadV1,
    )>,
    confirmed_player_gameplay_progress_time: Option<u64>,
    snapshot_config: WorldConfig,
    seed_model: Option<std::sync::Arc<WorldModel>>,
    script: RuntimeLiveScript,
    llm_sidecar: Box<RuntimeLlmSidecar>,
    agent_service_pump_started: bool,
    #[cfg(any(test, feature = "test_tier_required"))]
    agent_service_io_diagnostics: std::sync::Arc<agent_service_io_diagnostics::IoDiagnostics>,
    agent_service_session_count: usize,
    agent_service_pump_error: Option<&'static str>,
    pending_virtual_events: VecDeque<WorldEvent>,
    active_private_chat_authorized: bool,
    private_chat_event_owners: BTreeMap<u64, gameplay_feedback_scope::GameplayFeedbackOwner>,
    private_chat_intent_owners: BTreeMap<String, gameplay_feedback_scope::GameplayFeedbackOwner>,
    next_virtual_event_id: u64,
    authoritative_batches: VecDeque<RuntimeAuthoritativeBatchRecord>,
    next_authoritative_batch_id: u64,
    authoritative_challenges: VecDeque<RuntimeAuthoritativeChallengeRecord>,
    next_authoritative_challenge_id: u64,
    stable_checkpoints: VecDeque<RuntimeStableCheckpoint>,
    reorg_epoch: u64,
    session_policy: RuntimeSessionPolicy,
    session_revoke_metadata: BTreeMap<(String, String), RuntimeSessionRevokeMetadata>,
    rollback_intents: BTreeMap<String, oasis7_proto::viewer::RollbackIntentV2>,
    rollback_readiness: BTreeMap<String, recovery_receipt::RuntimeRollbackReadinessRecord>,
    consumed_strict_audit_nonces: BTreeSet<String>,
    settlement_ranking_gate: RuntimeSettlementRankingGate,
    latest_player_gameplay_feedback: Option<PlayerGameplayRecentFeedback>,
    latest_player_gameplay_causality: Option<PlayerGameplayCausalitySignal>,
    scoped_gameplay_feedback: BTreeMap<String, gameplay_feedback_scope::ScopedGameplayFeedback>,
    pending_gameplay_feedback:
        BTreeMap<(String, String), gameplay_feedback_scope::PendingGameplayFeedback>,
    active_gameplay_feedback_origin: Option<gameplay_feedback_scope::GameplayFeedbackOrigin>,
    active_gameplay_feedback_authorized: bool,
    next_gameplay_feedback_order: u64,
    runtime_action_players: BTreeMap<u64, String>,
    consumed_rollback_operator_nonces: BTreeSet<String>,
    prompt_control_authority: PromptControlRuntimeAuthority,
    hosted_local_mock_test_lane_active: bool,
    authoritative_recovery_write_fence: Option<String>,
    owner_acknowledged_event_seq: BTreeMap<(String, u64, String, String), u64>,
    #[cfg(test)]
    recovery_fault_injection: Option<recovery::RuntimeRecoveryFaultInjection>,
    #[cfg(test)]
    authoritative_recovery_dir_override: Option<PathBuf>,
    // Last field: retain exclusion until all other host fields have been dropped.
    #[cfg(any(test, feature = "test_tier_required"))]
    _world_writer_guard: Option<oasis7_hosted_access::auth_storage::ExclusiveDirectoryProcessLock>,
}
impl ViewerRuntimeLiveServer {
    pub fn new(
        mut config: ViewerRuntimeLiveServerConfig,
    ) -> Result<Self, ViewerRuntimeLiveServerError> {
        config
            .validate_response_limits()
            .map_err(ViewerRuntimeLiveServerError::Init)?;
        #[cfg(not(any(test, feature = "test_tier_required")))]
        if config.world_service.is_none()
            || config.generated_world_dir.is_some()
            || config.scenario.is_some()
            || !config.provider_backed_bootstrap_authorities.is_empty()
        {
            return Err(ViewerRuntimeLiveServerError::Init(
                "session requires an authenticated service without local authority".into(),
            ));
        }
        // Only the session worker reads credentials from the environment. Never
        // attach a service or signer after it has validated the session mode.
        if let Some(service) = &config.world_service {
            config.world_id = service.expected_world.world_id.clone();
        } else if config.world_service_agent_signer.is_some() {
            return Err(ViewerRuntimeLiveServerError::Init(
                "Agent signer requires a world service connection".into(),
            ));
        }
        config
            .validate_connection_mode()
            .map_err(ViewerRuntimeLiveServerError::Init)?;
        config
            .validate_prompt_result_limits()
            .map_err(ViewerRuntimeLiveServerError::Init)?;
        let prompt_control_authority = PromptControlRuntimeAuthority::new(
            config.prompt_result_cache_capacity,
            config.prompt_result_receipt_max_bytes,
        )
        .map_err(ViewerRuntimeLiveServerError::Init)?;
        #[cfg(any(test, feature = "test_tier_required"))]
        let world_writer_guard =
            generated_world_writer::acquire(config.generated_world_dir.as_deref())?;
        let (mut world, snapshot_config, seed_model, chunk_runtime) =
            bootstrap_runtime_live_world(&config).map_err(ViewerRuntimeLiveServerError::Init)?;
        #[cfg(not(any(test, feature = "test_tier_required")))]
        let recovered_generation: Option<
            recovery_receipt::RuntimeAuthoritativeRecoveryGeneration,
        > = None;
        #[cfg(any(test, feature = "test_tier_required"))]
        let mut recovered_generation = None;
        #[cfg(any(test, feature = "test_tier_required"))]
        if !VIEWER_BUILD.hosted_only()
            && let Some(recovery_dir) = config
                .generated_world_dir
                .as_deref()
                .map(|dir| dir.join("runtime-live-authoritative-recovery"))
        {
            std::fs::create_dir_all(&recovery_dir)?;
            let preflight_path = recovery_dir.join(format!(
                ".authoritative-recovery-preflight-{}",
                std::process::id()
            ));
            std::fs::write(&preflight_path, b"authoritative-recovery-preflight")?;
            std::fs::remove_file(&preflight_path)?;
            if let Some(committed) =
                crate::world::load_authoritative_recovery_generation(&recovery_dir)
                    .map_err(ViewerRuntimeLiveServerError::Runtime)?
            {
                let metadata = committed.recovery_metadata;
                let generation = serde_json::from_slice::<
                    recovery_receipt::RuntimeAuthoritativeRecoveryGeneration,
                >(&metadata)
                .map_err(|err| ViewerRuntimeLiveServerError::Serde(err.to_string()))?;
                world = committed.world;
                generation.validate_rollback_history(&world)?;
                recovered_generation = Some(generation);
            }
        }
        wake_dispatch::ensure_viewer_runtime_binding(&mut world, &config)?;
        let chain_linked = config.uses_world_service();
        #[cfg(any(test, feature = "test_tier_required"))]
        if !chain_linked {
            if std::env::var("OASIS7_ENABLE_SUBSURFACE_DISCOVERY_V1").as_deref() == Ok("1") {
                let _ = world.enable_deterministic_subsurface_discovery(7, 1);
            }
            support::apply_provider_backed_bootstrap_authorities(
                &mut world,
                &config.provider_backed_bootstrap_authorities,
            )
            .map_err(ViewerRuntimeLiveServerError::Init)?;
        }
        let hosted_local_mock_test_lane_enabled =
            control_plane::hosted_local_mock_test_lane_enabled(config.hosted_public_join_mode);
        let hosted_local_mock_test_lane_active = if hosted_local_mock_test_lane_enabled
            && chain_linked
            && world.state().agents.is_empty()
        {
            true
        } else {
            control_plane::install_hosted_local_mock_test_capability_fixtures(
                &mut world,
                config.hosted_public_join_mode,
            )
            .map_err(ViewerRuntimeLiveServerError::Init)?
        };
        let initial_world_time = world.state().time;
        let world_service_query_state =
            crate::world_service::client::WorldServiceQueryState::default();
        let seed_model = seed_model.map(std::sync::Arc::new);
        let mut llm_sidecar = Box::new(match seed_model.as_ref() {
            Some(model) => RuntimeLlmSidecar::new(config.decision_mode)
                .with_runtime_seed_model(std::sync::Arc::clone(model)),
            None => RuntimeLlmSidecar::new(config.decision_mode),
        });
        llm_sidecar.provider_service_required = chain_linked;
        llm_sidecar.provider_service_config = config.world_service.clone();
        llm_sidecar.provider_service_lineage_store_explicit =
            config.world_service.is_some() && config.ensure_service_agent_lineage_store().is_ok();
        llm_sidecar.provider_service_query_state = world_service_query_state.clone();
        llm_sidecar.provider_service_signer = config.world_service_agent_signer.clone();
        if hosted_local_mock_test_lane_active {
            llm_sidecar.enable_hosted_local_mock_test_lane();
        }
        if let Some(provider_lineage_store) = config.provider_lineage_store_path() {
            llm_sidecar.configure_provider_lineage_store(provider_lineage_store);
            llm_sidecar
                .restore_provider_lineage(&world)
                .map_err(ViewerRuntimeLiveServerError::Init)?;
        }
        llm_sidecar.chunk_runtime = chunk_runtime;
        if let Some(generation) = recovered_generation.as_ref() {
            Self::restore_persisted_session_side_effects(
                &mut llm_sidecar,
                &generation.session_side_effects,
            );
        }
        // Construct TLS/HTTP and validate configured credentials before this
        // server is published behind its shared serving mutex.
        let world_service_clients =
            world_service_client_cache::ClientCache::new(config.world_service.as_ref())?;
        let next_virtual_event_id = latest_runtime_event_seq(&world).saturating_add(1).max(1);
        let world_service_enabled = config.world_service.is_some();
        let mut server = Self {
            #[cfg(any(test, feature = "test_tier_required"))]
            _world_writer_guard: world_writer_guard,
            auto_play_paused: !config.auto_play_on_connect,
            control_state: control_state::ControlStatePublisher::new(!config.auto_play_on_connect)?,
            config,
            world: world_backing::RuntimeWorldBacking::new(world, world_service_enabled),
            initial_world_time,
            next_auto_play_step_at: None,
            last_chain_committed_height: 0,
            published_recovery_projection: None,
            verified_world_view: None,
            world_service_participant_admission_active: None,
            world_service_participant_policy_commit: None,
            world_service_query_state,
            world_service_clients,
            periodic_service_executor: None,
            prepared_owner_read: None,
            prepared_safe_alternative: None,
            prepared_gameplay_lookup: None,
            prepared_world_service_submission: None,
            pending_world_service_gameplay: Vec::new(),
            confirmed_player_gameplay_progress_time: None,
            snapshot_config,
            seed_model,
            script: RuntimeLiveScript::default(),
            llm_sidecar,
            agent_service_pump_started: false,
            #[cfg(any(test, feature = "test_tier_required"))]
            agent_service_io_diagnostics: std::sync::Arc::default(),
            agent_service_session_count: 0,
            agent_service_pump_error: None,
            pending_virtual_events: recovered_generation
                .as_ref()
                .map(|generation| {
                    generation
                        .session_side_effects
                        .pending_virtual_events
                        .clone()
                })
                .unwrap_or_default(),
            active_private_chat_authorized: false,
            private_chat_event_owners: BTreeMap::new(),
            private_chat_intent_owners: BTreeMap::new(),
            next_virtual_event_id,
            authoritative_batches: recovered_generation
                .as_ref()
                .map(|generation| generation.authoritative_batches.clone())
                .unwrap_or_default(),
            next_authoritative_batch_id: recovered_generation
                .as_ref()
                .map(|generation| generation.next_authoritative_batch_id)
                .unwrap_or(1),
            authoritative_challenges: recovered_generation
                .as_ref()
                .map(|generation| generation.authoritative_challenges.clone())
                .unwrap_or_default(),
            next_authoritative_challenge_id: recovered_generation
                .as_ref()
                .map(|generation| generation.next_authoritative_challenge_id)
                .unwrap_or(1),
            stable_checkpoints: recovered_generation
                .as_ref()
                .map(|generation| generation.stable_checkpoints.clone())
                .unwrap_or_default(),
            reorg_epoch: recovered_generation
                .as_ref()
                .map(|generation| generation.reorg_epoch)
                .unwrap_or(0),
            session_policy: recovered_generation
                .as_ref()
                .map(|generation| generation.session_policy.clone())
                .unwrap_or_default(),
            session_revoke_metadata: recovered_generation
                .as_ref()
                .map(|generation| {
                    generation
                        .session_revoke_metadata
                        .iter()
                        .map(|entry| {
                            (
                                session_revoke_metadata_key(
                                    entry.player_id.as_str(),
                                    entry.session_pubkey.as_str(),
                                ),
                                entry.metadata.clone(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default(),
            rollback_intents: recovered_generation
                .as_ref()
                .map(|generation| generation.rollback_intents.clone())
                .unwrap_or_default(),
            rollback_readiness: recovered_generation
                .as_ref()
                .map(|generation| generation.rollback_readiness.clone())
                .unwrap_or_default(),
            consumed_strict_audit_nonces: recovered_generation
                .as_ref()
                .map(|generation| generation.consumed_strict_audit_nonces.clone())
                .unwrap_or_default(),
            settlement_ranking_gate: RuntimeSettlementRankingGate::default(),
            latest_player_gameplay_feedback: None,
            latest_player_gameplay_causality: None,
            scoped_gameplay_feedback: BTreeMap::new(),
            pending_gameplay_feedback: BTreeMap::new(),
            active_gameplay_feedback_origin: None,
            active_gameplay_feedback_authorized: false,
            next_gameplay_feedback_order: 0,
            runtime_action_players: recovered_generation
                .as_ref()
                .map(|generation| generation.runtime_action_players.clone())
                .unwrap_or_default(),
            consumed_rollback_operator_nonces: recovered_generation
                .as_ref()
                .map(|generation| generation.consumed_rollback_operator_nonces.clone())
                .unwrap_or_default(),
            prompt_control_authority,
            hosted_local_mock_test_lane_active,
            authoritative_recovery_write_fence: None,
            owner_acknowledged_event_seq: BTreeMap::new(),
            #[cfg(test)]
            recovery_fault_injection: None,
            #[cfg(test)]
            authoritative_recovery_dir_override: None,
        };
        server.rebuild_settlement_ranking_gate();
        Ok(server)
    }
    pub fn run(self) -> Result<(), ViewerRuntimeLiveServerError> {
        self.run_with_web(None)
    }

    pub(crate) fn run_with_web(
        self,
        web: Option<crate::web_session::WebListener>,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        let listener = TcpListener::bind(&self.config.bind_addr)?;
        let shared = Arc::new(Mutex::new(self));
        let diagnostics = periodic_connection_diagnostic::TraceSink::from_env();
        Self::start_agent_service_pump(&shared)?;
        let _web_listener = web
            .map(|web| Self::start_web(Arc::clone(&shared), web, diagnostics.clone()))
            .transpose()?;
        for incoming in listener.incoming() {
            let stream = incoming?;
            let shared = Arc::clone(&shared);
            let diagnostics = diagnostics.clone();
            thread::spawn(move || {
                if let Err(err) = Self::serve_shared_stream(shared, stream, diagnostics) {
                    emit_stderr_or_event(
                        Level::WARN,
                        format!("viewer runtime live server error: {err:?}").as_str(),
                        "viewer runtime live server error",
                    );
                }
            });
        }
        Ok(())
    }

    fn start_web(
        shared: Arc<Mutex<Self>>,
        web: crate::web_session::WebListener,
        diagnostics: Option<Arc<TraceSink>>,
    ) -> std::io::Result<(std::net::SocketAddr, std::sync::mpsc::Sender<()>)> {
        web.start(move |socket| {
            let connection = diagnostics.as_ref().map(TraceSink::connection);
            if let Err(error) = Self::serve_shared_stream_with_connection(
                Arc::clone(&shared),
                SessionSocket::Web(Box::new(socket)),
                connection,
                false,
            ) {
                emit_stderr_or_event(
                    Level::WARN,
                    &format!("viewer web session error: {error:?}"),
                    "viewer web session error",
                );
            }
        })
    }

    #[cfg(test)]
    pub(crate) fn test_web_only(
        self,
        web: crate::web_session::WebListener,
    ) -> std::io::Result<(std::net::SocketAddr, std::sync::mpsc::Sender<()>)> {
        Self::start_web(Arc::new(Mutex::new(self)), web, None)
    }

    fn hosted_public_join_mode(&self) -> bool {
        self.config.hosted_public_join_mode
    }

    /// Validate and consume a server-issued Director visibility grant.
    pub fn consume_director_capability_grant(
        &mut self,
        grant: &crate::viewer::DirectorCapabilityGrant,
        expected_server: &str,
        required_signer_public_key: &str,
        now_unix_ms: u64,
    ) -> Result<(), String> {
        self.session_policy
            .validate_and_consume_director_capability_grant(
                grant,
                expected_server,
                required_signer_public_key,
                now_unix_ms,
            )
    }

    fn chain_link_enabled(&self) -> bool {
        self.config.uses_world_service()
    }

    pub(super) fn world_service_client(
        &self,
    ) -> Result<
        Option<crate::world_service::client::RemoteWorldServiceClient>,
        ViewerRuntimeLiveServerError,
    > {
        let Some(client) = self
            .world_service_clients
            .get(self.config.world_service.as_ref())?
        else {
            return Ok(None);
        };
        if client.config().formal_read_trust.is_some()
            && let Some(view) = &self.verified_world_view
        {
            client
                .resume_formal_view(view)
                .map_err(|error| ViewerRuntimeLiveServerError::Init(error.to_string()))?;
        }
        Ok(Some(
            client.with_query_state(self.world_service_query_state.clone()),
        ))
    }

    fn supports_agent_chat(&self) -> bool {
        self.config.world_service.is_some()
            || self.llm_sidecar.supports_agent_chat()
            || self.config.agent_chat_echo_enabled
    }

    #[cfg(any(test, feature = "test_tier_required"))]
    pub fn test_serve_shared_stream(
        shared: Arc<Mutex<Self>>,
        stream: TcpStream,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        Self::serve_shared_stream(
            shared,
            stream,
            periodic_connection_diagnostic::TraceSink::from_env(),
        )
    }

    #[cfg(test)]
    fn test_serve_shared_stream_with_connection(
        shared: Arc<Mutex<Self>>,
        stream: TcpStream,
        connection: Option<periodic_connection_diagnostic::ConnectionTrace>,
        session_already_primed: bool,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        Self::serve_shared_stream_with_connection(
            shared,
            SessionSocket::native(stream)?,
            connection,
            session_already_primed,
        )
    }

    fn serve_shared_stream(
        shared: Arc<Mutex<Self>>,
        stream: TcpStream,
        diagnostics: Option<Arc<periodic_connection_diagnostic::TraceSink>>,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        let connection = diagnostics.as_ref().map(TraceSink::connection);
        Self::serve_shared_stream_with_connection(
            shared,
            SessionSocket::native(stream)?,
            connection,
            false,
        )
    }

    fn serve_shared_stream_with_connection(
        shared: Arc<Mutex<Self>>,
        stream: SessionSocket,
        connection: Option<periodic_connection_diagnostic::ConnectionTrace>,
        session_already_primed: bool,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        let result = Self::serve_shared_stream_inner(
            shared,
            stream,
            connection.clone(),
            session_already_primed,
        );
        if let Some(connection) = connection {
            connection.emit_close(connection.close_snapshot());
        }
        result
    }

    fn serve_shared_stream_inner(
        shared: Arc<Mutex<Self>>,
        mut socket: SessionSocket,
        connection: Option<periodic_connection_diagnostic::ConnectionTrace>,
        session_already_primed: bool,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        Self::start_agent_service_pump(&shared)?;
        let mut agent_presence = agent_service_pump::AgentServicePresence::new(&shared);
        let mut frame = request_frame::RequestFrame::default();
        let limits = {
            let server = lock_shared_server(&shared)?;
            response_outbox::ResponseLimits::from_config(&server.config)
        };
        let mut session = RuntimeLiveSession::new_with_playing(false);
        session.chain_runtime_authoritatively_primed = session_already_primed;
        let mut periodic_io = periodic_service_io::SessionPoll::with_connection(connection.clone());

        loop {
            let loop_phase = stream_budget_diagnostics::phase(1);
            {
                let _phase = stream_budget_diagnostics::phase(2);
                Self::start_agent_service_pump(&shared)?;
            }
            let read_result = {
                let _phase = stream_budget_diagnostics::phase(3);
                socket.read_request(&mut frame)
            };
            match read_result {
                Ok(None) => {
                    if let Some(connection) = &connection {
                        connection
                            .set_close_reason(periodic_connection_diagnostic::CloseReason::Eof);
                    }
                    return Ok(());
                }
                Ok(Some(line)) => {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        let mut output = response_outbox::ResponseOutbox::new(limits);
                        let mut handled = Ok(());
                        match agency_control::parse_agency_control_frame(trimmed) {
                            agency_control::ParsedAgencyControlFrame::Request(request) => {
                                let is_mut = !matches!(
                                    request.command,
                                    agency_control::AgencyControlOperation::Inspect
                                );
                                let (pid, aid) =
                                    (request.player_id.clone(), request.agent_id.clone());
                                let response = {
                                    let mut server = lock_shared_server(&shared)?;
                                    let res = server.handle_agency_control_request(request);
                                    if is_mut && res.status == "ok" {
                                        server.advance_owner_acknowledged_seq(&pid, &aid);
                                    }
                                    res
                                };
                                agency_control::write_agency_control_response(
                                    &mut output,
                                    &response,
                                )?;
                            }
                            agency_control::ParsedAgencyControlFrame::StandingPolicyRequest(
                                request,
                            ) => {
                                let response = {
                                    let mut server = lock_shared_server(&shared)?;
                                    server.handle_standing_policy_control_request(request)
                                };
                                agency_control::write_agency_control_response(
                                    &mut output,
                                    &response,
                                )?;
                            }
                            agency_control::ParsedAgencyControlFrame::CustomFlywheelRequest(
                                value,
                            ) => {
                                let response = {
                                    let mut server = lock_shared_server(&shared)?;
                                    server.handle_custom_flywheel_control_request(value)
                                };
                                agency_control::write_agency_control_response(
                                    &mut output,
                                    &response,
                                )?;
                            }
                            agency_control::ParsedAgencyControlFrame::ServiceRecordRequest(
                                request,
                            ) => {
                                let response = {
                                    let mut server = lock_shared_server(&shared)?;
                                    server.handle_service_record_control_request(request)
                                };
                                agency_control::write_agency_control_response(
                                    &mut output,
                                    &response,
                                )?;
                            }
                            agency_control::ParsedAgencyControlFrame::Invalid(response) => {
                                agency_control::write_agency_control_response(
                                    &mut output,
                                    &response,
                                )?;
                            }
                            agency_control::ParsedAgencyControlFrame::NotAgencyControl => {
                                if let Ok(request) =
                                    crate::native_viewer_codec::request_from_json(trimmed)
                                {
                                    let request_phase =
                                        stream_budget_diagnostics::phase(match &request {
                                            ViewerRequest::HelloV2 { .. } => 40,
                                            ViewerRequest::RequestSnapshot => 41,
                                            _ => 42,
                                        });
                                    let chain_prime = Self::prime_shared_request_if_needed(
                                        &shared, &request, &session,
                                    )?;
                                    let prepared_submission =
                                        Self::prepare_shared_world_service_submission(
                                            &shared, &request,
                                        )?;
                                    let prepared_owner_read = Self::prepare_shared_owner_read(
                                        &shared, &request, &session,
                                    )?;
                                    let prepared_safe_alternative =
                                        Self::prepare_shared_safe_alternative(&shared, &request);
                                    let prepared_gameplay_lookup =
                                        Self::prepare_shared_gameplay_lookup(
                                            &shared, &request, &session,
                                        );
                                    handled = {
                                        let _phase = stream_budget_diagnostics::phase(5);
                                        let mut server = lock_shared_server(&shared)?;
                                        server.prepared_gameplay_lookup = prepared_gameplay_lookup;
                                        server.prepared_safe_alternative =
                                            prepared_safe_alternative;
                                        server.prepared_owner_read =
                                            prepared_owner_read.map(Box::new);
                                        server.prepared_world_service_submission =
                                            prepared_submission;
                                        let handled = server.handle_request_with_chain_prime(
                                            request,
                                            &mut session,
                                            &mut output,
                                            chain_prime,
                                        );
                                        server.finish_prepared_submission();
                                        server.prepared_owner_read = None;
                                        server.prepared_safe_alternative = None;
                                        server.prepared_gameplay_lookup = None;
                                        agent_presence.observe(&mut server, &session);
                                        handled
                                    };
                                    drop(request_phase);
                                }
                            }
                        }
                        let delivered = {
                            let _phase = stream_budget_diagnostics::phase(6);
                            output.deliver(&mut socket)
                        };
                        if let Err(error) = delivered {
                            if let Some(connection) = &connection {
                                connection.set_close_reason(
                                    periodic_connection_diagnostic::CloseReason::WriteError,
                                );
                            }
                            return Err(error.into());
                        }
                        if let Err(error) = handled {
                            if let Some(connection) = &connection {
                                connection.set_close_reason(
                                    periodic_connection_diagnostic::CloseReason::RequestError,
                                );
                            }
                            return Err(error);
                        }
                    }
                }
                Err(err) if is_timeout_error(&err) =>
                {
                    #[cfg(test)]
                    if let Some(connection) = &connection {
                        connection.emit_read_timeout(frame.buffered_bytes());
                    }
                }
                Err(err) if is_expected_disconnect_error(&err) => {
                    if let Some(connection) = &connection {
                        connection.set_close_reason(
                            periodic_connection_diagnostic::CloseReason::ReadError,
                        );
                    }
                    return Ok(());
                }
                Err(err) => {
                    if let Some(connection) = &connection {
                        connection.set_close_reason(
                            periodic_connection_diagnostic::CloseReason::ReadError,
                        );
                    }
                    return Err(ViewerRuntimeLiveServerError::Io(err));
                }
            }

            drop(loop_phase);
            let _periodic_phase = stream_budget_diagnostics::phase(7);
            let service_mode = lock_shared_server(&shared)?.config.uses_world_service();
            let mut output = response_outbox::ResponseOutbox::new(limits);
            if service_mode
                && periodic_io
                    .poll(&shared, &mut session, &mut output)
                    .is_err()
            {
                emit_stderr_or_event(
                    Level::WARN,
                    "viewer periodic service read deferred",
                    "viewer periodic service read deferred",
                );
            }

            let driven = {
                let mut server = lock_shared_server(&shared)?;
                agent_presence.observe(&mut server, &session);
                server.publish_live_control_state(&mut session, &mut output, None, false)?;
                if server.authoritative_recovery_write_fence.is_none()
                    && server.config.world_service.is_none()
                {
                    server.drive_auto_play(&mut session, &mut output)
                } else {
                    Ok(())
                }
            };
            if let Err(error) = periodic_io.deliver_output(&mut output, &mut socket) {
                if let Some(connection) = &connection {
                    connection
                        .set_close_reason(periodic_connection_diagnostic::CloseReason::WriteError);
                }
                return Err(error.into());
            }
            driven?;
        }
    }
}

#[cfg(test)]
fn test_first_agent_spawn_pos() -> Result<crate::geometry::GeoPos, String> {
    let (_, model) = crate::gameplay_actions::formal_release_default_seed_model()?;
    model
        .agents
        .get(oasis7_client_api::gameplay_actions::FIRST_AGENT_CLAIM_TARGET_AGENT_ID)
        .map(|agent| agent.pos)
        .ok_or_else(|| "seed model missing bootstrap agent".to_string())
}
