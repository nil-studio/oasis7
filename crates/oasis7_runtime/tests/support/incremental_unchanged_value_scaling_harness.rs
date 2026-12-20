//! Shared unchanged-value sender/receiver scaling helpers.
use oasis7_formal_protocol::{
    incremental_execution::{
        ExecutionParent, ExecutionTransaction, TransactionLimits, TransitionVerifier,
    },
    incremental_state::MerkleNodeReader,
    incremental_value::ValueIoBudget,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_runtime::incremental_field_member::SemanticKeyBudget;

pub(super) fn default_key_budget() -> SemanticKeyBudget {
    SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    }
}

pub(super) fn begin_scaling_tx<'a, S: MerkleNodeReader>(
    parent: ExecutionParent,
    state: &'a S,
    memory: &'a MemoryBudget,
    limits: TransactionLimits,
) -> ExecutionTransaction<'a, S> {
    ExecutionTransaction::begin(parent, [6; 32], state, memory, limits).unwrap()
}

pub(super) fn scaling_verifier<'a, S: MerkleNodeReader>(
    parent: &'a ExecutionParent,
    source: &'a S,
    memory: &'a MemoryBudget,
) -> TransitionVerifier<'a, S> {
    TransitionVerifier {
        parent,
        operation: [6; 32],
        source,
        memory,
        class: MemoryClass::Ordinary,
        max_pending_node_bytes: 4 << 20,
    }
}

pub(super) fn assert_uniform_samples<T: PartialEq + std::fmt::Debug>(samples: &[T], label: &str) {
    assert!(
        samples.windows(2).all(|pair| pair[0] == pair[1]),
        "{label}: {samples:?}"
    );
}

pub(super) fn scaling_io(
    base: ValueIoBudget,
    nodes_remaining: u64,
    read_bytes_remaining: u64,
    write_bytes_remaining: Option<u64>,
) -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining,
        read_bytes_remaining,
        write_bytes_remaining: write_bytes_remaining.unwrap_or(base.write_bytes_remaining),
    }
}
