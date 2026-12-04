//! Permanent typed terminal facts. Not an installation or signature authority.
use oasis7_agent_api::game::{GameTaskClosedV2, GameTaskRevokeAndCloseV2};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Complete Owner signed original is retained for strict Runtime revalidation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskTerminalRecordV2 {
    pub schema_revision: u32,
    pub original: crate::service_admission::SignedReadRequest<GameTaskRevokeAndCloseV2>,
    pub committed_height: u64,
    pub committed_at_unix_ms: u64,
    /// Whole canonical predecessor bytes, decoded and verified by Runtime.
    pub stop_predecessor_canonical_cbor: Option<Vec<u8>>,
    pub closed: GameTaskClosedV2,
}
/// No default fields: missing records/version in a present V2 value is corrupt.
/// This index is authority state, never eligible for cold-result eviction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskTerminalIndexV2 {
    pub schema_revision: u32,
    pub records: BTreeMap<String, TaskTerminalRecordV2>,
}
/// Callback errors remain distinct from this validator's bounded diagnostics.
#[derive(Debug)]
pub enum TaskTerminalValidationError<E> {
    Callback(E),
    Metadata(String),
}
impl TaskTerminalIndexV2 {
    pub fn validate(&self) -> Result<(), String> {
        match self.validate_with_work(&mut |_, _| Ok::<(), std::convert::Infallible>(())) {
            Ok(()) => Ok(()),
            Err(TaskTerminalValidationError::Metadata(error)) => Err(error),
            Err(TaskTerminalValidationError::Callback(never)) => match never {},
        }
    }
    /// The original shape algorithm, with work admitted before every dynamic
    /// traversal. This does not verify signatures or grant current authority.
    pub fn validate_with_work<E>(
        &self,
        work: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<(), TaskTerminalValidationError<E>> {
        step(work, 0)?;
        if self.schema_revision != 2 || self.records.is_empty() {
            return Err(TaskTerminalValidationError::Metadata(
                "invalid permanent task terminal index version or empty records".into(),
            ));
        }
        let mut records = self.records.iter();
        loop {
            // Includes the final next(): no uncharged record is visited first.
            step(work, 0)?;
            let Some((task_id, record)) = records.next() else {
                break;
            };
            let p = &record.original.request;
            plan_work(p, work)?;
            p.validate()
                .map_err(TaskTerminalValidationError::Metadata)?;
            let c = &record.closed;
            // Actual String Eq and the derived fixed-layout Fence Eq execute
            // only after all compared bytes have been admitted. No clone or
            // serialized-length multiplier is used as a work proxy.
            for (left, right) in [
                (task_id, &c.initial_fence.task_id),
                (&c.close_operation_id, &p.client_operation_id),
                (&c.termination_plan_digest, &p.termination_plan_digest),
                (&c.revoked_signer_public_key, &p.signer_public_key),
            ] {
                step(work, left.len() as u64)?;
                step(work, right.len() as u64)?;
            }
            fence_work(&c.initial_fence, work)?;
            fence_work(&p.permitted_branches.exact_initial_active, work)?;
            if record.schema_revision != 2
                || record.committed_height == 0
                || record.committed_at_unix_ms == 0
                || c.schema_revision != 2
                || record.committed_at_unix_ms > p.cleanup_until_ms.0
                || p.api_revision != 2
                || task_id != &c.initial_fence.task_id
                || c.initial_fence != p.permitted_branches.exact_initial_active
                || c.close_operation_id != p.client_operation_id
                || c.termination_plan_digest != p.termination_plan_digest
                || c.revoked_signer_public_key != p.signer_public_key
                || c.revoked_generation != p.revoke_generation
                || c.permanent_nonce_high_water != p.revoke_nonce
                || p.revoke_generation.0 <= p.signer_generation.0
                || p.revoke_nonce.0 <= p.signer_nonce.0
            {
                return Err(TaskTerminalValidationError::Metadata(
                    "invalid permanent task terminal record".into(),
                ));
            }
        }
        Ok(())
    }
}
fn step<E>(
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
    bytes: u64,
) -> Result<(), TaskTerminalValidationError<E>> {
    work(1, bytes).map_err(TaskTerminalValidationError::Callback)
}
// The AgentAPI validators reached here contain only fixed fields and trim/hex
// scans. Exhaustive patterns bind this admission to their actual field graph;
// adding a field must update the contract instead of silently escaping it.
fn plan_work<E>(
    p: &GameTaskRevokeAndCloseV2,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<(), TaskTerminalValidationError<E>> {
    use oasis7_agent_api::game::{GameOwnStopIntentV2, GameTaskCloseConditionsV2};
    step(work, 0)?;
    let GameTaskRevokeAndCloseV2 {
        api_revision: _,
        client_operation_id,
        custody_account_id,
        termination_plan_digest,
        permitted_branches,
        signer_public_key,
        signer_generation: _,
        signer_nonce: _,
        revoke_generation: _,
        revoke_nonce: _,
        cleanup_until_ms: _,
    } = p;
    let GameTaskCloseConditionsV2 {
        exact_initial_active,
        own_stop_intent,
    } = permitted_branches;
    fence_work(exact_initial_active, work)?;
    for text in [
        client_operation_id,
        custody_account_id,
        termination_plan_digest,
        signer_public_key,
    ] {
        step(work, text.len() as u64)?;
    }
    if let Some(intent) = own_stop_intent {
        let GameOwnStopIntentV2 {
            operation_id,
            intent_digest,
        } = intent;
        step(work, operation_id.len() as u64)?;
        step(work, intent_digest.len() as u64)?;
    }
    Ok(())
}
fn fence_work<E>(
    f: &oasis7_agent_api::game::GameTaskFenceV1,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<(), TaskTerminalValidationError<E>> {
    use oasis7_agent_api::game::{GameExecutorBindingV1, GameGoalReferenceV1, GameTaskFenceV1};
    step(work, 0)?;
    let GameTaskFenceV1 {
        world_id,
        genesis_digest,
        branch_id,
        reorg_epoch: _,
        agent_id,
        owner_binding,
        owner_generation: _,
        owner_public_key,
        task_id,
        task_revision: _,
        task_status: _,
        latest_goal_revision: _,
        active_goal_revision: _,
        active_goal_reference,
        executor_epoch: _,
        executor_binding,
    } = f;
    for text in [
        world_id,
        genesis_digest,
        branch_id,
        agent_id,
        owner_binding,
        owner_public_key,
        task_id,
    ] {
        step(work, text.len() as u64)?;
    }
    if let Some(reference) = active_goal_reference {
        let GameGoalReferenceV1 {
            goal_revision: _,
            goal_ref,
            prepare_operation_id,
            publish_operation_id,
            activation_committed_height: _,
        } = reference;
        step(work, 0)?;
        for text in [goal_ref, prepare_operation_id, publish_operation_id] {
            step(work, text.len() as u64)?;
        }
    }
    if let Some(binding) = executor_binding {
        let GameExecutorBindingV1 {
            executor_id,
            executor_public_key,
            delegation_generation: _,
            executor_epoch: _,
        } = binding;
        step(work, 0)?;
        for text in [executor_id, executor_public_key] {
            step(work, text.len() as u64)?;
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_index_requires_explicit_v2_records() {
        for invalid in [
            serde_json::json!({}),
            serde_json::json!({"schema_revision":2}),
            serde_json::json!({"records":{}}),
            serde_json::json!({"schema_revision":1,"records":{}}),
        ] {
            if let Ok(index) = serde_json::from_value::<TaskTerminalIndexV2>(invalid) {
                assert!(index.validate().is_err());
            }
        }
    }
    #[test]
    fn legacy_empty_revocation_shape_has_no_implicit_terminal_index() {
        let old = crate::CapabilityRevocationState::default();
        let value = serde_json::to_value(&old).unwrap();
        assert!(value.get("task_terminals_v2").is_none());
        let restored: crate::CapabilityRevocationState =
            serde_json::from_value(value.clone()).unwrap();
        assert!(restored.task_terminals_v2.is_none());
        assert_eq!(serde_json::to_value(restored).unwrap(), value);
        let mut present = value;
        present["task_terminals_v2"] = serde_json::json!({"schema_revision":2});
        assert!(serde_json::from_value::<crate::CapabilityRevocationState>(present).is_err());
    }
}

#[cfg(test)]
pub(crate) fn terminal_work_fixture() -> TaskTerminalIndexV2 {
    use oasis7_agent_api::game::{GAME_TASK_CLEANUP_DOMAIN_V2, GameTaskRevokeAndCloseV2};
    use serde_json::json;
    let private = "77".repeat(32);
    let public = crate::service_admission::sign_read_request("fixture", (), &private)
        .unwrap()
        .subject_public_key;
    let fence = json!({"world_id":"world","genesis_digest":"genesis","branch_id":"main","reorg_epoch":"0",
        "agent_id":"agent","owner_binding":"owner","owner_generation":"1","owner_public_key":"11".repeat(32),
        "task_id":"task","task_revision":"1","task_status":"active","latest_goal_revision":"0","active_goal_revision":"0",
        "active_goal_reference":null,"executor_epoch":"1","executor_binding":{"executor_id":"executor",
        "executor_public_key":"22".repeat(32),"delegation_generation":"1","executor_epoch":"1"}});
    let request: GameTaskRevokeAndCloseV2 = serde_json::from_value(json!({"api_revision":2,"client_operation_id":"close",
        "custody_account_id":"custody","termination_plan_digest":"33".repeat(32),"permitted_branches":{
        "exact_initial_active":fence,"own_stop_intent":{"operation_id":"stop","intent_digest":"44".repeat(32)}},
        "signer_public_key":public,"signer_generation":"1","signer_nonce":"1","revoke_generation":"2","revoke_nonce":"2",
        "cleanup_until_ms":"1000"})).unwrap();
    let original =
        crate::service_admission::sign_read_request(GAME_TASK_CLEANUP_DOMAIN_V2, request, &private)
            .unwrap();
    let record: TaskTerminalRecordV2 = serde_json::from_value(json!({"schema_revision":2,"original":original,
        "committed_height":1,"committed_at_unix_ms":10,"stop_predecessor_canonical_cbor":null,"closed":{
        "schema_revision":2,"close_operation_id":"close","close_original_digest":"66".repeat(32),
        "termination_plan_digest":"33".repeat(32),"initial_fence":fence,"actual_before_fence":fence,
        "selected_predicate":{"predicate":"initial_active"},"revoked_signer_public_key":public,
        "revoked_generation":"2","permanent_nonce_high_water":"2"}})).unwrap();
    TaskTerminalIndexV2 {
        schema_revision: 2,
        records: BTreeMap::from([("task".into(), record)]),
    }
}

#[cfg(test)]
mod work_tests {
    use super::*;
    #[test]
    fn actual_context_cancellation_is_preserved_before_plan_scans() {
        use crate::control_page_cbor::{ControlPageContext, ControlPageError};
        use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueTreeError};
        use oasis7_proto::memory_budget::MemoryBudget;
        use oasis7_wasm_abi::CanonicalCborWorkV1;
        let index = terminal_work_fixture();
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = ValueIoBudget {
            nodes_remaining: 100,
            read_bytes_remaining: 1000,
            write_bytes_remaining: 1000,
        };
        let cancelled = std::cell::Cell::new(false);
        let mut ctx = ControlPageContext::new(
            &memory,
            &mut io,
            CanonicalCborWorkV1 {
                visits_remaining: 10000,
                bytes_remaining: 1 << 20,
                max_depth: 64,
                max_map_keys: 64,
                max_key_bytes: 1000,
            },
            1000,
            || cancelled.get(),
        )
        .unwrap();
        let mut calls = 0;
        let error = index
            .validate_with_work(&mut |v, b| {
                calls += 1;
                // Header, before-next, then Plan's header: no trim/hex/Eq has run.
                if calls == 3 {
                    cancelled.set(true);
                }
                ctx.charge_work(v, b)
            })
            .unwrap_err();
        assert!(matches!(
            error,
            TaskTerminalValidationError::Callback(ControlPageError::Canonical(
                CanonicalCborStreamError::Cancelled
            ))
        ));
        assert_eq!(calls, 3);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn shared_validation_preserves_metadata_and_original_callback_cause() {
        let mut index = terminal_work_fixture();
        index.validate().unwrap();
        let mut visits = 0;
        let mut bytes = 0;
        index
            .validate_with_work(&mut |v, b| {
                visits += v;
                bytes += b;
                Ok::<_, ()>(())
            })
            .unwrap();
        assert!(visits > 20 && bytes > 500);
        let mut called = 0;
        let error = index
            .validate_with_work(&mut |_, _| {
                called += 1;
                Err(std::io::Error::from_raw_os_error(5))
            })
            .unwrap_err();
        let TaskTerminalValidationError::Callback(error) = error else {
            panic!("callback category")
        };
        assert_eq!(error.raw_os_error(), Some(5));
        assert_eq!(called, 1);
        index
            .records
            .get_mut("task")
            .unwrap()
            .original
            .request
            .client_operation_id = " ".repeat(65536);
        let legacy = index.validate().unwrap_err();
        let error = index
            .validate_with_work(&mut |_, _| Ok::<_, ()>(()))
            .unwrap_err();
        assert!(matches!(error, TaskTerminalValidationError::Metadata(text) if text == legacy));
        // Rejected before the original trim is called, not after serialization.
        let mut remaining = 1000u64;
        let error = index
            .validate_with_work(&mut |_, b| {
                remaining = remaining.checked_sub(b).ok_or("bytes")?;
                Ok(())
            })
            .unwrap_err();
        assert!(matches!(
            error,
            TaskTerminalValidationError::Callback("bytes")
        ));
    }
}
