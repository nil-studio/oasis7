//! Budgeted selected State DATA using the original sparse-tree kernel.
//! This workspace contains constants and scratch, never execution authority.
use super::*;
use crate::incremental_execution::ExecutionError;
use oasis7_proto::memory_budget::{
    MemoryBudget, MemoryClass, MemoryReservation, requested_btree_bytes,
};
use std::cell::RefCell;
use std::mem::size_of;

/// The caller supplies its continuing work callback for every operation. No
/// new allowance is created here. The constant empty table is retained once,
/// so a large point-read stream does not rebuild 257 hashes per leaf.
#[derive(Debug)]
pub struct StateDataWorkspaceV1 {
    empty: Vec<String>,
    memory: MemoryBudget,
    class: MemoryClass,
    _phase: MemoryReservation,
}
/// All StateDelta children, including the moved input capacities, retain their
/// admission until the actual value drops. No uncharged extraction is exposed.
#[derive(Debug)]
pub struct PaidStateDeltaV1 {
    value: StateDeltaV1,
    _phase: MemoryReservation,
}
impl PaidStateDeltaV1 {
    pub fn delta(&self) -> &StateDeltaV1 {
        &self.value
    }
    pub fn uses_budget(&self, memory: &MemoryBudget) -> bool {
        self._phase.uses_budget(memory)
    }
}
fn invalid() -> ExecutionError {
    ExecutionError::Invalid("bounded State DATA")
}
fn add(a: usize, b: usize) -> Result<usize, ExecutionError> {
    a.checked_add(b).ok_or_else(invalid)
}
fn mul(a: usize, b: usize) -> Result<usize, ExecutionError> {
    a.checked_mul(b).ok_or_else(invalid)
}
fn metered<T>(
    work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    run: impl FnOnce(&crate::merkle::WorkMeter<'_>) -> Result<T, String>,
) -> Result<T, ExecutionError> {
    let state = RefCell::new((work, None));
    let meter = |bytes: usize| {
        let mut state = state.borrow_mut();
        if state.1.is_some() {
            return Err("State DATA work stopped".to_string());
        }
        match (state.0)(1, bytes as u64) {
            Ok(()) => Ok(()),
            Err(error) => {
                state.1 = Some(error);
                Err("State DATA work stopped".to_string())
            }
        }
    };
    let result = run(&meter);
    if let Some(error) = state.borrow_mut().1.take() {
        return Err(error);
    }
    // Kernel diagnostics are bounded scratch and destroyed while the caller's
    // workspace/admission is alive. Callback causes retain their true type.
    result.map_err(|_| invalid())
}
impl StateDataWorkspaceV1 {
    pub fn new(
        memory: &MemoryBudget,
        class: MemoryClass,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<Self, ExecutionError> {
        work(1, 0)?;
        let phase = memory.reserve(64 * 1024, class)?;
        let empty = metered(work, |meter| codec::empty_hashes_metered(Some(meter)))?;
        Ok(Self {
            empty,
            memory: memory.clone(),
            class,
            _phase: phase,
        })
    }
    pub fn uses_budget(&self, memory: &MemoryBudget) -> bool {
        self.memory.same_pool(memory)
    }
    pub(super) fn scan_empty_table(
        &self,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Option<&[String]> {
        (self.uses_budget(memory) && self.class == class).then_some(&self.empty)
    }
    fn source(&self, reader: &impl MerkleNodeReader) -> Result<(), ExecutionError> {
        if reader.allocation_class() != Some(self.class)
            || reader
                .allocation_budget()
                .is_none_or(|m| !m.same_pool(&self.memory))
        {
            return Err(ExecutionError::Invalid("State DATA source pool/class"));
        }
        Ok(())
    }
    pub fn get(
        &mut self,
        root: &StateRootV1,
        key: &[u8],
        reader: &impl MerkleNodeReader,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<Option<[u8; 32]>, ExecutionError> {
        work(1, 0)?;
        self.source(reader)?;
        if root.node_root.len() != 64 || key.len() > STATE_MAX_KEY_BYTES {
            return Err(invalid());
        }
        metered(work, |meter| {
            root.get_using_empty(key, reader, &self.empty, Some(meter))
        })
    }
    pub fn build_delta(
        &mut self,
        before: StateRootV1,
        writes: Vec<StateWriteV1>,
        reader: &impl MerkleNodeReader,
        pending: usize,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<PaidStateDeltaV1, ExecutionError> {
        work(1, 0)?;
        self.source(reader)?;
        if before.node_root.len() != 64 || writes.len() > STATE_MAX_WRITES {
            return Err(invalid());
        }
        let bytes = graph(&before, &writes, pending, work)?;
        let phase = self.memory.reserve(bytes, self.class)?;
        let value = metered(work, |meter| {
            StateDeltaV1::build_using_empty(
                before,
                writes,
                reader,
                pending,
                Some(meter),
                Some(&self.empty),
            )
        })?;
        Ok(PaidStateDeltaV1 {
            value,
            _phase: phase,
        })
    }
}

fn graph(
    before: &StateRootV1,
    writes: &Vec<StateWriteV1>,
    pending: usize,
    work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
) -> Result<usize, ExecutionError> {
    let nodes = mul(writes.len(), DEPTH + 1)?;
    // Each replacement emits at most 256 fixed-format branches and one
    // bounded leaf. Pending limits logical bytes; RawVec capacity is <=2x.
    let raw = pending.min(mul(
        writes.len(),
        add(mul(DEPTH, codec::BRANCH_BYTES)?, STATE_MAX_PAGE_BYTES)?,
    )?);
    let maps = requested_btree_bytes::<String, Vec<u8>>(nodes).ok_or_else(invalid)?;
    let parent = requested_btree_bytes::<String, ()>(nodes).ok_or_else(invalid)?;
    // Updater pending + final reachable maps, one parent set, their hex keys,
    // pending RawVecs plus final clones, final Vec, and fixed DFS/replace path.
    let mut bytes = add(mul(maps, 2)?, parent)?;
    bytes = add(bytes, mul(nodes, 3 * 64 + size_of::<StateNodeWriteV1>())?)?;
    bytes = add(bytes, mul(raw, 4)?)?;
    bytes = add(bytes, 128 * 1024 + size_of::<StateDeltaV1>() + 64)?;
    bytes = add(bytes, before.node_root.capacity())?;
    bytes = add(bytes, mul(writes.capacity(), size_of::<StateWriteV1>())?)?;
    for write in writes {
        work(1, write.key.len() as u64)?;
        if write.key.len() > STATE_MAX_KEY_BYTES {
            return Err(invalid());
        }
        // Original moved keys plus one cloned current leaf coexist.
        bytes = add(bytes, add(write.key.capacity(), write.key.len())?)?;
    }
    Ok(bytes)
}

#[cfg(test)]
#[path = "incremental_state_data_tests.rs"]
mod tests;
