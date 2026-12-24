//! In-memory correlation, single-flight, and feedback replay algorithms.
//!
//! Runtime remains the durable source of truth. This store only fences
//! concurrent cognition contamination and validates feedback sequencing in
//! the Harness process.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use oasis7_agent_api::{
    CognitionError, ContinuousAgentRequestContextV1, ContinuousAgentTurnContextV1, Digest32,
    FeedbackEnvelopeV1, RuntimeReceiptLineageV1, feedback_digest,
};

use crate::RuntimeAuthority;

const MAX_FEEDBACK_REPLAY_ENTRIES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeedbackLane {
    Production,
    Compatibility,
}

#[derive(Debug, Clone)]
struct ActiveCognitionRequest {
    session_id: String,
    turn_id: String,
    request_id: String,
    request_digest: Digest32,
    lane: FeedbackLane,
}

#[derive(Debug, Clone, Default)]
struct FeedbackPartition {
    next_seq: u64,
    digest_by_id: BTreeMap<String, Digest32>,
    lane_by_id: BTreeMap<String, FeedbackLane>,
    digest_by_seq: BTreeMap<u64, (String, Digest32)>,
    replay_order: VecDeque<String>,
    held: BTreeMap<u64, HeldFeedback>,
}

#[derive(Debug, Clone)]
struct HeldFeedback {
    feedback: FeedbackEnvelopeV1,
    lane: FeedbackLane,
}

/// Non-serialized Runtime outbox projection. The host must first validate the
/// durable record and payload digest; this data is used only to rebuild local
/// replay/collision metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackHistoryProjection {
    pub feedback: FeedbackEnvelopeV1,
    pub acknowledged: bool,
    /// Host-authenticated outbox identity and delivery metadata. Production
    /// Oasis adapters always supply this; `None` remains available to
    /// portable fixtures that only exercise the replay algorithm.
    pub lineage: Option<FeedbackHistoryLineage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackHistoryLineage {
    /// Digest of the original durable payload, which may include projections
    /// intentionally absent from the redacted feedback DTO.
    pub original_envelope_digest: String,
    pub delivery_state: String,
    /// Present only when Runtime has already verified a committed receipt.
    pub receipt_lineage: Option<RuntimeReceiptLineageV1>,
}

/// In-memory single-flight and bounded replay guard. This does not persist
/// Runtime feedback or replay receipt/memory effects.
#[derive(Debug, Clone, Default)]
pub struct AgentCognitionStore {
    active_by_agent: BTreeMap<String, ActiveCognitionRequest>,
    digest_by_request_id: BTreeMap<String, Digest32>,
    subject_by_request_id: BTreeMap<String, String>,
    lane_by_request_id: BTreeMap<String, FeedbackLane>,
    feedback_partitions: BTreeMap<(String, String), FeedbackPartition>,
    feedback_recovery_blocked: BTreeMap<(String, String), String>,
    feedback_recovery_loaded: bool,
    feedback_recovery_initialized: bool,
}

impl AgentCognitionStore {
    pub fn restore_from_runtime<A: RuntimeAuthority>(
        &mut self,
        authority: &A,
    ) -> Result<(), CognitionError> {
        self.feedback_recovery_loaded = false;
        self.feedback_recovery_initialized = false;
        let history = authority.validated_feedback_history()?;
        self.restore_validated_feedback_history(&history)
    }

    /// Hydrate local replay/collision metadata from a host-validated complete
    /// Runtime history. No feedback effects are replayed here.
    pub(crate) fn restore_validated_feedback_history(
        &mut self,
        records: &[FeedbackHistoryProjection],
    ) -> Result<(), CognitionError> {
        self.feedback_recovery_loaded = false;
        self.feedback_recovery_initialized = false;
        let mut groups = BTreeMap::<(String, String), Vec<&FeedbackHistoryProjection>>::new();
        let mut id_partitions = BTreeMap::<String, BTreeSet<(String, String)>>::new();
        for record in records {
            let feedback = &record.feedback;
            feedback.validate()?;
            if let Some(lineage) = &record.lineage {
                let original_digest = Digest32(lineage.original_envelope_digest.clone());
                if !original_digest.is_canonical_blake3()
                    || !matches!(
                        lineage.delivery_state.as_str(),
                        "pending" | "in_flight" | "acked"
                    )
                    || record.acknowledged != (lineage.delivery_state == "acked")
                {
                    return Err(CognitionError::new(
                        "feedback_recovery_record_invalid",
                        "Runtime feedback history has invalid original digest or delivery state",
                    ));
                }
                match (feedback.status.as_str(), lineage.receipt_lineage.as_ref()) {
                    ("committed", Some(receipt)) => {
                        receipt.validate()?;
                        let expected_action = feedback
                            .candidate_action_id
                            .map(|action_id| format!("action:{action_id}"));
                        if feedback.runtime_receipt_id.as_deref()
                            != Some(receipt.receipt_id.as_str())
                            || receipt.agent_id != feedback.agent_subject
                            || receipt.agent_session_id != feedback.agent_session_id
                            || receipt.agent_turn_id != feedback.agent_turn_id
                            || receipt.decision_request_id != feedback.decision_request_id
                            || receipt.request_digest != feedback.request_digest.as_str()
                            || receipt.feedback_id != feedback.feedback_id
                            || expected_action.as_deref() != Some(receipt.action_id.as_str())
                        {
                            return Err(CognitionError::new(
                                "runtime_feedback_receipt_mismatch",
                                "host-validated committed feedback lineage does not match the envelope",
                            ));
                        }
                    }
                    ("committed", None) => {
                        return Err(CognitionError::new(
                            "runtime_feedback_receipt_missing",
                            "host-validated committed feedback is missing its receipt lineage",
                        ));
                    }
                    (_, Some(_)) => {
                        return Err(CognitionError::new(
                            "runtime_feedback_receipt_unexpected",
                            "non-committed feedback carries committed receipt lineage",
                        ));
                    }
                    (_, None) => {}
                }
            }
            let key = (
                feedback.agent_subject.clone(),
                feedback.agent_session_id.clone(),
            );
            id_partitions
                .entry(feedback.feedback_id.clone())
                .or_default()
                .insert(key.clone());
            groups.entry(key).or_default().push(record);
        }
        let colliding = id_partitions
            .values()
            .filter(|partitions| partitions.len() > 1)
            .flat_map(|partitions| partitions.iter().cloned())
            .collect::<BTreeSet<_>>();

        for (key, entries) in &mut groups {
            entries.sort_by_key(|record| record.feedback.feedback_seq);
            let mut reason = colliding.contains(key).then(|| {
                "Runtime feedback identity is reused by another Agent/session partition".to_string()
            });
            let mut sequences = BTreeSet::new();
            let mut identities = BTreeSet::new();
            for (index, record) in entries.iter().enumerate() {
                let feedback = &record.feedback;
                if !sequences.insert(feedback.feedback_seq)
                    || !identities.insert(feedback.feedback_id.as_str())
                {
                    reason = Some(
                        "Runtime feedback history contains a duplicate sequence or identity"
                            .to_string(),
                    );
                    break;
                }
                let expected = index as u64 + 1;
                if feedback.feedback_seq != expected {
                    reason = Some(format!(
                        "Runtime feedback history has a sequence gap: expected {expected}"
                    ));
                    break;
                }
                if !record.acknowledged {
                    reason = Some(format!(
                        "Runtime feedback {} is not acknowledged yet",
                        feedback.feedback_id
                    ));
                    break;
                }
            }
            if reason.is_none()
                && entries
                    .last()
                    .is_some_and(|record| !is_terminal_status(record.feedback.status.as_str()))
            {
                reason = Some(
                    "Runtime feedback history ends with a nonterminal disposition".to_string(),
                );
            }
            let maximum_seq = entries
                .last()
                .map(|record| record.feedback.feedback_seq)
                .unwrap_or_default();
            let authoritative = entries
                .iter()
                .map(|record| {
                    (
                        record.feedback.feedback_seq,
                        (
                            record.feedback.feedback_id.as_str(),
                            feedback_digest(&record.feedback),
                        ),
                    )
                })
                .collect::<BTreeMap<_, _>>();
            if let Some(existing) = self.feedback_partitions.get(key) {
                if existing.next_seq > maximum_seq || !existing.held.is_empty() {
                    reason.get_or_insert_with(|| {
                        "live feedback verifier state is ahead of or held beyond Runtime history"
                            .to_string()
                    });
                }
                if existing.digest_by_seq.iter().any(|(seq, (id, digest))| {
                    authoritative
                        .get(seq)
                        .is_none_or(|(source_id, source_digest)| {
                            *source_id != id.as_str() || source_digest != digest
                        })
                }) {
                    reason.get_or_insert_with(|| {
                        "live feedback verifier identity conflicts with Runtime history".to_string()
                    });
                }
            }
            if let Some(reason) = reason {
                self.feedback_recovery_blocked.insert(key.clone(), reason);
                continue;
            }
            let partition = self.feedback_partitions.entry(key.clone()).or_default();
            partition.next_seq = maximum_seq;
            partition.digest_by_id.clear();
            partition.lane_by_id.clear();
            partition.digest_by_seq.clear();
            partition.replay_order.clear();
            for record in entries.iter().rev().take(MAX_FEEDBACK_REPLAY_ENTRIES).rev() {
                let feedback = &record.feedback;
                let digest = feedback_digest(feedback);
                partition.digest_by_seq.insert(
                    feedback.feedback_seq,
                    (feedback.feedback_id.clone(), digest.clone()),
                );
                partition
                    .digest_by_id
                    .insert(feedback.feedback_id.clone(), digest);
                partition
                    .lane_by_id
                    .insert(feedback.feedback_id.clone(), FeedbackLane::Production);
                partition
                    .replay_order
                    .push_back(feedback.feedback_id.clone());
            }
            self.feedback_recovery_blocked.remove(key);
        }
        for (key, existing) in &self.feedback_partitions {
            if existing.next_seq > 0 && !groups.contains_key(key) {
                self.feedback_recovery_blocked.insert(
                    key.clone(),
                    "Runtime outbox does not contain the live feedback verifier history"
                        .to_string(),
                );
            }
        }
        self.feedback_recovery_initialized = self.feedback_recovery_blocked.is_empty();
        self.feedback_recovery_loaded = true;
        Ok(())
    }

    pub(crate) fn feedback_recovery_loaded(&self) -> bool {
        self.feedback_recovery_loaded
    }

    pub fn feedback_recovery_initialized(&self) -> bool {
        self.feedback_recovery_initialized
    }

    pub fn feedback_recovery_blocked(&self, agent: &str, session: &str) -> bool {
        self.feedback_recovery_blocked
            .contains_key(&(agent.to_string(), session.to_string()))
    }

    pub fn agent_feedback_recovery_blocked(&self, agent: &str) -> bool {
        self.feedback_recovery_blocked
            .keys()
            .any(|(subject, _)| subject == agent)
    }

    pub fn begin_turn(
        &mut self,
        turn: &ContinuousAgentTurnContextV1,
    ) -> Result<(), CognitionError> {
        turn.validate_for_agent(turn.agent_id.as_str())?;
        if let Some(reason) = self
            .feedback_recovery_blocked
            .get(&(turn.agent_id.clone(), turn.agent_session_id.clone()))
        {
            return Err(CognitionError::new(
                "feedback_recovery_blocked",
                reason.clone(),
            ));
        }
        if let Some(active) = self.active_by_agent.get(&turn.agent_id) {
            if active.session_id == turn.agent_session_id
                && active.turn_id == turn.agent_turn_id
                && active.request_id == turn.decision_request_id
                && active.request_digest == turn.request_digest
                && active.lane == FeedbackLane::Compatibility
            {
                return Ok(());
            }
            if active.session_id == turn.agent_session_id
                && active.turn_id == turn.agent_turn_id
                && active.request_id == turn.decision_request_id
                && active.request_digest == turn.request_digest
            {
                return Err(CognitionError::new(
                    "feedback_lane_mismatch",
                    "active request was admitted through a different lane",
                ));
            }
            return Err(CognitionError::new(
                "agent_busy",
                "an Agent already has an in-flight cognition request",
            ));
        }
        if self
            .digest_by_request_id
            .contains_key(&turn.decision_request_id)
        {
            if self
                .subject_by_request_id
                .get(&turn.decision_request_id)
                .is_some_and(|subject| subject != &turn.agent_id)
            {
                return Err(CognitionError::new(
                    "request_identity_collision",
                    "decision_request_id was reused by another Agent subject",
                ));
            }
            return Err(CognitionError::new(
                "request_replay",
                "decision_request_id was already admitted and is no longer active",
            ));
        }
        self.digest_by_request_id.insert(
            turn.decision_request_id.clone(),
            turn.request_digest.clone(),
        );
        self.lane_by_request_id.insert(
            turn.decision_request_id.clone(),
            FeedbackLane::Compatibility,
        );
        self.subject_by_request_id
            .insert(turn.decision_request_id.clone(), turn.agent_id.clone());
        self.active_by_agent.insert(
            turn.agent_id.clone(),
            ActiveCognitionRequest {
                session_id: turn.agent_session_id.clone(),
                turn_id: turn.agent_turn_id.clone(),
                request_id: turn.decision_request_id.clone(),
                request_digest: turn.request_digest.clone(),
                lane: FeedbackLane::Compatibility,
            },
        );
        Ok(())
    }

    /// Forget the request identity introduced by an attempt that could not
    /// reach the actor mailbox. This is deliberately identity-specific; it
    /// never alters a pre-existing replay fence or another Agent's state.
    pub(crate) fn rollback_unstarted_turn(&mut self, turn: &ContinuousAgentTurnContextV1) {
        if self
            .active_by_agent
            .get(&turn.agent_id)
            .is_some_and(|active| {
                active.session_id == turn.agent_session_id
                    && active.turn_id == turn.agent_turn_id
                    && active.request_id == turn.decision_request_id
                    && active.request_digest == turn.request_digest
                    && active.lane == FeedbackLane::Compatibility
            })
        {
            self.active_by_agent.remove(&turn.agent_id);
        }
        if self.digest_by_request_id.get(&turn.decision_request_id) == Some(&turn.request_digest)
            && self.subject_by_request_id.get(&turn.decision_request_id) == Some(&turn.agent_id)
        {
            self.digest_by_request_id.remove(&turn.decision_request_id);
            self.subject_by_request_id.remove(&turn.decision_request_id);
            self.lane_by_request_id.remove(&turn.decision_request_id);
        }
    }

    pub(crate) fn rollback_unstarted_request(&mut self, request: &ContinuousAgentRequestContextV1) {
        let digest = request.request_digest();
        if self
            .active_by_agent
            .get(&request.agent_subject)
            .is_some_and(|active| {
                active.session_id == request.agent_session_id
                    && active.turn_id == request.agent_turn_id
                    && active.request_id == request.decision_request_id
                    && active.request_digest == digest
                    && active.lane == FeedbackLane::Production
            })
        {
            self.active_by_agent.remove(&request.agent_subject);
        }
        if self.digest_by_request_id.get(&request.decision_request_id) == Some(&digest)
            && self.subject_by_request_id.get(&request.decision_request_id)
                == Some(&request.agent_subject)
        {
            self.digest_by_request_id
                .remove(&request.decision_request_id);
            self.subject_by_request_id
                .remove(&request.decision_request_id);
            self.lane_by_request_id.remove(&request.decision_request_id);
        }
    }

    /// Re-establish the predecessor's in-flight marker after a failed,
    /// synchronous handoff dispatch. Existing replay fences must still match;
    /// this operation cannot restore or replace authenticated history.
    pub(crate) fn restore_handoff_turn(
        &mut self,
        turn: &ContinuousAgentTurnContextV1,
    ) -> Result<(), CognitionError> {
        turn.validate_for_agent(&turn.agent_id)?;
        if self.active_by_agent.contains_key(&turn.agent_id) {
            return Err(CognitionError::new(
                "handoff_restore_conflict",
                "a newer cognition request is already active",
            ));
        }
        if self.digest_by_request_id.get(&turn.decision_request_id) != Some(&turn.request_digest)
            || self.subject_by_request_id.get(&turn.decision_request_id) != Some(&turn.agent_id)
            || self.lane_by_request_id.get(&turn.decision_request_id)
                != Some(&FeedbackLane::Compatibility)
        {
            return Err(CognitionError::new(
                "handoff_identity_stale",
                "predecessor request replay fence no longer matches",
            ));
        }
        if self
            .feedback_recovery_blocked
            .contains_key(&(turn.agent_id.clone(), turn.agent_session_id.clone()))
        {
            return Err(CognitionError::new(
                "handoff_restore_conflict",
                "predecessor partition became recovery-fenced during handoff",
            ));
        }
        self.active_by_agent.insert(
            turn.agent_id.clone(),
            ActiveCognitionRequest {
                session_id: turn.agent_session_id.clone(),
                turn_id: turn.agent_turn_id.clone(),
                request_id: turn.decision_request_id.clone(),
                request_digest: turn.request_digest.clone(),
                lane: FeedbackLane::Compatibility,
            },
        );
        Ok(())
    }

    pub(crate) fn restore_handoff_request(
        &mut self,
        request: &ContinuousAgentRequestContextV1,
    ) -> Result<(), CognitionError> {
        request.validate()?;
        if self.active_by_agent.contains_key(&request.agent_subject) {
            return Err(CognitionError::new(
                "handoff_restore_conflict",
                "a newer cognition request is already active",
            ));
        }
        let digest = request.request_digest();
        if self.digest_by_request_id.get(&request.decision_request_id) != Some(&digest)
            || self.subject_by_request_id.get(&request.decision_request_id)
                != Some(&request.agent_subject)
            || self.lane_by_request_id.get(&request.decision_request_id)
                != Some(&FeedbackLane::Production)
        {
            return Err(CognitionError::new(
                "handoff_identity_stale",
                "predecessor request replay fence no longer matches",
            ));
        }
        if self.feedback_recovery_blocked.contains_key(&(
            request.agent_subject.clone(),
            request.agent_session_id.clone(),
        )) {
            return Err(CognitionError::new(
                "handoff_restore_conflict",
                "predecessor partition became recovery-fenced during handoff",
            ));
        }
        self.active_by_agent.insert(
            request.agent_subject.clone(),
            ActiveCognitionRequest {
                session_id: request.agent_session_id.clone(),
                turn_id: request.agent_turn_id.clone(),
                request_id: request.decision_request_id.clone(),
                request_digest: digest,
                lane: FeedbackLane::Production,
            },
        );
        Ok(())
    }

    pub(crate) fn has_request_fence(&self, request_id: &str) -> bool {
        self.digest_by_request_id.contains_key(request_id)
    }

    pub(crate) fn has_active_request(&self, agent: &str) -> bool {
        self.active_by_agent.contains_key(agent)
    }

    pub fn begin_request(
        &mut self,
        request: ContinuousAgentRequestContextV1,
    ) -> Result<(), CognitionError> {
        request.validate()?;
        let key = (
            request.agent_subject.clone(),
            request.agent_session_id.clone(),
        );
        if let Some(reason) = self.feedback_recovery_blocked.get(&key) {
            return Err(CognitionError::new(
                "feedback_recovery_blocked",
                reason.clone(),
            ));
        }
        let digest = request.request_digest();
        if let Some(previous) = self.digest_by_request_id.get(&request.decision_request_id) {
            if previous != &digest
                || self
                    .subject_by_request_id
                    .get(&request.decision_request_id)
                    .is_some_and(|subject| subject != &request.agent_subject)
            {
                return Err(CognitionError::new(
                    "request_identity_collision",
                    "decision_request_id was reused with different canonical identity",
                ));
            }
            if self.active_by_agent.values().any(|active| {
                active.request_id == request.decision_request_id && active.request_digest == digest
            }) {
                return if self.active_by_agent.values().any(|active| {
                    active.request_id == request.decision_request_id
                        && active.request_digest == digest
                        && active.lane == FeedbackLane::Production
                }) {
                    Ok(())
                } else {
                    Err(CognitionError::new(
                        "feedback_lane_mismatch",
                        "active request was admitted through a different lane",
                    ))
                };
            }
            return Err(CognitionError::new(
                "request_replay",
                "decision_request_id was already admitted and is no longer active",
            ));
        }
        if self.active_by_agent.contains_key(&request.agent_subject) {
            return Err(CognitionError::new(
                "agent_busy",
                "an Agent already has an in-flight cognition request",
            ));
        }
        self.digest_by_request_id
            .insert(request.decision_request_id.clone(), digest.clone());
        self.lane_by_request_id.insert(
            request.decision_request_id.clone(),
            FeedbackLane::Production,
        );
        self.subject_by_request_id.insert(
            request.decision_request_id.clone(),
            request.agent_subject.clone(),
        );
        self.active_by_agent.insert(
            request.agent_subject,
            ActiveCognitionRequest {
                session_id: request.agent_session_id,
                turn_id: request.agent_turn_id,
                request_id: request.decision_request_id,
                request_digest: digest,
                lane: FeedbackLane::Production,
            },
        );
        Ok(())
    }

    pub fn accept_feedback(&mut self, feedback: FeedbackEnvelopeV1) -> Result<(), CognitionError> {
        self.accept_feedback_in_lane(feedback, FeedbackLane::Production)
    }

    pub(crate) fn accept_compatibility_feedback(
        &mut self,
        feedback: FeedbackEnvelopeV1,
    ) -> Result<(), CognitionError> {
        self.accept_feedback_in_lane(feedback, FeedbackLane::Compatibility)
    }

    /// Check a terminal replay without reapplying its effects. The accepted
    /// lane and complete envelope digest are retained together in the bounded
    /// replay partition.
    pub(crate) fn replay_feedback(
        &self,
        feedback: &FeedbackEnvelopeV1,
    ) -> Result<bool, CognitionError> {
        feedback.validate()?;
        let partition_key = (
            feedback.agent_subject.clone(),
            feedback.agent_session_id.clone(),
        );
        let Some(partition) = self.feedback_partitions.get(&partition_key) else {
            return Ok(false);
        };
        let Some(previous) = partition.digest_by_id.get(&feedback.feedback_id) else {
            return Ok(false);
        };
        if !partition.lane_by_id.contains_key(&feedback.feedback_id) {
            return Err(CognitionError::new(
                "feedback_replay_invalid",
                "feedback replay lane metadata is unavailable",
            ));
        }
        Self::replay_or_reject_feedback(previous, feedback_digest(feedback))?;
        Ok(true)
    }

    fn accept_feedback_in_lane(
        &mut self,
        feedback: FeedbackEnvelopeV1,
        lane: FeedbackLane,
    ) -> Result<(), CognitionError> {
        if !self.active_by_agent.contains_key(&feedback.agent_subject)
            && self
                .active_by_agent
                .keys()
                .any(|agent| agent != &feedback.agent_subject)
        {
            return Err(CognitionError::new(
                "cross_agent_feedback",
                "feedback does not belong to the active Agent subject",
            ));
        }
        feedback.validate()?;
        let partition_key = (
            feedback.agent_subject.clone(),
            feedback.agent_session_id.clone(),
        );
        let current_digest = feedback_digest(&feedback);
        if let Some(partition) = self.feedback_partitions.get(&partition_key)
            && let Some(previous) = partition.digest_by_id.get(&feedback.feedback_id)
        {
            Self::replay_or_reject_feedback(previous, current_digest)?;
            if partition.lane_by_id.get(&feedback.feedback_id) != Some(&lane) {
                return Err(CognitionError::new(
                    "feedback_lane_mismatch",
                    "feedback replay belongs to a different admission lane",
                ));
            }
            return Ok(());
        }
        let Some(active) = self.active_by_agent.get(&feedback.agent_subject) else {
            if let Some(partition) = self.feedback_partitions.get(&partition_key)
                && let Some((previous_id, previous_digest)) =
                    partition.digest_by_seq.get(&feedback.feedback_seq)
                && (previous_id != &feedback.feedback_id || previous_digest != &current_digest)
            {
                return Err(CognitionError::new(
                    "feedback_identity_collision",
                    "feedback_seq was reused with a different envelope",
                ));
            }
            return Err(CognitionError::new(
                "unknown_feedback",
                "feedback does not match an active cognition request",
            ));
        };
        if active.lane != lane {
            return Err(CognitionError::new(
                "feedback_lane_mismatch",
                "feedback lane does not match the active cognition request",
            ));
        }
        let partition = self.feedback_partitions.entry(partition_key).or_default();
        if active.session_id != feedback.agent_session_id
            || active.turn_id != feedback.agent_turn_id
            || active.request_id != feedback.decision_request_id
        {
            return Err(CognitionError::new(
                "feedback_correlation_mismatch",
                "feedback cognition lineage does not match the active request",
            ));
        }
        if active.request_digest != feedback.request_digest {
            return Err(CognitionError::new(
                "feedback_digest_mismatch",
                "feedback request digest does not match the active request",
            ));
        }
        let expected = partition.next_seq.saturating_add(1);
        if feedback.feedback_seq > expected {
            if let Some(previous) = partition.held.get(&feedback.feedback_seq) {
                if previous.lane != lane {
                    return Err(CognitionError::new(
                        "feedback_lane_mismatch",
                        "held feedback belongs to a different admission lane",
                    ));
                }
                if feedback_digest(&previous.feedback) != current_digest {
                    return Err(CognitionError::new(
                        "feedback_identity_collision",
                        "feedback_seq was reused with a different held envelope",
                    ));
                }
                return Err(CognitionError::new(
                    "feedback_sequence_gap",
                    format!("expected feedback sequence {expected}"),
                ));
            }
            if let Some(previous) = partition
                .held
                .values()
                .find(|previous| previous.feedback.feedback_id == feedback.feedback_id)
            {
                if previous.lane != lane {
                    return Err(CognitionError::new(
                        "feedback_lane_mismatch",
                        "held feedback belongs to a different admission lane",
                    ));
                }
                if feedback_digest(&previous.feedback) != current_digest {
                    return Err(CognitionError::new(
                        "feedback_id_conflict",
                        "feedback_id was reused with a different held envelope",
                    ));
                }
                return Err(CognitionError::new(
                    "feedback_sequence_gap",
                    format!("expected feedback sequence {expected}"),
                ));
            }
            if partition.held.len() >= MAX_FEEDBACK_REPLAY_ENTRIES {
                return Err(CognitionError::new(
                    "feedback_sequence_overflow",
                    "feedback sequence gap exceeds the bounded replay window",
                ));
            }
            partition
                .held
                .insert(feedback.feedback_seq, HeldFeedback { feedback, lane });
            return Err(CognitionError::new(
                "feedback_sequence_gap",
                format!("expected feedback sequence {expected}"),
            ));
        }
        if feedback.feedback_seq < expected {
            if let Some((previous_id, previous)) =
                partition.digest_by_seq.get(&feedback.feedback_seq)
            {
                if previous_id == &feedback.feedback_id {
                    return Self::replay_or_reject_feedback(previous, current_digest);
                }
                return Err(CognitionError::new(
                    "feedback_identity_collision",
                    "feedback_seq was reused with a different envelope",
                ));
            }
            return Err(CognitionError::new(
                "feedback_sequence_gap",
                format!(
                    "feedback sequence {} is behind {expected}",
                    feedback.feedback_seq
                ),
            ));
        }
        Self::remember_feedback(
            partition,
            feedback.feedback_id.clone(),
            current_digest,
            lane,
        );
        partition.next_seq = feedback.feedback_seq;
        if is_terminal_status(feedback.status.as_str()) {
            self.active_by_agent.remove(&feedback.agent_subject);
        }
        while let Some(next) = partition.held.remove(&partition.next_seq.saturating_add(1)) {
            let digest = feedback_digest(&next.feedback);
            Self::remember_feedback(
                partition,
                next.feedback.feedback_id.clone(),
                digest,
                next.lane,
            );
            partition.next_seq = next.feedback.feedback_seq;
            if is_terminal_status(next.feedback.status.as_str()) {
                self.active_by_agent.remove(&next.feedback.agent_subject);
            }
        }
        Ok(())
    }

    /// Apply one feedback envelope and the caller's durable commit as a
    /// transaction. Rollback is intentionally limited to this feedback's
    /// active request and `(agent, session)` replay partition; authenticated
    /// history, request replay fences, and other sessions are never replaced.
    pub(crate) fn accept_feedback_with_persistence_observed<F>(
        &mut self,
        feedback: FeedbackEnvelopeV1,
        persist: F,
    ) -> Result<(), CognitionError>
    where
        F: FnOnce(&Self) -> Result<(), String>,
    {
        let agent = feedback.agent_subject.clone();
        let partition_key = (agent.clone(), feedback.agent_session_id.clone());
        let active_before = self.active_by_agent.get(&agent).cloned();
        let partition_before = self.feedback_partitions.get(&partition_key).cloned();

        let restore = |store: &mut Self| {
            match active_before {
                Some(active) => {
                    store.active_by_agent.insert(agent.clone(), active);
                }
                None => {
                    store.active_by_agent.remove(&agent);
                }
            }
            match partition_before {
                Some(partition) => {
                    store
                        .feedback_partitions
                        .insert(partition_key.clone(), partition);
                }
                None => {
                    store.feedback_partitions.remove(&partition_key);
                }
            }
        };

        if let Err(error) = self.accept_feedback(feedback) {
            restore(self);
            return Err(error);
        }
        if let Err(error) = persist(self) {
            restore(self);
            return Err(CognitionError::new("feedback_persistence_failed", error));
        }
        Ok(())
    }

    fn replay_or_reject_feedback(
        previous: &Digest32,
        current: Digest32,
    ) -> Result<(), CognitionError> {
        if previous == &current {
            return Ok(());
        }
        Err(CognitionError::new(
            "feedback_id_conflict",
            "feedback_id was reused with a different envelope",
        ))
    }

    fn remember_feedback(
        partition: &mut FeedbackPartition,
        feedback_id: String,
        digest: Digest32,
        lane: FeedbackLane,
    ) {
        let sequence = partition.next_seq.saturating_add(1);
        partition
            .digest_by_seq
            .insert(sequence, (feedback_id.clone(), digest.clone()));
        partition.digest_by_id.insert(feedback_id.clone(), digest);
        partition.lane_by_id.insert(feedback_id.clone(), lane);
        partition.replay_order.push_back(feedback_id);
        while partition.replay_order.len() > MAX_FEEDBACK_REPLAY_ENTRIES {
            let Some(expired_id) = partition.replay_order.pop_front() else {
                break;
            };
            partition.digest_by_id.remove(&expired_id);
            partition.lane_by_id.remove(&expired_id);
            if let Some(sequence) = partition
                .digest_by_seq
                .iter()
                .find_map(|(sequence, (id, _))| (id == &expired_id).then_some(*sequence))
            {
                partition.digest_by_seq.remove(&sequence);
            }
        }
    }

    pub fn block_feedback_recovery(
        &mut self,
        agent_subject: impl Into<String>,
        session_id: impl Into<String>,
        reason: impl Into<String>,
    ) {
        self.feedback_recovery_blocked
            .insert((agent_subject.into(), session_id.into()), reason.into());
    }

    pub fn clear_agent(&mut self, agent_subject: &str) {
        self.active_by_agent.remove(agent_subject);
    }

    pub fn contains_feedback(
        &self,
        agent_subject: &str,
        agent_session_id: &str,
        feedback_id: &str,
    ) -> bool {
        self.feedback_partitions
            .get(&(agent_subject.to_string(), agent_session_id.to_string()))
            .is_some_and(|partition| partition.digest_by_id.contains_key(feedback_id))
    }
}

fn is_terminal_status(status: &str) -> bool {
    matches!(status, "committed" | "rejected" | "failed")
}

#[cfg(test)]
#[path = "cognition_tests.rs"]
mod tests;
