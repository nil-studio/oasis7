use std::sync::atomic::Ordering;

use crate::consensus_support::reserve_action_payload_bytes;
use crate::{
    NodeConsensusAction, NodeError, NodeReplicatedExecutionInputV1, NodeRuntime,
    REPLICATED_EXECUTION_INPUT_ACTION_ID, REPLICATED_EXECUTION_INPUT_SUBMITTER,
};
use oasis7_consensus::replicated_execution_input::prepare_bound_replicated_execution_input_action_with;

impl NodeRuntime {
    /// Queue a producer-authored execution input for the next canonical
    /// proposal. The input is committed as a reserved consensus action, so
    /// every materializing node receives the same bytes through the block and
    /// action root. The target height is bound after persisted engine state is
    /// restored and before the worker starts; a non-proposer's stale input is
    /// dropped when that height is committed by the network.
    pub fn submit_replicated_execution_input(
        &self,
        input: NodeReplicatedExecutionInputV1,
    ) -> Result<(), NodeError> {
        if self.running.load(Ordering::Acquire) {
            return Err(NodeError::Consensus {
                reason: "replicated execution input must be queued before runtime start"
                    .to_string(),
            });
        }
        if input.target_height != 0 {
            return Err(NodeError::Consensus {
                reason: format!(
                    "producer replicated execution input must be unbound before start: target_height={}",
                    input.target_height
                ),
            });
        }
        let payload_cbor = input
            .encode()
            .map_err(|reason| NodeError::Consensus { reason })?;
        if payload_cbor.len() > self.config.max_consensus_action_payload_bytes {
            return Err(NodeError::Consensus {
                reason: format!(
                    "replicated execution input payload too large: bytes={} limit={}",
                    payload_cbor.len(),
                    self.config.max_consensus_action_payload_bytes
                ),
            });
        }
        let action = NodeConsensusAction::from_payload(
            REPLICATED_EXECUTION_INPUT_ACTION_ID,
            REPLICATED_EXECUTION_INPUT_SUBMITTER,
            payload_cbor,
        )
        .map_err(|err| NodeError::Consensus { reason: err.reason })?;
        let mut pending = self
            .pending_consensus_actions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.running.load(Ordering::Acquire) {
            return Err(NodeError::Consensus {
                reason: "replicated execution input must be queued before runtime start"
                    .to_string(),
            });
        }
        if pending
            .iter()
            .any(|existing| existing.action_id == REPLICATED_EXECUTION_INPUT_ACTION_ID)
        {
            return Err(NodeError::Consensus {
                reason: "a replicated execution input is already queued".to_string(),
            });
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
}

pub(super) fn bind_pending_replicated_execution_inputs(
    runtime: &NodeRuntime,
    target_height: u64,
    engine_reserved_bytes: usize,
) -> Result<(), NodeError> {
    let mut pending = runtime
        .pending_consensus_actions
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // Stage the one reserved input before changing its original allocation.
    // The shared binder reads the original without cloning its payload.
    // Retain the existing temporary reservation conservatively; the legacy
    // codec scratch and complete physical owner remain separate follow-ups.
    let mut replacement = None;
    let mut found_reserved = false;
    for (index, action) in pending.iter().enumerate() {
        if action.action_id != REPLICATED_EXECUTION_INPUT_ACTION_ID
            || action.submitter_player_id != REPLICATED_EXECUTION_INPUT_SUBMITTER
        {
            continue;
        }
        if std::mem::replace(&mut found_reserved, true) {
            return Err(NodeError::Consensus {
                reason: "multiple reserved replicated execution inputs".into(),
            });
        }
        let fee = crate::consensus_support::reserve_proposal_action_copies(
            &runtime.memory_budget,
            std::slice::from_ref(action),
        )?
        .ok_or_else(|| NodeError::Consensus {
            reason: "replicated execution input binding copy budget exhausted".into(),
        })?;
        let mut growth = None;
        let bound = prepare_bound_replicated_execution_input_action_with(action, target_height, |length| {
            let limit = runtime.config.max_consensus_action_payload_bytes;
            if length > limit {
                return Err(format!("replicated execution input payload too large after binding: bytes={length} limit={limit}"));
            }
            if length > action.payload_cbor.len() {
                growth = Some(runtime.memory_budget.reserve(
                    length - action.payload_cbor.len(), oasis7_proto::memory_budget::MemoryClass::Ordinary
                ).map_err(|_| "replicated execution input binding growth budget exhausted")?);
            }
            Ok(())
        }).map_err(|reason| NodeError::Consensus { reason })?;
        if let Some(bound) = bound {
            replacement = Some((index, bound, (fee, growth)));
        }
    }
    // Bootstrap may have restored an original guarded proposal reservation.
    // Check the staged queue and engine-owned reservation before replacement.
    let pending_bytes = pending
        .iter()
        .enumerate()
        .try_fold(engine_reserved_bytes, |total, (index, action)| {
            let action = match &replacement {
                Some((replacement_index, bound, _)) if *replacement_index == index => bound,
                _ => action,
            };
            total.checked_add(action.payload_cbor.len())
        })
        .ok_or_else(|| NodeError::Consensus {
            reason: "pending execution input and restored proposal byte count overflow".to_string(),
        })?;
    if pending_bytes > runtime.config.max_pending_consensus_action_queue_bytes {
        return Err(NodeError::Consensus {
            reason: format!(
                "pending consensus action payload bytes exceed limit after execution input binding: bytes={} limit={}",
                pending_bytes, runtime.config.max_pending_consensus_action_queue_bytes
            ),
        });
    }
    if let Some((index, bound, _fee)) = replacement {
        pending[index] = bound;
    }
    runtime
        .pending_consensus_action_queue_bytes
        .store(pending_bytes, Ordering::Release);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NodeConfig, NodeRole};

    #[test]
    fn binding_rejects_duplicate_even_when_first_input_is_already_bound() {
        let runtime =
            NodeRuntime::new(NodeConfig::new("node", "world", NodeRole::Observer).unwrap());
        runtime
            .submit_replicated_execution_input(NodeReplicatedExecutionInputV1::new(
                "test",
                0,
                vec![1, 2, 3],
            ))
            .unwrap();
        bind_pending_replicated_execution_inputs(&runtime, 1, 0).unwrap();
        // Recovery/invariant fixture: a second already-bound original must
        // not pass merely because the binder did not need to replace either.
        let pointers = {
            let mut pending = runtime.pending_consensus_actions.lock().unwrap();
            let duplicate = pending[0].clone();
            pending.push(duplicate);
            [
                pending[0].payload_cbor.as_ptr(),
                pending[1].payload_cbor.as_ptr(),
            ]
        };
        let before = runtime
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire);
        let used = runtime.memory_budget.used();
        let error = bind_pending_replicated_execution_inputs(&runtime, 1, 0).unwrap_err();
        assert!(matches!(
            error,
            NodeError::Consensus { reason }
                if reason == "multiple reserved replicated execution inputs"
        ));
        let pending = runtime.pending_consensus_actions.lock().unwrap();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].payload_cbor.as_ptr(), pointers[0]);
        assert_eq!(pending[1].payload_cbor.as_ptr(), pointers[1]);
        assert_eq!(
            runtime
                .pending_consensus_action_queue_bytes
                .load(Ordering::Acquire),
            before
        );
        assert_eq!(runtime.memory_budget.used(), used);
    }

    #[test]
    fn binding_enforces_per_action_limit_before_publishing_replacement() {
        let input = NodeReplicatedExecutionInputV1::new("test", 0, vec![1, 2, 3]);
        let original = input.encode().unwrap();
        let config = NodeConfig::new("node", "world", NodeRole::Observer)
            .unwrap()
            .with_max_consensus_action_payload_bytes(original.len())
            .unwrap();
        let runtime = NodeRuntime::new(config);
        runtime.submit_replicated_execution_input(input).unwrap();
        let pointer = runtime.pending_consensus_actions.lock().unwrap()[0]
            .payload_cbor
            .as_ptr();
        let used = runtime.memory_budget.used();
        let before = runtime
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire);

        let error = bind_pending_replicated_execution_inputs(&runtime, 256, 0).unwrap_err();
        assert!(matches!(
            error,
            NodeError::Consensus { reason }
                if reason.starts_with("replicated execution input payload too large after binding")
        ));
        {
            let pending = runtime.pending_consensus_actions.lock().unwrap();
            assert_eq!(pending[0].payload_cbor, original);
            assert_eq!(pending[0].payload_cbor.as_ptr(), pointer);
        }
        assert_eq!(
            runtime
                .pending_consensus_action_queue_bytes
                .load(Ordering::Acquire),
            before
        );
        assert_eq!(runtime.memory_budget.used(), used);

        bind_pending_replicated_execution_inputs(&runtime, 1, 0).unwrap();
        let pending = runtime.pending_consensus_actions.lock().unwrap();
        assert_eq!(pending[0].payload_cbor.len(), original.len());
        let bound = crate::decode_replicated_execution_input_action(&pending[0])
            .unwrap()
            .unwrap();
        assert_eq!(bound.target_height, 1);
        assert_eq!(runtime.memory_budget.used(), used);
    }

    #[test]
    fn binding_growth_is_reserved_before_replacement_and_refunded_on_retry() {
        let mut runtime =
            NodeRuntime::new(NodeConfig::new("node", "world", NodeRole::Observer).unwrap());
        runtime
            .submit_replicated_execution_input(NodeReplicatedExecutionInputV1::new(
                "test",
                0,
                vec![1; 4096],
            ))
            .unwrap();
        let (base, original) = {
            let pending = runtime.pending_consensus_actions.lock().unwrap();
            (
                crate::consensus_support::proposal_action_copy_layout(&pending).unwrap(),
                pending[0].payload_cbor.clone(),
            )
        };
        // Two additional bytes are needed to bind height 256. Leave one.
        runtime.memory_budget =
            oasis7_proto::memory_budget::MemoryBudget::new(base + 2, 0).unwrap();
        let held = runtime
            .memory_budget
            .reserve(1, oasis7_proto::memory_budget::MemoryClass::Ordinary)
            .unwrap();
        assert!(
            matches!(bind_pending_replicated_execution_inputs(&runtime, 256, 0),
            Err(NodeError::Consensus { reason }) if reason.contains("growth budget exhausted"))
        );
        assert_eq!(runtime.memory_budget.used(), 1);
        assert_eq!(
            runtime.pending_consensus_actions.lock().unwrap()[0].payload_cbor,
            original
        );
        assert_eq!(
            runtime
                .pending_consensus_action_queue_bytes
                .load(Ordering::Acquire),
            original.len()
        );
        drop(held);
        bind_pending_replicated_execution_inputs(&runtime, 256, 0).unwrap();
        let pending = runtime.pending_consensus_actions.lock().unwrap();
        assert_eq!(pending[0].payload_cbor.capacity(), original.len() + 2);
        assert_eq!(
            crate::decode_replicated_execution_input_action(&pending[0])
                .unwrap()
                .unwrap()
                .target_height,
            256
        );
        assert_eq!(
            runtime
                .pending_consensus_action_queue_bytes
                .load(Ordering::Acquire),
            pending[0].payload_cbor.len()
        );
        assert_eq!(runtime.memory_budget.used(), 0);
    }

    #[test]
    fn binding_capacity_failure_preserves_original_and_allows_retry() {
        let input = NodeReplicatedExecutionInputV1::new("test", 0, vec![1, 2, 3]);
        let original = input.encode().unwrap();
        let reserved = 8;
        let config = NodeConfig::new("node", "world", NodeRole::Observer)
            .unwrap()
            .with_max_pending_consensus_action_queue_bytes(original.len() + reserved)
            .unwrap();
        let runtime = NodeRuntime::new(config);
        runtime.submit_replicated_execution_input(input).unwrap();
        let before = runtime
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire);
        let pointer = runtime.pending_consensus_actions.lock().unwrap()[0]
            .payload_cbor
            .as_ptr();
        let used = runtime.memory_budget.used();

        // Binding 256 instead of zero grows the canonical integer encoding.
        // With the existing engine reservation it cannot fit.
        assert!(bind_pending_replicated_execution_inputs(&runtime, 256, reserved).is_err());
        {
            let pending = runtime.pending_consensus_actions.lock().unwrap();
            assert_eq!(pending[0].payload_cbor, original);
            assert_eq!(pending[0].payload_cbor.as_ptr(), pointer);
        }
        assert_eq!(
            runtime
                .pending_consensus_action_queue_bytes
                .load(Ordering::Acquire),
            before
        );
        assert_eq!(runtime.memory_budget.used(), used);

        bind_pending_replicated_execution_inputs(&runtime, 1, reserved).unwrap();
        let pending = runtime.pending_consensus_actions.lock().unwrap();
        let bound = crate::decode_replicated_execution_input_action(&pending[0])
            .unwrap()
            .unwrap();
        assert_eq!(bound.target_height, 1);
        assert_eq!(
            runtime
                .pending_consensus_action_queue_bytes
                .load(Ordering::Acquire),
            pending[0].payload_cbor.len() + reserved
        );
        assert_eq!(runtime.memory_budget.used(), used);
    }
}
