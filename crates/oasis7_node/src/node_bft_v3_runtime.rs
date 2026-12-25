//! Qualified-H wire-3 runtime with explicitly configured separate peer planes.
use crate::runtime_util::lock_state;
use crate::{NodeError, NodeRuntime};
use oasis7_protected_bft::protected_bft_v3::{BftSignerBindingV3, RemoteBftSignerProviderV3};
use std::sync::{Arc, atomic::Ordering};
#[path = "node_bft_v3_actions.rs"]
mod actions;
pub use actions::NodeBftPaidProposalV3;
#[cfg(test)]
pub(crate) use actions::assert_retained_window_selection;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use actions::prefix_layout_by;
pub(crate) use oasis7_node_network::node_bft_v3_private_exchange as private_exchange;
use oasis7_node_types::node_bft_v3_completions as completions;
pub(super) fn validate_single_action(action: &crate::NodeConsensusAction) -> Result<(), NodeError> {
    actions::validate_single_action(action)
}
mod membership {
    use super::SelectedNodeBftConfigV3;
    use crate::{NodeBftExecutionCommitResultV3, NodeError};
    use oasis7_consensus::tendermint_v3::BftHeaderHeightScheduleV3;
    use oasis7_protected_bft::protected_bft_v3::{BftSignerCheckpointV3, BftSignerLeaseV3};

    pub(super) fn active_key(
        selected: &SelectedNodeBftConfigV3,
        schedule: &BftHeaderHeightScheduleV3,
    ) -> Option<String> {
        oasis7_node_types::node_bft_v3_membership::active_key(&selected.binding, schedule)
    }

    pub(super) fn install(
        selected: &SelectedNodeBftConfigV3,
        schedule: &BftHeaderHeightScheduleV3,
        result: &NodeBftExecutionCommitResultV3,
        lease: &mut dyn BftSignerLeaseV3,
        checkpoint: &mut BftSignerCheckpointV3,
    ) -> Result<(), NodeError> {
        oasis7_node_types::node_bft_v3_membership::install(
            selected.membership_enabled,
            &selected.binding,
            schedule,
            result,
            lease,
            checkpoint,
        )
    }
}
#[path = "node_bft_v3_rotation.rs"]
mod rotation;
#[path = "node_bft_v3_startup.rs"]
mod startup;
pub(crate) use oasis7_node_types::node_bft_v3_successor_rotation as successor_rotation;
#[path = "node_bft_v3_worker.rs"]
mod worker;
pub(super) fn start(runtime: &mut NodeRuntime) -> Result<(), NodeError> {
    startup::start(runtime)
}
#[derive(Clone)]
pub(crate) struct SelectedNodeBftConfigV3 {
    pub network: Option<PeerConfigV3>,
    pub membership_enabled: bool,
    pub rotation_requests: Arc<rotation::RotationQueue>,
    pub binding: BftSignerBindingV3,
    pub provider: Arc<RemoteBftSignerProviderV3>,
    pub capacity_exhausted: Arc<std::sync::atomic::AtomicBool>,
}
#[derive(Clone)]
pub(super) struct PeerConfigV3 {
    pub transport: Arc<dyn crate::NodeBftPeerTransportV3>,
    pub exchange: Arc<dyn private_exchange::NodeBftPrivateCandidateExchangeV3>,
    pub execution: Arc<private_exchange::NodeBftPeerExecutionStateV3>,
}
#[derive(Debug, Clone, Default)]
pub struct NodeBftStatusV3 {
    pub running: bool,
    pub height: u64,
    pub round: u64,
    pub committed_height: u64,
    pub durable_event_count: usize,
    pub blocked_reason: Option<String>,
    /// Last worker observation, not a live lease check or admission capability.
    pub observation: Option<NodeBftObservationV1>,
    /// Test-only recent stage timings. Timing records do not establish
    /// authorization or operation success.
    #[cfg(any(test, feature = "test-hooks"))]
    pub stage_trace: std::collections::VecDeque<NodeBftStageTiming>,
}
#[cfg(any(test, feature = "test-hooks"))]
#[derive(Debug, Clone)]
pub struct NodeBftStageTiming {
    pub ordinal: u64,
    pub height: u64,
    pub round: u64,
    pub stage: &'static str,
    /// None is an entered stage whose exit was not observed.
    pub elapsed_ms: Option<u128>,
}
#[cfg(any(test, feature = "test-hooks"))]
impl NodeBftStatusV3 {
    pub(super) fn enter_stage(&mut self, height: u64, round: u64, stage: &'static str) -> u64 {
        let trace = &mut self.stage_trace;
        let ordinal = trace
            .back()
            .map_or(0, |record| record.ordinal.saturating_add(1));
        if trace.len() == 128 {
            trace.pop_front();
        }
        trace.push_back(NodeBftStageTiming {
            ordinal,
            height,
            round,
            stage,
            elapsed_ms: None,
        });
        ordinal
    }

    pub(super) fn exit_stage(&mut self, ordinal: u64, elapsed_ms: u128) {
        if let Some(record) = self.stage_trace.iter_mut().find(|r| r.ordinal == ordinal) {
            record.elapsed_ms = Some(elapsed_ms);
        }
    }
}
#[cfg(test)]
#[test]
fn stage_trace_keeps_recent_entries_without_misattributing_evicted_exits() {
    let mut status = NodeBftStatusV3::default();
    let first = status.enter_stage(1, 0, "acquire");
    for _ in 0..128 {
        status.enter_stage(2, 1, "validate");
    }
    let last = status.stage_trace.back().unwrap().ordinal;
    status.exit_stage(first, 30);
    assert_eq!(status.stage_trace.len(), 128);
    assert!(status.stage_trace.iter().all(|r| r.elapsed_ms.is_none()));
    status.exit_stage(last, 15);
    let record = status.stage_trace.back().unwrap();
    assert_eq!(
        (record.height, record.round, record.stage),
        (2, 1, "validate")
    );
    assert_eq!(record.elapsed_ms, Some(15));
}
pub use oasis7_node_types::NodeBftObservationV1;
pub(super) fn error(reason: impl Into<String>) -> NodeError {
    NodeError::Consensus {
        reason: reason.into(),
    }
}
impl NodeRuntime {
    pub fn with_tendermint_v3(
        mut self,
        binding: BftSignerBindingV3,
        provider: Arc<RemoteBftSignerProviderV3>,
    ) -> Result<Self, NodeError> {
        if self.running.load(Ordering::SeqCst) || self.worker.is_some() {
            return Err(NodeError::AlreadyRunning {
                node_id: self.config.node_id.clone(),
            });
        }
        if self.bft_config.is_some() || self.bft_v3_config.is_some() {
            return Err(error("another consensus profile is already selected"));
        }
        let selected = SelectedNodeBftConfigV3 {
            network: None,
            membership_enabled: false,
            rotation_requests: Arc::new(rotation::RotationQueue::default()),
            binding,
            provider,
            capacity_exhausted: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        startup::validate_runtime(&self, &selected)?;
        self.bft_v3_config = Some(selected);
        Ok(self)
    }
    pub fn with_tendermint_v3_network(
        mut self,
        binding: BftSignerBindingV3,
        provider: Arc<RemoteBftSignerProviderV3>,
        transport: Arc<dyn crate::NodeBftPeerTransportV3>,
        exchange: Arc<dyn private_exchange::NodeBftPrivateCandidateExchangeV3>,
        execution: Arc<private_exchange::NodeBftPeerExecutionStateV3>,
    ) -> Result<Self, NodeError> {
        if self.running.load(Ordering::SeqCst) || self.worker.is_some() {
            return Err(NodeError::AlreadyRunning {
                node_id: self.config.node_id.clone(),
            });
        }
        if self.bft_config.is_some() || self.bft_v3_config.is_some() {
            return Err(error("another consensus profile is already selected"));
        }
        let selected = SelectedNodeBftConfigV3 {
            binding,
            provider,
            membership_enabled: false,
            rotation_requests: Arc::new(rotation::RotationQueue::default()),
            network: Some(PeerConfigV3 {
                transport,
                exchange,
                execution,
            }),
            capacity_exhausted: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        startup::validate_runtime(&self, &selected)?;
        self.bft_v3_config = Some(selected);
        Ok(self)
    }
    pub fn with_tendermint_v3_membership_network(
        mut self,
        binding: BftSignerBindingV3,
        provider: Arc<RemoteBftSignerProviderV3>,
        transport: Arc<dyn crate::NodeBftPeerTransportV3>,
        exchange: Arc<dyn private_exchange::NodeBftPrivateCandidateExchangeV3>,
        execution: Arc<private_exchange::NodeBftPeerExecutionStateV3>,
    ) -> Result<Self, NodeError> {
        if self.running.load(Ordering::SeqCst) || self.worker.is_some() {
            return Err(NodeError::AlreadyRunning {
                node_id: self.config.node_id.clone(),
            });
        }
        if self.bft_config.is_some() || self.bft_v3_config.is_some() {
            return Err(error("another consensus profile is already selected"));
        }
        let selected = SelectedNodeBftConfigV3 {
            binding,
            provider,
            membership_enabled: true,
            rotation_requests: Arc::new(rotation::RotationQueue::default()),
            network: Some(PeerConfigV3 {
                transport,
                exchange,
                execution,
            }),
            capacity_exhausted: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        startup::validate_runtime(&self, &selected)?;
        self.bft_v3_config = Some(selected);
        Ok(self)
    }
    /// Explicitly opt into protected wire-3 membership installation before start.
    pub fn with_tendermint_v3_membership(mut self) -> Result<Self, NodeError> {
        if self.running.load(Ordering::SeqCst) || self.worker.is_some() {
            return Err(error("wire-3 membership must be selected before start"));
        }
        let selected = self
            .bft_v3_config
            .as_mut()
            .ok_or_else(|| error("wire-3 profile must be selected first"))?;
        selected.membership_enabled = true;
        let selected = self
            .bft_v3_config
            .as_ref()
            .ok_or_else(|| error("wire-3 profile disappeared"))?;
        startup::validate_runtime(&self, selected)?;
        Ok(self)
    }
    pub fn bft_v3_status(&self) -> Option<NodeBftStatusV3> {
        self.bft_v3_config.as_ref()?;
        let state = lock_state(&self.state);
        let mut status = state.bft_v3_status.clone().unwrap_or_default();
        status.running = self.running.load(Ordering::SeqCst);
        status.blocked_reason = state
            .last_error
            .clone()
            .or_else(|| (!status.running).then(|| "wire-3 runtime is stopped".into()));
        Some(status)
    }
    pub(super) fn validate_bft_v3_payload_admission(
        &self,
        payload: &[u8],
    ) -> Result<(), NodeError> {
        let hook = self
            .execution_hook
            .as_ref()
            .ok_or_else(|| error("wire-3 requires an execution hook"))?;
        startup::lock_hook(hook)?
            .validate_bft_v3_action_payload(payload)
            .map_err(error)
    }
}

impl NodeRuntime {
    pub fn try_with_shared_execution_hook(
        mut self,
        hook: private_exchange::NodeBftSharedExecutionHookV3,
    ) -> Result<Self, NodeError> {
        if self.running.load(Ordering::SeqCst) || self.worker.is_some() {
            return Err(NodeError::AlreadyRunning {
                node_id: self.config.node_id.clone(),
            });
        }
        self.execution_hook = Some(hook);
        Ok(self)
    }
}
