use super::*;
use oasis7_consensus::replicated_execution_input::replicated_input_height;

impl PosNodeEngine {
    pub(super) fn discard_replicated_execution_inputs_through_height(
        &mut self,
        committed_height: u64,
    ) -> Result<(), NodeError> {
        let mut stale_action_ids = Vec::new();
        let mut stale_payload_bytes = 0usize;
        for (action_id, action) in &self.pending_consensus_actions {
            let decoded_input = replicated_input_height(action).map_err(
                |reason| NodeError::Consensus {
                    reason: format!(
                        "decode queued replicated execution input failed action_id={action_id}: {reason}"
                    ),
                },
            )?;
            if (action.action_id == REPLICATED_EXECUTION_INPUT_ACTION_ID
                || action.submitter_player_id == REPLICATED_EXECUTION_INPUT_SUBMITTER)
                && decoded_input.is_none()
            {
                return Err(NodeError::Consensus {
                    reason: format!(
                        "reserved replicated execution input identity is malformed action_id={action_id} submitter={}",
                        action.submitter_player_id
                    ),
                });
            }
            let Some(target_height) = decoded_input else {
                continue;
            };
            if target_height == 0 {
                return Err(NodeError::Consensus {
                    reason: format!(
                        "queued replicated execution input is not height-bound at committed height {}",
                        committed_height
                    ),
                });
            }
            if target_height <= committed_height {
                stale_action_ids.push(*action_id);
                stale_payload_bytes = stale_payload_bytes
                    .checked_add(action.payload_cbor.len())
                    .ok_or_else(|| NodeError::Consensus {
                        reason: "queued replicated execution input payload byte count overflow"
                            .to_string(),
                    })?;
            }
        }
        for action_id in stale_action_ids {
            self.pending_consensus_actions.remove(&action_id);
        }
        if stale_payload_bytes > 0 {
            release_action_payload_bytes(
                &self.pending_consensus_action_queue_bytes,
                stale_payload_bytes,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn stale_input_scan_keeps_future_original_and_releases_only_its_bytes_once() {
    use std::sync::atomic::Ordering;
    let config = NodeConfig::new("node-stale", "world-stale", NodeRole::Observer).unwrap();
    let mut engine = PosNodeEngine::new(&config).unwrap();
    let ordinary = NodeConsensusAction::from_payload(1, "player", vec![1, 2, 3]).unwrap();
    let input = NodeConsensusAction::from_payload(
        REPLICATED_EXECUTION_INPUT_ACTION_ID,
        REPLICATED_EXECUTION_INPUT_SUBMITTER,
        oasis7_consensus::replicated_execution_input::NodeReplicatedExecutionInputV1::new(
            "fixture",
            4,
            vec![17; 65536],
        )
        .encode()
        .unwrap(),
    )
    .unwrap();
    let pointer = input.payload_cbor.as_ptr();
    let bytes = input.payload_cbor.len() + ordinary.payload_cbor.len();
    engine
        .pending_consensus_action_queue_bytes
        .store(bytes, Ordering::Release);
    for action in [ordinary, input] {
        engine
            .pending_consensus_actions
            .insert(action.action_id, action);
    }
    engine
        .discard_replicated_execution_inputs_through_height(3)
        .unwrap();
    assert_eq!(
        engine.pending_consensus_actions[&REPLICATED_EXECUTION_INPUT_ACTION_ID]
            .payload_cbor
            .as_ptr(),
        pointer
    );
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        bytes
    );
    for height in [4, 5] {
        engine
            .discard_replicated_execution_inputs_through_height(height)
            .unwrap();
        assert_eq!(engine.pending_consensus_actions.len(), 1);
        assert_eq!(engine.pending_consensus_actions[&1].payload_cbor, [1, 2, 3]);
        assert_eq!(
            engine
                .pending_consensus_action_queue_bytes
                .load(Ordering::Acquire),
            3
        );
    }
}

impl PosNodeEngine {
    // dark: #8341 — qualify against the original ordered map before any drain.
    #[allow(dead_code)]
    pub(super) fn preflight_queued_input_height(
        &self,
    ) -> Result<Result<Option<u64>, String>, usize> {
        use oasis7_consensus::replicated_execution_input::validated_replicated_input_height_with_scratch;
        use oasis7_proto::memory_budget::MemoryClass;
        let scan = |scratch: &mut [u8]| {
            validated_replicated_input_height_with_scratch(
                self.pending_consensus_actions.values(),
                0,
                scratch,
            )
        };
        // Definite strings borrow the original. Only chunked data needs scratch.
        let bytes = match scan(&mut []) {
            Ok(result) => return Ok(result),
            Err(bytes) => bytes,
        };
        // Only one action can have the reserved ID in the ordered map.
        // The whole encoded entry bounds all concatenated string fragments.
        let _fee = self
            .action_merge_memory
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| bytes)?;
        let mut scratch = Vec::new();
        scratch.try_reserve_exact(bytes).map_err(|_| bytes)?;
        if scratch.capacity() != bytes {
            return Err(bytes);
        }
        scratch.resize(bytes, 0);
        scan(&mut scratch)
    }
}

#[cfg(test)]
#[test]
fn chunked_input_preflight_retries_without_draining_or_refunding_queue() {
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
    use std::sync::atomic::Ordering;
    let config = NodeConfig::new("node-scratch", "world-scratch", NodeRole::Observer).unwrap();
    let mut engine = PosNodeEngine::new(&config).unwrap();
    // Legacy array form, chunked kind, height 4, one payload byte.
    let raw = vec![0x84, 1, 0x7f, 0x61, b'a', 0x61, b'b', 0xff, 4, 0x81, 1];
    let bytes = raw.len();
    let action = NodeConsensusAction::from_payload(
        REPLICATED_EXECUTION_INPUT_ACTION_ID,
        REPLICATED_EXECUTION_INPUT_SUBMITTER,
        raw,
    )
    .unwrap();
    let pointer = action.payload_cbor.as_ptr();
    engine
        .pending_consensus_actions
        .insert(action.action_id, action);
    engine
        .pending_consensus_action_queue_bytes
        .store(bytes, Ordering::Release);
    engine.action_merge_memory = MemoryBudget::new(bytes, 0).unwrap();
    let held = engine
        .action_merge_memory
        .reserve(1, MemoryClass::Ordinary)
        .unwrap();
    assert_eq!(engine.preflight_queued_input_height(), Err(bytes));
    assert_eq!(engine.action_merge_memory.used(), 1);
    drop(held);
    assert_eq!(engine.preflight_queued_input_height(), Ok(Ok(Some(4))));
    assert_eq!(engine.action_merge_memory.used(), 0);
    assert_eq!(
        engine.pending_consensus_actions[&REPLICATED_EXECUTION_INPUT_ACTION_ID]
            .payload_cbor
            .as_ptr(),
        pointer
    );
    assert_eq!(
        engine
            .pending_consensus_action_queue_bytes
            .load(Ordering::Acquire),
        bytes
    );
}
