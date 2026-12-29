//! Production constructor and lifecycle owner for the formal single-authority
//! Node profile. It consumes existing configuration/keys and restores only
//! through endpoint-authenticated native evidence or an exact approved initial
//! publication.
use super::{
    execution_bridge::{
        formal_node_hook::FormalNodeHook, formal_package, formal_writer::FormalWriter,
    },
    formal_live_config::ValidatedFormalLiveConfigV1,
    formal_live_service::full_sync_read_gate::{
        FullSyncV3ReadGate, FullSyncV3ReadGateConfig, fresh_provider_incarnation,
        validate_full_sync_read_mode_gate_pair,
    },
    formal_live_service::{
        FormalHttpServer, FormalLiveHistoryResolver, FormalLiveService, FormalLiveState,
        PublishedReadState,
    },
};
#[cfg(test)]
use crate::formal_live_config::FormalLiveConfigV1;
use crate::formal_live_config::FormalLiveReadGateExt;
use ed25519_dalek::SigningKey;
use oasis7_client_api::world_service::WorldIdentity;
use oasis7_distfs::controlled_authority::{
    formal::{
        RecoveryTailV1, SignedNormalDurableSetTransitionV1, VerifiedAuthorityV1,
        VerifiedFormalReadAnchorV1, VerifiedRecoveryBootstrapV1,
        business_index::{
            BusinessIndexNodeReader, BusinessIndexNodeWriteV1, BusinessIndexPathV1,
            BusinessIndexRootV1,
        },
        coordinator::FormalDurabilityEndpoint,
        transport::RemoteFormalEndpoint,
    },
    replicated_protocol::EndpointRole,
};
use oasis7_node::{NodeConfig, NodeNetworkPolicy, NodeRole, NodeRuntime};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

#[path = "formal_live_open_timing.rs"]
mod open_timing;
#[path = "formal_live_runtime_original_pending_owner.rs"]
mod original_pending_owner;
#[path = "formal_live_runtime_quiesce.rs"]
mod quiesce;
use open_timing::OpenTiming;
#[path = "formal_live_runtime_startup.rs"]
mod startup;
#[path = "formal_live_runtime_transition.rs"]
mod transition;
use startup::acquire_runtime_identity;
#[cfg(test)]
use startup::local_single_authority_node_config;

pub(crate) const BUSINESS_NODE_CACHE_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const BUSINESS_NODE_CACHE_ENTRIES: usize = 16_384;

#[cfg(unix)]
#[path = "formal_live_runtime_observation.rs"]
pub(super) mod observation;
#[cfg(unix)]
#[path = "formal_live_runtime_owner.rs"]
mod owner;
pub(crate) use owner::bounded_reason;
#[cfg(unix)]
pub(crate) use owner::observe_operation_owner;
#[cfg(unix)]
pub(crate) use owner::{
    DurableSetControlRequestV1, cold_read_original_pending_for_owner,
    control_durable_set_transition, control_prepare_durable_set_transition,
    freeze_original_pending,
};
#[cfg(unix)]
pub(crate) use owner::{FormalRuntimeInstanceV1, FormalRuntimeOwnerSnapshotV1};

#[cfg(test)]
#[path = "formal_live_runtime_tests.rs"]
pub(crate) mod tests;

/// Opened, but not yet running, formal Node. Construction performs all trust,
/// policy, endpoint and bootstrap checks before starting an ingress listener.
pub(crate) struct FormalLiveRuntime {
    _identity_lease: Arc<super::node_keypair_config::RuntimeIdentityLease>,
    validated: ValidatedFormalLiveConfigV1,
    active_authority: VerifiedAuthorityV1,
    world: WorldIdentity,
    node_signer: SigningKey,
    runtime: Arc<Mutex<NodeRuntime>>,
    published: Arc<PublishedReadState>,
    history: Arc<dyn FormalLiveHistoryResolver>,
    state: FormalLiveState,
    admission_gate: Arc<Mutex<()>>,
    original_pending:
        Option<Arc<Mutex<super::formal_live_original_pending_producer::OriginalPendingProducerV1>>>,
    original_pending_directory: Option<PathBuf>,
    durable_set_arm:
        Arc<super::execution_bridge::formal_durable_set_arm::FormalDurableSetArmControlV1>,
    server: Option<FormalHttpServer>,
    stop_worker: Option<PendingNodeStop>,
    #[cfg(test)]
    stop_entry_signal: Option<std::sync::mpsc::SyncSender<std::time::Instant>>,
    effect_delivery: Option<super::formal_live_effect_delivery::FormalEffectDeliveryRuntime>,
    started: bool,
}

struct PendingNodeStop {
    result: std::sync::mpsc::Receiver<Result<(), String>>,
    worker: std::thread::JoinHandle<Result<(), String>>,
}

impl PendingNodeStop {
    fn spawn(
        runtime: Arc<Mutex<NodeRuntime>>,
        state: FormalLiveState,
    ) -> Result<Self, std::io::Error> {
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("oasis7-formal-stop".into())
            .spawn(move || {
                let result = match runtime.lock() {
                    Ok(mut runtime) => runtime
                        .stop()
                        .map_err(|error| format!("formal NodeRuntime stop: {error:?}")),
                    Err(_) => Err("formal Node runtime lock poisoned".into()),
                };
                if result.is_ok() {
                    state
                        .node_running
                        .store(false, std::sync::atomic::Ordering::Release);
                } else if let Ok(mut last_error) = state.last_error.lock() {
                    *last_error = result.as_ref().err().cloned();
                }
                let _ = send.send(result.clone());
                result
            })?;
        Ok(Self {
            result: receive,
            worker,
        })
    }
}

pub(super) fn startup_governance_history_anchor(
    writer_anchor: &VerifiedFormalReadAnchorV1,
    recovery: Option<&VerifiedRecoveryBootstrapV1>,
    trust: &oasis7_distfs::controlled_authority::formal::InitialActivationTrustV1,
    initial: &oasis7_distfs::controlled_authority::formal::SignedInitialActivationV1,
) -> Result<VerifiedFormalReadAnchorV1, String> {
    let Some(recovery) = recovery else {
        return Ok(writer_anchor.clone());
    };

    let recovery_cut = recovery.cut();
    let writer_position = writer_anchor.head().record().position;
    let recovery_position = recovery_cut.record().position;
    if writer_position < recovery_position {
        return Err("HistoryUnavailable: restored writer precedes its recovery cut".into());
    }
    if writer_position > recovery_position {
        // A completed recovery may already have advanced this writer. Leave
        // that qualified descendant on the ordinary exact-replay path.
        return Ok(writer_anchor.clone());
    }

    let successor_context = recovery
        .recovery()
        .successor()
        .context_digest()
        .map_err(|error| error.to_string())?;
    let writer_context = writer_anchor
        .authority()
        .context_digest()
        .map_err(|error| error.to_string())?;
    if writer_context != successor_context {
        return Err(
            "HistoryUnavailable: restored writer authority differs from recovery successor".into(),
        );
    }

    if writer_anchor.head().record() != recovery_cut.record()
        || writer_anchor.head().head() != recovery_cut.head()
        || writer_anchor.head().finalizing_authority_id() != recovery_cut.finalizing_authority_id()
    {
        return Err("HistoryUnavailable: restored writer differs from exact recovery cut".into());
    }
    let expected_pending = recovery
        .external_anchor()
        .with_pending_recovery(recovery.recovery())
        .map_err(|error| error.to_string())?;
    if writer_anchor.checkpoint() != expected_pending.checkpoint()
        || writer_context
            != expected_pending
                .authority()
                .context_digest()
                .map_err(|error| error.to_string())?
    {
        return Err(
            "HistoryUnavailable: restored pending writer differs from its verified recovery permission"
                .into(),
        );
    }

    if recovery.recovery().body().tail == RecoveryTailV1::Empty {
        // An empty recovery qualifies its successor at the same cut; replay
        // that exact successor normally.
        return Ok(writer_anchor.clone());
    }

    // A non-empty tail is still pending and therefore cannot be used as a
    // read target. The entire retained chain shares this sealed cut; its
    // oldest schema-1 permission identifies the cursor before any retained
    // recovery context was installed.
    let mut first_evidence = recovery.permission_evidence();
    while let Some(prior) = first_evidence.prior_permission.as_deref() {
        first_evidence = prior;
    }
    let first = first_evidence
        .verify(trust, initial)
        .map_err(|error| format!("HistoryUnavailable: recovery chain root: {error}"))?;
    if first.cut().record() != recovery_cut.record()
        || first.cut().head() != recovery_cut.head()
        || first.cut().finalizing_authority_id() != recovery_cut.finalizing_authority_id()
    {
        return Err(
            "HistoryUnavailable: retained recovery chain differs from exact pending cut".into(),
        );
    }
    Ok(first.external_anchor().clone())
}

#[path = "formal_live_business_reader.rs"]
mod business_reader;
#[cfg(test)]
use business_reader::{
    BoundedBusinessNodeCache, seed_verified_business_writes, validate_business_node_digest,
    verify_dual_business_node, verify_dual_business_path,
};
pub(crate) use business_reader::{RemoteBusinessIndexReader, business_reader_for};

impl FormalLiveRuntime {
    /// Build native history and writer from one verified configuration.
    #[cfg(test)]
    pub(crate) fn open_with_native_history(config_path: &Path) -> Result<Self, String> {
        Self::open_from_validated_with_native_history(FormalLiveConfigV1::load(config_path)?)
    }

    #[cfg(test)]
    pub(crate) fn open_from_validated_with_native_history(
        validated: ValidatedFormalLiveConfigV1,
    ) -> Result<Self, String> {
        Self::open_from_validated_with_original_pending_adapter(validated, None)
    }

    /// Explicit opt-in. A validated, exact original owner installs one shared
    /// instance before the actual Node hook and HTTP ingress are constructed.
    /// Ordinary production remains disabled until the final Cutover slice.
    #[cfg(test)]
    pub(crate) fn open_from_validated_with_original_pending_adapter(
        validated: ValidatedFormalLiveConfigV1,
        original_pending: Option<
            Arc<Mutex<super::formal_live_original_pending_producer::OriginalPendingProducerV1>>,
        >,
    ) -> Result<Self, String> {
        Self::open_from_validated_with_original_pending_adapter_and_directory(
            validated,
            original_pending,
            None,
        )
    }

    fn open_from_validated_with_original_pending_adapter_and_directory(
        validated: ValidatedFormalLiveConfigV1,
        original_pending: Option<
            Arc<Mutex<super::formal_live_original_pending_producer::OriginalPendingProducerV1>>,
        >,
        original_pending_directory: Option<PathBuf>,
    ) -> Result<Self, String> {
        if original_pending_directory.is_some() && original_pending.is_none() {
            return Err("original pending producer/directory must be installed together".into());
        }
        let identity_lease = acquire_runtime_identity(&validated)?;
        let timing = OpenTiming::new();
        let _open = timing.stage("open_total");
        let initial = timing.stage("history_resolver_and_startup_anchor");
        let business_reader = business_reader_for(&validated)?;
        let (history, startup) = super::formal_live_history::from_validated_for_runtime(
            &validated,
            business_reader.clone(),
        )?;
        business_reader.bind_verified_startup(&validated, &startup)?;
        drop(initial);
        Self::open_validated_with_startup(
            validated,
            history,
            business_reader,
            Some(startup),
            &timing,
            identity_lease,
            (original_pending, original_pending_directory),
        )
    }

    pub(crate) fn active_authority(&self) -> &VerifiedAuthorityV1 {
        &self.active_authority
    }

    /// Test observation of maintenance on the same stopped writer/endpoint owners.
    #[cfg(test)]
    pub(crate) fn advance_storage_maintenance_for_test(&mut self) -> Result<bool, String> {
        if self.started || self.stop_worker.is_some() {
            return Err("storage maintenance observation requires completed runtime stop".into());
        }
        self.runtime
            .lock()
            .map_err(|_| "Node runtime lock poisoned during storage maintenance observation")?
            .advance_stopped_storage_maintenance()
    }

    #[cfg(test)]
    pub(crate) fn start(&mut self) -> Result<(), String> {
        self.start_with_decoder(crate::task_read_adapter::DECODERS.formal)
    }

    fn start_with_decoder(
        &mut self,
        decode_task: crate::task_read::formal::Decoder,
    ) -> Result<(), String> {
        let gate = self
            .validated
            .build_full_sync_read_gate(&self.node_signer)?;
        self.start_with_full_sync_read_authorization(gate, decode_task)
    }

    /// Starts the same production host with explicit V3 read dependencies.
    /// The startup path constructs these from the operator-pinned
    /// configuration. Missing dependencies still fail before the listener.
    pub(crate) fn start_with_full_sync_read_authorization(
        &mut self,
        gate_config: Option<FullSyncV3ReadGateConfig>,
        decode_task: crate::task_read::formal::Decoder,
    ) -> Result<(), String> {
        if self.started {
            return Err("formal live runtime is already started".into());
        }
        use super::formal_live_config::FullSyncProviderReadAuthorizationModeV1 as Mode;
        let read_mode = self.validated.config.full_sync_provider_read_authorization;
        validate_full_sync_read_mode_gate_pair(read_mode, gate_config.is_some())?;
        let full_sync_read_gate = match (read_mode, gate_config) {
            (Mode::LegacyV1, None) => None,
            (Mode::V3Required, Some(config)) => Some(Arc::new(FullSyncV3ReadGate::new(
                self.validated.trust.initial_trust.clone(),
                config.signed_v2_policy,
                config.signed_v3_policy,
                config.minimum_anchor,
                hex::encode(self.node_signer.verifying_key().to_bytes()),
                fresh_provider_incarnation()?,
                config.source,
            )?)),
            _ => unreachable!("full-sync read mode/dependency pair was validated"),
        };
        // Bind first so a listener failure cannot leave a running Node without
        // its required operator status surface.
        let service = FormalLiveService::new(
            self.validated.config.node_id.clone(),
            self.world.clone(),
            self.node_signer.clone(),
            Arc::clone(&self.runtime),
            Arc::clone(&self.published),
            self.validated.trust.clone(),
            Arc::clone(&self.history),
            self.state.clone(),
            Arc::clone(&self.admission_gate),
            decode_task,
        )
        .with_configured_owner_goals(&self.validated.config)?;
        let service = match &self.original_pending {
            Some(pending) => service.with_original_pending_producer(Arc::clone(pending)),
            None => service,
        };
        let service = match full_sync_read_gate {
            Some(gate) => service.with_full_sync_read_gate(gate)?,
            None => service,
        };
        let service = Arc::new(service);
        let _admission = self
            .admission_gate
            .lock()
            .map_err(|_| "formal Node admission gate poisoned")?;
        let server = service.serve_loopback(self.validated.config.status_bind)?;
        if let Some(delivery) = &mut self.effect_delivery
            && let Err(error) = delivery.start(self.state.clone())
        {
            let mut server = server;
            let _ = server.stop();
            return Err(error);
        }
        let start_result = match self.runtime.lock() {
            Ok(mut runtime) => runtime
                .start()
                .map_err(|error| format!("formal NodeRuntime start: {error:?}")),
            Err(_) => Err("formal Node runtime lock poisoned".into()),
        };
        if let Err(error) = start_result {
            drop(_admission);
            let mut server = server;
            let _ = server.stop();
            return Err(error);
        }
        let tick_count = match self.runtime.lock() {
            Ok(runtime) => runtime.snapshot().tick_count,
            Err(_) => {
                drop(_admission);
                let mut server = server;
                let _ = server.stop();
                return Err("formal Node runtime lock poisoned after start".into());
            }
        };
        self.state
            .node_running
            .store(true, std::sync::atomic::Ordering::Release);
        self.state
            .tick_count
            .store(tick_count, std::sync::atomic::Ordering::Release);
        self.state
            .stopping
            .store(false, std::sync::atomic::Ordering::Release);
        if let Ok(mut last_error) = self.state.last_error.lock() {
            *last_error = None;
        }
        self.state
            .ready
            .store(true, std::sync::atomic::Ordering::Release);
        self.server = Some(server);
        self.started = true;
        Ok(())
    }

    /// Graceful stop budgets admission and Node waits by the supplied interval.
    /// A timeout keeps the owner alive and leaves status at
    /// `stopping`; callers can poll status and retry the same stop operation.
    /// Admission and worker waits share one deadline; OS scheduling can delay return.
    pub(crate) fn stop(&mut self, timeout: Duration) -> Result<(), String> {
        let deadline = std::time::Instant::now() + timeout;
        #[cfg(test)]
        if let Some(signal) = self.stop_entry_signal.take() {
            let _ = signal.try_send(deadline);
        }
        if let Some(delivery) = &self.effect_delivery {
            delivery.request_stop();
        }
        // Close ingress before waiting for the already-admitted operation.
        self.state
            .ready
            .store(false, std::sync::atomic::Ordering::Release);
        self.state
            .stopping
            .store(true, std::sync::atomic::Ordering::Release);
        if self.admission_gate.is_poisoned() {
            return Err("formal Node admission gate poisoned".into());
        }
        // An idle owner still runs delivery/server cleanup, including stop(0).
        if self.started || self.stop_worker.is_some() {
            let Some(admission) = quiesce::acquire_for_stop(&self.admission_gate, deadline)? else {
                return Err("formal Node stop is still pending; runtime remains owned".into());
            };
            drop(admission);
        }
        // A guard obtained before expiry must never permit a late new worker.
        if self.started && self.stop_worker.is_none() && std::time::Instant::now() >= deadline {
            return Err("formal Node stop is still pending; runtime remains owned".into());
        }
        if self.started && self.stop_worker.is_none() {
            self.stop_worker = Some(
                match PendingNodeStop::spawn(Arc::clone(&self.runtime), self.state.clone()) {
                    Ok(pending) => pending,
                    Err(error) => {
                        self.state
                            .stopping
                            .store(false, std::sync::atomic::Ordering::Release);
                        if let Ok(mut last_error) = self.state.last_error.lock() {
                            *last_error = Some(format!("formal Node stop worker: {error}"));
                        }
                        return Err(format!("formal Node stop worker: {error}"));
                    }
                },
            );
        }
        if let Some(pending) = self.stop_worker.as_ref() {
            match pending
                .result
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            {
                Ok(result) => {
                    let pending = self.stop_worker.take().expect("stop worker exists");
                    let worker_result = pending
                        .worker
                        .join()
                        .map_err(|_| "formal Node stop worker panicked".to_owned())?;
                    if worker_result != result {
                        return Err("formal Node stop channel/worker result mismatch".into());
                    }
                    if let Err(error) = result {
                        if let Ok(runtime) = self.runtime.lock()
                            && runtime.snapshot().running
                        {
                            return Err(error);
                        }
                        if let Ok(mut last_error) = self.state.last_error.lock() {
                            *last_error = Some(error.clone());
                        }
                        self.state
                            .node_running
                            .store(false, std::sync::atomic::Ordering::Release);
                        self.state
                            .stopping
                            .store(false, std::sync::atomic::Ordering::Release);
                        self.started = false;
                        if let Some(mut server) = self.server.take() {
                            server.stop()?;
                        }
                        return Err(error);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    self.state
                        .stopping
                        .store(true, std::sync::atomic::Ordering::Release);
                    return Err("formal Node stop is still pending; runtime remains owned".into());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    if let Some(pending) = self.stop_worker.take() {
                        let _ = pending.worker.join();
                    }
                    return Err("formal Node stop result channel closed".into());
                }
            }
        }
        if let Some(delivery) = &mut self.effect_delivery {
            delivery.stop(deadline.saturating_duration_since(std::time::Instant::now()))?;
        }
        if let Some(mut server) = self.server.take() {
            server.stop()?;
        }
        self.state
            .stopping
            .store(false, std::sync::atomic::Ordering::Release);
        self.started = false;
        Ok(())
    }
}

/// Production CLI entry. It accepts only the formal profile path; history
/// resolution is built from that same operator configuration by the native
/// storage adapter, with no unavailable or synthetic fallback.
pub(crate) fn run(
    config_path: &Path,
    decode_task: crate::task_read::formal::Decoder,
) -> Result<(), String> {
    owner::run_standalone(config_path, decode_task)
}

#[cfg(unix)]
#[cfg(test)]
pub(crate) fn run_operation_owner_worker(
    config_path: &Path,
    operation_id: &str,
    request_digest: &str,
    expected_config_digest: &str,
) -> Result<(), String> {
    owner::run_operation_worker(
        config_path,
        operation_id,
        request_digest,
        expected_config_digest,
    )
}

#[cfg(unix)]
pub(crate) fn query_operation_owner(
    config_path: &Path,
    operation_id: &str,
    request_digest: &str,
    expected_config_digest: &str,
    expected_incarnation: Option<&str>,
) -> Result<Option<FormalRuntimeOwnerSnapshotV1>, String> {
    owner::query_operation(
        config_path,
        operation_id,
        request_digest,
        expected_config_digest,
        expected_incarnation,
    )
}

#[cfg(unix)]
pub(crate) fn current_operation_owner(
    config_path: &Path,
) -> Result<FormalRuntimeOwnerSnapshotV1, String> {
    owner::current_operation(config_path)
}

#[cfg(unix)]
pub(crate) fn stop_operation_owner(
    config_path: &Path,
    instance: &FormalRuntimeInstanceV1,
    timeout: Duration,
) -> Result<FormalRuntimeOwnerSnapshotV1, String> {
    owner::stop_operation(config_path, instance, timeout)
}

#[cfg(unix)]
pub(crate) fn launch_operation_owner(
    config_path: &Path,
    operation_id: &str,
    request_digest: &str,
    expected_config_digest: &str,
    timeout: Duration,
) -> Result<FormalRuntimeOwnerSnapshotV1, String> {
    owner::launch_operation(
        config_path,
        operation_id,
        request_digest,
        expected_config_digest,
        timeout,
    )
}

#[cfg(unix)]
#[path = "formal_live_runtime_owner_fixed_trust.rs"]
mod owner_fixed_trust;
#[cfg(unix)]
pub(crate) use owner_fixed_trust::{
    launch_operation_owner_with_fixed_trust, query_operation_owner_with_fixed_trust,
    run_operation_owner_worker_with_fixed_trust,
};
