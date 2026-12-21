use super::{Directory, limits, logical, physical, state_error};
use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore as Store, PageCompression, StatePageSession as StateSess,
    ValuePageSession as ValSess,
};
use oasis7_formal_protocol::{
    incremental_execution::{
        AuthorityBinding, ExecutionError, ExecutionFence, ExecutionParent, ExecutionTransaction,
        PreparedGuard, RootSetV1, TransactionLimits,
    },
    incremental_state::{StateDeltaV1, StatePageWriter},
    incremental_value::{ValueNodeWriter, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_runtime::{
    incremental_field_member::{
        FIELD_MEMBER_DOMAIN, MemberRecordError as MemberErr, MemberRecordWriteContext as WriteCtx,
        SemanticKeyBudget,
    },
    incremental_field_overlay::{
        WorldFieldOverlayContextV1 as OverlayCtx, WorldFieldOverlayErrorV1 as OverlayErr,
    },
    incremental_field_read::WorldFieldReadContextV1 as ReadCtx,
};
use std::cell::Cell;

pub(super) struct FaultWriter<'a, W> {
    source: &'a mut W,
    active: &'a Cell<bool>,
    mode: usize,
    puts: &'a Cell<usize>,
    root_puts: &'a Cell<usize>,
    stop: &'a Cell<bool>,
    io_error: &'static str,
}

impl<W: ValueNodeWriter> ValueNodeWriter for FaultWriter<'_, W> {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        let root = bytes
            .windows(FIELD_MEMBER_DOMAIN.len() + 3)
            .any(|w| w.starts_with(FIELD_MEMBER_DOMAIN) && w[FIELD_MEMBER_DOMAIN.len() + 2] == 10);
        self.source.put_node(id, bytes)?;
        if self.active.get() {
            self.puts.set(self.puts.get() + 1);
            if root {
                self.root_puts.set(self.root_puts.get() + 1);
            }
            if matches!(self.mode, 3 | 4) && self.puts.get() == 1
                || matches!(self.mode, 5 | 6) && root
            {
                if matches!(self.mode, 3 | 5) {
                    return Err(ValueTreeError::Io(std::io::Error::other(self.io_error)));
                }
                self.stop.set(true);
            }
        }
        Ok(())
    }
}

impl<W: StatePageWriter> StatePageWriter for FaultWriter<'_, W> {
    fn put_state_pages_cancelled(
        &mut self,
        delta: &ReservedValue<StateDeltaV1>,
        memory: &MemoryBudget,
        cancel: &mut dyn FnMut() -> bool,
    ) -> Result<(), ValueTreeError> {
        self.source.put_state_pages_cancelled(delta, memory, cancel)
    }
}

#[derive(Clone, Copy)]
pub(super) enum FaultChangeKind {
    InitialReset,
    NoopZero,
    Mutate(usize),
    WrongDomain,
    WrongExpected,
}

type ErrFn<'a> = &'a mut dyn FnMut() -> Option<ValueTreeError>;
type CancelFn<'a> = &'a mut dyn FnMut() -> bool;
pub(super) type FaultReadCtx<'a, 's> =
    ReadCtx<'a, StateSess<'s>, ValSess<'s>, ErrFn<'a>, CancelFn<'a>>;
pub(super) type FaultOverlayCtx<'t, 's, 'v> =
    OverlayCtx<'t, 's, 'v, StateSess<'s>, ValSess<'s>, ErrFn<'v>, CancelFn<'v>>;
pub(super) type FaultWriteCtx<'a, 's> = WriteCtx<'a, FaultWriter<'a, ValSess<'s>>, CancelFn<'a>>;

fn key_budget() -> SemanticKeyBudget {
    SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    }
}

pub(super) fn run_overlay_getter_and_put_faults<Q: std::fmt::Debug>(
    put_io_error: &'static str,
    (qualify_semantic_bytes, qualify_record_bytes): (u64, u64),
    seed_fn: impl FnOnce(&Store, &MemoryBudget) -> RootSetV1,
    open_fn: impl FnOnce(&RootSetV1, &mut FaultReadCtx<'_, '_>) -> Q,
    mut change_fn: impl FnMut(
        &Q,
        FaultChangeKind,
        &mut FaultOverlayCtx<'_, '_, '_>,
        &mut FaultWriteCtx<'_, '_>,
        &PreparedGuard,
        &ExecutionFence,
    ) -> Result<Option<Q>, OverlayErr>,
    mut assert_zero_fn: impl FnMut(
        &Q,
        &mut FaultOverlayCtx<'_, '_, '_>,
        &PreparedGuard,
        &ExecutionFence,
    ),
) {
    let directory = Directory::new();
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let store = Store::create(
        &directory.0.join("faults"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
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
    let open_state = || {
        let s = store
            .state_session(physical(), MemoryClass::Ordinary)
            .unwrap();
        if cfg!(feature = "test_tier_full") {
            s
        } else {
            s.with_read_memo(256, 1 << 20).unwrap()
        }
    };
    let memo_state = (!cfg!(feature = "test_tier_full")).then(&open_state);
    let base = {
        let fresh;
        let state = match &memo_state {
            Some(s) => s,
            None => {
                fresh = open_state();
                &fresh
            }
        };
        let values = store.value_session(physical());
        let (mut io, mut keys) = (logical(), key_budget());
        let (mut take_err, mut never) = (|| state.take_read_error().map(state_error), || false);
        open_fn(
            &roots,
            &mut ReadCtx {
                root: &roots.state[0],
                state,
                values: ValueReadContext {
                    source: &values,
                    memory: &memory,
                    class: MemoryClass::Ordinary,
                    io: &mut io,
                },
                key_work: &mut keys,
                semantic_bytes: qualify_semantic_bytes,
                record_bytes: qualify_record_bytes,
                take_state_error: &mut take_err,
                cancelled: &mut never,
            },
        )
    };
    let tx_limits = TransactionLimits {
        max_reads: 32,
        max_writes: 8,
        max_facts: 4,
        max_pending_node_bytes: 4 << 20,
    };
    let recipes_dir = store.root().join("recipes");
    for mode in 0..12 {
        let (active, getter, stop) = (Cell::new(false), Cell::new(false), Cell::new(false));
        let (reads, writes) = (Cell::new(0usize), Cell::new(0usize));
        let (read_n, write_n) = (Cell::new(usize::MAX), Cell::new(usize::MAX));
        let (puts, root_puts) = (Cell::new(0usize), Cell::new(0usize));
        let fresh;
        let state = match &memo_state {
            Some(s) => s,
            None => {
                fresh = open_state();
                &fresh
            }
        };
        let values = store.value_session(physical());
        let mut tx =
            ExecutionTransaction::begin(parent.clone(), [6; 32], state, &memory, tx_limits)
                .unwrap();
        let (mut io, mut wio, mut keys, mut wkeys) =
            (logical(), logical(), key_budget(), key_budget());
        let mut take_err = || state.take_read_error().map(state_error);
        let mut ocancel = || {
            if active.get() {
                reads.set(reads.get() + 1);
                if !getter.get() && mode == 1 && reads.get() == read_n.get() + 1 {
                    return true;
                }
                if getter.get() {
                    writes.set(writes.get() + 1);
                }
            }
            stop.get()
        };
        let mut overlay: FaultOverlayCtx<'_, '_, '_> = OverlayCtx {
            transaction: &mut tx,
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
            cancelled: &mut ocancel,
        };
        let mut backend = store.value_session(physical());
        let mut writer = FaultWriter {
            source: &mut backend,
            active: &active,
            mode,
            puts: &puts,
            root_puts: &root_puts,
            stop: &stop,
            io_error: put_io_error,
        };
        let mut wcancel = || {
            if active.get() {
                writes.set(writes.get() + 1);
                if mode == 2 && writes.get() == write_n.get() + 1 {
                    return true;
                }
            }
            stop.get()
        };
        let mut write: FaultWriteCtx<'_, '_> = WriteCtx {
            sink: &mut writer,
            memory: &memory,
            io: &mut wio,
            key_work: &mut wkeys,
            limits: limits(),
            cancelled: &mut wcancel,
        };
        let stale = overlay.transaction.guard();
        let proof = change_fn(
            &base,
            FaultChangeKind::InitialReset,
            &mut overlay,
            &mut write,
            &stale,
            &live,
        )
        .unwrap()
        .unwrap();
        active.set(true);
        getter.set(true);
        let guard = overlay.transaction.guard();
        assert_zero_fn(&proof, &mut overlay, &guard, &live);
        read_n.set(reads.get());
        write_n.set(writes.get());
        assert!(read_n.get() > 0 && write_n.get() > 0);
        reads.set(0);
        writes.set(0);
        getter.set(false);
        let recipes = std::fs::read_dir(&recipes_dir).unwrap().count();
        if mode == 7 {
            overlay.values.io.nodes_remaining = 0;
        } else if mode == 8 {
            overlay.key_work.bytes_remaining = 0;
        }
        let kind = match mode {
            3..=6 => FaultChangeKind::Mutate(mode),
            9 => FaultChangeKind::WrongDomain,
            10 => FaultChangeKind::WrongExpected,
            _ => FaultChangeKind::NoopZero,
        };
        let guard = if mode == 11 {
            stale
        } else {
            overlay.transaction.guard()
        };
        let res = change_fn(&proof, kind, &mut overlay, &mut write, &guard, &live);
        if mode == 0 {
            assert!(res.unwrap().is_none());
            assert_eq!(reads.get(), read_n.get() + 1);
            assert_eq!(writes.get(), write_n.get() + 1);
            eprintln!(
                "independent getter N read={} write={}; NoOp N+1 read={} write={}",
                read_n.get(),
                write_n.get(),
                reads.get(),
                writes.get()
            );
            let guard = overlay.transaction.guard();
            tx.seal(&guard, &live, 1).unwrap();
            continue;
        }
        let ok = match mode {
            1 | 2 | 4 | 6 => matches!(
                res,
                Err(OverlayErr::Value(ValueTreeError::Cancelled)
                    | OverlayErr::Member(MemberErr::Value(ValueTreeError::Cancelled)))
            ),
            3 | 5 => matches!(
                res,
                Err(OverlayErr::Value(ValueTreeError::Io(_))
                    | OverlayErr::Member(MemberErr::Value(ValueTreeError::Io(_))))
            ),
            7 | 8 => matches!(
                res,
                Err(OverlayErr::Value(ValueTreeError::ResourceLimited(_)))
            ),
            9 | 10 => matches!(res, Err(OverlayErr::Value(ValueTreeError::Invalid(_)))),
            11 => matches!(res, Err(OverlayErr::Execution(ExecutionError::StaleGuard))),
            _ => unreachable!(),
        };
        assert!(ok, "mode{mode}: {res:?}");
        if mode == 1 {
            assert_eq!(reads.get(), read_n.get() + 1);
        } else if mode == 2 {
            assert_eq!(writes.get(), write_n.get() + 1);
        } else if matches!(mode, 3..=6) {
            assert_eq!(puts.get(), if mode <= 4 { 1 } else { 3 });
            assert_eq!(root_puts.get(), usize::from(mode >= 5));
            assert!(std::fs::read_dir(&recipes_dir).unwrap().count() > recipes);
        }
        let guard = overlay.transaction.guard();
        assert!(matches!(
            tx.seal(&guard, &live, 1),
            Err(ExecutionError::Aborted)
        ));
    }
}
