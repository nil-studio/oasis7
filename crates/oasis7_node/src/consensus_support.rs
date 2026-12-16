use super::*;
use oasis7_proto::memory_budget::{
    MemoryBudget, MemoryClass, MemoryReservation, requested_btree_bytes,
};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Physical requested clone capacity, excluding the source allocations and
/// other selection scratch. Shared by all three BFT proposal owners.
pub(super) fn proposal_action_copy_layout(actions: &[NodeConsensusAction]) -> Option<usize> {
    proposal_action_copy_layout_from_iter(actions.iter())
}

pub(super) fn proposal_action_copy_layout_from_iter<'a>(
    mut actions: impl ExactSizeIterator<Item = &'a NodeConsensusAction>,
) -> Option<usize> {
    let backing = std::mem::size_of::<NodeConsensusAction>().checked_mul(actions.len())?;
    actions.try_fold(backing, |total, action| {
        total
            .checked_add(action.payload_cbor.len())?
            .checked_add(action.payload_hash.len())?
            .checked_add(action.submitter_player_id.len())
    })
}

pub(super) fn reserve_proposal_action_copies(
    memory: &oasis7_proto::memory_budget::MemoryBudget,
    actions: &[NodeConsensusAction],
) -> Result<Option<oasis7_proto::memory_budget::MemoryReservation>, NodeError> {
    let bytes = proposal_action_copy_layout(actions).ok_or_else(|| NodeError::Consensus {
        reason: "BFT proposal copy layout overflow".into(),
    })?;
    // Capacity is transient backpressure, not a consensus or layout fault.
    Ok(memory
        .reserve(bytes, oasis7_proto::memory_budget::MemoryClass::Ordinary)
        .ok())
}

/// V1/V2 keep one ordered index and one rejected-ID vector while
/// constructing the admitted proposal copy. Index sorting is in place.
pub(super) fn local_bft_selection_layout(actions: &[NodeConsensusAction]) -> Option<usize> {
    let scratch = actions
        .len()
        .checked_mul(std::mem::size_of::<usize>() + std::mem::size_of::<u64>())?;
    proposal_action_copy_layout(actions)?.checked_add(scratch)
}

pub(super) fn reserve_local_bft_selection(
    memory: &oasis7_proto::memory_budget::MemoryBudget,
    actions: &[NodeConsensusAction],
) -> Result<Option<oasis7_proto::memory_budget::MemoryReservation>, NodeError> {
    let bytes = local_bft_selection_layout(actions).ok_or_else(|| NodeError::Consensus {
        reason: "BFT local selection layout overflow".into(),
    })?;
    Ok(memory
        .reserve(bytes, oasis7_proto::memory_budget::MemoryClass::Ordinary)
        .ok())
}

pub(super) fn selection_buffer<T>(count: usize) -> Result<Vec<T>, NodeError> {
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

/// Stable ID order using one explicitly admitted index vector.
pub(super) fn stable_action_order(
    pending: &[NodeConsensusAction],
) -> Result<Vec<usize>, NodeError> {
    let mut ordered = selection_buffer(pending.len())?;
    ordered.extend(0..pending.len());
    ordered.sort_unstable_by_key(|&index| (pending[index].action_id, index));
    Ok(ordered)
}

/// Reorder the original values by permutation cycles, without copying their
/// children or allocating another sort buffer. Equal IDs preserve their order.
pub(super) fn apply_stable_action_order(
    pending: &mut [NodeConsensusAction],
    mut ordered: Vec<usize>,
) {
    for start in 0..ordered.len() {
        let mut current = start;
        while ordered[current] != start {
            let next = ordered[current];
            pending.swap(current, next);
            ordered[current] = current;
            current = next;
        }
        ordered[current] = current;
    }
}

pub(super) fn node_pos_error(err: NodePosError) -> NodeError {
    NodeError::Consensus { reason: err.reason }
}

pub(super) fn node_consensus_error(err: NodeConsensusError) -> NodeError {
    NodeError::Consensus { reason: err.reason }
}

pub(super) fn checked_consensus_successor(
    value: u64,
    field: &str,
    context: &str,
) -> Result<u64, NodeError> {
    value.checked_add(1).ok_or_else(|| NodeError::Consensus {
        reason: format!("{field} overflow while {context}: current={value}"),
    })
}

pub(super) fn checked_replication_successor(
    value: u64,
    field: &str,
    context: &str,
) -> Result<u64, NodeError> {
    value.checked_add(1).ok_or_else(|| NodeError::Replication {
        reason: format!("{field} overflow while {context}: current={value}"),
    })
}

/// Compare a BFT action batch with its exact CBOR encoding without retaining a second batch.
/// A mismatch is sticky, but keep serializing so codec errors still take precedence.
pub fn matches_bft_action_encoding(
    actions: &[NodeConsensusAction],
    bytes: &[u8],
) -> Result<bool, String> {
    struct Compare<'a>(Option<&'a [u8]>);

    impl std::io::Write for Compare<'_> {
        fn write(&mut self, chunk: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.and_then(|rest| rest.strip_prefix(chunk));
            Ok(chunk.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut compare = Compare(Some(bytes));
    serde_cbor::to_writer(&mut compare, &actions).map_err(|error| error.to_string())?;
    Ok(matches!(compare.0, Some([])))
}

pub fn compute_consensus_action_root(actions: &[NodeConsensusAction]) -> Result<String, NodeError> {
    core_compute_consensus_action_root(actions).map_err(node_consensus_error)
}

pub(super) struct QueuedMergeInput {
    pub(super) actions: Vec<NodeConsensusAction>,
    pub(super) index_fee: Option<MemoryReservation>,
}

pub(super) fn merge_pending_consensus_actions_with_budget(
    pending: &mut BTreeMap<u64, NodeConsensusAction>,
    mut incoming: QueuedMergeInput,
    max_pending_actions: usize,
    queue_bytes: &AtomicUsize,
    max_queue_bytes: usize,
    incoming_already_reserved: bool,
    memory: &oasis7_proto::memory_budget::MemoryBudget,
) -> Result<(), NodeError> {
    let reservation = if incoming_already_reserved {
        IncomingReservation::ReleaseOnError
    } else {
        IncomingReservation::Unreserved
    };
    merge_pending_consensus_actions(
        pending,
        &mut incoming.actions,
        max_pending_actions,
        queue_bytes,
        max_queue_bytes,
        reservation,
        (memory, incoming.index_fee.as_ref()),
    )
}

pub(super) fn merge_rejected_consensus_actions_with_budget(
    pending: &mut BTreeMap<u64, NodeConsensusAction>,
    incoming: &mut Vec<NodeConsensusAction>,
    max_pending_actions: usize,
    queue_bytes: &AtomicUsize,
    max_queue_bytes: usize,
    incoming_already_reserved: bool,
    memory: &oasis7_proto::memory_budget::MemoryBudget,
) -> Result<(), NodeError> {
    // The pending proposal remains the authoritative owner until the
    // requeue succeeds. Never release its reservation on a failed merge.
    let reservation = if incoming_already_reserved {
        IncomingReservation::RetainOnError
    } else {
        IncomingReservation::Unreserved
    };
    merge_pending_consensus_actions(
        pending,
        incoming,
        max_pending_actions,
        queue_bytes,
        max_queue_bytes,
        reservation,
        (memory, None),
    )
}

#[derive(Clone, Copy)]
enum IncomingReservation {
    Unreserved,
    ReleaseOnError,
    RetainOnError,
}

fn merge_pending_consensus_actions(
    pending: &mut BTreeMap<u64, NodeConsensusAction>,
    incoming: &mut Vec<NodeConsensusAction>,
    max_pending_actions: usize,
    queue_bytes: &AtomicUsize,
    max_queue_bytes: usize,
    reservation: IncomingReservation,
    (memory, preadmitted): (&MemoryBudget, Option<&MemoryReservation>),
) -> Result<(), NodeError> {
    let incoming_already_reserved = !matches!(reservation, IncomingReservation::Unreserved);
    let release_on_error = matches!(reservation, IncomingReservation::ReleaseOnError);
    let max_pending_actions = max_pending_actions.max(1);
    if incoming.is_empty() {
        return Ok(());
    }

    let mut incoming_bytes = 0usize;
    for action in incoming.iter() {
        incoming_bytes = match incoming_bytes.checked_add(action.payload_cbor.len()) {
            Some(total) => total,
            None => {
                if release_on_error {
                    release_action_payload_bytes(queue_bytes, usize::MAX);
                }
                return Err(NodeError::Consensus {
                    reason: "pending consensus action payload byte count overflow".to_string(),
                });
            }
        };
    }

    // Admit the temporary index before allocating. The original retained
    // engine map and its child owners remain a separate migration.
    // A transferred fee may also cover the partial batch Vec. Borrow it
    // from the outer owner, so errors cannot refund before that Vec drops.
    let local_fee = if preadmitted.is_none() {
        admit_merge_index(memory, incoming.len())
    } else {
        None
    };
    let index_fee = preadmitted.or(local_fee.as_ref()).filter(|fee| {
        requested_btree_bytes::<u64, &NodeConsensusAction>(incoming.len())
            .is_some_and(|bytes| fee.uses_budget(memory) && fee.bytes() >= bytes)
    });
    if index_fee.is_none() {
        if release_on_error {
            release_action_payload_bytes(queue_bytes, incoming_bytes);
        }
        return Err(NodeError::Consensus {
            reason: "pending consensus action merge index memory budget exhausted".into(),
        });
    }
    // Borrow the original actions instead of allocating duplicate identity
    // strings. The fee outlives this index on every return path.
    let mut unique_incoming = BTreeMap::<u64, &NodeConsensusAction>::new();
    for action in incoming.iter() {
        if let Err(err) = action.validate() {
            if release_on_error {
                release_action_payload_bytes(queue_bytes, incoming_bytes);
            }
            return Err(node_consensus_error(err));
        }
        match unique_incoming.get(&action.action_id) {
            Some(existing)
                if existing.payload_hash == action.payload_hash
                    && existing.submitter_player_id == action.submitter_player_id => {}
            Some(_) => {
                if release_on_error {
                    release_action_payload_bytes(queue_bytes, incoming_bytes);
                }
                return Err(NodeError::Consensus {
                    reason: format!(
                        "conflicting consensus action payload for action_id={}",
                        action.action_id
                    ),
                });
            }
            None => {
                unique_incoming.insert(action.action_id, action);
            }
        }
    }

    for action in incoming.iter() {
        if let Some(existing) = pending.get(&action.action_id) {
            if existing.payload_hash != action.payload_hash {
                if release_on_error {
                    release_action_payload_bytes(queue_bytes, incoming_bytes);
                }
                return Err(NodeError::Consensus {
                    reason: format!(
                        "conflicting consensus action payload for action_id={}",
                        action.action_id
                    ),
                });
            }
            if existing.submitter_player_id != action.submitter_player_id {
                if release_on_error {
                    release_action_payload_bytes(queue_bytes, incoming_bytes);
                }
                return Err(NodeError::Consensus {
                    reason: format!(
                        "conflicting consensus action submitter for action_id={}",
                        action.action_id
                    ),
                });
            }
        }
    }

    let unique_new_actions = unique_incoming
        .keys()
        .filter(|action_id| !pending.contains_key(action_id))
        .count();
    let projected = match pending.len().checked_add(unique_new_actions) {
        Some(projected) => projected,
        None => {
            if release_on_error {
                release_action_payload_bytes(queue_bytes, incoming_bytes);
            }
            return Err(NodeError::Consensus {
                reason: "pending consensus action projected length overflow".to_string(),
            });
        }
    };
    if projected > max_pending_actions {
        if release_on_error {
            release_action_payload_bytes(queue_bytes, incoming_bytes);
        }
        return Err(NodeError::Consensus {
            reason: format!(
                "pending consensus action engine buffer saturated: current={} incoming_unique={} limit={}",
                pending.len(),
                unique_new_actions,
                max_pending_actions
            ),
        });
    }

    let unique_new_bytes = match unique_incoming
        .iter()
        .filter(|(action_id, _)| !pending.contains_key(action_id))
        .try_fold(0usize, |total, (_, action)| {
            total.checked_add(action.payload_cbor.len())
        }) {
        Some(bytes) => bytes,
        None => {
            if release_on_error {
                release_action_payload_bytes(queue_bytes, incoming_bytes);
            }
            return Err(NodeError::Consensus {
                reason: "pending consensus action unique payload byte count overflow".to_string(),
            });
        }
    };
    if incoming_already_reserved {
        let current = queue_bytes.load(Ordering::Acquire);
        if current < incoming_bytes || current > max_queue_bytes {
            if release_on_error {
                release_action_payload_bytes(queue_bytes, incoming_bytes);
            }
            return Err(NodeError::Consensus {
                reason: format!(
                    "pending consensus action queue byte reservation invalid: current={} incoming={} limit={}",
                    current, incoming_bytes, max_queue_bytes
                ),
            });
        }
    } else {
        reserve_action_payload_bytes(queue_bytes, max_queue_bytes, unique_new_bytes)?;
    }

    drop(unique_incoming);
    drop(local_fee);
    for action in std::mem::take(incoming) {
        pending.entry(action.action_id).or_insert(action);
    }
    if incoming_already_reserved {
        release_action_payload_bytes(queue_bytes, incoming_bytes.saturating_sub(unique_new_bytes));
    }
    Ok(())
}

pub(super) fn reserve_action_payload_bytes(
    queue_bytes: &AtomicUsize,
    max_queue_bytes: usize,
    additional_bytes: usize,
) -> Result<(), NodeError> {
    if additional_bytes == 0 {
        return Ok(());
    }
    let mut current = queue_bytes.load(Ordering::Acquire);
    loop {
        let projected =
            current
                .checked_add(additional_bytes)
                .ok_or_else(|| NodeError::Consensus {
                    reason: "pending consensus action queue byte count overflow".to_string(),
                })?;
        if projected > max_queue_bytes {
            return Err(NodeError::Consensus {
                reason: format!(
                    "pending consensus action queue byte budget exceeded: current={} incoming={} limit={}",
                    current, additional_bytes, max_queue_bytes
                ),
            });
        }
        match queue_bytes.compare_exchange(current, projected, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => return Ok(()),
            Err(observed) => current = observed,
        }
    }
}

pub(super) fn release_action_payload_bytes(queue_bytes: &AtomicUsize, released_bytes: usize) {
    if released_bytes == 0 {
        return;
    }
    let mut current = queue_bytes.load(Ordering::Acquire);
    loop {
        let next = current.saturating_sub(released_bytes);
        match queue_bytes.compare_exchange(current, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return,
            Err(observed) => current = observed,
        }
    }
}

fn admit_merge_index(memory: &MemoryBudget, count: usize) -> Option<MemoryReservation> {
    let bytes = requested_btree_bytes::<u64, &NodeConsensusAction>(count)?;
    memory.reserve(bytes, MemoryClass::Ordinary).ok()
}

pub(super) fn dequeue_pending_consensus_actions(
    pending: &mut Vec<NodeConsensusAction>,
    capacity: usize,
    memory: &MemoryBudget,
) -> QueuedMergeInput {
    let count = capacity.min(pending.len());
    let empty = || QueuedMergeInput {
        actions: Vec::new(),
        index_fee: None,
    };
    if count == 0 {
        return empty();
    }
    // Full handoff reuses existing backing. A partial handoff needs a new
    // Vec in addition to the merge index; admit both before any movement.
    let partial = count < pending.len();
    let scratch = requested_btree_bytes::<u64, &NodeConsensusAction>(count).and_then(|index| {
        if partial {
            count
                .checked_mul(std::mem::size_of::<NodeConsensusAction>())
                .and_then(|batch| index.checked_add(batch))
        } else {
            Some(index)
        }
    });
    let Some(index_fee) =
        scratch.and_then(|bytes| memory.reserve(bytes, MemoryClass::Ordinary).ok())
    else {
        return empty();
    };
    let actions = if partial {
        let Ok(mut batch) = selection_buffer(count) else {
            return empty();
        };
        batch.extend(pending.drain(..count));
        batch
    } else {
        std::mem::take(pending)
    };
    QueuedMergeInput {
        actions,
        index_fee: Some(index_fee),
    }
}

pub(super) fn drain_ordered_consensus_actions(
    pending: &mut BTreeMap<u64, NodeConsensusAction>,
) -> Vec<NodeConsensusAction> {
    core_drain_ordered_consensus_actions(pending)
}

pub(super) fn validate_consensus_action_root(
    action_root: &str,
    actions: &[NodeConsensusAction],
) -> Result<(), NodeError> {
    core_validate_consensus_action_root(action_root, actions).map_err(node_consensus_error)
}

pub(super) fn sign_commit_message(
    message: &mut GossipCommitMessage,
    signer: &NodeConsensusMessageSigner,
) -> Result<(), NodeError> {
    core_sign_commit_message(message, signer).map_err(node_consensus_error)
}

pub(super) fn sign_proposal_message(
    message: &mut GossipProposalMessage,
    signer: &NodeConsensusMessageSigner,
) -> Result<(), NodeError> {
    core_sign_proposal_message(message, signer).map_err(node_consensus_error)
}

pub(super) fn sign_attestation_message(
    message: &mut GossipAttestationMessage,
    signer: &NodeConsensusMessageSigner,
) -> Result<(), NodeError> {
    core_sign_attestation_message(message, signer).map_err(node_consensus_error)
}

pub(super) fn verify_commit_message_signature(
    message: &GossipCommitMessage,
    enforce: bool,
) -> Result<(), NodeError> {
    core_verify_commit_message_signature(message, enforce).map_err(node_consensus_error)
}

pub(super) fn verify_proposal_message_signature(
    message: &GossipProposalMessage,
    enforce: bool,
) -> Result<(), NodeError> {
    core_verify_proposal_message_signature(message, enforce).map_err(node_consensus_error)
}

pub(super) fn verify_attestation_message_signature(
    message: &GossipAttestationMessage,
    enforce: bool,
) -> Result<(), NodeError> {
    core_verify_attestation_message_signature(message, enforce).map_err(node_consensus_error)
}
