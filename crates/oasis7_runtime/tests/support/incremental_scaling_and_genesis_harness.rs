#![allow(dead_code, unused_imports)]
use oasis7_distfs_incremental::incremental_page_store::{
    ChargedMerklePage, IncrementalPageStore, PageCompression, PageIoBudget, PageStoreError,
    StatePageSession,
};
use oasis7_formal_protocol::{
    incremental_execution::{AuthorityBinding, ExecutionParent, ExecutionWriteV1, RootSetV1},
    incremental_state::{
        MerkleNodeReader, StateDeltaV1, StateNamespaceV1, StatePageWriter, StateRootV1,
        StateScanBudget, StateWriteV1,
    },
    incremental_value::{ValueIoBudget, ValueNodeReader, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_runtime::incremental_field_member::{
    MemberRecordError, MemberRecordLimitsV1, MemberRecordWriteContext, SemanticKeyBudget,
    SemanticKeyError,
};
use std::{cell::Cell, sync::Arc};

pub(super) fn default_physical_scope(base: PageIoBudget) -> PageIoBudget {
    let mut io = base;
    io.reads_remaining = 2_000_000;
    io
}

pub(super) fn default_logical_io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 256 << 20,
        write_bytes_remaining: 256 << 20,
    }
}

pub(super) fn default_scan() -> StateScanBudget {
    StateScanBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 256 << 20,
        leaves_remaining: 100_000,
    }
}

pub(super) fn test_parent(roots: RootSetV1) -> ExecutionParent {
    ExecutionParent {
        roots,
        commit: [4; 32],
        authority: AuthorityBinding {
            token: [5; 32],
            epoch: 7,
        },
    }
}

pub(super) fn commit_namespace_rows(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    scope: PageIoBudget,
    (label, tag): (&str, [u8; 32]),
    rows: &[ReservedValue<ExecutionWriteV1>],
    namespaces: &[StateNamespaceV1],
    delta_cap: usize,
) -> RootSetV1 {
    let mut values = store.value_session(scope.clone());
    let mut roots = RootSetV1::empty(label.into(), tag).unwrap();
    for &ns in namespaces {
        let state = store
            .state_session(scope.clone(), MemoryClass::Ordinary)
            .unwrap();
        let mut writes: Vec<_> = rows
            .iter()
            .filter(|r| r.namespace == ns)
            .map(|r| StateWriteV1 {
                key: r.mutation.key.clone(),
                before: None,
                after: r.mutation.after,
            })
            .collect();
        writes.sort_by(|a, b| a.key.cmp(&b.key));
        let charge = memory
            .reserve((delta_cap * 2).max(8 << 20), MemoryClass::Ordinary)
            .unwrap();
        let delta = charge.retain(
            StateDeltaV1::build(StateRootV1::empty(ns).unwrap(), writes, &state, delta_cap)
                .unwrap(),
        );
        values.put_state_pages(&delta, memory).unwrap();
        let index = roots.state.iter().position(|r| r.namespace == ns).unwrap();
        roots.state[index] = delta.after.clone();
    }
    roots
}

pub(super) struct GenesisLimitSpec {
    pub(super) cells_limit: u64,
    pub(super) cancel_emit_at: usize,
    pub(super) physical: PageIoBudget,
    pub(super) logical: ValueIoBudget,
    pub(super) limits: MemberRecordLimitsV1,
}

/// Shared 7-mode genesis limit and final-emit cancellation verifier.
pub(super) fn run_genesis_limits_and_emit_cancellation<F, T, D, FDir>(
    spec: GenesisLimitSpec,
    mut make_dir: FDir,
    mut prepare: F,
) where
    FDir: FnMut() -> (D, std::path::PathBuf),
    F: FnMut(
        &mut MemberRecordWriteContext<
            '_,
            oasis7_distfs_incremental::incremental_page_store::ValuePageSession<'_>,
            &dyn Fn() -> bool,
        >,
        u64,
        &mut dyn FnMut() -> Result<(), ValueTreeError>,
    ) -> Result<T, MemberRecordError>,
{
    for mode in 0..7 {
        let (_dir_guard, dir_path) = make_dir();
        let memory = MemoryBudget::new(if mode == 4 { 8192 } else { 64 << 20 }, 0).unwrap();
        let store =
            IncrementalPageStore::create(&dir_path, memory.clone(), PageCompression::Raw).unwrap();
        let mut backend = store.value_session(spec.physical.clone());
        let mut io = spec.logical.clone();
        if mode == 3 {
            io.nodes_remaining = 0;
        }
        let mut keys = SemanticKeyBudget {
            bytes_remaining: if mode == 2 { 0 } else { 1 << 20 },
        };
        let emitted = Cell::new(0usize);
        let stop = Cell::new(mode == 0);
        let cells = if mode == 1 { 0 } else { spec.cells_limit };
        let cancelled = || stop.get();
        let mut on_emit = || {
            emitted.set(emitted.get() + 1);
            if mode == 5 {
                return Err(ValueTreeError::Io(std::io::Error::other(
                    "provisional emit",
                )));
            }
            if mode == 6 && emitted.get() == spec.cancel_emit_at {
                stop.set(true);
            }
            Ok(())
        };
        let mut ctx = MemberRecordWriteContext {
            sink: &mut backend,
            memory: &memory,
            io: &mut io,
            key_work: &mut keys,
            limits: spec.limits,
            cancelled: &cancelled as &dyn Fn() -> bool,
        };
        let result = prepare(&mut ctx, cells, &mut on_emit);
        match mode {
            0 | 6 => assert!(matches!(
                result,
                Err(MemberRecordError::Value(ValueTreeError::Cancelled))
            )),
            1 | 3 => assert!(matches!(
                result,
                Err(MemberRecordError::Value(ValueTreeError::ResourceLimited(_)))
            )),
            2 => assert!(matches!(
                result,
                Err(MemberRecordError::Key(SemanticKeyError::ResourceLimited))
            )),
            4 => assert!(matches!(
                result,
                Err(MemberRecordError::Value(ValueTreeError::Memory(_)))
            )),
            5 => assert!(matches!(
                result,
                Err(MemberRecordError::Value(ValueTreeError::Io(_)))
            )),
            _ => unreachable!(),
        }
        assert_eq!(
            emitted.get(),
            if mode == 5 || mode == 2 {
                1
            } else if mode == 6 {
                spec.cancel_emit_at
            } else {
                0
            }
        );
    }
}

pub(super) struct CountState<'a, 'b> {
    pub(super) source: &'a StatePageSession<'b>,
    pub(super) calls: Cell<u64>,
}

impl CountState<'_, '_> {
    pub(super) fn take_read_error(&self) -> Option<PageStoreError> {
        self.source.take_read_error()
    }

    pub(super) fn remaining_io(&self) -> Result<PageIoBudget, PageStoreError> {
        self.source.remaining_io()
    }
}

impl MerkleNodeReader for CountState<'_, '_> {
    type Node = ChargedMerklePage;

    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        self.source.allocation_budget()
    }

    fn allocation_class(&self) -> Option<MemoryClass> {
        self.source.allocation_class()
    }

    fn read_node(&self, id: &str, max: usize) -> Result<Option<Self::Node>, String> {
        self.calls.set(self.calls.get() + 1);
        self.source.read_node(id, max)
    }
}

pub(super) struct ForbidValue<'a, R> {
    pub(super) source: &'a R,
    pub(super) forbidden_id: [u8; 32],
    pub(super) error: &'static str,
    pub(super) hits: &'a Cell<u64>,
    pub(super) calls: Option<&'a Cell<usize>>,
    pub(super) max_read: Option<&'a Cell<usize>>,
}

impl<R: ValueNodeReader> ValueNodeReader for ForbidValue<'_, R> {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        if let Some(calls) = self.calls {
            calls.set(calls.get() + 1);
        }
        if let Some(max_read) = self.max_read {
            max_read.set(max_read.get().max(max));
        }
        if id == &self.forbidden_id {
            self.hits.set(self.hits.get() + 1);
            return Err(ValueTreeError::Invalid(self.error));
        }
        self.source.read_node(id, max, memory, class)
    }
}
