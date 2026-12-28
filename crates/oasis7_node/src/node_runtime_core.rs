use std::fmt;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};

use oasis7_cas::LocalCasStore;
use oasis7_distfs_feedback::{
    FeedbackAppendRequest, FeedbackCreateRequest, FeedbackMutationReceipt, FeedbackStore,
    FeedbackTombstoneRequest, build_feedback_announce_from_receipt,
};
use oasis7_proto::distributed_dht as proto_dht;
use oasis7_proto::world_error::WorldError as ProtoWorldError;

use crate::consensus_support::reserve_action_payload_bytes;
pub(crate) use crate::node_runtime_state::RuntimeState;
use crate::runtime_util::now_unix_ms;
use crate::{
    NodeCommittedActionBatch, NodeCommittedActionBatchesHandle, NodeConfig, NodeConsensusAction,
    NodeConsensusProgressObserver, NodeError, NodeExecutionHook, NodeReplicationNetworkHandle,
    NodeRuntime, REPLICATED_EXECUTION_INPUT_ACTION_ID, REPLICATED_EXECUTION_INPUT_SUBMITTER,
    compute_consensus_action_root, validate_consensus_action_root,
    validate_replicated_execution_input_actions,
};

#[path = "node_bft_action_validation.rs"]
pub(crate) mod bft_action_validation;

#[cfg(not(target_arch = "wasm32"))]
#[path = "node_runtime_main_token_admission.rs"]
// dark: #8598 — connect this fixed qualification to the actual Stage S1 paid ingress.
#[allow(dead_code)]
mod paid_admission;
#[cfg(not(target_arch = "wasm32"))]
pub use paid_admission::{SignedAgentRefusal, verify_signed_agent_fields_v1};

#[cfg(test)]
pub(crate) use oasis7_node_types::consensus_action_payload::LocalMainTokenWireAmount;
#[cfg(test)]
use oasis7_node_types::consensus_action_payload::{
    LocalConsensusActionAuthEnvelope, LocalConsensusActionPayloadBody,
    LocalConsensusActionPayloadEnvelope, LocalMainTokenActionAuthProof,
    LocalMainTokenActionAuthScheme,
};

impl fmt::Debug for NodeRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeRuntime")
            .field("config", &self.config)
            .field(
                "has_replication_network",
                &self.replication_network.is_some(),
            )
            .field(
                "replication_network_consensus_enabled",
                &self.replication_network_consensus_enabled,
            )
            .field("has_feedback_store", &self.feedback_store.is_some())
            .field("has_execution_hook", &self.execution_hook.is_some())
            .field(
                "has_consensus_progress_observer",
                &(self.consensus_progress_observer.is_some()
                    || self.consensus_progress_observer_dispatcher.is_some()),
            )
            .field("running", &self.running.load(Ordering::SeqCst))
            .finish()
    }
}

impl NodeRuntime {
    /// Shared BFT proposal admission for runtime methods and worker threads.
    /// The worker must use the same installed execution hook as the runtime so
    /// governance preflight cannot drift between ingress paths.
    pub fn new(config: NodeConfig) -> Self {
        let budget = config.consensus_memory_budget();
        Self::new_with_memory_budget(config, budget)
    }

    /// Inject the existing Host pool at construction, before any worker or
    /// retained allocation exists. This does not change logical queue limits.
    pub fn new_with_memory_budget(
        config: NodeConfig,
        memory_budget: oasis7_proto::memory_budget::MemoryBudget,
    ) -> Self {
        let feedback_store = config.feedback_p2p.as_ref().and_then(|feedback_config| {
            config.replication.as_ref().map(|replication_config| {
                Arc::new(FeedbackStore::new(
                    LocalCasStore::new(replication_config.root_dir.join("store")),
                    feedback_config.store.clone(),
                ))
            })
        });
        Self {
            config,
            bound_chain_id: None,
            memory_budget,
            bft_config: None,
            bft_v3_config: None,
            bft_v3_recovery_batches: Arc::new(Mutex::new(Vec::new())),
            local_execution_bootstrap: None,
            local_execution_genesis_bootstrap: None,
            replication_network: None,
            replication_network_consensus_enabled: true,
            gossip_endpoint: None,
            feedback_store,
            pending_feedback_announces: Arc::new(Mutex::new(Vec::new())),
            execution_hook: None,
            consensus_progress_observer: None,
            consensus_progress_observer_dispatcher: None,
            pending_consensus_actions: Arc::new(Mutex::new(Vec::new())),
            pending_consensus_action_queue_bytes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            committed_action_batches: Arc::new((Mutex::new(Vec::new()), Condvar::new())),
            running: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            replica_maintenance_dht: None,
            state: Arc::new(Mutex::new(RuntimeState::default())),
            stop_tx: None,
            worker: None,
            #[cfg(test)]
            fail_next_worker_spawn: false,
            #[cfg(test)]
            fail_next_observer_worker_spawn: false,
        }
    }

    pub fn with_replication_network(mut self, network: NodeReplicationNetworkHandle) -> Self {
        self.replication_network = Some(network);
        self
    }

    pub fn with_replication_network_consensus_enabled(mut self, enabled: bool) -> Self {
        self.replication_network_consensus_enabled = enabled;
        self
    }

    pub fn with_execution_hook<T>(mut self, hook: T) -> Self
    where
        T: NodeExecutionHook + 'static,
    {
        self.execution_hook = Some(Arc::new(Mutex::new(Box::new(hook))));
        self
    }

    /// Drive the existing hook's bounded maintenance without resuming execution.
    pub fn advance_stopped_storage_maintenance(&mut self) -> Result<bool, String> {
        if self.running.load(Ordering::SeqCst) || self.worker.is_some() {
            return Err("stopped storage maintenance requires a fully stopped Node".into());
        }
        self.execution_hook
            .as_ref()
            .ok_or("stopped storage maintenance requires an execution hook")?
            .lock()
            .map_err(|_| "execution hook lock poisoned during stopped storage maintenance")?
            .advance_stopped_storage_maintenance()
    }

    /// Seed an explicit local execution boundary before consensus starts.
    /// This is reserved for a caller that has persisted and independently
    /// validated the corresponding runtime world; ordinary nodes remain at
    /// the genesis height.
    pub fn with_local_execution_bootstrap(
        mut self,
        bootstrap: crate::NodeExecutionBootstrap,
    ) -> Self {
        self.local_execution_bootstrap = Some(bootstrap);
        self
    }

    /// Seed a fresh local Node from a hook-issued, qualified InitialActivation
    /// capability. Ordinary callers and hooks cannot use the positive-height
    /// bootstrap API to bypass this genesis-specific boundary.
    pub fn with_local_execution_genesis_bootstrap(
        mut self,
        bootstrap: crate::NodeExecutionGenesisBootstrap,
    ) -> Self {
        self.local_execution_genesis_bootstrap = Some(bootstrap);
        self
    }

    pub fn with_consensus_progress_observer<T>(mut self, observer: T) -> Self
    where
        T: NodeConsensusProgressObserver + 'static,
    {
        self.consensus_progress_observer = Some(Box::new(observer));
        self
    }

    pub fn with_replica_maintenance_dht(
        mut self,
        dht: Arc<dyn proto_dht::DistributedDht<ProtoWorldError> + Send + Sync>,
    ) -> Self {
        self.replica_maintenance_dht = Some(dht);
        self
    }

    pub fn with_bound_chain_id(mut self, chain_id: impl Into<String>) -> Self {
        self.set_bound_chain_id(chain_id);
        self
    }

    pub fn set_bound_chain_id(&mut self, chain_id: impl Into<String>) {
        let trimmed = chain_id.into().trim().to_string();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("unbound") {
            self.bound_chain_id = Some(trimmed);
        }
    }

    pub fn effective_chain_id(&self) -> &str {
        if let Some(chain_id) = self.bound_chain_id.as_deref() {
            return chain_id;
        }
        if let Some(selected) = &self.bft_v3_config {
            return selected.binding.scope.chain_id.as_str();
        }
        if let Some(bft) = &self.bft_config {
            return bft.scope.chain_id.as_str();
        }
        self.config.world_id.as_str()
    }

    pub fn config(&self) -> &NodeConfig {
        &self.config
    }

    pub fn submit_consensus_action_payload(
        &self,
        action_id: u64,
        payload_cbor: Vec<u8>,
    ) -> Result<(), NodeError> {
        self.submit_consensus_action_payload_as_player(
            self.config.player_id.clone(),
            action_id,
            payload_cbor,
        )
    }

    pub fn submit_consensus_action_payload_as_player(
        &self,
        player_id: impl Into<String>,
        action_id: u64,
        payload_cbor: Vec<u8>,
    ) -> Result<(), NodeError> {
        let player_id = player_id.into();
        let player_id = player_id.trim();
        if player_id.is_empty() {
            return Err(NodeError::Consensus {
                reason: "submitter player_id cannot be empty".to_string(),
            });
        }
        if player_id != self.config.player_id {
            return Err(NodeError::Consensus {
                reason: format!(
                    "submitter player_id mismatch expected={} actual={}",
                    self.config.player_id, player_id
                ),
            });
        }
        if action_id == REPLICATED_EXECUTION_INPUT_ACTION_ID
            || player_id == REPLICATED_EXECUTION_INPUT_SUBMITTER
        {
            return Err(NodeError::Consensus {
                reason: "reserved replicated execution input identity is not available to player actions"
                    .to_string(),
            });
        }
        if payload_cbor.len() > self.config.max_consensus_action_payload_bytes {
            return Err(NodeError::Consensus {
                reason: format!(
                    "consensus action payload too large: bytes={} limit={}",
                    payload_cbor.len(),
                    self.config.max_consensus_action_payload_bytes
                ),
            });
        }
        self.validate_selected_consensus_payload(&payload_cbor)?;
        let action = NodeConsensusAction::from_payload(
            action_id,
            self.config.player_id.clone(),
            payload_cbor,
        )
        .map_err(|err| NodeError::Consensus { reason: err.reason })?;
        if let Some(selected) = &self.bft_v3_config {
            if selected.capacity_exhausted.load(Ordering::Acquire) {
                return Err(NodeError::Consensus {
                    reason: "wire-3 H prefix capacity exhausted".into(),
                });
            }
            crate::node_bft_v3_runtime::validate_single_action(&action)?;
        }
        let mut pending = self
            .pending_consensus_actions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if (self.bft_config.is_some() || self.bft_v3_config.is_some())
            && bft_action_validation::reject_conflicting_queue_id(&pending, &action)?
        {
            return Ok(());
        }
        if pending.len() >= self.config.max_pending_consensus_actions {
            return Err(NodeError::Consensus {
                reason: format!(
                    "pending consensus actions queue saturated: len={} limit={}",
                    pending.len(),
                    self.config.max_pending_consensus_actions
                ),
            });
        }
        reserve_action_payload_bytes(
            &self.pending_consensus_action_queue_bytes,
            self.config.max_pending_consensus_action_queue_bytes,
            action.payload_cbor.len(),
        )?;
        pending.push(action);
        Ok(())
    }

    pub fn submit_feedback(
        &self,
        request: FeedbackCreateRequest,
    ) -> Result<FeedbackMutationReceipt, NodeError> {
        let store = self.require_feedback_store()?;
        let receipt = store
            .submit_feedback(request)
            .map_err(node_feedback_error)?;
        self.enqueue_feedback_announce(store, &receipt)?;
        Ok(receipt)
    }

    pub fn append_feedback(
        &self,
        request: FeedbackAppendRequest,
    ) -> Result<FeedbackMutationReceipt, NodeError> {
        let store = self.require_feedback_store()?;
        let receipt = store
            .append_feedback(request)
            .map_err(node_feedback_error)?;
        self.enqueue_feedback_announce(store, &receipt)?;
        Ok(receipt)
    }

    pub fn tombstone_feedback(
        &self,
        request: FeedbackTombstoneRequest,
    ) -> Result<FeedbackMutationReceipt, NodeError> {
        let store = self.require_feedback_store()?;
        let receipt = store
            .tombstone_feedback(request)
            .map_err(node_feedback_error)?;
        self.enqueue_feedback_announce(store, &receipt)?;
        Ok(receipt)
    }

    pub fn drain_committed_action_batches(&self) -> Vec<NodeCommittedActionBatch> {
        let (committed_lock, _) = &*self.committed_action_batches;
        let mut committed = committed_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *committed)
    }

    pub fn committed_action_batches_handle(&self) -> NodeCommittedActionBatchesHandle {
        NodeCommittedActionBatchesHandle::new(Arc::clone(&self.committed_action_batches))
    }

    fn require_feedback_store(&self) -> Result<&Arc<FeedbackStore>, NodeError> {
        self.feedback_store
            .as_ref()
            .ok_or_else(|| NodeError::Replication {
                reason: "feedback_p2p is not configured".to_string(),
            })
    }

    fn enqueue_feedback_announce(
        &self,
        store: &FeedbackStore,
        receipt: &FeedbackMutationReceipt,
    ) -> Result<(), NodeError> {
        let now_ms = now_unix_ms();
        let announce = build_feedback_announce_from_receipt(
            store,
            self.config.world_id.as_str(),
            receipt,
            now_ms,
        )
        .map_err(node_feedback_error)?;
        let max_pending = self
            .config
            .feedback_p2p
            .as_ref()
            .map(|config| {
                config
                    .max_outgoing_announces_per_tick
                    .max(1)
                    .saturating_mul(64)
            })
            .unwrap_or(64);
        let mut pending = self
            .pending_feedback_announces
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if pending.len() >= max_pending {
            return Err(NodeError::Replication {
                reason: format!(
                    "feedback announce queue saturated: len={} limit={}",
                    pending.len(),
                    max_pending
                ),
            });
        }
        pending.push(announce);
        Ok(())
    }
}

fn node_feedback_error(err: ProtoWorldError) -> NodeError {
    NodeError::Replication {
        reason: format!("feedback operation failed: {err:?}"),
    }
}

#[cfg(test)]
#[path = "node_runtime_governance_auth_tests.rs"]
mod governance_auth_tests;

mod governance_auth {
    pub use oasis7_node_types::consensus_action_payload::governance_auth::*;

    pub(super) fn preflight(
        runtime: &crate::NodeRuntime,
        payload_cbor: &[u8],
        envelope: &oasis7_node_types::consensus_action_payload::LocalConsensusActionPayloadEnvelope,
    ) -> Result<(), crate::NodeError> {
        preflight_with_hook(&runtime.execution_hook, payload_cbor, envelope)
    }
}

pub(crate) use governance_auth::retain_for_bft_v3_parent;
pub(crate) use governance_auth::retain_for_proposal as retain_governance_action_for_proposal;
pub(crate) use governance_auth::validate_consensus_action_payload_auth_for_chain;

#[cfg(test)]
#[path = "node_runtime_cleanup_v2_tests.rs"]
mod cleanup_v2_tests;
