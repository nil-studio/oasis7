use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use oasis7_distfs_feedback::FeedbackStoreConfig;
#[cfg(test)]
use oasis7_proto::distributed_dht::{PeerDeploymentMode, PeerNodeRole, PeerReachabilityClass};
#[cfg(test)]
use oasis7_proto::distributed_net::{NetworkLane, NetworkLaneOperation};

use crate::pos_validation::validate_pos_config;
use crate::{NodeError, NodeReplicationConfig};

mod main_token_controller_binding;
mod network_policy;
mod node_config_flags;
mod snapshots;

pub use main_token_controller_binding::{
    NodeMainTokenControllerBindingConfig, NodeMainTokenControllerSignerPolicy,
};
pub use network_policy::{
    NodeAutoNatStatus, NodeHolePunchViability, NodeNetworkPolicy, NodePublicPortReachability,
    NodeReachabilityAutoDetection, NodeUserMode, NodeUserModeRecommendation,
};
pub use snapshots::{
    NodeCommittedActionBatch, NodeConsensusSnapshot, NodeFinalityLatencySnapshot,
    NodePeerCommittedHead, NodePendingConsensusActionsSnapshot, NodePendingProposalSnapshot,
    NodeReplicationGapSyncRouteSnapshot, NodeSnapshot,
};

const DEFAULT_MAX_PENDING_CONSENSUS_ACTIONS: usize = 4096;
const DEFAULT_MAX_ENGINE_PENDING_CONSENSUS_ACTIONS: usize = 4096;
const DEFAULT_MAX_CONSENSUS_ACTION_PAYLOAD_BYTES: usize = 256 * 1024;
const DEFAULT_MAX_COMMITTED_ACTION_BATCHES: usize = 4096;
// Keep raw action retention below 96 MiB on the constrained public-testnet
// hosts while leaving headroom for execution snapshots and allocator peaks.
const DEFAULT_MAX_PENDING_CONSENSUS_ACTION_QUEUE_BYTES: usize = 64 * 1024 * 1024;
const DEFAULT_MAX_COMMITTED_ACTION_BATCH_BYTES: usize = 32 * 1024 * 1024;
const DEFAULT_MAX_DYNAMIC_GOSSIP_PEERS: usize = 1024;
const DEFAULT_DYNAMIC_GOSSIP_PEER_TTL_MS: i64 = 10 * 60 * 1000;
const DEFAULT_REPLICA_MAINTENANCE_MAX_CONTENT_HASH_SAMPLES: usize = 128;
const DEFAULT_REPLICA_MAINTENANCE_POLL_INTERVAL_MS: i64 = 60_000;
const DEFAULT_FEEDBACK_P2P_MAX_INCOMING_ANNOUNCES_PER_TICK: usize = 128;
const DEFAULT_FEEDBACK_P2P_MAX_OUTGOING_ANNOUNCES_PER_TICK: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeRole {
    Sequencer,
    Storage,
    Observer,
}

impl NodeRole {
    pub fn as_str(self) -> &'static str {
        match self {
            NodeRole::Sequencer => "sequencer",
            NodeRole::Storage => "storage",
            NodeRole::Observer => "observer",
        }
    }
}

impl fmt::Display for NodeRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for NodeRole {
    type Err = NodeError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "sequencer" => Ok(NodeRole::Sequencer),
            "storage" => Ok(NodeRole::Storage),
            "observer" => Ok(NodeRole::Observer),
            _ => Err(NodeError::InvalidRole {
                role: raw.to_string(),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeConsensusMode {
    Pos,
    TendermintV1,
    TendermintV2,
    TendermintV3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub enum PosConsensusStatus {
    Pending,
    Committed,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PosValidator {
    pub validator_id: String,
    pub stake: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodePosConfig {
    pub validators: Vec<PosValidator>,
    pub validator_player_ids: BTreeMap<String, String>,
    pub validator_signer_public_keys: BTreeMap<String, String>,
    pub supermajority_numerator: u64,
    pub supermajority_denominator: u64,
    pub epoch_length_slots: u64,
    pub slot_duration_ms: u64,
    pub ticks_per_slot: u64,
    pub proposal_tick_phase: u64,
    pub adaptive_tick_scheduler_enabled: bool,
    pub slot_clock_genesis_unix_ms: Option<i64>,
    pub max_past_slot_lag: u64,
}

impl NodePosConfig {
    pub fn ethereum_like(validators: Vec<PosValidator>) -> Self {
        let mut validator_player_ids = BTreeMap::new();
        for validator in &validators {
            validator_player_ids.insert(
                validator.validator_id.clone(),
                validator.validator_id.clone(),
            );
        }
        Self {
            validators,
            validator_player_ids,
            validator_signer_public_keys: BTreeMap::new(),
            supermajority_numerator: 2,
            supermajority_denominator: 3,
            epoch_length_slots: 32,
            slot_duration_ms: 1,
            ticks_per_slot: 1,
            proposal_tick_phase: 0,
            adaptive_tick_scheduler_enabled: false,
            slot_clock_genesis_unix_ms: None,
            max_past_slot_lag: 256,
        }
    }

    pub fn with_validator_player_ids(
        mut self,
        validator_player_ids: BTreeMap<String, String>,
    ) -> Result<Self, NodeError> {
        self.validator_player_ids = validator_player_ids;
        validate_pos_config(&self)?;
        Ok(self)
    }

    pub fn with_validator_signer_public_keys(
        mut self,
        validator_signer_public_keys: BTreeMap<String, String>,
    ) -> Result<Self, NodeError> {
        self.validator_signer_public_keys = validator_signer_public_keys;
        validate_pos_config(&self)?;
        Ok(self)
    }

    pub fn with_ticks_per_slot(mut self, ticks_per_slot: u64) -> Result<Self, NodeError> {
        self.ticks_per_slot = ticks_per_slot;
        if ticks_per_slot > 0 && self.proposal_tick_phase >= ticks_per_slot {
            self.proposal_tick_phase = ticks_per_slot - 1;
        }
        validate_pos_config(&self)?;
        Ok(self)
    }

    pub fn with_proposal_tick_phase(mut self, proposal_tick_phase: u64) -> Result<Self, NodeError> {
        self.proposal_tick_phase = proposal_tick_phase;
        validate_pos_config(&self)?;
        Ok(self)
    }

    pub fn with_adaptive_tick_scheduler_enabled(mut self, enabled: bool) -> Self {
        self.adaptive_tick_scheduler_enabled = enabled;
        self
    }

    pub fn with_max_past_slot_lag(mut self, max_past_slot_lag: u64) -> Result<Self, NodeError> {
        self.max_past_slot_lag = max_past_slot_lag;
        validate_pos_config(&self)?;
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeConfig {
    pub node_id: String,
    pub player_id: String,
    pub world_id: String,
    pub tick_interval: Duration,
    pub role: NodeRole,
    pub network_policy: NodeNetworkPolicy,
    pub pos_config: NodePosConfig,
    pub allow_local_proposals: bool,
    pub auto_attest_all_validators: bool,
    pub require_execution_on_commit: bool,
    pub require_peer_execution_hashes: bool,
    pub max_pending_consensus_actions: usize,
    pub max_engine_pending_consensus_actions: usize,
    pub max_consensus_action_payload_bytes: usize,
    pub max_committed_action_batches: usize,
    pub max_pending_consensus_action_queue_bytes: usize,
    pub max_committed_action_batch_bytes: usize,
    pub max_dynamic_gossip_peers: usize,
    pub dynamic_gossip_peer_ttl_ms: i64,
    pub main_token_controller_binding: NodeMainTokenControllerBindingConfig,
    pub replica_maintenance: Option<NodeReplicaMaintenanceConfig>,
    pub gossip: Option<NodeGossipConfig>,
    pub replication: Option<NodeReplicationConfig>,
    pub feedback_p2p: Option<NodeFeedbackP2pConfig>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeReplicaMaintenanceConfig {
    pub enabled: bool,
    pub max_content_hash_samples_per_round: usize,
    pub target_replicas_per_blob: usize,
    pub max_repairs_per_round: usize,
    pub max_rebalances_per_round: usize,
    pub rebalance_source_load_min_per_mille: u16,
    pub rebalance_target_load_max_per_mille: u16,
    pub poll_interval_ms: i64,
}

impl Default for NodeReplicaMaintenanceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_content_hash_samples_per_round:
                DEFAULT_REPLICA_MAINTENANCE_MAX_CONTENT_HASH_SAMPLES,
            target_replicas_per_blob: 3,
            max_repairs_per_round: 32,
            max_rebalances_per_round: 32,
            rebalance_source_load_min_per_mille: 850,
            rebalance_target_load_max_per_mille: 450,
            poll_interval_ms: DEFAULT_REPLICA_MAINTENANCE_POLL_INTERVAL_MS,
        }
    }
}

impl NodeReplicaMaintenanceConfig {
    pub fn validate(&self) -> Result<(), NodeError> {
        if self.max_content_hash_samples_per_round == 0 {
            return Err(NodeError::InvalidConfig {
                reason: "replica_maintenance.max_content_hash_samples_per_round must be positive"
                    .to_string(),
            });
        }
        if self.target_replicas_per_blob == 0 {
            return Err(NodeError::InvalidConfig {
                reason: "replica_maintenance.target_replicas_per_blob must be positive".to_string(),
            });
        }
        if self.poll_interval_ms <= 0 {
            return Err(NodeError::InvalidConfig {
                reason: "replica_maintenance.poll_interval_ms must be positive".to_string(),
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeGossipConfig {
    pub bind_addr: SocketAddr,
    pub peers: Vec<SocketAddr>,
    pub max_dynamic_peers: usize,
    pub dynamic_peer_ttl_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeFeedbackP2pConfig {
    pub store: FeedbackStoreConfig,
    pub max_incoming_announces_per_tick: usize,
    pub max_outgoing_announces_per_tick: usize,
}

impl Default for NodeFeedbackP2pConfig {
    fn default() -> Self {
        Self {
            store: FeedbackStoreConfig::default(),
            max_incoming_announces_per_tick: DEFAULT_FEEDBACK_P2P_MAX_INCOMING_ANNOUNCES_PER_TICK,
            max_outgoing_announces_per_tick: DEFAULT_FEEDBACK_P2P_MAX_OUTGOING_ANNOUNCES_PER_TICK,
        }
    }
}

impl NodeFeedbackP2pConfig {
    pub fn with_store(mut self, store: FeedbackStoreConfig) -> Self {
        self.store = store;
        self
    }

    pub fn validate(&self) -> Result<(), NodeError> {
        if self.max_incoming_announces_per_tick == 0 {
            return Err(NodeError::InvalidConfig {
                reason: "feedback_p2p.max_incoming_announces_per_tick must be positive".to_string(),
            });
        }
        if self.max_outgoing_announces_per_tick == 0 {
            return Err(NodeError::InvalidConfig {
                reason: "feedback_p2p.max_outgoing_announces_per_tick must be positive".to_string(),
            });
        }
        Ok(())
    }

    pub fn with_max_incoming_announces_per_tick(
        mut self,
        max_incoming_announces_per_tick: usize,
    ) -> Result<Self, NodeError> {
        self.max_incoming_announces_per_tick = max_incoming_announces_per_tick;
        self.validate()?;
        Ok(self)
    }

    pub fn with_max_outgoing_announces_per_tick(
        mut self,
        max_outgoing_announces_per_tick: usize,
    ) -> Result<Self, NodeError> {
        self.max_outgoing_announces_per_tick = max_outgoing_announces_per_tick;
        self.validate()?;
        Ok(self)
    }
}

fn require_positive_usize(value: usize, field: &'static str) -> Result<usize, NodeError> {
    if value == 0 {
        return Err(NodeError::InvalidConfig {
            reason: format!("{field} must be positive"),
        });
    }
    Ok(value)
}

fn dedup_gossip_peers(peers: Vec<SocketAddr>) -> Vec<SocketAddr> {
    peers
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

impl NodeConfig {
    pub fn new(
        node_id: impl Into<String>,
        world_id: impl Into<String>,
        role: NodeRole,
    ) -> Result<Self, NodeError> {
        let node_id = node_id.into().trim().to_string();
        let world_id = world_id.into().trim().to_string();
        if node_id.is_empty() {
            return Err(NodeError::InvalidConfig {
                reason: "node_id cannot be empty".to_string(),
            });
        }
        if world_id.is_empty() {
            return Err(NodeError::InvalidConfig {
                reason: "world_id cannot be empty".to_string(),
            });
        }

        let pos_config = NodePosConfig::ethereum_like(vec![PosValidator {
            validator_id: node_id.clone(),
            stake: 100,
        }]);
        validate_pos_config(&pos_config)?;

        Ok(Self {
            player_id: node_id.clone(),
            node_id,
            world_id,
            tick_interval: Duration::from_millis(200),
            role,
            network_policy: NodeNetworkPolicy::for_runtime_role(role),
            pos_config,
            allow_local_proposals: true,
            auto_attest_all_validators: false,
            require_execution_on_commit: matches!(role, NodeRole::Sequencer),
            require_peer_execution_hashes: false,
            max_pending_consensus_actions: DEFAULT_MAX_PENDING_CONSENSUS_ACTIONS,
            max_engine_pending_consensus_actions: DEFAULT_MAX_ENGINE_PENDING_CONSENSUS_ACTIONS,
            max_consensus_action_payload_bytes: DEFAULT_MAX_CONSENSUS_ACTION_PAYLOAD_BYTES,
            max_committed_action_batches: DEFAULT_MAX_COMMITTED_ACTION_BATCHES,
            max_pending_consensus_action_queue_bytes:
                DEFAULT_MAX_PENDING_CONSENSUS_ACTION_QUEUE_BYTES,
            max_committed_action_batch_bytes: DEFAULT_MAX_COMMITTED_ACTION_BATCH_BYTES,
            max_dynamic_gossip_peers: DEFAULT_MAX_DYNAMIC_GOSSIP_PEERS,
            dynamic_gossip_peer_ttl_ms: DEFAULT_DYNAMIC_GOSSIP_PEER_TTL_MS,
            main_token_controller_binding: NodeMainTokenControllerBindingConfig::default(),
            replica_maintenance: None,
            gossip: None,
            replication: None,
            feedback_p2p: None,
        })
    }

    pub fn with_player_id(mut self, player_id: impl Into<String>) -> Result<Self, NodeError> {
        let player_id = player_id.into().trim().to_string();
        if player_id.is_empty() {
            return Err(NodeError::InvalidConfig {
                reason: "player_id cannot be empty".to_string(),
            });
        }
        self.player_id = player_id;
        Ok(self)
    }

    pub fn with_tick_interval(mut self, interval: Duration) -> Result<Self, NodeError> {
        if interval.is_zero() {
            return Err(NodeError::InvalidConfig {
                reason: "tick_interval must be positive".to_string(),
            });
        }
        self.tick_interval = interval;
        Ok(self)
    }

    pub fn with_pos_config(mut self, pos_config: NodePosConfig) -> Result<Self, NodeError> {
        validate_pos_config(&pos_config)?;
        self.pos_config = pos_config;
        Ok(self)
    }

    pub fn with_pos_validators(self, validators: Vec<PosValidator>) -> Result<Self, NodeError> {
        self.with_pos_config(NodePosConfig::ethereum_like(validators))
    }

    pub fn with_network_policy(
        mut self,
        network_policy: NodeNetworkPolicy,
    ) -> Result<Self, NodeError> {
        network_policy.validate_for_runtime_role(self.role)?;
        self.network_policy = network_policy;
        Ok(self)
    }

    pub fn with_max_pending_consensus_actions(
        mut self,
        max_pending_consensus_actions: usize,
    ) -> Result<Self, NodeError> {
        self.max_pending_consensus_actions = require_positive_usize(
            max_pending_consensus_actions,
            "max_pending_consensus_actions",
        )?;
        Ok(self)
    }

    pub fn with_max_consensus_action_payload_bytes(
        mut self,
        max_consensus_action_payload_bytes: usize,
    ) -> Result<Self, NodeError> {
        self.max_consensus_action_payload_bytes = require_positive_usize(
            max_consensus_action_payload_bytes,
            "max_consensus_action_payload_bytes",
        )?;
        Ok(self)
    }

    pub fn with_max_engine_pending_consensus_actions(
        mut self,
        max_engine_pending_consensus_actions: usize,
    ) -> Result<Self, NodeError> {
        self.max_engine_pending_consensus_actions = require_positive_usize(
            max_engine_pending_consensus_actions,
            "max_engine_pending_consensus_actions",
        )?;
        Ok(self)
    }

    pub fn with_max_committed_action_batches(
        mut self,
        max_committed_action_batches: usize,
    ) -> Result<Self, NodeError> {
        self.max_committed_action_batches =
            require_positive_usize(max_committed_action_batches, "max_committed_action_batches")?;
        Ok(self)
    }

    pub fn with_max_dynamic_gossip_peers(
        mut self,
        max_dynamic_gossip_peers: usize,
    ) -> Result<Self, NodeError> {
        self.max_dynamic_gossip_peers =
            require_positive_usize(max_dynamic_gossip_peers, "max_dynamic_gossip_peers")?;
        self.refresh_gossip_limits();
        Ok(self)
    }

    pub fn with_dynamic_gossip_peer_ttl_ms(
        mut self,
        dynamic_gossip_peer_ttl_ms: i64,
    ) -> Result<Self, NodeError> {
        if dynamic_gossip_peer_ttl_ms <= 0 {
            return Err(NodeError::InvalidConfig {
                reason: "dynamic_gossip_peer_ttl_ms must be positive".to_string(),
            });
        }
        self.dynamic_gossip_peer_ttl_ms = dynamic_gossip_peer_ttl_ms;
        self.refresh_gossip_limits();
        Ok(self)
    }

    pub fn with_gossip(
        self,
        bind_addr: SocketAddr,
        peers: Vec<SocketAddr>,
    ) -> Result<Self, NodeError> {
        if peers.is_empty() {
            return Err(NodeError::InvalidConfig {
                reason: "gossip peers cannot be empty".to_string(),
            });
        }
        Ok(self.with_gossip_optional(bind_addr, peers))
    }

    pub fn with_gossip_optional(mut self, bind_addr: SocketAddr, peers: Vec<SocketAddr>) -> Self {
        self.gossip = Some(NodeGossipConfig {
            bind_addr,
            peers: dedup_gossip_peers(peers),
            max_dynamic_peers: self.max_dynamic_gossip_peers,
            dynamic_peer_ttl_ms: self.dynamic_gossip_peer_ttl_ms,
        });
        self
    }

    pub fn with_main_token_controller_binding(
        mut self,
        main_token_controller_binding: NodeMainTokenControllerBindingConfig,
    ) -> Result<Self, NodeError> {
        main_token_controller_binding.validate()?;
        self.main_token_controller_binding = main_token_controller_binding;
        Ok(self)
    }

    pub fn with_replication_root(
        mut self,
        root_dir: impl Into<PathBuf>,
    ) -> Result<Self, NodeError> {
        self.replication = Some(NodeReplicationConfig::new(root_dir)?);
        Ok(self)
    }

    pub fn with_replication(mut self, replication: NodeReplicationConfig) -> Self {
        self.replication = Some(replication);
        self
    }

    pub fn with_feedback_p2p(
        mut self,
        feedback_p2p: NodeFeedbackP2pConfig,
    ) -> Result<Self, NodeError> {
        feedback_p2p.validate()?;
        self.feedback_p2p = Some(feedback_p2p);
        Ok(self)
    }

    pub fn with_replica_maintenance(
        mut self,
        replica_maintenance: NodeReplicaMaintenanceConfig,
    ) -> Result<Self, NodeError> {
        replica_maintenance.validate()?;
        self.replica_maintenance = Some(replica_maintenance);
        Ok(self)
    }

    fn refresh_gossip_limits(&mut self) {
        if let Some(gossip) = self.gossip.as_mut() {
            gossip.max_dynamic_peers = self.max_dynamic_gossip_peers;
            gossip.dynamic_peer_ttl_ms = self.dynamic_gossip_peer_ttl_ms;
        }
    }
}

#[cfg(test)]
#[path = "types_tests.rs"]
mod tests;
