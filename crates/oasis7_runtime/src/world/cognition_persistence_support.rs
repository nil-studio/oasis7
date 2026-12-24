//! Small typed helpers for World cognition projection recovery.
//!
//! Keeping repair and journal canonicalization separate from the transaction
//! methods makes the authority boundary easier to audit without changing the
//! persisted projection shape.

use super::super::cognition_persistence_validation::{
    cognition_error, cognition_event_payload_projection, cognition_validation,
};
use super::World;
use super::{
    CognitionJournalEvent, CognitionJournalProjection, CognitionProjection, CognitionReceiptViewV1,
    IdempotencyProjection, WORLD_COMMIT_SCHEMA, append_cognition_event,
};
use crate::cognition::{AgentDecisionEnvelopeV1, world_state_binding_digest_v1};
use crate::cognition_recovery::{
    RuntimeCognitionBaseBindingV1, RuntimeCognitionCommitRequestV1,
    RuntimeCognitionResponseArtifactV1, RuntimeReceiptLineageV1, WorldCommitRecordV1,
    WorldRootViewV1, cognition_digest_v1, default_cognition_persistence_projection,
    response_artifact_digest,
};
use crate::cognition_scheduler::SchedulerWakeV1;
use crate::error::WorldError;
use serde_json::{Value as JsonValue, json};
use std::collections::BTreeMap;

pub(super) fn receipt_digest_for_marker(marker: &WorldCommitRecordV1) -> String {
    let mut receipt = json!({
        "receipt_id": marker.receipt_id,
        "envelope_digest": marker.envelope_digest,
        "action_id": marker.action_id,
        "world_root": marker.parent_world_hash,
    });
    if !marker.response_artifact_digest.is_empty() {
        receipt["response_artifact_digest"] = json!(marker.response_artifact_digest);
    }
    cognition_digest_v1("oasis7.cognition.receipt.v1", &receipt)
}

pub(super) fn validate_prepare_response_artifact(
    envelope: &AgentDecisionEnvelopeV1,
    artifact: &JsonValue,
) -> Result<RuntimeCognitionResponseArtifactV1, WorldError> {
    let identity: RuntimeCognitionResponseArtifactV1 = serde_json::from_value(artifact.clone())
        .map_err(|_| cognition_validation("response_artifact_identity_invalid"))?;
    identity
        .validate()
        .map_err(|_| cognition_validation("response_artifact_identity_invalid"))?;
    let outer = artifact
        .get("outer_lineage")
        .and_then(JsonValue::as_object)
        .ok_or_else(|| cognition_validation("response_outer_lineage_missing"))?;
    let expected_base_world_hash = if envelope.base_world_hash.starts_with("blake3:") {
        envelope.base_world_hash.clone()
    } else {
        world_state_binding_digest_v1(
            &envelope.world_id,
            &envelope.branch_id,
            envelope.finality_epoch,
            envelope.finality_block_hash.as_deref(),
            &envelope.finality_status,
            envelope.base_tick,
            &envelope.base_world_hash,
            envelope.reorg_epoch,
            &envelope.runtime_manifest_hash,
        )
    };
    let expected_manifest_hash = if envelope.runtime_manifest_hash.starts_with("blake3:") {
        envelope.runtime_manifest_hash.clone()
    } else {
        cognition_digest_v1(
            "oasis7.runtime.manifest.v1",
            &envelope.runtime_manifest_hash,
        )
    };
    let outer_block_hash = outer
        .get("finality_block_hash")
        .and_then(JsonValue::as_str)
        .map(str::to_string);
    if outer.get("agent_id").and_then(JsonValue::as_str) != Some(envelope.agent_id.as_str())
        || outer.get("world_id").and_then(JsonValue::as_str) != Some(envelope.world_id.as_str())
        || outer.get("branch_id").and_then(JsonValue::as_str) != Some(envelope.branch_id.as_str())
        || outer.get("finality_epoch").and_then(JsonValue::as_u64) != Some(envelope.finality_epoch)
        || outer_block_hash != envelope.finality_block_hash
        || outer.get("finality_status").and_then(JsonValue::as_str)
            != Some(envelope.finality_status.as_str())
        || outer.get("base_tick").and_then(JsonValue::as_u64) != Some(envelope.base_tick)
        || outer.get("base_world_hash").and_then(JsonValue::as_str)
            != Some(expected_base_world_hash.as_str())
        || outer.get("reorg_epoch").and_then(JsonValue::as_u64) != Some(envelope.reorg_epoch)
        || outer
            .get("runtime_manifest_hash")
            .and_then(JsonValue::as_str)
            != Some(expected_manifest_hash.as_str())
    {
        return Err(cognition_validation("response_outer_lineage_mismatch"));
    }
    if identity.agent_session_id != envelope.agent_session_id
        || identity.agent_turn_id != envelope.agent_turn_id
        || identity.decision_request_id != envelope.decision_request_id
        || identity.request_digest != envelope.request_digest
    {
        return Err(cognition_validation("response_artifact_lineage_mismatch"));
    }
    Ok(identity)
}

fn response_artifact_with_outer_lineage(
    artifact: &RuntimeCognitionResponseArtifactV1,
    agent_id: &str,
    base_binding: &RuntimeCognitionBaseBindingV1,
) -> Result<JsonValue, WorldError> {
    let mut value = serde_json::to_value(artifact).map_err(WorldError::from)?;
    value["outer_lineage"] = json!({
        "agent_id": agent_id,
        "world_id": base_binding.world_id,
        "branch_id": base_binding.branch_id,
        "finality_epoch": base_binding.finality_epoch,
        "finality_block_hash": base_binding.finality_block_hash,
        "finality_status": base_binding.finality_status,
        "base_tick": base_binding.base_tick,
        "base_world_hash": base_binding.base_world_hash,
        "reorg_epoch": base_binding.reorg_epoch,
        "runtime_manifest_hash": base_binding.runtime_manifest_hash,
    });
    Ok(value)
}

fn task_fenced_base_binding_compatible(
    captured: &RuntimeCognitionBaseBindingV1,
    current: &RuntimeCognitionBaseBindingV1,
    lease_valid_until_tick: u64,
) -> bool {
    captured.validate().is_ok()
        && !matches!(current.finality_status.as_str(), "reorged" | "suspended")
        && captured.world_id == current.world_id
        && captured.branch_id == current.branch_id
        && captured.finality_epoch == current.finality_epoch
        && captured.finality_block_hash == current.finality_block_hash
        && captured.finality_status == current.finality_status
        && captured.reorg_epoch == current.reorg_epoch
        && captured.runtime_manifest_hash == current.runtime_manifest_hash
        && captured.base_tick <= current.base_tick
        && current.base_tick <= lease_valid_until_tick
        && (captured.base_tick < current.base_tick
            || captured.base_world_hash == current.base_world_hash)
}

fn commit_record_base_binding(record: &WorldCommitRecordV1) -> RuntimeCognitionBaseBindingV1 {
    let base_world_hash = if record.parent_world_hash.starts_with("blake3:") {
        record.parent_world_hash.clone()
    } else {
        world_state_binding_digest_v1(
            &record.world_id,
            &record.branch_id,
            record.finality_epoch,
            record.finality_block_hash.as_deref(),
            &record.finality_status,
            record.parent_tick,
            &record.parent_world_hash,
            record.reorg_epoch,
            &record.runtime_manifest_hash,
        )
    };
    let runtime_manifest_hash = if record.runtime_manifest_hash.starts_with("blake3:") {
        record.runtime_manifest_hash.clone()
    } else {
        cognition_digest_v1("oasis7.runtime.manifest.v1", &record.runtime_manifest_hash)
    };
    RuntimeCognitionBaseBindingV1 {
        world_id: record.world_id.clone(),
        branch_id: record.branch_id.clone(),
        finality_epoch: record.finality_epoch,
        finality_block_hash: record.finality_block_hash.clone(),
        finality_status: record.finality_status.clone(),
        base_tick: record.parent_tick,
        base_world_hash,
        reorg_epoch: record.reorg_epoch,
        runtime_manifest_hash,
    }
}

impl World {
    fn bind_cognition_response_artifact(
        &mut self,
        commit_id: &str,
        response_artifact: &RuntimeCognitionResponseArtifactV1,
    ) -> Result<(), WorldError> {
        let mut projection = self.cognition.clone();
        let envelope_digest = projection
            .get("commit_records")
            .and_then(JsonValue::as_array)
            .and_then(|records| {
                records.iter().find(|record| {
                    record.get("commit_id").and_then(JsonValue::as_str) == Some(commit_id)
                })
            })
            .and_then(|record| record.get("envelope_digest"))
            .and_then(JsonValue::as_str)
            .ok_or_else(|| cognition_validation("envelope_digest_missing"))?
            .to_string();
        let response_digest = projection
            .get("responses")
            .and_then(JsonValue::as_array)
            .and_then(|responses| {
                responses.iter().find(|response| {
                    response.get("envelope_digest").and_then(JsonValue::as_str)
                        == Some(envelope_digest.as_str())
                })
            })
            .and_then(|response| response.get("response_artifact"))
            .map(response_artifact_digest)
            .unwrap_or_else(|| {
                response_artifact_digest(
                    &serde_json::to_value(response_artifact).unwrap_or(JsonValue::Null),
                )
            });
        let record = projection
            .get_mut("commit_records")
            .and_then(JsonValue::as_array_mut)
            .and_then(|records| {
                records.iter_mut().find(|record| {
                    record.get("commit_id").and_then(JsonValue::as_str) == Some(commit_id)
                })
            })
            .ok_or_else(|| cognition_validation("commit_record_missing"))?;
        record["response_context_discriminator"] = json!(response_artifact.context_discriminator);
        record["response_context_version"] = json!(response_artifact.context_version);
        record["response_retry_seq"] = json!(response_artifact.retry_seq);
        record["transport_attempt"] = json!(response_artifact.transport_attempt);
        record["response_artifact_digest"] = json!(response_digest);
        let receipt_id = record["receipt_id"]
            .as_str()
            .ok_or_else(|| cognition_validation("receipt_id_missing"))?
            .to_string();
        let envelope_digest = record["envelope_digest"]
            .as_str()
            .ok_or_else(|| cognition_validation("envelope_digest_missing"))?
            .to_string();
        let action_id = record["action_id"]
            .as_str()
            .ok_or_else(|| cognition_validation("action_id_missing"))?
            .to_string();
        let world_root = record["parent_world_hash"]
            .as_str()
            .ok_or_else(|| cognition_validation("parent_world_hash_missing"))?
            .to_string();
        record["receipt_digest"] = json!(cognition_digest_v1(
            "oasis7.cognition.receipt.v1",
            &json!({
                "receipt_id": receipt_id,
                "envelope_digest": envelope_digest,
                "action_id": action_id,
                "world_root": world_root,
                "response_artifact_digest": response_digest,
            })
        ));
        self.cognition = projection;
        Ok(())
    }
}

impl World {
    pub(in crate::world) fn has_recorded_stale_cognition_rejection(
        &self,
        envelope: &AgentDecisionEnvelopeV1,
    ) -> Result<bool, WorldError> {
        let parsed: CognitionProjection = serde_json::from_value(self.cognition.clone())
            .map_err(|error| cognition_error("invalid_cognition_projection", error))?;
        let Some(entry) = parsed
            .idempotency_index
            .get(&envelope.envelope_idempotency_key)
        else {
            return Ok(false);
        };
        if entry.envelope_digest != envelope.envelope_digest || entry.disposition != "rejected" {
            return Ok(false);
        }
        let events = self.cognition["cognition_journal"]["events"]
            .as_array()
            .ok_or_else(|| cognition_validation("cognition_events_not_array"))?;
        let matches_identity = |event: &JsonValue, kind: &str| {
            event["kind"] == kind
                && event["agent_id"] == envelope.agent_id
                && event["agent_session_id"] == envelope.agent_session_id
                && event["agent_turn_id"] == envelope.agent_turn_id
                && event["decision_request_id"] == envelope.decision_request_id
                && event["request_digest"] == envelope.request_digest
                && event["envelope_digest"] == envelope.envelope_digest
                && event["envelope_idempotency_key"] == envelope.envelope_idempotency_key
        };
        Ok(events
            .iter()
            .any(|event| matches_identity(event, "DecisionRejected"))
            && events.iter().any(|event| {
                matches_identity(event, "CognitionTurnCompleted") && event["status"] == "rejected"
            }))
    }

    pub fn commit_cognition_action(
        &mut self,
        request: RuntimeCognitionCommitRequestV1,
        action: crate::Action,
        response_artifact: RuntimeCognitionResponseArtifactV1,
    ) -> Result<(WorldCommitRecordV1, RuntimeReceiptLineageV1), WorldError> {
        let decision_request_id = request.decision_request_id.clone();
        let res = self.commit_cognition_action_inner(request, action, response_artifact, None, &[]);
        if res.is_err() {
            self.release_standing_policy_reservation_if_unprepared(
                &decision_request_id,
                "commit_cognition_rejected",
            )?;
        }
        res
    }

    /// Task execution carries public authority separately from private context input.
    pub fn commit_task_cognition_action(
        &mut self,
        request: RuntimeCognitionCommitRequestV1,
        action: crate::Action,
        response_artifact: RuntimeCognitionResponseArtifactV1,
        task_authority: (&oasis7_agent_api::game::GameTaskFenceV1, &str, u64),
        staged: &[crate::service_admission::CanonicalIntentResultV1],
    ) -> Result<(WorldCommitRecordV1, RuntimeReceiptLineageV1), WorldError> {
        let decision_request_id = request.decision_request_id.clone();
        let res = self.commit_cognition_action_inner(
            request,
            action,
            response_artifact,
            Some(task_authority),
            staged,
        );
        if res.is_err() {
            self.release_standing_policy_reservation_if_unprepared(
                &decision_request_id,
                "commit_task_cognition_rejected",
            )?;
        }
        res
    }

    fn existing_cognition_commit(
        &self,
        request: &RuntimeCognitionCommitRequestV1,
        action_digest: &str,
        response_artifact: &RuntimeCognitionResponseArtifactV1,
        task_fenced: bool,
    ) -> Result<Option<(WorldCommitRecordV1, RuntimeReceiptLineageV1)>, WorldError> {
        // Idempotency is keyed by the complete outer request identity, not by
        // the current World head. A retry can arrive after the committed
        // action advanced that head; look up the durable marker before doing
        // the optimistic-concurrency check so an exact replay returns the
        // original receipt without creating another terminal event/effect.
        if let Ok(parsed) =
            serde_json::from_value::<CognitionProjection>(if self.cognition.is_null() {
                default_cognition_persistence_projection()
            } else {
                self.cognition.clone()
            })
            && let Some(existing) = parsed.commit_records.iter().find(|record| {
                record.agent_id == request.agent_id
                    && record.agent_session_id == request.agent_session_id
                    && record.agent_turn_id == request.agent_turn_id
                    && record.decision_request_id == request.decision_request_id
                    && record.request_digest == request.request_digest
            })
        {
            let stored_action_digest = self
                .cognition
                .get("action_digests")
                .and_then(JsonValue::as_object)
                .and_then(|digests| digests.get(&existing.commit_id))
                .and_then(JsonValue::as_str)
                .map(str::to_string)
                .or_else(|| {
                    parsed
                        .staged_actions
                        .get(&existing.commit_id)
                        .map(|staged| cognition_digest_v1("oasis7.cognition.action.v1", staged))
                });
            if existing.status == "prepared" && stored_action_digest.is_none() {
                return Err(cognition_validation("cognition_staged_action_missing"));
            }
            if stored_action_digest
                .as_deref()
                .is_some_and(|stored| stored != action_digest)
            {
                return Err(cognition_validation("envelope_idempotency_conflict"));
            }
            if existing.status == "aborted" {
                return Err(cognition_validation(
                    existing
                        .abort_reason
                        .as_deref()
                        .unwrap_or("cognition_commit_aborted"),
                ));
            }
            let replay_artifact_value = if task_fenced {
                let existing_binding = commit_record_base_binding(existing);
                if !task_fenced_base_binding_compatible(
                    &request.captured_base_binding,
                    &existing_binding,
                    existing_binding.base_tick,
                ) {
                    return Err(cognition_validation("response_artifact_lineage_mismatch"));
                }
                response_artifact_with_outer_lineage(
                    response_artifact,
                    &request.agent_id,
                    &existing_binding,
                )?
            } else {
                response_artifact_with_outer_lineage(
                    response_artifact,
                    &request.agent_id,
                    &request.captured_base_binding,
                )?
            };
            let response_matches = parsed.responses.iter().any(|response| {
                response.envelope_digest == existing.envelope_digest
                    && response.response_artifact.as_ref() == Some(&replay_artifact_value)
            });
            if !response_matches {
                return Err(cognition_validation("response_artifact_lineage_mismatch"));
            }
            if existing.status == "committed" {
                let lineage = self.read_runtime_receipt_lineage(&existing.receipt_id)?;
                self.verify_runtime_receipt_lineage(&lineage)?;
                return Ok(Some((existing.clone(), lineage)));
            }
        }

        Ok(None)
    }

    fn commit_cognition_action_inner(
        &mut self,
        request: RuntimeCognitionCommitRequestV1,
        action: crate::Action,
        response_artifact: RuntimeCognitionResponseArtifactV1,
        task_authority: Option<(&oasis7_agent_api::game::GameTaskFenceV1, &str, u64)>,
        staged: &[crate::service_admission::CanonicalIntentResultV1],
    ) -> Result<(WorldCommitRecordV1, RuntimeReceiptLineageV1), WorldError> {
        request
            .validate()
            .map_err(|error| cognition_validation(error.code()))?;
        response_artifact
            .validate_for_request(&request)
            .map_err(|error| cognition_validation(error.code()))?;
        let action_value = serde_json::to_value(&action).map_err(WorldError::from)?;
        let action_digest = cognition_digest_v1("oasis7.cognition.action.v1", &action_value);

        if let Some(existing) = self.existing_cognition_commit(
            &request,
            &action_digest,
            &response_artifact,
            task_authority.is_some(),
        )? {
            return Ok(existing);
        }

        let validated_task_context =
            crate::service_admission::game_task::validate_task_cognition_admission(
                self,
                &request,
                task_authority,
                staged,
            )
            .map_err(|_| cognition_validation("cognition_task_fenced"))?;

        let authority = self.current_cognition_runtime_authority()?;
        let base_binding = self.cognition_runtime_base_binding(&authority);
        let base_binding_compatible = match validated_task_context.as_ref() {
            Some(context) => task_fenced_base_binding_compatible(
                &request.captured_base_binding,
                &base_binding,
                context.valid_until_tick.0,
            ),
            None => request.captured_base_binding == base_binding,
        };
        if !base_binding_compatible {
            let (stale_digest, stale_key) =
                Self::stale_cognition_rejection_identity(&request, &action)?;
            let mut transaction = self.clone();
            transaction.record_stale_cognition_rejection(
                &request.agent_id,
                &request.agent_session_id,
                &request.agent_turn_id,
                &request.decision_request_id,
                &request.request_digest,
                &stale_digest,
                &stale_key,
            )?;
            transaction.persist_runtime_transaction_if_configured()?;
            *self = transaction;
            return Err(stale_base_error());
        }
        if !self.state.agents.is_empty() && !self.state.agents.contains_key(&request.agent_id) {
            return Err(cognition_validation("cognition_agent_missing"));
        }
        if action.actor_id() != Some(request.agent_id.as_str()) {
            return Err(cognition_validation("cognition_action_identity_mismatch"));
        }
        let response_artifact_value = response_artifact_with_outer_lineage(
            &response_artifact,
            &request.agent_id,
            &base_binding,
        )?;
        let valid_until_tick = validated_task_context
            .as_ref()
            .map_or(self.state.time, |context| context.valid_until_tick.0);
        let mut transaction = self.clone();
        let envelope = AgentDecisionEnvelopeV1 {
            schema_version: crate::cognition::AGENT_DECISION_ENVELOPE_V1_SCHEMA.to_string(),
            world_id: base_binding.world_id.clone(),
            agent_id: request.agent_id,
            branch_id: base_binding.branch_id.clone(),
            finality_epoch: base_binding.finality_epoch,
            finality_block_hash: base_binding.finality_block_hash.clone(),
            finality_status: base_binding.finality_status.clone(),
            agent_session_id: request.agent_session_id,
            agent_turn_id: request.agent_turn_id,
            decision_request_id: request.decision_request_id,
            retry_seq: request.retry_seq,
            base_tick: self.state.time,
            base_world_hash: base_binding.base_world_hash.clone(),
            reorg_epoch: base_binding.reorg_epoch,
            runtime_manifest_hash: base_binding.runtime_manifest_hash.clone(),
            capability_snapshot_hash: request.capability_snapshot_hash,
            authority_context_hash: request.authority_context_hash,
            observation_digest: request.observation_digest,
            context_digest: request.context_digest,
            issued_at_tick: self.state.time,
            valid_until_tick,
            preconditions: Vec::new(),
            decision_kind: "act".to_string(),
            action: action_value,
            request_digest: request.request_digest,
            decision_digest: String::new(),
            envelope_digest: String::new(),
            provider_invocation_key: String::new(),
            envelope_idempotency_key: String::new(),
            origin_intent_ref: None,
            source: "continuous-agent-runtime".to_string(),
        };
        let mut envelope = envelope;
        envelope.decision_digest = envelope.derive_decision_digest();
        envelope.envelope_digest = envelope.derive_envelope_digest();
        envelope.provider_invocation_key = envelope.derive_provider_invocation_key();
        envelope.envelope_idempotency_key = envelope.derive_envelope_idempotency_key();
        let prepared = transaction
            .prepare_cognition_envelope(envelope, Some(response_artifact_value.clone()))?;
        let existing_response = transaction
            .cognition
            .get("responses")
            .and_then(JsonValue::as_array)
            .and_then(|responses| {
                responses.iter().find(|response| {
                    response.get("envelope_digest").and_then(JsonValue::as_str)
                        == Some(prepared.envelope_digest.as_str())
                })
            })
            .and_then(|response| response.get("response_artifact"));
        if existing_response != Some(&response_artifact_value) {
            return Err(cognition_validation("response_artifact_lineage_mismatch"));
        }
        if prepared.status == "committed" {
            let lineage = transaction.read_runtime_receipt_lineage(&prepared.receipt_id)?;
            transaction.verify_runtime_receipt_lineage(&lineage)?;
            *self = transaction;
            return Ok((prepared, lineage));
        }
        transaction.bind_cognition_response_artifact(&prepared.commit_id, &response_artifact)?;
        let committed = match transaction.finalize_cognition_commit(&prepared.commit_id) {
            Ok(committed) => committed,
            Err(error) => {
                if matches!(&error, WorldError::ResourceBalanceInvalid { reason } if reason.starts_with("agent_delegation:"))
                {
                    *self = transaction;
                }
                return Err(error);
            }
        };
        let lineage = transaction.read_runtime_receipt_lineage(&committed.receipt_id)?;
        transaction.verify_runtime_receipt_lineage(&lineage)?;
        *self = transaction;
        Ok((committed, lineage))
    }

    pub(in crate::world) fn validate_persisted_cognition_wakes(
        &self,
        scheduler_state: &JsonValue,
    ) -> Result<(), WorldError> {
        let scheduler_state = self.hydrate_legacy_wake_request_digests(scheduler_state)?;
        let mut values = Vec::new();
        if let Some(active) = scheduler_state.get("active").and_then(JsonValue::as_array) {
            values.extend(active.iter().cloned());
        }
        for bucket in ["backpressure", "in_flight"] {
            if let Some(entries) = scheduler_state.get(bucket).and_then(JsonValue::as_object) {
                values.extend(entries.values().cloned());
            }
        }
        for value in values {
            let wake: SchedulerWakeV1 = serde_json::from_value(value)
                .map_err(|error| cognition_error("invalid_scheduler_wake", error))?;
            self.validate_cognition_wake_binding(&wake)?;
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Stale rejection persists the complete request identity and envelope binding explicitly."
    )]
    pub(in crate::world) fn record_stale_cognition_rejection(
        &mut self,
        agent_id: &str,
        agent_session_id: &str,
        agent_turn_id: &str,
        decision_request_id: &str,
        request_digest: &str,
        envelope_digest: &str,
        envelope_idempotency_key: &str,
    ) -> Result<(), WorldError> {
        let mut next = if self.cognition.is_null() {
            default_cognition_persistence_projection()
        } else {
            self.cognition.clone()
        };
        let parsed: CognitionProjection = serde_json::from_value(next.clone())
            .map_err(|error| cognition_error("invalid_cognition_projection", error))?;
        let existing = parsed.idempotency_index.get(envelope_idempotency_key);
        if existing.is_some_and(|entry| entry.envelope_digest != envelope_digest) {
            return Err(cognition_validation("envelope_idempotency_conflict"));
        }
        if existing.is_some_and(|entry| entry.disposition != "rejected") {
            return Err(cognition_validation("envelope_idempotency_conflict"));
        }
        let events = next["cognition_journal"]["events"]
            .as_array()
            .ok_or_else(|| cognition_validation("cognition_events_not_array"))?;
        let matches_identity = |event: &JsonValue, kind: &str| {
            event["kind"] == kind
                && event["agent_id"] == agent_id
                && event["agent_session_id"] == agent_session_id
                && event["agent_turn_id"] == agent_turn_id
                && event["decision_request_id"] == decision_request_id
                && event["request_digest"] == request_digest
                && event["envelope_digest"] == envelope_digest
                && event["envelope_idempotency_key"] == envelope_idempotency_key
        };
        let rejected = events
            .iter()
            .any(|event| matches_identity(event, "DecisionRejected"));
        let completed = events.iter().any(|event| {
            matches_identity(event, "CognitionTurnCompleted") && event["status"] == "rejected"
        });
        if existing.is_some_and(|entry| entry.disposition == "rejected") {
            return if rejected && completed {
                Ok(())
            } else {
                Err(cognition_validation(
                    "cognition_rejection_projection_mismatch",
                ))
            };
        }
        if rejected || completed {
            return Err(cognition_validation(
                "cognition_rejection_projection_mismatch",
            ));
        }
        let object = next
            .as_object_mut()
            .ok_or_else(|| cognition_validation("cognition_projection_not_object"))?;
        object
            .entry("idempotency_index")
            .or_insert_with(|| JsonValue::Object(serde_json::Map::new()))
            .as_object_mut()
            .ok_or_else(|| cognition_validation("idempotency_index_not_object"))?
            .insert(
                envelope_idempotency_key.to_string(),
                json!({
                    "envelope_digest": envelope_digest,
                    "disposition": "rejected",
                    "receipt_id": ""
                }),
            );
        let identity = json!({
            "agent_id": agent_id,
            "agent_session_id": agent_session_id,
            "agent_turn_id": agent_turn_id,
            "decision_request_id": decision_request_id,
            "request_digest": request_digest,
            "envelope_digest": envelope_digest,
            "envelope_idempotency_key": envelope_idempotency_key,
        });
        let mut rejection = identity.clone();
        rejection["reject_reason"] = json!("stale_base");
        append_cognition_event(&mut next, "DecisionRejected", rejection)?;
        let mut completion = identity;
        completion["status"] = json!("rejected");
        append_cognition_event(&mut next, "CognitionTurnCompleted", completion)?;
        let recovery = next
            .as_object_mut()
            .and_then(|object| object.get_mut("recovery"))
            .and_then(JsonValue::as_object_mut)
            .ok_or_else(|| cognition_validation("recovery_projection_not_object"))?;
        recovery.insert("disposition".to_string(), json!("rejected"));
        recovery.insert("reject_reason".to_string(), json!("stale_base"));
        recovery.insert(
            "idempotency_key".to_string(),
            json!(envelope_idempotency_key),
        );
        self.cognition = next;
        Ok(())
    }
}

#[path = "cognition_persistence_projection.rs"]
mod projection;
pub(super) use projection::{
    committed_marker_history_conflict, has_idempotency_conflict, has_receipt_conflict,
    marker_root_conflict, reconcile_committed_projection, record_repair, select_commit_record,
    stale_base_error, validate_lineage_binding, validate_marker, visible_root_conflict,
};
#[path = "cognition_task_replay.rs"]
mod task_replay;
