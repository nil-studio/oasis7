//! Shared typed scalar/RootRef `put_node` fault-injection harness.
use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore as Store, PageCompression, PageIoBudget, PageStoreError,
    StatePageSession as StateSess, ValuePageSession as ValSess,
};
use oasis7_formal_protocol::{
    incremental_execution::{
        AuthorityBinding, ExecutionError, ExecutionFence, ExecutionParent, ExecutionTransaction,
        PreparedGuard, RootSetV1, TransactionLimits,
    },
    incremental_state::{StateNamespaceV1, StatePageWriter},
    incremental_value::{
        ValueIoBudget, ValueNodeReader, ValueNodeWriter, ValueReadContext, ValueTreeError,
    },
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_runtime::{
    incremental_field_member::{
        FIELD_MEMBER_DOMAIN, MemberRecordError as MemberErr, MemberRecordLimitsV1,
        MemberRecordWriteContext as WriteCtx, SemanticKeyBudget,
    },
    incremental_field_overlay::{
        WorldFieldOverlayContextV1 as OverlayCtx, WorldFieldOverlayErrorV1 as OverlayErr,
    },
    incremental_field_read::WorldFieldReadContextV1 as ReadCtx,
};
use std::{cell::Cell, path::PathBuf, sync::Arc};

pub(super) struct PutFaultWriter<'a, W> {
    sink: &'a mut W,
    armed: &'a Cell<bool>,
    stopped: &'a Cell<bool>,
    hits: &'a Cell<u64>,
    routing: bool,
    cancel: bool,
    io_error: &'static str,
}

impl<W: ValueNodeWriter> ValueNodeWriter for PutFaultWriter<'_, W> {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        let root_ref = bytes
            .windows(FIELD_MEMBER_DOMAIN.len())
            .position(|w| w == FIELD_MEMBER_DOMAIN)
            .is_some_and(|p| bytes.get(p + FIELD_MEMBER_DOMAIN.len() + 2) == Some(&10));
        self.sink.put_node(id, bytes)?;
        if self.armed.get() && (!self.routing || root_ref) {
            self.hits.set(self.hits.get() + 1);
            if self.cancel {
                self.stopped.set(true);
            } else {
                return Err(ValueTreeError::Io(std::io::Error::other(self.io_error)));
            }
        }
        Ok(())
    }
}
impl<W: ValueNodeWriter> StatePageWriter for PutFaultWriter<'_, W> {}
impl<W: ValueNodeReader> ValueNodeReader for PutFaultWriter<'_, W> {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        self.sink.read_node(id, max, memory, class)
    }
}

type ErrFn<'a> = &'a mut dyn FnMut() -> Option<ValueTreeError>;
type CancelFn<'a> = &'a mut dyn FnMut() -> bool;
pub(super) type PutFaultReadCtx<'a, 's> =
    ReadCtx<'a, StateSess<'s>, ValSess<'s>, ErrFn<'a>, CancelFn<'a>>;
pub(super) type PutFaultOverlayCtx<'t, 's, 'v> =
    OverlayCtx<'t, 's, 'v, StateSess<'s>, ValSess<'s>, ErrFn<'v>, CancelFn<'v>>;
pub(super) type PutFaultWriteCtx<'a, 's> =
    WriteCtx<'a, PutFaultWriter<'a, ValSess<'s>>, CancelFn<'a>>;

fn key_budget() -> SemanticKeyBudget {
    SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    }
}

pub(super) fn run_put_fault_suite<D, Q>(
    (modes, namespace, io_error): (usize, StateNamespaceV1, &'static str),
    (phys_io, log_io, write_limits, state_err): (
        PageIoBudget,
        ValueIoBudget,
        MemberRecordLimitsV1,
        fn(PageStoreError) -> ValueTreeError,
    ),
    mut make_dir: impl FnMut() -> (D, PathBuf),
    seed_fn: impl Fn(&Store, &MemoryBudget) -> RootSetV1,
    open_fn: impl Fn(&RootSetV1, &mut PutFaultReadCtx<'_, '_>) -> Q,
    prefix_fn: impl Fn(
        &mut Q,
        &mut PutFaultOverlayCtx<'_, '_, '_>,
        &mut PutFaultWriteCtx<'_, '_>,
        &ExecutionFence,
    ),
    fault_fn: impl Fn(
        usize,
        &Q,
        &mut PutFaultOverlayCtx<'_, '_, '_>,
        &mut PutFaultWriteCtx<'_, '_>,
        &PreparedGuard,
        &ExecutionFence,
    ) -> Result<(), OverlayErr>,
) {
    let tx_limits = TransactionLimits {
        max_reads: 160,
        max_writes: 16,
        max_facts: 4,
        max_pending_node_bytes: 4 << 20,
    };
    for mode in 0..modes {
        let (_dir, ops_path) = make_dir();
        let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
        let store = Store::create(&ops_path, memory.clone(), PageCompression::Raw).unwrap();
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
        let state = store
            .state_session(phys_io.clone(), MemoryClass::Ordinary)
            .unwrap();
        let values = store.value_session(phys_io.clone());
        let mut qualified = {
            let (mut io, mut keys) = (log_io.clone(), key_budget());
            let (mut take_err, mut never) = (|| state.take_read_error().map(state_err), || false);
            open_fn(
                &roots,
                &mut ReadCtx {
                    root: roots
                        .state
                        .iter()
                        .find(|r| r.namespace == namespace)
                        .unwrap(),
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
            )
        };
        let (armed, stopped, hits) = (Cell::new(false), Cell::new(false), Cell::new(0));
        let mut tx =
            ExecutionTransaction::begin(parent, [6; 32], &state, &memory, tx_limits).unwrap();
        let (mut oio, mut okeys) = (log_io.clone(), key_budget());
        let (mut take_oerr, mut ocancel) =
            (|| state.take_read_error().map(state_err), || stopped.get());
        let mut overlay: PutFaultOverlayCtx<'_, '_, '_> = OverlayCtx {
            transaction: &mut tx,
            values: ValueReadContext {
                source: &values,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut oio,
            },
            key_work: &mut okeys,
            semantic_bytes: 1024,
            record_bytes: 4096,
            take_state_error: &mut take_oerr,
            cancelled: &mut ocancel,
        };
        let mut physical_writer = store.value_session(phys_io.clone());
        let mut writer = PutFaultWriter {
            sink: &mut physical_writer,
            armed: &armed,
            stopped: &stopped,
            hits: &hits,
            routing: mode >= 2,
            cancel: mode % 2 == 1,
            io_error,
        };
        let (mut wio, mut wkeys) = (log_io.clone(), key_budget());
        let mut wcancel = || stopped.get();
        let mut write: PutFaultWriteCtx<'_, '_> = WriteCtx {
            sink: &mut writer,
            memory: &memory,
            io: &mut wio,
            key_work: &mut wkeys,
            limits: write_limits,
            cancelled: &mut wcancel,
        };
        prefix_fn(&mut qualified, &mut overlay, &mut write, &live);
        armed.set(mode < 4);
        if mode == 5 {
            overlay.values.io.nodes_remaining = 0;
        }
        let guard = overlay.transaction.guard();
        let res = fault_fn(mode, &qualified, &mut overlay, &mut write, &guard, &live);
        let ok = match mode {
            4 => matches!(res, Err(OverlayErr::Value(ValueTreeError::Invalid(_)))),
            5 => matches!(
                res,
                Err(OverlayErr::Value(ValueTreeError::ResourceLimited(_)))
            ),
            m if m % 2 == 1 => matches!(
                res,
                Err(OverlayErr::Value(ValueTreeError::Cancelled)
                    | OverlayErr::Member(MemberErr::Value(ValueTreeError::Cancelled)))
            ),
            _ => matches!(
                res,
                Err(OverlayErr::Member(MemberErr::Value(ValueTreeError::Io(_)))
                    | OverlayErr::Value(ValueTreeError::Io(_)))
            ),
        };
        assert!(ok, "mode={mode}: {res:?}");
        assert_eq!(hits.get(), u64::from(mode < 4));
        assert!(matches!(
            tx.seal(&guard, &live, 1),
            Err(ExecutionError::Aborted)
        ));
    }
}
