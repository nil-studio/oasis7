//! Pure BFT v1/v3 configuration, engineering status, and worker observation DTOs.

use oasis7_bft_protocol::BftScopeV1;
use oasis7_consensus::tendermint_v1::{BftTimeoutsV1, BftValidatorSetV1, BftValidatorV1};

/// Explicit local configuration for the fixed-set engineering BFT runtime.
/// This is operator configuration, not a governance or validator-set proof.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeBftConfigV1 {
    pub scope: BftScopeV1,
    pub authority_epoch: u64,
    pub validators: Vec<BftValidatorV1>,
    pub local_validator_id: String,
    pub timeouts: BftTimeoutsV1,
}

impl NodeBftConfigV1 {
    pub fn validate(&self, world_id: &str) -> Result<BftValidatorSetV1, String> {
        if self.scope.world_id != world_id {
            return Err("BFT scope world does not match NodeRuntime world".into());
        }
        self.scope.validate()?;
        self.timeouts.validate()?;
        let set = BftValidatorSetV1::new(self.scope.clone(), self.validators.clone())?;
        if set.validator(&self.local_validator_id).is_none() {
            return Err("local BFT validator is not in the configured fixed set".into());
        }
        Ok(set)
    }
}

/// Engineering process status, separate from a formal authority/profile proof.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct NodeBftStatusV1 {
    pub running: bool,
    pub height: u64,
    pub round: u64,
    pub step: String,
    pub committed_height: u64,
    pub validator_set_hash: String,
    pub locked_block_id: Option<String>,
    pub locked_round: Option<u64>,
    pub valid_block_id: Option<String>,
    pub valid_round: Option<u64>,
    pub durable_event_count: usize,
    pub rejected_inbound_messages: u64,
    pub last_inbound_rejection: Option<String>,
    pub rejected_local_actions: u64,
    pub last_local_action_rejection: Option<String>,
    pub last_transport_error: Option<String>,
    pub blocked_reason: Option<String>,
}

/// Bounded diagnostic facts from the worker's verified checkpoint and opaque schedule.
/// No private journal, payload, credential or raw provider error is exposed.
/// A reader must not interpret these historical facts as signing permission.
#[derive(Debug, Clone, serde::Serialize)]
pub struct NodeBftObservationV1 {
    pub observed_at_unix_ms: i64,
    pub world_id: String,
    pub chain_id: String,
    pub operator_instance_id: String,
    pub authority_epoch: u64,
    pub height: u64,
    pub round: u64,
    pub active_set_hash: String,
    pub pending_set_hash: Option<String>,
    pub binding_digest: String,
    pub checkpoint_revision: u64,
    pub observed_lease_generation: u64,
    pub window_start_height: u64,
    pub committed_window_heights: usize,
    pub pending_driver_apply: bool,
    pub last_applied_height: Option<u64>,
    pub last_applied_header_id: Option<String>,
}
