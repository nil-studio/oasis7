//! Runtime-owned durable continuation lifecycle and transitions.
use super::cognition::is_canonical_identifier;
use super::cognition_scheduler::SchedulerWakeV1;
pub use oasis7_agent_api::legacy_scheduler::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
const MAX_ID_BYTES: usize = 128;
const CONTINUATION_SCHEMA: &str = "agent-continuation.v1";
const CONTINUATION_STATUS_DIGEST_DOMAIN: &str = "oasis7.cognition.continuation-status.v1";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CognitionBudgetConsumptionV1 {
    pub continuation_id: String,
    pub wake_id: String,
    pub consumed: u64,
    pub remaining_budget: ContinuationBudgetV1,
    pub status: ContinuationStatusV1,
    pub continuation_status_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CognitionWakeHandoffResultV1 {
    pub wake: SchedulerWakeV1,
    pub continuation: AgentContinuation,
    #[serde(default)]
    pub replanned_continuation: Option<AgentContinuation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentContinuation {
    pub schema_version: String,
    pub continuation_id: String,
    pub wake_id: String,
    pub world_id: String,
    pub branch_id: String,
    pub finality_epoch: u64,
    #[serde(default)]
    pub finality_block_hash: Option<String>,
    pub finality_status: String,
    pub reorg_epoch: u64,
    pub runtime_manifest_hash: String,
    pub agent_id: String,
    pub agent_session_id: String,
    pub agent_turn_id: String,
    pub decision_request_id: String,
    pub origin_turn_id: String,
    pub origin_request_digest: String,
    pub continuation_proposal_id: String,
    pub proposal_digest: String,
    #[serde(default)]
    pub action_or_envelope_digest: Option<String>,
    pub wake_conditions: Vec<WakeConditionV1>,
    #[serde(default)]
    pub next_wake_tick: Option<u64>,
    pub remaining_budget: ContinuationBudgetV1,
    #[serde(default)]
    pub valid_until_tick: Option<u64>,
    pub precondition_digest: String,
    pub wake_seq: u64,
    /// The committed logical tick at which this status projection was
    /// produced.  It is Runtime-owned and participates in the status digest.
    #[serde(default)]
    pub logical_tick: u64,
    pub status: ContinuationStatusV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation_status_digest: Option<String>,
    #[serde(default)]
    pub terminal_disposition: Option<String>,
}

impl AgentContinuation {
    pub fn refresh_status_digest(&mut self) {
        self.continuation_status_digest = Some(self.status_digest());
    }

    /// Validate a complete Runtime-owned continuation projection.  The
    /// legacy persisted shape may omit `continuation_status_digest`, but a
    /// projection crossing into the simulator must carry the Runtime-issued
    /// digest and match the canonical status fields exactly.
    pub fn validate_authoritative(&self) -> Result<(), WakeConditionError> {
        self.validate_authoritative_shape()?;
        WakeConditionValidator::validate(self.wake_conditions.as_slice())?;
        self.validate_authoritative_disposition()?;
        if self.continuation_status_digest.as_deref() != Some(self.status_digest().as_str()) {
            return Err(WakeConditionError::new("recovery_pending"));
        }
        Ok(())
    }

    pub(crate) fn authoritative_identifiers(&self) -> impl Iterator<Item = &str> {
        [
            Some(self.continuation_id.as_str()),
            Some(self.wake_id.as_str()),
            Some(self.world_id.as_str()),
            Some(self.branch_id.as_str()),
            Some(self.finality_status.as_str()),
            Some(self.runtime_manifest_hash.as_str()),
            Some(self.agent_id.as_str()),
            Some(self.agent_session_id.as_str()),
            Some(self.agent_turn_id.as_str()),
            Some(self.decision_request_id.as_str()),
            Some(self.origin_turn_id.as_str()),
            Some(self.origin_request_digest.as_str()),
            Some(self.continuation_proposal_id.as_str()),
            Some(self.proposal_digest.as_str()),
            Some(self.precondition_digest.as_str()),
            self.finality_block_hash.as_deref(),
            self.action_or_envelope_digest.as_deref(),
            self.terminal_disposition.as_deref(),
        ]
        .into_iter()
        .flatten()
    }

    fn is_terminal(&self) -> bool {
        matches!(
            self.status,
            ContinuationStatusV1::Completed
                | ContinuationStatusV1::Cancelled
                | ContinuationStatusV1::Invalidated
                | ContinuationStatusV1::Expired
                | ContinuationStatusV1::Rejected
        )
    }

    pub(crate) fn validate_authoritative_shape(&self) -> Result<(), WakeConditionError> {
        if self.schema_version != CONTINUATION_SCHEMA
            || !self
                .authoritative_identifiers()
                .all(|text| is_canonical_identifier(text, MAX_ID_BYTES))
            || (self.remaining_budget.value == 0 && !self.is_terminal())
            || !matches!(self.remaining_budget.unit.as_str(), "steps" | "ticks")
            || !crate::cognition::finality_binding_is_legal(
                &self.finality_status,
                self.finality_block_hash.as_deref(),
            )
        {
            return Err(WakeConditionError::new("recovery_pending"));
        }
        Ok(())
    }

    pub(crate) fn validate_authoritative_disposition(&self) -> Result<(), WakeConditionError> {
        if self.is_terminal() != self.terminal_disposition.is_some() {
            return Err(WakeConditionError::new("recovery_pending"));
        }
        Ok(())
    }

    /// Derive the Runtime-owned continuation context identity.  Keeping this
    /// method on the durable projection prevents adapters from introducing a
    /// competing local digest algorithm.
    pub fn continuation_digest(&self) -> String {
        h_v1(
            "oasis7.cognition.continuation-context.v1",
            &json!({
                "continuation_proposal_id": self.continuation_proposal_id,
                "proposal_digest": self.proposal_digest,
                "continuation_id": self.continuation_id,
                "wake_id": self.wake_id,
                "wake_seq": self.wake_seq,
                "world_id": self.world_id,
                "branch_id": self.branch_id,
                "finality_epoch": self.finality_epoch,
                "finality_block_hash": self.finality_block_hash,
                "finality_status": self.finality_status,
                "reorg_epoch": self.reorg_epoch,
                "runtime_manifest_hash": self.runtime_manifest_hash,
                "remaining_budget": self.remaining_budget,
                "valid_until_tick": self.valid_until_tick,
                "status": self.status,
                "continuation_status_digest": self.continuation_status_digest,
                "terminal_disposition": self.terminal_disposition,
            }),
        )
    }

    pub fn status_digest(&self) -> String {
        let preimage = self.status_digest_preimage(
            self.status,
            self.logical_tick,
            self.terminal_disposition.as_deref(),
        );
        let bytes = oasis7_wasm_abi::encode_canonical_cbor(&preimage)
            .expect("cognition identity payload must be canonicalizable");
        format!("blake3:{}", blake3::hash(&bytes))
    }

    /// Borrow the native status digest payload for a prospective transition.
    /// The caller selects the canonical encoder and retains the source row.
    pub fn status_digest_preimage<'a>(
        &'a self,
        status: ContinuationStatusV1,
        logical_tick: u64,
        terminal_disposition: Option<&'a str>,
    ) -> impl Serialize + 'a {
        let payload = ContinuationStatusDigestInput {
            continuation_id: &self.continuation_id,
            wake_id: &self.wake_id,
            wake_seq: self.wake_seq,
            from_status: None,
            to_status: status,
            logical_tick,
            world_id: &self.world_id,
            branch_id: &self.branch_id,
            finality_epoch: self.finality_epoch,
            finality_block_hash: self.finality_block_hash.as_deref(),
            finality_status: &self.finality_status,
            reorg_epoch: self.reorg_epoch,
            proposal_digest: &self.proposal_digest,
            terminal_disposition,
        };
        (CONTINUATION_STATUS_DIGEST_DOMAIN, payload)
    }
}
#[derive(Debug, Serialize)]
struct ContinuationStatusDigestInput<'a> {
    continuation_id: &'a str,
    wake_id: &'a str,
    wake_seq: u64,
    from_status: Option<ContinuationStatusV1>,
    to_status: ContinuationStatusV1,
    logical_tick: u64,
    world_id: &'a str,
    branch_id: &'a str,
    finality_epoch: u64,
    finality_block_hash: Option<&'a str>,
    finality_status: &'a str,
    reorg_epoch: u64,
    proposal_digest: &'a str,
    terminal_disposition: Option<&'a str>,
}

fn h_v1<T: Serialize>(domain: &str, payload: &T) -> String {
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&(domain, payload))
        .expect("cognition identity payload must be canonicalizable");
    format!("blake3:{}", blake3::hash(&bytes))
}
