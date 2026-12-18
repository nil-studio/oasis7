//! Exact canonical CBOR admission and prefix accounting, without payload copies.
use super::error;
use crate::{NodeConsensusAction, NodeError};
use oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1 as MAX_BYTES;
use oasis7_consensus::formal_bft_payload_v3::BFT_PRIVATE_ACTIONS_MAX_COUNT_V3;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
struct Counter(usize);
impl std::io::Write for Counter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_add(b.len())
            .filter(|n| *n <= MAX_BYTES)
            .ok_or_else(|| std::io::Error::other("wire-3 action byte capacity"))?;
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn item_bytes(action: &NodeConsensusAction) -> Result<usize, NodeError> {
    if action.payload_cbor.len() > MAX_BYTES {
        return Err(error("wire-3 single action exceeds batch capacity"));
    }
    let mut count = Counter(0);
    serde_cbor::to_writer(&mut count, action)
        .map_err(|_| error("wire-3 single action exceeds batch capacity"))?;
    Ok(count.0)
}
fn array_header(count: usize) -> usize {
    match count as u64 {
        0..=23 => 1,
        24..=255 => 2,
        256..=65535 => 3,
        65536..=4294967295 => 5,
        _ => 9,
    }
}
pub(super) fn validate_single_action(action: &NodeConsensusAction) -> Result<(), NodeError> {
    if item_bytes(action)?
        .checked_add(array_header(1))
        .is_none_or(|n| n > MAX_BYTES)
    {
        return Err(error("wire-3 single action exceeds batch capacity"));
    }
    Ok(())
}
pub(crate) fn prefix_layout<'a>(
    mut actions: impl Iterator<Item = &'a NodeConsensusAction> + Clone,
    engine_limit: usize,
) -> Result<(usize, usize), NodeError> {
    let (count, size) = prefix_layout_by(actions.clone(), engine_limit, item_bytes, || {
        error("wire-3 batch size overflow")
    })?;
    if count == 0
        && let Some(first) = actions.next()
    {
        validate_single_action(first)?;
    }
    Ok((count, size))
}

// Share array header transitions and the first non-fitting item rule.
// The paid owner supplies a cancellable size pass.
pub(crate) fn prefix_layout_by<'a, E>(
    actions: impl Iterator<Item = &'a NodeConsensusAction>,
    engine_limit: usize,
    mut measure: impl FnMut(&NodeConsensusAction) -> Result<usize, E>,
    overflow: impl Fn() -> E,
) -> Result<(usize, usize), E> {
    let mut count = 0usize;
    let mut bytes = 0usize;
    for action in actions.take(engine_limit.min(BFT_PRIVATE_ACTIONS_MAX_COUNT_V3)) {
        let size = measure(action)?;
        let total = bytes.checked_add(size).ok_or_else(&overflow)?;
        if total
            .checked_add(array_header(count + 1))
            .is_none_or(|n| n > MAX_BYTES)
        {
            break;
        }
        bytes = total;
        count += 1;
    }
    Ok((count, bytes + array_header(count)))
}
#[cfg(test)]
fn select_prefix(
    mut actions: Vec<NodeConsensusAction>,
    engine_limit: usize,
) -> Result<Vec<NodeConsensusAction>, NodeError> {
    actions.sort_by_key(|a| a.action_id);
    let (count, _) = prefix_layout(actions.iter(), engine_limit)?;
    actions.truncate(count);
    Ok(actions)
}
// The batch's data drops before its fee, including on the rejection path.
/// Node-owned proposal copy. Hooks borrow the exact originals and their
/// accounting pool for synchronous validation. No wire representation.
pub struct NodeBftPaidProposalV3 {
    actions: Vec<NodeConsensusAction>,
    fee: MemoryReservation,
    memory: MemoryBudget,
}

pub(super) enum LocalCandidate {
    Owned(crate::NodeBftPrivateCandidateV3),
    Paid(
        oasis7_proto::memory_budget::ReservedValue<crate::NodeBftPrivateCandidateV3>,
        NodeBftPaidProposalV3,
    ),
}

impl NodeBftPaidProposalV3 {
    pub fn actions(&self) -> &[NodeConsensusAction] {
        &self.actions
    }

    pub fn memory(&self) -> &MemoryBudget {
        &self.memory
    }

    pub fn reserved_bytes(&self) -> usize {
        self.fee.bytes()
    }

    pub(super) fn build_candidate(
        self,
        hook: &mut dyn crate::NodeExecutionHook,
        schedule: &oasis7_consensus::tendermint_v3::BftHeaderHeightScheduleV3,
        expected: &crate::NodeBftExecutionContextV3,
    ) -> Result<LocalCandidate, NodeError> {
        hook.validate_bft_v3_paid_proposal(schedule, &self)
            .map_err(|_| error("wire-3 queued parent-policy admission rejected"))?;
        if let Some(result) = hook.try_build_bft_v3_paid_candidate(expected, &self) {
            let candidate =
                result.map_err(|_| error("wire-3 paid candidate construction failed"))?;
            if !candidate.uses_budget(&self.memory)
                || candidate.reserved_bytes() < candidate.actions_cbor.capacity()
            {
                return Err(error("wire-3 candidate output charge mismatch"));
            }
            return Ok(LocalCandidate::Paid(candidate, self));
        }
        let _fee = self.fee;
        let actions = self.actions;
        // This is a synchronous local copy. If a hook retains anything beyond
        // this call, its own owner must admit that separate allocation.
        hook.build_bft_v3_candidate(crate::NodeBftBuildContextV3 {
            execution: expected.clone(),
            actions,
        })
        .map(LocalCandidate::Owned)
        .map_err(|_| error("wire-3 candidate construction failed"))
    }
}

fn clone_layout<'a>(
    actions: impl ExactSizeIterator<Item = &'a NodeConsensusAction>,
) -> Result<usize, NodeError> {
    crate::consensus_support::proposal_action_copy_layout_from_iter(actions)
        .ok_or_else(|| error("wire-3 proposal copy layout overflow"))
}

fn clone_paid_prefix<'a>(
    original: impl ExactSizeIterator<Item = &'a NodeConsensusAction> + Clone,
    memory: &MemoryBudget,
) -> Result<Option<NodeBftPaidProposalV3>, NodeError> {
    let Ok(fee) = memory.reserve(clone_layout(original.clone())?, MemoryClass::Ordinary) else {
        return Ok(None);
    };
    let mut actions = Vec::new();
    actions
        .try_reserve_exact(original.len())
        .map_err(|_| error("wire-3 proposal copy allocation"))?;
    if actions.capacity() != original.len() {
        return Err(error("wire-3 proposal copy backing capacity"));
    }
    for original in original {
        // Pinned Rust Vec/String clone requests exactly the used lengths.
        let copied = original.clone();
        if copied.payload_cbor.capacity() != original.payload_cbor.len()
            || copied.payload_hash.capacity() != original.payload_hash.len()
            || copied.submitter_player_id.capacity() != original.submitter_player_id.len()
        {
            return Err(error("wire-3 proposal copy child capacity"));
        }
        actions.push(copied);
    }
    Ok(Some(NodeBftPaidProposalV3 {
        actions,
        fee,
        memory: memory.clone(),
    }))
}

// Count and copy the same borrowed prefix, with no intermediate bare vector.
fn select_borrowed_paid_prefix<'a>(
    original: impl ExactSizeIterator<Item = &'a NodeConsensusAction> + Clone,
    engine_limit: usize,
    memory: &MemoryBudget,
) -> Result<Option<NodeBftPaidProposalV3>, NodeError> {
    let (count, _) = prefix_layout(original.clone(), engine_limit)?;
    clone_paid_prefix(original.take(count), memory)
}

#[cfg(test)]
pub(crate) fn assert_retained_window_selection<'a>(
    originals: impl ExactSizeIterator<Item = &'a NodeConsensusAction> + Clone,
    memory: &MemoryBudget,
) -> oasis7_proto::memory_budget::ReservedValue<Vec<NodeConsensusAction>> {
    let baseline = memory.used();
    let selected = select_borrowed_paid_prefix(originals.clone(), 2, memory)
        .unwrap()
        .expect("two actions fit alongside the full retained window");
    assert_eq!(selected.actions.len(), 2);
    let expected = clone_layout(originals.clone().take(2)).unwrap();
    assert_eq!(memory.used(), baseline + expected);
    for (copy, original) in selected.actions.iter().zip(originals.clone()) {
        assert_eq!(copy, original);
        assert_ne!(copy.payload_cbor.as_ptr(), original.payload_cbor.as_ptr());
    }
    selected.fee.retain(selected.actions)
}

/// Select from the live queue immediately before constructing a new proposal.
pub(super) fn select_current_paid(
    pending: &mut Vec<NodeConsensusAction>,
    pending_bytes: &std::sync::atomic::AtomicUsize,
    context: &crate::NodeBftExecutionContextV3,
    engine_limit: usize,
    memory: &MemoryBudget,
) -> Result<Option<NodeBftPaidProposalV3>, NodeError> {
    {
        let bytes = pending
            .len()
            .checked_mul(std::mem::size_of::<usize>())
            .ok_or_else(|| error("wire-3 ordering workspace overflow"))?;
        let Ok(_ordering_fee) = memory.reserve(bytes, MemoryClass::Ordinary) else {
            return Ok(None);
        };
        let ordered = crate::consensus_support::stable_action_order(pending)?;
        crate::consensus_support::apply_stable_action_order(pending, ordered);
    }
    let mut highwater = std::collections::BTreeMap::new();
    let mut released = 0usize;
    pending.retain(|action| {
        let keep =
            crate::node_runtime_core::retain_for_bft_v3_parent(action, context, &mut highwater);
        if !keep {
            released = released.saturating_add(action.payload_cbor.len());
        }
        keep
    });
    // Another submitter may already own a reservation while waiting for this
    // queue lock. Release only removed payloads, preserving that reservation.
    crate::consensus_support::release_action_payload_bytes(pending_bytes, released);
    select_borrowed_paid_prefix(pending.iter(), engine_limit, memory)
}

// Existing selection regressions exercise the same live selector. The test
// seam makes an independent assertion copy while the charged value is live.
#[cfg(test)]
fn select_current(
    pending: &mut Vec<NodeConsensusAction>,
    pending_bytes: &std::sync::atomic::AtomicUsize,
    context: &crate::NodeBftExecutionContextV3,
    engine_limit: usize,
) -> Result<Vec<NodeConsensusAction>, NodeError> {
    let memory = MemoryBudget::new(usize::MAX, 0).unwrap();
    let paid = select_current_paid(pending, pending_bytes, context, engine_limit, &memory)?
        .expect("unbounded test pool");
    Ok(paid.actions.clone())
}
#[cfg(test)]
#[path = "node_bft_v3_governance_queue_tests.rs"]
mod governance_queue_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_consensus::formal_bft_payload_v3::decode_private_actions_v3;
    fn action(id: u64, n: usize) -> NodeConsensusAction {
        NodeConsensusAction::from_payload(id, "test", vec![0; n]).unwrap()
    }
    #[test]
    fn proposal_copy_admits_exact_capacity_and_shared_pool_contention() {
        let mut original = vec![action(1, 32), action(2, 48)];
        original[0].payload_cbor.reserve(128);
        original[0].submitter_player_id.reserve(128);
        let n = clone_layout(original.iter()).unwrap();
        let pool = MemoryBudget::new(n + 7, 0).unwrap();
        let occupied = pool.reserve(7, MemoryClass::Ordinary).unwrap();
        let runtime = crate::NodeRuntime::new_with_memory_budget(
            crate::NodeConfig::new("node", "world", crate::NodeRole::Observer).unwrap(),
            pool.clone(),
        );
        assert!(runtime.memory_budget.same_pool(&pool));
        let paid = clone_paid_prefix(original.iter(), &runtime.memory_budget)
            .unwrap()
            .unwrap();
        assert_eq!(pool.used(), n + 7);
        assert_eq!(paid.actions, original);
        assert_eq!(paid.reserved_bytes(), n);
        assert!(paid.memory().same_pool(&pool));
        assert_eq!(paid.actions().as_ptr(), paid.actions.as_ptr());
        assert!(paid.memory().reserve(1, MemoryClass::Ordinary).is_err());
        assert_eq!(pool.used(), n + 7);
        assert_ne!(
            paid.actions[0].payload_cbor.as_ptr(),
            original[0].payload_cbor.as_ptr()
        );
        assert!(clone_paid_prefix(original.iter(), &pool).unwrap().is_none());
        drop(paid);
        assert_eq!(pool.used(), 7);
        let extra = pool.reserve(1, MemoryClass::Ordinary).unwrap();
        assert!(clone_paid_prefix(original.iter(), &pool).unwrap().is_none());
        assert_eq!(pool.used(), 8);
        drop(extra);
        drop(occupied);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn proposal_copy_borrows_retained_sources_without_an_intermediate_vector() {
        use oasis7_proto::memory_budget::ReservedValue;

        let originals = [action(1, 32), action(2, 48)];
        let n = clone_layout(originals.iter()).unwrap();
        let source_layout = originals
            .iter()
            .map(|action| {
                std::mem::size_of::<ReservedValue<NodeConsensusAction>>()
                    + action.payload_cbor.capacity()
                    + action.payload_hash.capacity()
                    + action.submitter_player_id.capacity()
            })
            .collect::<Vec<_>>();
        let source_bytes = source_layout.iter().sum::<usize>();
        let pool = MemoryBudget::new(source_bytes + n, 0).unwrap();
        let retained = originals
            .into_iter()
            .zip(source_layout)
            .map(|(original, bytes)| {
                pool.reserve(bytes, MemoryClass::Ordinary)
                    .unwrap()
                    .retain(original)
            })
            .collect::<Vec<_>>();
        let original_ptr = retained[0].payload_cbor.as_ptr();
        let borrowed = || retained.iter().map(|original| &**original);

        let contention = pool.reserve(1, MemoryClass::Ordinary).unwrap();
        assert!(
            select_borrowed_paid_prefix(borrowed(), 2, &pool)
                .unwrap()
                .is_none()
        );
        assert_eq!(pool.used(), source_bytes + 1);
        drop(contention);

        let paid = select_borrowed_paid_prefix(borrowed(), 2, &pool)
            .unwrap()
            .unwrap();
        assert_eq!(pool.used(), source_bytes + n);
        assert!(paid.actions.iter().eq(borrowed()));
        assert_ne!(paid.actions[0].payload_cbor.as_ptr(), original_ptr);
        assert_eq!(retained[0].payload_cbor.as_ptr(), original_ptr);
        drop(paid);
        assert_eq!(pool.used(), source_bytes);

        let prefix = select_borrowed_paid_prefix(borrowed(), 1, &pool)
            .unwrap()
            .unwrap();
        assert_eq!(prefix.actions.len(), 1);
        assert_eq!(&prefix.actions[0], &*retained[0]);
        assert_eq!(
            prefix.fee.bytes(),
            clone_layout(borrowed().take(1)).unwrap()
        );
        assert_eq!(pool.used(), source_bytes + prefix.fee.bytes());
        assert_eq!(retained[0].payload_cbor.as_ptr(), original_ptr);
        drop(prefix);
        assert_eq!(pool.used(), source_bytes);

        let empty = select_borrowed_paid_prefix(borrowed(), 0, &pool)
            .unwrap()
            .unwrap();
        assert!(empty.actions.is_empty());
        assert_eq!(pool.used(), source_bytes);
        drop(empty);
        drop(retained);
        assert_eq!(pool.used(), 0);
    }

    #[test]
    fn count_and_exact_byte_prefixes_pass_independent_decoder() {
        let actions = (1..=1025).rev().map(|id| action(id, 1)).collect();
        let selected = select_prefix(actions, 4096).unwrap();
        assert_eq!(selected.len(), 1024);
        assert_eq!(
            decode_private_actions_v3(&serde_cbor::to_vec(&selected).unwrap()).unwrap(),
            selected
        );
        for count in [23, 24, 255, 256] {
            let v = (1..=count).map(|id| action(id, 1)).collect::<Vec<_>>();
            let calculated =
                v.iter().map(|a| item_bytes(a).unwrap()).sum::<usize>() + array_header(v.len());
            assert_eq!(calculated, serde_cbor::to_vec(&v).unwrap().len());
        }
        let input = (1..=12).map(|id| action(id, 100_000)).collect();
        let selected = select_prefix(input, 4096).unwrap();
        assert!(selected.len() < 12 && !selected.is_empty());
        let bytes = serde_cbor::to_vec(&selected).unwrap();
        assert!(bytes.len() <= MAX_BYTES);
        assert_eq!(decode_private_actions_v3(&bytes).unwrap(), selected);
        let mut over = selected;
        over.push(action(over.len() as u64 + 1, 100_000));
        assert!(serde_cbor::to_vec(&over).unwrap().len() > MAX_BYTES);
    }
    #[test]
    fn one_element_array_metadata_is_part_of_admission() {
        let mut low = 0;
        let mut high = MAX_BYTES;
        while low < high {
            let mid = low + (high - low).div_ceil(2);
            if validate_single_action(&action(1, mid)).is_ok() {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        let exact = action(1, low);
        assert!(validate_single_action(&exact).is_ok());
        assert!(validate_single_action(&action(1, low + 1)).is_err());
        assert_eq!(serde_cbor::to_vec(&vec![exact]).unwrap().len(), MAX_BYTES);
    }
}
