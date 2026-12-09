use crate::{NodeConfig, NodeError};

impl NodeConfig {
    pub(crate) fn consensus_memory_budget(&self) -> oasis7_proto::memory_budget::MemoryBudget {
        // Reserve capacity for the existing logical windows plus the bounded
        // V3 copy and per-action scratch. Only migrated allocations are charged
        // to this pool; the other queue/recovery owners follow in #8337.
        let proposal = oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1.saturating_add(
            oasis7_consensus::formal_bft_payload_v3::BFT_PRIVATE_ACTIONS_MAX_COUNT_V3
                .saturating_mul(std::mem::size_of::<crate::NodeConsensusAction>()),
        );
        let ordinary = self
            .max_pending_consensus_action_queue_bytes
            .saturating_add(self.max_committed_action_batch_bytes)
            .saturating_add(self.max_consensus_action_payload_bytes)
            .saturating_add(proposal);
        let recovery = self
            .max_committed_action_batch_bytes
            .min(usize::MAX - ordinary);
        oasis7_proto::memory_budget::MemoryBudget::new(ordinary + recovery, recovery)
            .expect("recovery reserve is part of total capacity")
    }

    pub fn with_max_pending_consensus_action_queue_bytes(
        mut self,
        max_pending_consensus_action_queue_bytes: usize,
    ) -> Result<Self, NodeError> {
        if max_pending_consensus_action_queue_bytes == 0 {
            return Err(NodeError::InvalidConfig {
                reason: "max_pending_consensus_action_queue_bytes must be positive".to_string(),
            });
        }
        self.max_pending_consensus_action_queue_bytes = max_pending_consensus_action_queue_bytes;
        Ok(self)
    }

    pub fn with_max_committed_action_batch_bytes(
        mut self,
        max_committed_action_batch_bytes: usize,
    ) -> Result<Self, NodeError> {
        if max_committed_action_batch_bytes == 0 {
            return Err(NodeError::InvalidConfig {
                reason: "max_committed_action_batch_bytes must be positive".to_string(),
            });
        }
        self.max_committed_action_batch_bytes = max_committed_action_batch_bytes;
        Ok(self)
    }
}
