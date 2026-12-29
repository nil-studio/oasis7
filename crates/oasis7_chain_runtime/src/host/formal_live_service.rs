//! Loopback-only signed HTTP surface for the formal local Node runtime.
//!
//! Read responses are produced only by `FormalCommittedReadService` from an
//! immutable World cut and opaque verified anchor. Submission validates the
//! existing signed action, then queues it in the actual `NodeRuntime`; this
//! adapter never records results or edits the World itself.
use ed25519_dalek::SigningKey;
pub(crate) use oasis7_world_service::formal_read_error::{FormalReadError, FormalReadResult};
use oasis7_world_service::{
    agent_authority, agent_chat, authority, correlation,
    formal_read::{FormalReadHistoryV1, FormalReadVerifier, MAX_FORMAL_HISTORY_STEPS},
    formal_read_service::{FormalCommittedReadService, FormalReadPublication},
    game_task,
    wire::{
        AuthenticatedLookup, CHANGES_PATH, LOOKUP_PATH, SUBMIT_PATH, SignedReadRequest, VIEW_PATH,
        WorldServicePayloadV1,
    },
};
// Gameplay submission assembly still requires its L4 adapter; native Service owns
// generic authentication, but cannot construct the Runtime action on its own.
use oasis7_client_api::world_service::{
    AdmissionDurability, CommitRef, FormalReadAnchorRefV1, FormalReadProfileV1, IntentOutcome,
    IntentResponse, ReadWorldChangesRequest, ReadWorldViewRequest, ReadWorldViewResponse,
    SubmitIntentRequest, WORLD_SERVICE_CONTRACT_VERSION, WorldIdentity,
};
use oasis7_distfs::controlled_authority::{
    LocalRequestIdentity,
    formal::{VerifiedFormalReadAnchorV1, business_index::BusinessIndexNodeReader},
    replicated_protocol::ClosedRecord,
};
use oasis7_node::NodeRuntime;
use oasis7_runtime::World;
use oasis7_runtime_world_host::gameplay_service as gameplay;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[cfg(test)]
#[path = "formal_live_test_control.rs"]
pub(crate) mod test_control;
#[cfg(test)]
#[path = "formal_live_service_tests.rs"]
mod tests;

#[path = "formal_live_payload_authority.rs"]
mod payload_authority;
use payload_authority::validate_payload;

#[path = "formal_live_business_service.rs"]
mod business_service;
#[path = "formal_live_changes_service.rs"]
mod changes_service;
#[path = "formal_live_device.rs"]
mod device;
#[path = "formal_live_full_sync_read_gate.rs"]
pub(crate) mod full_sync_read_gate;
#[path = "formal_live_full_sync.rs"]
mod full_sync_service;
#[path = "formal_live_participant_issuer.rs"]
mod issuer;
#[path = "formal_live_participant.rs"]
mod participant;
#[path = "formal_live_participant_owner.rs"]
mod participant_owner;
const MAX_REQUEST_BODY: usize = 256 * 1024;
const MAX_HTTP_HEADER: usize = 8 * 1024;
const MAX_HTTP_REPLY: usize = 8 * 1024 * 1024;
const MAX_NODE_ERROR_CHARS: usize = 384;
const HTTP_CONNECTION_TIMEOUT: Duration = Duration::from_secs(2);
const FORMAL_HTTP_THREAD_STACK_BYTES: usize = 8 * 1024 * 1024;
const SERVICE_READINESS_PATH: &str = "/healthz";
pub(super) const CHAIN_STATUS_PATH: &str = "/v1/chain/status";

#[derive(Clone)]
pub(crate) struct PublishedReadCut {
    pub(crate) world: World,
    pub(crate) anchor: VerifiedFormalReadAnchorV1,
}

/// Bounded immutable cut material for an in-flight or recently completed
/// state-sync session. The byte budget counts canonical serialized closure
/// bytes; the number of opaque anchors and their metadata is independently
/// capped by `MAX_FULL_SYNC_CACHE_ENTRIES`.
#[derive(Default)]
pub(crate) struct FullSyncMaterialCache {
    pub(crate) entries: VecDeque<FullSyncMaterialCacheEntry>,
    pub(crate) serialized_bytes: usize,
}

pub(crate) struct FullSyncMaterialCacheEntry {
    pub(crate) cut: oasis7_client_api::world_service_full_sync::FormalFullSyncCutV1,
    pub(crate) anchor: VerifiedFormalReadAnchorV1,
    /// Last live cut whose ancestry from `anchor` was checked by the typed
    /// history resolver. This lets subsequent chunk requests reuse the
    /// qualification while same-epoch writes advance the published head.
    pub(crate) qualified_head: VerifiedFormalReadAnchorV1,
    pub(crate) serialized_material: Arc<[u8]>,
    pub(crate) last_used: Instant,
}

type PinnedReadCut = Arc<Mutex<PublishedReadCut>>;

/// Atomic publication sink shared by the formal hook and read service.
#[derive(Default)]
pub(crate) struct PublishedReadState {
    current: Mutex<Option<PinnedReadCut>>,
    #[cfg(test)]
    test_control: Mutex<Option<Arc<test_control::BoundaryState>>>,
}
#[path = "formal_live_published_read.rs"]
mod published_read;

impl PublishedReadState {
    #[cfg(test)]
    pub(crate) fn position(&self) -> Result<u64, String> {
        self.observe(|cut| Ok(cut.anchor.head().record().position))
    }
    #[cfg(test)]
    pub(crate) fn control_boundaries(&self) -> Result<test_control::BoundaryControl, String> {
        let control = test_control::BoundaryControl::new();
        let mut slot = self
            .test_control
            .lock()
            .map_err(|_| "formal test control lock poisoned")?;
        if slot.is_some() {
            return Err("formal test runtime already has a boundary controller".into());
        }
        *slot = Some(control.shared());
        Ok(control)
    }
    #[cfg(test)]
    fn test_control_state(&self) -> Result<Option<Arc<test_control::BoundaryState>>, String> {
        self.test_control
            .lock()
            .map(|control| control.clone())
            .map_err(|_| "formal test control lock poisoned".into())
    }
    pub(crate) fn publish(
        &self,
        world: World,
        anchor: VerifiedFormalReadAnchorV1,
    ) -> Result<(), String> {
        // Validate the full immutable cut before making it visible. The lock
        // replaces World and anchor together, so a reader can never mix heads.
        FormalReadPublication::new(anchor.clone(), world.clone())
            .map_err(|error| error.to_string())?;
        let mut current = self
            .current
            .lock()
            .map_err(|_| "formal read publication lock poisoned")?;
        #[cfg(test)]
        let position = anchor.head().record().position;
        let retired = current.replace(Arc::new(Mutex::new(PublishedReadCut { world, anchor })));
        drop(current);
        drop(retired);
        #[cfg(test)]
        if let Some(control) = self.test_control_state()? {
            control.published(position)?;
        }
        Ok(())
    }
}
impl super::execution_bridge::formal_node_hook::FormalPublicationSink for PublishedReadState {
    fn publish(&self, world: World, anchor: VerifiedFormalReadAnchorV1) -> Result<(), String> {
        PublishedReadState::publish(self, world, anchor)
    }
    #[cfg(test)]
    fn test_boundary_control(&self) -> Result<Option<Arc<test_control::BoundaryState>>, String> {
        self.test_control_state()
    }
}

type FormalLiveAnchorRefV1Alias = FormalReadAnchorRefV1;
#[path = "formal_live_service_status.rs"]
mod status_routes;
#[cfg(test)]
use status_routes::FormalHealthV1;
use status_routes::FormalServiceErrorV1;
pub(crate) use status_routes::{FormalLiveHistoryResolver, FormalLiveStatusV1};

#[derive(Clone)]
pub(crate) struct FormalLiveState {
    pub(crate) ready: Arc<AtomicBool>,
    pub(crate) stopping: Arc<AtomicBool>,
    pub(crate) node_running: Arc<AtomicBool>,
    pub(crate) tick_count: Arc<std::sync::atomic::AtomicU64>,
    pub(crate) last_error: Arc<Mutex<Option<String>>>,
    pub(crate) effect_delivery:
        Arc<Mutex<Option<super::formal_live_effect_delivery::FormalEffectDeliveryStatusV1>>>,
}
impl Default for FormalLiveState {
    fn default() -> Self {
        Self {
            ready: Arc::new(AtomicBool::new(false)),
            stopping: Arc::new(AtomicBool::new(false)),
            node_running: Arc::new(AtomicBool::new(false)),
            tick_count: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            last_error: Arc::new(Mutex::new(None)),
            effect_delivery: Arc::new(Mutex::new(None)),
        }
    }
}

pub(crate) struct FormalLiveService {
    decode_task: crate::task_read::formal::Decoder,
    node_id: String,
    world: WorldIdentity,
    signer: SigningKey,
    runtime: Arc<Mutex<NodeRuntime>>,
    published: Arc<PublishedReadState>,
    trust: oasis7_world_service::client::FormalReadTrustConfigV1,
    history: Arc<dyn FormalLiveHistoryResolver>,
    full_sync_material_cache: Mutex<FullSyncMaterialCache>,
    owner_goals: Option<Arc<oasis7_world_service::private_goal_store::PrivateGoalStore>>,
    state: FormalLiveState,
    admission_gate: Arc<Mutex<()>>,
    full_sync_read_gate: Option<Arc<full_sync_read_gate::FullSyncV3ReadGate>>,
    // Opt-in exact original owner queue hook; default runtime stays unchanged.
    // The owner must join this with the SAME admission gate for Frozen.
    original_pending:
        Option<Arc<Mutex<super::formal_live_original_pending_producer::OriginalPendingProducerV1>>>,
}
impl FormalLiveService {
    #[expect(
        clippy::too_many_arguments,
        reason = "The formal service receives its explicit trust and runtime dependencies."
    )]
    pub(crate) fn new(
        node_id: String,
        world: WorldIdentity,
        signer: SigningKey,
        runtime: Arc<Mutex<NodeRuntime>>,
        published: Arc<PublishedReadState>,
        trust: oasis7_world_service::client::FormalReadTrustConfigV1,
        history: Arc<dyn FormalLiveHistoryResolver>,
        state: FormalLiveState,
        admission_gate: Arc<Mutex<()>>,
        decode_task: crate::task_read::formal::Decoder,
    ) -> Self {
        Self {
            decode_task,
            node_id,
            world,
            signer,
            runtime,
            published,
            trust,
            history,
            full_sync_material_cache: Mutex::new(FullSyncMaterialCache::default()),
            state,
            admission_gate,
            full_sync_read_gate: None,
            original_pending: None,
            owner_goals: None,
        }
    }

    /// Exact original P/R pending adapter. No persistence/grant/cutover is
    /// implied by enabling the optional recorder; the owner coordinates its
    /// actual Frozen transition separately under the same admission gate.
    pub(crate) fn with_original_pending_producer(
        mut self,
        producer: Arc<
            Mutex<super::formal_live_original_pending_producer::OriginalPendingProducerV1>,
        >,
    ) -> Self {
        self.original_pending = Some(producer);
        self
    }

    pub(crate) fn with_full_sync_read_gate(
        mut self,
        gate: Arc<full_sync_read_gate::FullSyncV3ReadGate>,
    ) -> Result<Self, String> {
        let provider_key = hex::encode(self.signer.verifying_key().to_bytes());
        gate.validate_service_binding(&self.trust.initial_trust, &self.world, &provider_key)?;
        self.full_sync_read_gate = Some(gate);
        Ok(self)
    }

    pub(crate) fn serve_loopback(
        self: Arc<Self>,
        bind: SocketAddr,
    ) -> Result<FormalHttpServer, String> {
        if !bind.ip().is_loopback() || bind.port() == 0 {
            return Err("formal service bind must be a nonzero loopback address".into());
        }
        let listener =
            TcpListener::bind(bind).map_err(|error| format!("formal status bind: {error}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| error.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let service = Arc::clone(&self);
        let join = thread::Builder::new()
            .name("oasis7-formal-http".into())
            // Formal proof/history validation and signed page construction
            // run inline on this single bounded HTTP worker. Use a fixed
            // stack budget rather than the platform default for spawned threads.
            .stack_size(FORMAL_HTTP_THREAD_STACK_BYTES)
            .spawn(move || {
                while !thread_stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut stream, peer)) => {
                            if !peer.ip().is_loopback() {
                                continue;
                            }
                            if let Err(error) = serve_connection(&service, &mut stream) {
                                let _ = write_http_reply(&mut stream, 400, &plain_error(&error));
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(error) => {
                            if let Ok(mut last_error) = service.state.last_error.lock() {
                                *last_error = Some(format!("formal HTTP listener: {error}"));
                            }
                            service.state.ready.store(false, Ordering::Release);
                            break;
                        }
                    }
                }
            })
            .map_err(|error| format!("formal HTTP thread: {error}"))?;
        Ok(FormalHttpServer {
            stop,
            join: Some(join),
        })
    }

    fn handle(&self, method: &str, path: &str, body: &[u8]) -> HttpReply {
        match (method, path) {
            ("GET", SERVICE_READINESS_PATH) => self.handle_health(),
            ("GET", CHAIN_STATUS_PATH) => self.handle_status(),
            ("POST", CHAIN_STATUS_PATH) => http::handle_status_observation(self, body),
            ("POST", participant_owner::PARTICIPANT_OWNER_VIEW_PATH) => {
                self.handle_participant_owner(body)
            }
            ("POST", VIEW_PATH) => self.handle_view(body),
            ("POST", participant::FORMAL_PARTICIPANT_PATH) => self.handle_participant(body),
            ("POST", device::DEVICE_PATH) => self.handle_device(body),
            ("POST", issuer::PIN_PATH | issuer::SEAL_PATH | issuer::QUALIFY_PATH) => {
                self.handle_participant_issuer(path, body)
            }
            ("POST", participant_owner::OWNER_GOAL_PREPARE_PATH) => {
                self.handle_owner_goal_prepare(body)
            }
            ("POST", participant_owner::FORMAL_TASK_READ_PATH) => {
                self.handle_formal_task_read(body)
            }
            ("POST", participant_owner::FORMAL_CONTEXT_PREPARE_PATH) => {
                self.handle_formal_context(body, true)
            }
            ("POST", participant_owner::FORMAL_CONTEXT_LOOKUP_PATH) => {
                self.handle_formal_context(body, false)
            }
            ("POST", participant_owner::FORMAL_GOAL_SNAPSHOT_PATH) => {
                self.handle_formal_goal_snapshot(body)
            }
            ("POST", participant_owner::OWNER_SUBMIT_PATH) => self.handle_owner_submit(body),
            ("POST", SUBMIT_PATH) => self.handle_submit(body),
            ("POST", LOOKUP_PATH) => self.handle_lookup(body),
            ("POST", business_service::OWNER_LOOKUP_PATH) => self.handle_owner_lookup(body),
            ("POST", business_service::REGISTRATION_LOOKUP_PATH) => {
                self.handle_registration_lookup(body)
            }
            ("POST", CHANGES_PATH) => self.handle_changes(body),
            (
                "POST",
                oasis7_client_api::world_service_full_sync::FORMAL_FULL_SYNC_MANIFEST_PATH,
            ) => full_sync_service::handle_manifest(self, body),
            ("POST", oasis7_client_api::world_service_full_sync::FORMAL_FULL_SYNC_OBJECT_PATH) => {
                full_sync_service::handle_object(self, body)
            }
            _ => signed_error_with_digest(
                404,
                path,
                authority::request_digest(path, &body),
                "not_found",
                "formal route unavailable",
                &self.signer,
            ),
        }
    }

    /// Read a signed view while retaining the exact private publication which
    /// produced it. Business lookup consumes this typed publication directly;
    /// it never reconstructs trust from the response's public CommitRef.
    fn read_view_with_publication(
        &self,
        signed: &SignedReadRequest<ReadWorldViewRequest>,
    ) -> Result<
        (
            ReadWorldViewResponse<oasis7_world_projection::WorldServiceProjection>,
            FormalReadPublication,
        ),
        FormalReadError,
    > {
        #[cfg(test)]
        let mut lookup_stage = {
            let enabled = std::env::var_os("OASIS7_FORMAL_LOOKUP_TIMING").is_some();
            let started = std::time::Instant::now();
            let mut previous = started;
            move |stage: &str| {
                if enabled {
                    eprintln!(
                        "formal_read_view_timing stage={stage} stage_ms={} elapsed_ms={}",
                        previous.elapsed().as_millis(),
                        started.elapsed().as_millis()
                    );
                }
                previous = std::time::Instant::now();
            }
        };
        let status = self.runtime_status();
        let degraded_read_only =
            !status.ready && self.state.ready.load(Ordering::Acquire) && status.state == "degraded";
        if !status.ready && !degraded_read_only {
            return Err(FormalReadError::NotReady(
                "formal runtime is not ready".into(),
            ));
        }
        let request = &signed.request;
        request
            .validate_formal_shape()
            .map_err(|error| FormalReadError::RequestRejected(error.to_string()))?;
        if request.world != self.world {
            return Err(FormalReadError::RequestRejected(
                "formal read requires the configured world".into(),
            ));
        }
        authority::verify_read_request(VIEW_PATH, signed)
            .map_err(FormalReadError::RequestRejected)?;
        let current = self.published.current_for_read()?;
        if degraded_read_only {
            // A failed write path may keep serving the last independently
            // qualified publication. In degraded mode, do not present that
            // stale cut as a fresh read: the caller must pin the exact current
            // CommitRef, and its normal proof verification below remains in
            // force. The fixed CommitRef is only a selector; it cannot create
            // or advance the opaque published anchor.
            let fixed = request.fixed_commit.as_ref().ok_or_else(|| {
                FormalReadError::RequestRejected(
                    "formal runtime is degraded; an exact committed read is required".into(),
                )
            })?;
            if fixed.world != self.world
                || fixed.position != current.anchor.head().record().position
                || fixed.execution_block_hash != current.anchor.head().head().record_id
            {
                return Err(FormalReadError::RequestRejected(
                    "formal runtime is degraded; only its last qualified CommitRef is readable"
                        .into(),
                ));
            }
        }
        // Always authorize against the currently published World before
        // resolving any older or intermediate target. A historical target's
        // permission state must never revive a revoked Agent reader.
        FormalReadPublication::new(current.anchor.clone(), current.world.clone())?
            .authorize_audience(&request.scope_id, &signed.subject_public_key)?;
        let origin_ref = request.formal_anchor.as_ref().ok_or_else(|| {
            FormalReadError::RequestRejected("formal read caller anchor missing".into())
        })?;
        #[cfg(test)]
        lookup_stage("authorization_and_current_publication");
        let origin = if *origin_ref == anchor_ref(&current.anchor)? {
            FormalReadPublication::new(current.anchor.clone(), current.world.clone())?
        } else {
            self.history.origin_publication(origin_ref)?
        };
        #[cfg(test)]
        lookup_stage("origin_material");
        validate_anchor_ref(origin_ref, origin.anchor())?;
        let origin_anchor = origin.anchor().clone();
        let target = if let Some(fixed) = &request.fixed_commit {
            let target = if fixed.position == current.anchor.head().record().position
                && fixed.execution_block_hash == current.anchor.head().head().record_id
                && fixed.world == self.world
            {
                FormalReadPublication::new(current.anchor.clone(), current.world.clone())?
            } else {
                self.history.fixed_publication(fixed)?
            };
            let target_anchor = target.anchor().clone();
            if !same_anchor(&target_anchor, &current.anchor)? {
                if target_anchor.head().record().position > current.anchor.head().record().position
                {
                    return Err(FormalReadError::HistoryUnavailable(
                        "HistoryUnavailable: fixed formal read is ahead of the live publisher"
                            .into(),
                    ));
                }
                let live_publication =
                    FormalReadPublication::new(current.anchor.clone(), current.world.clone())?;
                let target_to_live = self.history.history_page(
                    &target_anchor,
                    &current.anchor,
                    MAX_FORMAL_HISTORY_STEPS,
                )?;
                if target_to_live.schema_version != 1 {
                    return Err(FormalReadError::Integrity(
                        "formal fixed-to-live history schema".into(),
                    ));
                }
                if target_to_live.steps.len() > MAX_FORMAL_HISTORY_STEPS {
                    return Err(FormalReadError::HistoryUnavailable(
                        "HistoryUnavailable: fixed-to-live history exceeds the 128-step bound"
                            .into(),
                    ));
                }
                let live_probe = ReadWorldViewRequest {
                    observation_nonce: Some("07".repeat(32)),
                    formal_anchor: Some(anchor_ref(&target_anchor)?),
                    contract_version:
                        oasis7_client_api::world_service::WORLD_SERVICE_CONTRACT_VERSION,
                    world: self.world.clone(),
                    scope_id: "public".into(),
                    min_commit: None,
                    fixed_commit: None,
                    deadline_unix_ms: None,
                };
                let live_probe = authority::sign_read_request(
                    VIEW_PATH,
                    live_probe,
                    &hex::encode(self.signer.to_bytes()),
                )
                .map_err(FormalReadError::Internal)?;
                let live_service = FormalCommittedReadService::new(
                    self.trust.initial_trust.clone(),
                    live_publication,
                )?;
                let live_response = live_service.read(&live_probe, &target, &target_to_live)?;
                let mut verifier =
                    FormalReadVerifier::new(&self.trust.initial_trust, target_anchor.clone())
                        .map_err(FormalReadError::Integrity)?;
                oasis7_world_projection::formal_read::verify_view(
                    &mut verifier,
                    &live_response,
                    &live_probe.request,
                    &live_probe.subject_public_key,
                )
                .map_err(FormalReadError::Integrity)?;
            }
            target
        } else {
            // Use the already qualified current World for nearby readers. A
            // distant reader advances through an exact native intermediate cut
            // so the per-page bound never becomes a total-history limit.
            let distance = current
                .anchor
                .head()
                .record()
                .position
                .checked_sub(origin_anchor.head().record().position)
                .ok_or_else(|| {
                    FormalReadError::HistoryUnavailable(
                        "HistoryUnavailable: caller anchor is ahead of live publication".into(),
                    )
                })?;
            if distance > MAX_FORMAL_HISTORY_STEPS as u64 {
                self.history.forward_publication(
                    &origin_anchor,
                    &current.anchor,
                    MAX_FORMAL_HISTORY_STEPS,
                )?
            } else {
                FormalReadPublication::new(current.anchor.clone(), current.world.clone())?
            }
        };
        let target_anchor = target.anchor().clone();
        if target_anchor.head().record().position > current.anchor.head().record().position {
            return Err(FormalReadError::HistoryUnavailable(
                "HistoryUnavailable: selected formal cut is ahead of live publisher".into(),
            ));
        }
        let history = if same_anchor(&origin_anchor, &target_anchor)? {
            FormalReadHistoryV1 {
                schema_version: 1,
                steps: Vec::new(),
            }
        } else {
            self.history
                .history_page(&origin_anchor, &target_anchor, MAX_FORMAL_HISTORY_STEPS)?
        };
        if history.schema_version != 1 {
            return Err(FormalReadError::Integrity(
                "formal read history schema".into(),
            ));
        }
        if history.steps.len() > MAX_FORMAL_HISTORY_STEPS {
            return Err(FormalReadError::HistoryUnavailable(
                "HistoryUnavailable: formal read history page exceeds the 128-step bound".into(),
            ));
        }
        #[cfg(test)]
        lookup_stage("target_selection_and_history_page");
        let service = FormalCommittedReadService::new(self.trust.initial_trust.clone(), target)?;
        let response = service.read(signed, &origin, &history)?;
        #[cfg(test)]
        lookup_stage("committed_read_service");
        response
            .validate(request)
            .map_err(|error| FormalReadError::Internal(error.to_string()))?;
        Ok((response, service.into_publication()))
    }

    fn submit(
        &self,
        request: SubmitIntentRequest<WorldServicePayloadV1>,
        original_signed_request: &[u8],
        owner: Option<(PublishedReadCut, PinnedReadCut)>,
    ) -> Result<IntentResponse<serde_json::Value>, (u16, &'static str, String)> {
        let _admission = self.admission_gate.lock().map_err(|_| {
            (
                503,
                "runtime_unavailable",
                "Node admission gate poisoned".into(),
            )
        })?;
        request
            .validate()
            .map_err(|error| (400, "invalid_request", error.to_string()))?;
        if !self.runtime_status().ready {
            return Err((503, "not_ready", "formal runtime is not ready".into()));
        }
        if request
            .deadline_unix_ms
            .is_some_and(|deadline| deadline < now_unix_ms())
        {
            return Err((408, "expired", "submit deadline has expired".into()));
        }
        let (cut, expected) = if let Some((cut, pin)) = owner {
            (cut, Some(pin))
        } else {
            let cut = self
                .published
                .current()
                .map_err(|error| (503, "not_ready", error))?;
            (cut, None)
        };
        if request.correlation.key.world != self.world {
            return Err((
                400,
                "world_mismatch",
                "submit world differs from formal runtime".into(),
            ));
        }
        let actual_correlation =
            correlation::derive_correlation(self.world.clone(), &request.signed_payload)
                .map_err(|error| (400, "invalid_payload", error))?;
        if actual_correlation != request.correlation {
            return Err((
                400,
                "correlation_mismatch",
                "signed payload correlation mismatch".into(),
            ));
        }
        validate_payload(&cut.world, &request.signed_payload)
            .map_err(|error| (400, "invalid_payload", error))?;
        if let WorldServicePayloadV1::GameParticipantRegister { owner, admission } =
            &request.signed_payload
        {
            let binding = cut
                .world
                .current_cognition_runtime_binding()
                .map_err(|e| (400, "invalid_payload", format!("{e:?}")))?;
            oasis7_runtime::service_admission::participant::validate_registration(
                &cut.world,
                owner,
                admission,
                &binding.branch_id,
                binding.reorg_epoch,
            )
            .map_err(|e| (400, "invalid_payload", e))?;
        }
        let key_digest = correlation::key_digest(&request.correlation.key)
            .map_err(|error| (400, "invalid_payload", error))?;
        let digest = blake3::hash(key_digest.as_bytes());
        let action_id =
            u64::from_be_bytes(digest.as_bytes()[..8].try_into().expect("hash width")).max(1);
        let action = oasis7_world_service::correlation::encode_consensus_intent(&request)
            .map_err(|error| (400, "invalid_payload", error))?;
        let key = &actual_correlation.key;
        let identity = LocalRequestIdentity {
            verified_subject: key.verified_subject.clone(),
            operation_domain: key.operation_domain.clone(),
            nonce_scope: key.nonce_scope.clone(),
            request_id: key.request_id_or_nonce.clone(),
        };
        self.enqueue_original(
            identity,
            original_signed_request,
            action_id,
            action,
            expected.as_ref(),
        )?;
        Ok(IntentResponse {
            gameplay_submit_tick: matches!(
                request.signed_payload,
                WorldServicePayloadV1::GameplayJson(_)
            )
            .then_some(cut.world.state().time),
            terminal_recovery_authority: None,
            formal_profile: Some(FormalReadProfileV1::controlled()),
            execution_evidence_scope: None,
            contract_version: WORLD_SERVICE_CONTRACT_VERSION,
            correlation: actual_correlation,
            outcome: IntentOutcome::Received {
                durability: AdmissionDurability::Volatile,
            },
        })
    }

    // Caller holds admission_gate through validation, capture and enqueue.
    fn enqueue_original(
        &self,
        identity: LocalRequestIdentity,
        original_signed_request: &[u8],
        action_id: u64,
        action: Vec<u8>,
        expected: Option<&PinnedReadCut>,
    ) -> Result<(), (u16, &'static str, String)> {
        // A signed payload that has already been accepted into the Node
        // private proposal must remain in the original owner handoff. Take
        // capacity/identity reservations before queueing, while the shared
        // admission gate excludes a concurrent exact-owner freeze.
        let tracked_identity = if let Some(tracker) = &self.original_pending {
            tracker
                .lock()
                .map_err(|_| {
                    (
                        503,
                        "runtime_unavailable",
                        "original pending tracker poisoned".into(),
                    )
                })?
                .preflight_accepted_enqueue(&identity, original_signed_request)
                .map_err(|error| (503, "pending_unavailable", error))?;
            Some(identity)
        } else {
            None
        };
        let original_action_bytes = self.original_pending.as_ref().map(|_| action.clone());
        let runtime = self.runtime.lock().map_err(|_| {
            (
                503,
                "runtime_unavailable",
                "Node runtime lock poisoned".into(),
            )
        })?;
        // An equal-height replacement is also stale.
        let guard = expected
            .map(|pin| self.published.guard_owner_enqueue(pin))
            .transpose()
            .map_err(|error| (503, "formal_participant_unavailable", error))?;
        runtime
            .submit_consensus_action_payload(action_id, action)
            .map_err(|error| {
                (
                    503,
                    "action_queue_unavailable",
                    format!("Node action queue rejected submit: {error:?}"),
                )
            })?;
        drop(guard);
        if let Some(identity) = tracked_identity {
            let captured = self
                .original_pending
                .as_ref()
                .expect("tracked identity requires original pending producer")
                .lock()
                .map_err(|_| "original pending owner lock poisoned".to_string())
                .and_then(|mut tracker| {
                    tracker.note_enqueued_with_action(
                        identity,
                        original_signed_request.to_vec(),
                        original_action_bytes.expect("tracked Node action already captured"),
                    )
                });
            if let Err(error) = captured {
                // Node may already contain the original action; never turn
                // unknown capture into an ordinary success or accept new work.
                self.state.stopping.store(true, Ordering::Release);
                self.state.ready.store(false, Ordering::Release);
                return Err((503, "pending_outcome_unknown", error));
            }
        }
        Ok(())
    }
    fn handle_lookup(&self, body: &[u8]) -> HttpReply {
        if let Ok(request) =
            parse_strict::<oasis7_world_service::wire::FormalAuthenticatedLookupV1>(body)
        {
            return self.handle_formal_lookup(request);
        }
        let request: AuthenticatedLookup = match parse_strict(body) {
            Ok(request) => request,
            Err(error) => {
                return raw_error(LOOKUP_PATH, body, "invalid_request", &error, &self.signer);
            }
        };
        let digest = authority::request_digest(LOOKUP_PATH, &request);
        let validation = (|| {
            request
                .request
                .validate()
                .map_err(|error| error.to_string())?;
            let actual = correlation::derive_correlation(self.world.clone(), &request.original)?;
            if actual.key != request.request.key {
                return Err("lookup key does not match the signed payload".into());
            }
            let current = self.published.current()?;
            payload_authority::validate_lookup_payload(&current.world, &request.original)?;
            Ok::<_, String>(())
        })();
        if let Err(error) = validation {
            return signed_error_with_digest(
                400,
                LOOKUP_PATH,
                digest,
                "invalid_lookup",
                &error,
                &self.signer,
            );
        }
        signed_error_with_digest(
            503,
            LOOKUP_PATH,
            digest,
            "formal_business_proof_unavailable",
            "lookup requires a qualified formal business-result proof",
            &self.signer,
        )
    }
}

#[path = "formal_live_service_anchor_helpers.rs"]
mod anchor_helpers;
use anchor_helpers::{anchor_ref, same_anchor, validate_anchor_ref};

pub(super) fn parse_strict<T: DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    if body.is_empty() || body.len() > MAX_REQUEST_BODY {
        return Err("request body is empty or exceeds the 256 KiB bound".into());
    }
    let mut decoder = serde_json::Deserializer::from_slice(body);
    let mut ignored = false;
    let request = serde_ignored::deserialize(&mut decoder, super::mark_ignored_field(&mut ignored))
        .map_err(|_| "invalid JSON request".to_owned())?;
    decoder
        .end()
        .map_err(|_| "invalid trailing JSON request data".to_owned())?;
    if ignored {
        return Err("unsupported request field".into());
    }
    Ok(request)
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

#[path = "formal_live_service_http.rs"]
pub(super) mod http;
pub(crate) use http::FormalHttpServer;
use http::*;
