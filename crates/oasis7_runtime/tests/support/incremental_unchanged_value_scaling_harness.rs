//! Shared unchanged-value sender/receiver scaling helpers supporting both the
//! structural-bound (`CountState` + `max_read`) and owner-pass (`calls` + cold
//! recovery reopen) verification protocols without homogenizing their budgets.
#![allow(dead_code)]
use super::scaling_harness::{CountState, ForbidValue, test_parent};
use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore as Store, PageCompression, PageIoBudget, PageStoreError,
    StatePageSession as StateSess, ValuePageSession as ValSess,
};
use oasis7_formal_protocol::{
    incremental_execution::{
        ExecutionFence, ExecutionParent, ExecutionTransaction, PreparedGuard, RootSetV1,
        TransactionLimits, TransitionRecordV1, TransitionVerifier,
    },
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{VALUE_MAX_NODE_BYTES, ValueIoBudget, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_runtime::{
    incremental_field_member::{
        FieldDescriptor, MemberRecordLimitsV1, MemberRecordWriteContext as WriteCtx,
        SemanticKeyBudget, WorldFieldKeyV1, WorldFieldRecordKindV1,
    },
    incremental_field_overlay::WorldFieldOverlayContextV1 as OverlayCtx,
    incremental_field_read::WorldFieldReadContextV1 as ReadCtx,
};
use std::{cell::Cell, path::Path};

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

pub(super) fn relative_text_entry_key(field: FieldDescriptor, column: &str) -> WorldFieldKeyV1 {
    let mut h = blake3::Hasher::new();
    h.update(b"oasis7.iws.semantic-key.v1\0");
    h.update(&[5, 0, 1]);
    h.update(&(column.len() as u64).to_be_bytes());
    h.update(column.as_bytes());
    WorldFieldKeyV1::new(
        field,
        WorldFieldRecordKindV1::Entry,
        Some(*h.finalize().as_bytes()),
    )
    .unwrap()
}

pub(super) fn tier_page_compression() -> PageCompression {
    if cfg!(feature = "test_tier_full") {
        PageCompression::Zstd
    } else {
        PageCompression::Raw
    }
}

pub(super) fn produce_and_reopen_recovery_store(
    path: &Path,
    text_bytes: usize,
    compression: PageCompression,
    produce: impl FnOnce(&Store, &MemoryBudget) -> RootSetV1,
) -> (RootSetV1, MemoryBudget, MemoryReservation, Store) {
    let roots = {
        let memory = MemoryBudget::new(128 << 20, 8 << 20).unwrap();
        let _source = memory
            .reserve(text_bytes + (256 << 10), MemoryClass::Ordinary)
            .unwrap();
        let store = Store::create(path, memory.clone(), compression).unwrap();
        produce(&store, &memory)
    };
    let memory = MemoryBudget::new(24 << 20, 4 << 20).unwrap();
    let root_hold = memory.reserve(8192, MemoryClass::Recovery).unwrap();
    let store = Store::open(path, memory.clone(), compression, MemoryClass::Recovery).unwrap();
    (roots, memory, root_hold, store)
}

type ErrFn<'a> = &'a mut dyn FnMut() -> Option<ValueTreeError>;
type CancelFn<'a> = &'a mut dyn FnMut() -> bool;
pub(super) type ScalingWriteCtx<'a, 's> = WriteCtx<'a, ValSess<'s>, CancelFn<'a>>;
pub(super) type StructuralOverlayCtx<'t, 'a, 's, 'v> = OverlayCtx<
    't,
    's,
    'v,
    CountState<'a, 's>,
    ForbidValue<'v, ValSess<'s>>,
    ErrFn<'v>,
    CancelFn<'v>,
>;
pub(super) type StructuralAcceptCtx<'a, 'c, 's> =
    ReadCtx<'a, CountState<'c, 's>, ForbidValue<'a, ValSess<'s>>, ErrFn<'a>, CancelFn<'a>>;
pub(super) type OwnerPassOverlayCtx<'t, 's, 'v> =
    OverlayCtx<'t, 's, 'v, StateSess<'s>, ForbidValue<'v, ValSess<'s>>, ErrFn<'v>, CancelFn<'v>>;
pub(super) type OwnerPassAcceptCtx<'a, 's> =
    ReadCtx<'a, StateSess<'s>, ForbidValue<'a, ValSess<'s>>, ErrFn<'a>, CancelFn<'a>>;

pub(super) type StructuralDelta = ((u64, u64), (u64, u64), usize, (u64, u64, u64, u64));
pub(super) type OwnerPassDelta = ((u64, u64, u64, u64, u64), (u64, u64), usize, usize);

pub(super) fn run_structural_unchanged_step(
    (store, memory, roots): (&Store, &MemoryBudget, &RootSetV1),
    (namespace, forbidden_id, forbid_error): (StateNamespaceV1, [u8; 32], &'static str),
    (family_label, item_label, length): (&'static str, &'static str, usize),
    (phys_io, log_io, write_limits, state_err): (
        PageIoBudget,
        ValueIoBudget,
        MemberRecordLimitsV1,
        fn(PageStoreError) -> ValueTreeError,
    ),
    mutate_fn: impl FnOnce(
        &mut StructuralOverlayCtx<'_, '_, '_, '_>,
        &mut ScalingWriteCtx<'_, '_>,
        &PreparedGuard,
        &ExecutionFence,
    ),
    accept_fn: impl FnOnce(
        &TransitionVerifier<'_, CountState<'_, '_>>,
        &TransitionRecordV1,
        &mut StructuralAcceptCtx<'_, '_, '_>,
    ),
) -> StructuralDelta {
    let parent = test_parent(roots.clone());
    let live = parent.fence().unwrap();
    let state_backend = store
        .state_session(phys_io.clone(), MemoryClass::Ordinary)
        .unwrap();
    let state = CountState {
        source: &state_backend,
        calls: Cell::new(0),
    };
    let values = store.value_session(phys_io.clone());
    let (hits, max) = (Cell::new(0), Cell::new(0));
    let forbid = ForbidValue {
        source: &values,
        forbidden_id,
        error: forbid_error,
        hits: &hits,
        calls: None,
        max_read: Some(&max),
    };
    let tx_limits = TransactionLimits {
        max_reads: 16,
        max_writes: 4,
        max_facts: 1,
        max_pending_node_bytes: 4 << 20,
    };
    let mut tx = begin_scaling_tx(parent.clone(), &state, memory, tx_limits);
    let mut io = scaling_io(
        log_io.clone(),
        log_io.nodes_remaining,
        log_io.read_bytes_remaining,
        None,
    );
    let mut keys = default_key_budget();
    let sealed = {
        let (mut take_err, mut never_o) = (|| state.take_read_error().map(state_err), || false);
        let mut overlay: StructuralOverlayCtx<'_, '_, '_, '_> = OverlayCtx {
            transaction: &mut tx,
            values: ValueReadContext {
                source: &forbid,
                memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut keys,
            semantic_bytes: 1024,
            record_bytes: 4096,
            take_state_error: &mut take_err,
            cancelled: &mut never_o,
        };
        let mut writer = store.value_session(phys_io.clone());
        let (mut write_io, mut write_keys, mut never_w) =
            (log_io.clone(), default_key_budget(), || false);
        let mut write: ScalingWriteCtx<'_, '_> = WriteCtx {
            sink: &mut writer,
            memory,
            io: &mut write_io,
            key_work: &mut write_keys,
            limits: write_limits,
            cancelled: &mut never_w,
        };
        let guard = overlay.transaction.guard();
        mutate_fn(&mut overlay, &mut write, &guard, &live);
        let guard = overlay.transaction.guard();
        tx.seal(&guard, &live, 1).unwrap()
    };
    assert_eq!(sealed.record.writes.len(), 1);

    let state2_backend = store
        .state_session(phys_io.clone(), MemoryClass::Ordinary)
        .unwrap();
    let state2 = CountState {
        source: &state2_backend,
        calls: Cell::new(0),
    };
    let values2 = store.value_session(phys_io.clone());
    let forbid2 = ForbidValue {
        source: &values2,
        forbidden_id,
        error: forbid_error,
        hits: &hits,
        calls: None,
        max_read: Some(&max),
    };
    let (mut rio, mut rkeys) = (log_io.clone(), default_key_budget());
    {
        let (mut take_err2, mut never_r) = (|| state2.take_read_error().map(state_err), || false);
        let mut ctx: StructuralAcceptCtx<'_, '_, '_> = ReadCtx {
            root: sealed
                .record
                .after
                .state
                .iter()
                .find(|r| r.namespace == namespace)
                .unwrap(),
            state: &state2,
            values: ValueReadContext {
                source: &forbid2,
                memory,
                class: MemoryClass::Ordinary,
                io: &mut rio,
            },
            key_work: &mut rkeys,
            semantic_bytes: 1024,
            record_bytes: 4096,
            take_state_error: &mut take_err2,
            cancelled: &mut never_r,
        };
        let verifier = scaling_verifier(&parent, &state2, memory);
        accept_fn(&verifier, &sealed.record, &mut ctx);
    }

    let bound = (sealed.record.reads.len() + 2 * sealed.record.writes.len()) as u64 * 257;
    assert!(state.calls.get() <= bound, "sender logical State paths");
    assert!(
        state2.calls.get() <= bound,
        "full generic+typed State paths"
    );
    assert_eq!(hits.get(), 0);
    assert!(max.get() <= VALUE_MAX_NODE_BYTES);
    let sender = (
        log_io.nodes_remaining - io.nodes_remaining,
        log_io.read_bytes_remaining - io.read_bytes_remaining,
    );
    let recv = (
        log_io.nodes_remaining - rio.nodes_remaining,
        log_io.read_bytes_remaining - rio.read_bytes_remaining,
    );
    let (sv, rv) = (
        values.remaining_io().unwrap(),
        values2.remaining_io().unwrap(),
    );
    eprintln!(
        "{family_label} {item_label}={length} max={} state=({}, {}/{bound}) logical=({sender:?}, {recv:?})",
        max.get(),
        state.calls.get(),
        state2.calls.get(),
    );
    let phys = (
        phys_io.reads_remaining - sv.reads_remaining,
        phys_io.read_bytes_remaining - sv.read_bytes_remaining,
        phys_io.reads_remaining - rv.reads_remaining,
        phys_io.read_bytes_remaining - rv.read_bytes_remaining,
    );
    (sender, recv, max.get(), phys)
}

pub(super) fn run_owner_pass_unchanged_step(
    (store, memory, roots): (&Store, &MemoryBudget, &RootSetV1),
    (forbidden_id, forbid_error, label, text_len): ([u8; 32], &'static str, &'static str, usize),
    (use_read_memo, expected_writes): (bool, usize),
    (phys_io, base_log_io, state_err): (
        PageIoBudget,
        ValueIoBudget,
        fn(PageStoreError) -> ValueTreeError,
    ),
    mutate_fn: impl FnOnce(
        &mut OwnerPassOverlayCtx<'_, '_, '_>,
        &mut ScalingWriteCtx<'_, '_>,
        &PreparedGuard,
        &ExecutionFence,
    ),
    accept_fn: impl FnOnce(
        &TransitionVerifier<'_, StateSess<'_>>,
        &TransitionRecordV1,
        &mut OwnerPassAcceptCtx<'_, '_>,
    ),
) -> OwnerPassDelta {
    let parent = test_parent(roots.clone());
    let live = parent.fence().unwrap();
    let mut state = store
        .state_session(phys_io.clone(), MemoryClass::Ordinary)
        .unwrap();
    if use_read_memo && !cfg!(feature = "test_tier_full") {
        state = state.with_read_memo(256, 1 << 20).unwrap();
    }
    let values = store.value_session(phys_io.clone());
    let (hits, calls) = (Cell::new(0u64), Cell::new(0usize));
    let source = ForbidValue {
        source: &values,
        forbidden_id,
        error: forbid_error,
        hits: &hits,
        calls: Some(&calls),
        max_read: None,
    };
    let tx_limits = TransactionLimits {
        max_reads: 32,
        max_writes: 8,
        max_facts: 4,
        max_pending_node_bytes: 4 << 20,
    };
    let mut tx = begin_scaling_tx(parent.clone(), &state, memory, tx_limits);
    let mut writer = store.value_session(phys_io);
    let (sender, sender_calls, sealed) = {
        let mut read_io = scaling_io(base_log_io.clone(), 4096, 512 << 10, None);
        let mut keys = default_key_budget();
        let (mut take_err, mut never_o) = (|| state.take_read_error().map(state_err), || false);
        let mut overlay: OwnerPassOverlayCtx<'_, '_, '_> = OverlayCtx {
            transaction: &mut tx,
            values: ValueReadContext {
                source: &source,
                memory,
                class: MemoryClass::Ordinary,
                io: &mut read_io,
            },
            key_work: &mut keys,
            semantic_bytes: 4096,
            record_bytes: 8192,
            take_state_error: &mut take_err,
            cancelled: &mut never_o,
        };
        let mut write_io = scaling_io(base_log_io.clone(), 8192, 512 << 10, Some(1 << 20));
        let (mut write_keys, mut never_w) = (default_key_budget(), || false);
        let mut write: ScalingWriteCtx<'_, '_> = WriteCtx {
            sink: &mut writer,
            memory,
            io: &mut write_io,
            key_work: &mut write_keys,
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 4096,
                payload_bytes: 165,
                record_bytes: 8192,
            },
            cancelled: &mut never_w,
        };
        let guard = overlay.transaction.guard();
        mutate_fn(&mut overlay, &mut write, &guard, &live);
        let sender = (
            4096 - overlay.values.io.nodes_remaining,
            (512 << 10) - overlay.values.io.read_bytes_remaining,
            8192 - write.io.nodes_remaining,
            (512 << 10) - write.io.read_bytes_remaining,
            (1 << 20) - write.io.write_bytes_remaining,
        );
        let guard = overlay.transaction.guard();
        (sender, calls.get(), tx.seal(&guard, &live, 1).unwrap())
    };
    assert_eq!(sealed.record.writes.len(), expected_writes);

    let verifier = scaling_verifier(&parent, &state, memory);
    let (mut io, mut keys) = (
        scaling_io(base_log_io, 4096, 512 << 10, None),
        default_key_budget(),
    );
    let recv = {
        let (mut take_err2, mut never_r) = (|| state.take_read_error().map(state_err), || false);
        let mut context: OwnerPassAcceptCtx<'_, '_> = ReadCtx {
            root: &sealed.record.after.state[0],
            state: &state,
            values: ValueReadContext {
                source: &source,
                memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut keys,
            semantic_bytes: 4096,
            record_bytes: 8192,
            take_state_error: &mut take_err2,
            cancelled: &mut never_r,
        };
        accept_fn(&verifier, &sealed.record, &mut context);
        (
            4096 - context.values.io.nodes_remaining,
            (512 << 10) - context.values.io.read_bytes_remaining,
        )
    };
    assert_eq!(hits.get(), 0);
    eprintln!(
        "{label}={text_len}: sender={sender:?} receiver={recv:?} calls=({sender_calls}, {})",
        calls.get(),
    );
    (sender, recv, sender_calls, calls.get())
}
