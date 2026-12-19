//! Read-only receipt verification for a task whose exact signed result
//! was already found in the canonical ledger. Never enqueue feedback here.
use super::*;
use crate::service_admission::CognitionIntentV1;

impl World {
    pub(crate) fn verify_task_replay_receipt(
        &self,
        intent: &CognitionIntentV1,
        receipt: &JsonValue,
        valid_until_tick: u64,
    ) -> Result<String, String> {
        let request = &intent.request;
        let current = self
            .current_cognition_base_binding()
            .map_err(|e| format!("{e:?}"))?;
        if !task_fenced_base_binding_compatible(
            &request.captured_base_binding,
            &current,
            valid_until_tick,
        ) {
            return Err("task replay authority or lease changed".into());
        }
        let digest = cognition_digest_v1(
            "oasis7.cognition.action.v1",
            &serde_json::to_value(&intent.action).map_err(|e| e.to_string())?,
        );
        let (record, lineage) = self
            .existing_cognition_commit(request, &digest, &intent.response_artifact, true)
            .map_err(|e| format!("{e:?}"))?
            .ok_or("task replay has no durable commit")?;
        let key = json!([
            request.agent_id,
            request.agent_session_id,
            request.agent_turn_id,
            request.decision_request_id,
            request.request_digest,
        ])
        .to_string();
        let feedback = self
            .runtime_feedback_outbox()
            .map_err(|e| format!("{e:?}"))?
            .into_iter()
            .find(|entry| entry.feedback_id == lineage.feedback_id)
            .ok_or("task replay feedback missing")?;
        if self.cognition["action_digests"].get(&record.commit_id) != Some(&json!(digest))
            || self.cognition["service_causal_proposals"].get(&key)
                != Some(&json!(intent.causal_proposal))
            || feedback.agent_subject != lineage.agent_id
            || feedback.agent_session_id != lineage.agent_session_id
            || feedback.agent_turn_id != lineage.agent_turn_id
            || feedback.decision_request_id != lineage.decision_request_id
            || feedback.request_digest != lineage.request_digest
            || feedback.payload["status"] != "committed"
            || feedback.payload["candidate_action_id"]
                .as_u64()
                .is_none_or(|id| lineage.action_id != format!("action:{id}"))
            || feedback.projection.envelope_digest.as_ref() != Some(&lineage.envelope_digest)
            || feedback.payload["runtime_receipt_id"] != lineage.receipt_id
            || receipt
                != &json!({"commit_record": record, "lineage": lineage, "feedback": feedback.payload})
        {
            return Err("task replay receipt mismatch".into());
        }
        Ok(lineage.receipt_id)
    }
}
