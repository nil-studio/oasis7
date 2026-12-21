use super::{Directory, logical, physical_scope, state_error};
use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore as Store, PageCompression, PageStoreError, StatePageSession as StateSess,
    ValuePageSession as ValSess,
};
use oasis7_formal_protocol::{
    incremental_execution::{
        AuthorityBinding, ExecutionError, ExecutionFence, ExecutionParent, ExecutionTransaction,
        PreparedGuard, RootSetV1, TransactionLimits,
    },
    incremental_state::{StateDeltaV1, StateNamespaceV1, StatePageWriter},
    incremental_value::{ValueNodeWriter, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_runtime::{
    incremental_field_member::{
        MemberRecordError as MemberErr, MemberRecordLimitsV1, MemberRecordWriteContext as WriteCtx,
        SemanticKeyBudget,
    },
    incremental_field_overlay::{
        WorldFieldOverlayContextV1 as OverlayCtx, WorldFieldOverlayErrorV1 as OverlayErr,
    },
    incremental_field_read::WorldFieldReadContextV1 as ReadCtx,
};
use std::{cell::Cell, sync::atomic::AtomicBool};

pub(super) struct FinalPut<'a, W> {
    inner: W,
    store: &'a Store,
    memory: &'a MemoryBudget,
    armed: &'a Cell<bool>,
    cancel: &'a Cell<bool>,
    published: &'a Cell<u64>,
    fail: bool,
}

impl<W: ValueNodeWriter> ValueNodeWriter for FinalPut<'_, W> {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        let tag = b"oasis7.iws.record-root.v1\0";
        if !(self.armed.get() && bytes.windows(tag.len()).any(|b| b == tag)) {
            return self.inner.put_node(id, bytes);
        }
        let no = AtomicBool::new(false);
        let before = self.store.read_page(
            &id,
            bytes.len(),
            MemoryClass::Ordinary,
            &mut physical_scope(),
            &no,
        );
        assert!(matches!(before, Err(PageStoreError::Missing(missing)) if missing == id));
        let copy = self
            .memory
            .reserve(bytes.len(), MemoryClass::Ordinary)?
            .retain(bytes.to_vec());
        self.inner.put_node(id, bytes)?;
        let got = self
            .store
            .read_page(
                &id,
                copy.len(),
                MemoryClass::Ordinary,
                &mut physical_scope(),
                &no,
            )
            .unwrap();
        assert_eq!(got.as_slice(), copy.as_slice());
        self.published.set(self.published.get() + 1);
        if self.fail {
            return Err(ValueTreeError::Io(std::io::Error::other(
                "injected failure after final root publication",
            )));
        }
        self.cancel.set(true);
        Ok(())
    }
}

impl<W: StatePageWriter> StatePageWriter for FinalPut<'_, W> {
    fn put_state_pages_cancelled(
        &mut self,
        delta: &ReservedValue<StateDeltaV1>,
        memory: &MemoryBudget,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(), ValueTreeError> {
        self.inner
            .put_state_pages_cancelled(delta, memory, cancelled)
    }
}

pub(super) struct FinalRootPutConfig {
    pub namespace: StateNamespaceV1,
    pub use_read_memo_fast: bool,
    pub initial_expected_u64: u64,
    pub label: &'static str,
}

type ErrFn<'a> = &'a mut dyn FnMut() -> Option<ValueTreeError>;
type CancelFn<'a> = &'a mut dyn FnMut() -> bool;
pub(super) type PutReadCtx<'a, 's> =
    ReadCtx<'a, StateSess<'s>, ValSess<'s>, ErrFn<'a>, CancelFn<'a>>;
pub(super) type PutOverlayCtx<'t, 's, 'v> =
    OverlayCtx<'t, 's, 'v, StateSess<'s>, ValSess<'s>, ErrFn<'v>, CancelFn<'v>>;
pub(super) type PutWriteCtx<'a, 's> = WriteCtx<'a, FinalPut<'a, ValSess<'s>>, CancelFn<'a>>;

fn key_budget() -> SemanticKeyBudget {
    SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    }
}

pub(super) fn run_final_real_root_put_case<Q: std::fmt::Debug>(
    compression: PageCompression,
    config: FinalRootPutConfig,
    seed_fn: impl FnOnce(&Store, &MemoryBudget) -> RootSetV1,
    open_fn: impl FnOnce(&RootSetV1, &mut PutReadCtx<'_, '_>) -> Q,
    mut change_fn: impl FnMut(
        &Q,
        u64,
        u64,
        &mut PutOverlayCtx<'_, '_, '_>,
        &mut PutWriteCtx<'_, '_>,
        &PreparedGuard,
        &ExecutionFence,
    ) -> Result<Option<Q>, OverlayErr>,
) {
    let directory = Directory::new();
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let store = Store::create(&directory.0.join("overlay"), memory.clone(), compression).unwrap();
    let roots = seed_fn(&store, &memory);
    let parent = ExecutionParent {
        roots: roots.clone(),
        commit: [4; 32],
        authority: AuthorityBinding {
            token: [5; 32],
            epoch: 7,
        },
    };
    let live = parent.fence().unwrap();
    let mut state = store
        .state_session(physical_scope(), MemoryClass::Ordinary)
        .unwrap();
    if config.use_read_memo_fast && !cfg!(feature = "test_tier_full") {
        state = state.with_read_memo(256, 1 << 20).unwrap();
    }
    let values = store.value_session(physical_scope());
    let (mut io, mut keys) = (logical(), key_budget());
    let top = roots
        .state
        .iter()
        .find(|r| r.namespace == config.namespace)
        .unwrap();
    let mut take_err = || state.take_read_error().map(state_error);
    let mut never = || false;
    let base = open_fn(
        &roots,
        &mut ReadCtx {
            root: top,
            state: &state,
            values: ValueReadContext {
                source: &values,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut keys,
            semantic_bytes: 1024,
            record_bytes: 4096,
            take_state_error: &mut take_err,
            cancelled: &mut never,
        },
    );
    let tx_limits = TransactionLimits {
        max_reads: 32,
        max_writes: 8,
        max_facts: 4,
        max_pending_node_bytes: 4 << 20,
    };
    let rec_limits = MemberRecordLimitsV1 {
        semantic_bytes: 1024,
        payload_bytes: 165,
        record_bytes: 4096,
    };
    for fail in [false, true] {
        let (armed, cancelled, published) = (Cell::new(false), Cell::new(false), Cell::new(0));
        let mut writer = FinalPut {
            inner: store.value_session(physical_scope()),
            store: &store,
            memory: &memory,
            armed: &armed,
            cancel: &cancelled,
            published: &published,
            fail,
        };
        let mut tx =
            ExecutionTransaction::begin(parent.clone(), [6; 32], &state, &memory, tx_limits)
                .unwrap();
        let (mut rio, mut wio, mut rkeys, mut wkeys) =
            (logical(), logical(), key_budget(), key_budget());
        let (mut take_rerr, mut never_r, mut wcancel) = (
            || state.take_read_error().map(state_error),
            || false,
            || cancelled.get(),
        );
        let mut read: PutOverlayCtx<'_, '_, '_> = OverlayCtx {
            transaction: &mut tx,
            values: ValueReadContext {
                source: &values,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut rio,
            },
            key_work: &mut rkeys,
            semantic_bytes: 1024,
            record_bytes: 4096,
            take_state_error: &mut take_rerr,
            cancelled: &mut never_r,
        };
        let mut write: PutWriteCtx<'_, '_> = WriteCtx {
            sink: &mut writer,
            memory: &memory,
            io: &mut wio,
            key_work: &mut wkeys,
            limits: rec_limits,
            cancelled: &mut wcancel,
        };
        let guard = read.transaction.guard();
        let init = config.initial_expected_u64;
        let proof = change_fn(&base, init, 18, &mut read, &mut write, &guard, &live)
            .unwrap()
            .unwrap();
        armed.set(true);
        let guard = read.transaction.guard();
        let after = if fail { 20 } else { 19 };
        let res = change_fn(&proof, 18, after, &mut read, &mut write, &guard, &live);
        assert_eq!(published.get(), 1);
        if fail {
            match res {
                Err(OverlayErr::Member(MemberErr::Value(ValueTreeError::Io(e)))) => {
                    assert_eq!(
                        e.to_string(),
                        "injected failure after final root publication"
                    );
                }
                other => panic!("wrong finalput failure: {other:?}"),
            }
        } else {
            assert!(matches!(
                res,
                Err(
                    OverlayErr::Member(MemberErr::Value(ValueTreeError::Cancelled))
                        | OverlayErr::Value(ValueTreeError::Cancelled)
                )
            ));
        }
        let guard = tx.guard();
        assert!(matches!(
            tx.seal(&guard, &live, 1),
            Err(ExecutionError::Aborted)
        ));
        eprintln!(
            "{} finalput codec={compression:?} io={fail}: real fresh publication1, prefixAborted",
            config.label
        );
    }
}
