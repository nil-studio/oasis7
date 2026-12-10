use super::*;
use crate::consensus_support::release_action_payload_bytes;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicUsize;

pub(super) enum QueueIdStatus {
    New,
    Exact,
    Conflict,
}

pub(super) fn classify_queue_id<'a>(
    pending: impl Iterator<Item = &'a NodeConsensusAction>,
    action: &NodeConsensusAction,
) -> QueueIdStatus {
    let mut found_exact = false;
    for existing in pending.filter(|existing| existing.action_id == action.action_id) {
        if existing != action {
            return QueueIdStatus::Conflict;
        }
        found_exact = true;
    }
    if found_exact {
        QueueIdStatus::Exact
    } else {
        QueueIdStatus::New
    }
}

pub(super) fn reject_conflicting_queue_id(
    pending: &[NodeConsensusAction],
    action: &NodeConsensusAction,
) -> Result<bool, NodeError> {
    match classify_queue_id(pending.iter(), action) {
        QueueIdStatus::New => Ok(false),
        QueueIdStatus::Exact => Ok(true),
        QueueIdStatus::Conflict => Err(NodeError::Consensus {
            reason: format!(
                "conflicting BFT queued action for action_id={}",
                action.action_id
            ),
        }),
    }
}

// All fallible validation and proposal copies are complete before changing the
// queue. Exact duplicates were checked above, so keep the first original for
// each selected ID rather than replacing its payload allocation with a clone.
fn retain_selected_originals(
    pending: &mut Vec<NodeConsensusAction>,
    selected: &[NodeConsensusAction],
    mut ordered: Vec<usize>,
) {
    let mut selected = selected.iter().peekable();
    // Order was stable by (ID, original index). Retain the first original
    // for each selected ID, even when a later exact duplicate qualified.
    ordered.retain(|index| {
        if selected
            .peek()
            .is_some_and(|next| next.action_id == pending[*index].action_id)
        {
            let _ = selected.next();
            true
        } else {
            false
        }
    });
    ordered.sort_unstable();
    let mut keep = ordered.into_iter().peekable();
    let mut index = 0;
    pending.retain(|_| {
        let retain = keep.peek() == Some(&index);
        if retain {
            let _ = keep.next();
        }
        index += 1;
        retain
    });
    // IDs are unique after compaction. No stable-sort scratch is needed.
    pending.sort_unstable_by_key(|action| action.action_id);
}

fn ordered_local_indices(pending: &[NodeConsensusAction]) -> Result<Vec<usize>, NodeError> {
    let mut ordered = selection_buffer(pending.len())?;
    ordered.extend(0..pending.len());
    ordered.sort_unstable_by_key(|&index| (pending[index].action_id, index));
    for pair in ordered.windows(2) {
        let first = &pending[pair[0]];
        let second = &pending[pair[1]];
        if first.action_id == second.action_id && first != second {
            return Err(NodeError::Consensus {
                reason: format!(
                    "conflicting preexisting BFT queued actions for action_id={}",
                    first.action_id
                ),
            });
        }
    }
    Ok(ordered)
}

fn selection_buffer<T>(count: usize) -> Result<Vec<T>, NodeError> {
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(count)
        .map_err(|_| NodeError::Consensus {
            reason: "BFT local selection allocation refused".into(),
        })?;
    if buffer.capacity() != count {
        return Err(NodeError::Consensus {
            reason: "BFT local selection capacity differs from admission".into(),
        });
    }
    Ok(buffer)
}

impl NodeRuntime {
    /// Apply the selected profile's stateful admission before generic payload
    /// authentication and the legacy-only governance preflight.
    pub(super) fn validate_selected_consensus_payload(
        &self,
        payload: &[u8],
    ) -> Result<(), NodeError> {
        if self.bft_config.is_some() {
            self.validate_bft_payload_admission(payload)?;
        }
        if self.bft_v2_config.is_some() {
            self.validate_bft_v2_payload_admission(payload)?;
        }
        if self.bft_v3_config.is_some() {
            self.validate_bft_v3_payload_admission(payload)?;
        }
        let envelope = governance_auth::decode_authenticated_payload(&self.config, payload)?;
        // BFT V2 and V3 each perform stateful validation through their own
        // execution hook. The ordinary governance preflight uses a different
        // parent projection, so it is not applied to these profiles.
        if self.bft_v2_config.is_none() && self.bft_v3_config.is_none() {
            governance_auth::preflight(self, payload, &envelope)?;
        }
        Ok(())
    }

    pub(crate) fn validate_bft_payload_admission(&self, payload: &[u8]) -> Result<(), NodeError> {
        let hook = self
            .execution_hook
            .as_ref()
            .ok_or_else(|| NodeError::Consensus {
                reason: "BFT action admission requires an execution hook".into(),
            })?;
        hook.lock()
            .map_err(|_| NodeError::Consensus {
                reason: "BFT execution hook lock poisoned".into(),
            })?
            .validate_bft_action_payload(payload)
            .map_err(|reason| NodeError::Consensus { reason })
    }

    pub(crate) fn validate_bft_pending_admission(&self) -> Result<(), NodeError> {
        let pending = self
            .pending_consensus_actions
            .lock()
            .map_err(|_| NodeError::Consensus {
                reason: "BFT pending action queue lock poisoned".into(),
            })?;
        let mut by_id = BTreeMap::<u64, &NodeConsensusAction>::new();
        for action in pending.iter() {
            if let Some(previous) = by_id.get(&action.action_id) {
                if *previous != action {
                    return Err(NodeError::Consensus {
                        reason: format!(
                            "conflicting preexisting BFT queued actions for action_id={}",
                            action.action_id
                        ),
                    });
                }
                continue;
            }
            by_id.insert(action.action_id, action);
            self.validate_bft_payload_admission(&action.payload_cbor)?;
        }
        Ok(())
    }

    pub(crate) fn canonicalize_bft_local_actions(
        pending: &mut Vec<NodeConsensusAction>,
        pending_bytes: &AtomicUsize,
        hook: &dyn NodeExecutionHook,
    ) -> Result<(Vec<NodeConsensusAction>, Vec<u64>), NodeError> {
        let ordered = ordered_local_indices(pending)?;

        let mut selected = selection_buffer(ordered.len())?;
        let mut rejected = selection_buffer(ordered.len())?;
        let mut released_bytes = 0usize;
        let mut highwater = BTreeMap::<String, u64>::new();
        for &index in &ordered {
            let action = &pending[index];
            if selected
                .last()
                .is_some_and(|previous: &NodeConsensusAction| {
                    previous.action_id == action.action_id
                })
            {
                released_bytes = released_bytes
                    .checked_add(action.payload_cbor.len())
                    .ok_or_else(|| NodeError::Consensus {
                        reason: "BFT local action byte accounting overflow".into(),
                    })?;
                continue;
            }
            if crate::node_runtime_core::retain_governance_action_for_proposal(
                action,
                Some(hook),
                &mut highwater,
            ) {
                selected.push((*action).clone());
            } else {
                released_bytes = released_bytes
                    .checked_add(action.payload_cbor.len())
                    .ok_or_else(|| NodeError::Consensus {
                        reason: "BFT local action byte accounting overflow".into(),
                    })?;
                rejected.push(action.action_id);
            }
        }
        retain_selected_originals(pending, &selected, ordered);
        release_action_payload_bytes(pending_bytes, released_bytes);
        Ok((selected, rejected))
    }

    pub(crate) fn canonicalize_bft_v2_local_actions(
        pending: &mut Vec<NodeConsensusAction>,
        pending_bytes: &AtomicUsize,
        hook: &mut dyn NodeExecutionHook,
        schedule: &oasis7_consensus::tendermint_v2::BftHeightProposerScheduleV2,
    ) -> Result<(Vec<NodeConsensusAction>, Vec<u64>), NodeError> {
        let ordered = ordered_local_indices(pending)?;

        // Check the cursor even when the queue is empty. Candidate-by-candidate
        // validation below may discard a stale action, but must not disguise a
        // broken execution cursor as an empty proposal.
        hook.validate_bft_v2_action_batch(schedule, &[])
            .map_err(|reason| NodeError::Consensus { reason })?;

        let mut selected = selection_buffer(ordered.len())?;
        let mut rejected = selection_buffer(ordered.len())?;
        let mut released_bytes = 0usize;
        for &index in &ordered {
            let action = &pending[index];
            if selected
                .last()
                .is_some_and(|previous: &NodeConsensusAction| {
                    previous.action_id == action.action_id
                })
            {
                released_bytes = released_bytes
                    .checked_add(action.payload_cbor.len())
                    .ok_or_else(|| NodeError::Consensus {
                        reason: "BFT V2 local action byte accounting overflow".into(),
                    })?;
                continue;
            }

            selected.push((*action).clone());
            if hook
                .validate_bft_v2_action_batch(schedule, &selected)
                .is_err()
            {
                drop(selected.pop());
                released_bytes = released_bytes
                    .checked_add(action.payload_cbor.len())
                    .ok_or_else(|| NodeError::Consensus {
                        reason: "BFT V2 local action byte accounting overflow".into(),
                    })?;
                rejected.push(action.action_id);
            }
        }
        retain_selected_originals(pending, &selected, ordered);
        release_action_payload_bytes(pending_bytes, released_bytes);
        Ok((selected, rejected))
    }

    pub(crate) fn validate_bft_proposal_actions_with_execution_hook(
        config: &NodeConfig,
        execution_hook: &mut dyn NodeExecutionHook,
        actions: &[NodeConsensusAction],
        height: u64,
    ) -> Result<(), NodeError> {
        if actions.len() > config.max_engine_pending_consensus_actions {
            return Err(NodeError::Consensus {
                reason: "BFT proposal has more actions than the configured consensus bound".into(),
            });
        }
        for action in actions {
            action.validate().map_err(|error| NodeError::Consensus {
                reason: error.reason,
            })?;
            if action.payload_cbor.len() > config.max_consensus_action_payload_bytes {
                return Err(NodeError::Consensus {
                    reason: format!(
                        "BFT action payload exceeds configured limit action_id={} bytes={} limit={}",
                        action.action_id,
                        action.payload_cbor.len(),
                        config.max_consensus_action_payload_bytes
                    ),
                });
            }
            let envelope = governance_auth::decode_authenticated_payload(
                config,
                action.payload_cbor.as_slice(),
            )?;
            execution_hook
                .validate_bft_action_payload(action.payload_cbor.as_slice())
                .map_err(|reason| NodeError::Consensus { reason })?;
            governance_auth::preflight_with_execution_hook(
                execution_hook,
                action.payload_cbor.as_slice(),
                &envelope,
            )?;
        }
        validate_replicated_execution_input_actions(actions, height)
            .map_err(|reason| NodeError::Consensus { reason })?;
        validate_consensus_action_root(&compute_consensus_action_root(actions)?, actions)?;
        Ok(())
    }
}
