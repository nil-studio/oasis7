use super::{Directory, logical, physical_scope, state_error};
use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore, PageCompression, StatePageSession, ValuePageSession,
};
use oasis7_formal_protocol::{
    incremental_execution::{
        AuthorityBinding, ExecutionError, ExecutionFence, ExecutionParent, ExecutionTransaction,
        PreparedGuard, RootSetV1, TransactionLimits,
    },
    incremental_state::{MerkleNodeReader, StateNamespaceV1, StateRootV1},
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_runtime::{
    incremental_field_member::{MemberRecordLimitsV1, MemberRecordWriteContext, SemanticKeyBudget},
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_field_read::WorldFieldReadContextV1,
};
use std::sync::Arc;

pub(super) struct Fault<'a, R> {
    source: &'a R,
    pool: MemoryBudget,
    state: bool,
    undercharged: bool,
}

impl<R: ValueNodeReader> ValueNodeReader for Fault<'_, R> {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        let page = self.source.read_node(id, max, memory, class)?;
        if page.starts_with(b"oasis7.iws.state-page.v1\0") == self.state {
            let charge = if self.undercharged {
                memory.reserve(1, class)?
            } else {
                self.pool.reserve(page.len(), MemoryClass::Ordinary)?
            };
            return Ok(Arc::new(charge.retain(page.to_vec())));
        }
        Ok(page)
    }
}

struct AllocationContract<'a, M> {
    source: &'a M,
    pool: &'a MemoryBudget,
    class: MemoryClass,
}

impl<M: MerkleNodeReader> MerkleNodeReader for AllocationContract<'_, M> {
    type Node = M::Node;
    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(self.class)
    }
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(self.pool)
    }
    fn read_node(&self, id: &str, max: usize) -> Result<Option<Self::Node>, String> {
        self.source.read_node(id, max)
    }
}

type ErrFn<'a> = &'a mut dyn FnMut() -> Option<ValueTreeError>;
type CancelFn<'a> = &'a mut dyn FnMut() -> bool;
pub(super) type CarrierTransferCtx<'a, M, R> =
    WorldFieldReadContextV1<'a, M, R, ErrFn<'a>, CancelFn<'a>>;
pub(super) type CarrierReadCtx<'a, 's> =
    CarrierTransferCtx<'a, StatePageSession<'s>, ValuePageSession<'s>>;
pub(super) type CarrierOverlayCtx<'t, 's, 'v, R> =
    WorldFieldOverlayContextV1<'t, 's, 'v, StatePageSession<'s>, R, ErrFn<'v>, CancelFn<'v>>;
pub(super) type CarrierWriteCtx<'a, 's> =
    MemberRecordWriteContext<'a, ValuePageSession<'s>, CancelFn<'a>>;

pub(super) trait SourceCarriersTransfer {
    const NAMESPACE: StateNamespaceV1;
    const USE_READ_MEMO_FAST: bool;
    const LABEL: &'static str;

    fn seed(&self, store: &IncrementalPageStore, memory: &MemoryBudget) -> RootSetV1;
    fn transfer_pages<M: MerkleNodeReader, R: ValueNodeReader>(
        &self,
        roots: &RootSetV1,
        context: &mut CarrierTransferCtx<'_, M, R>,
        sink: &mut ValuePageSession<'_>,
    ) -> Result<(), ValueTreeError>;
}

fn with_read_ctx<M: MerkleNodeReader, R: ValueNodeReader, U>(
    root: &StateRootV1,
    state: &M,
    values: &R,
    memory: &MemoryBudget,
    mut take_err: impl FnMut() -> Option<ValueTreeError>,
    f: impl FnOnce(&mut CarrierTransferCtx<'_, M, R>) -> U,
) -> U {
    let (mut io, mut keys) = (
        logical(),
        SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        },
    );
    let mut never = || false;
    f(&mut WorldFieldReadContextV1 {
        root,
        state,
        values: ValueReadContext {
            source: values,
            memory,
            class: MemoryClass::Ordinary,
            io: &mut io,
        },
        key_work: &mut keys,
        semantic_bytes: 1024,
        record_bytes: 4096,
        take_state_error: &mut take_err,
        cancelled: &mut never,
    })
}

fn with_overlay_ctx<'s, R: ValueNodeReader, U>(
    tx: &mut ExecutionTransaction<'s, StatePageSession<'s>>,
    state: &'s StatePageSession<'s>,
    source: &R,
    memory: &MemoryBudget,
    f: impl FnOnce(&mut CarrierOverlayCtx<'_, 's, '_, R>) -> U,
) -> U {
    let (mut io, mut keys) = (
        logical(),
        SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        },
    );
    let mut take_err = || state.take_read_error().map(state_error);
    let mut never = || false;
    f(&mut WorldFieldOverlayContextV1 {
        transaction: tx,
        values: ValueReadContext {
            source,
            memory,
            class: MemoryClass::Ordinary,
            io: &mut io,
        },
        key_work: &mut keys,
        semantic_bytes: 1024,
        record_bytes: 4096,
        take_state_error: &mut take_err,
        cancelled: &mut never,
    })
}

pub(super) fn run_source_carriers_case<T: SourceCarriersTransfer, Q>(
    case: &T,
    open_fn: impl FnOnce(&RootSetV1, &mut CarrierReadCtx<'_, '_>) -> Q,
    mut change_fn: impl FnMut(
        &Q,
        &mut CarrierOverlayCtx<'_, '_, '_, ValuePageSession<'_>>,
        &mut CarrierWriteCtx<'_, '_>,
        &PreparedGuard,
        &ExecutionFence,
    ) -> Q,
    mut read_fn: impl FnMut(
        &Q,
        &mut CarrierOverlayCtx<'_, '_, '_, Fault<'_, ValuePageSession<'_>>>,
        &PreparedGuard,
        &ExecutionFence,
    ) -> Result<(), WorldFieldOverlayErrorV1>,
) {
    let directory = Directory::new();
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let store = IncrementalPageStore::create(
        &directory.0.join("overlay"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let roots = case.seed(&store, &memory);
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
        let mut s = store
            .state_session(physical_scope(), MemoryClass::Ordinary)
            .unwrap();
        if T::USE_READ_MEMO_FAST && !cfg!(feature = "test_tier_full") {
            s = s.with_read_memo(256, 1 << 20).unwrap();
        }
        s
    };
    let state = open_state();
    let values = store.value_session(physical_scope());
    let top = roots
        .state
        .iter()
        .find(|r| r.namespace == T::NAMESPACE)
        .unwrap();
    let base = with_read_ctx(
        top,
        &state,
        &values,
        &memory,
        || state.take_read_error().map(state_error),
        |ctx| open_fn(&roots, ctx),
    );
    let limits = TransactionLimits {
        max_reads: 32,
        max_writes: 8,
        max_facts: 4,
        max_pending_node_bytes: 4 << 20,
    };
    for state_pages in [false, true] {
        for undercharged in [false, true] {
            let state = open_state();
            let good = store.value_session(physical_scope());
            let mut backend = store.value_session(physical_scope());
            let mut tx =
                ExecutionTransaction::begin(parent.clone(), [6; 32], &state, &memory, limits)
                    .unwrap();
            let guard = tx.guard();
            let proof = with_overlay_ctx(&mut tx, &state, &good, &memory, |overlay| {
                let (mut wio, mut wkeys) = (
                    logical(),
                    SemanticKeyBudget {
                        bytes_remaining: 1 << 20,
                    },
                );
                let mut never_w = || false;
                change_fn(
                    &base,
                    overlay,
                    &mut MemberRecordWriteContext {
                        sink: &mut backend,
                        memory: &memory,
                        io: &mut wio,
                        key_work: &mut wkeys,
                        limits: MemberRecordLimitsV1 {
                            semantic_bytes: 1024,
                            payload_bytes: 165,
                            record_bytes: 4096,
                        },
                        cancelled: &mut never_w,
                    },
                    &guard,
                    &live,
                )
            });
            let fault = Fault {
                source: &good,
                pool: MemoryBudget::new(4 << 20, 0).unwrap(),
                state: state_pages,
                undercharged,
            };
            let guard = tx.guard();
            let result = with_overlay_ctx(&mut tx, &state, &fault, &memory, |overlay| {
                read_fn(&proof, overlay, &guard, &live)
            });
            assert!(
                matches!(
                    result,
                    Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(_)))
                ),
                "point state={state_pages} undercharged={undercharged}: {result:?}"
            );
            let guard = tx.guard();
            assert!(matches!(
                tx.seal(&guard, &live, 1),
                Err(ExecutionError::Aborted)
            ));
            if !state_pages {
                let transfer = with_read_ctx(
                    &roots.state[0],
                    &state,
                    &fault,
                    &memory,
                    || None,
                    |ctx| case.transfer_pages(&roots, ctx, &mut backend),
                );
                assert!(
                    matches!(transfer, Err(ValueTreeError::Invalid(_))),
                    "transfer state={state_pages} undercharged={undercharged}"
                );
            }
            eprintln!(
                "{} source state={state_pages} undercharged={undercharged}: point refused and prefix aborted; value transfer checked separately",
                T::LABEL
            );
        }
    }
}

pub(super) fn run_typed_transfer_state_contract_case<T: SourceCarriersTransfer>(case: &T) {
    let directory = Directory::new();
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let store = IncrementalPageStore::create(
        &directory.0.join("state-contract"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let roots = case.seed(&store, &memory);
    let state = store
        .state_session(physical_scope(), MemoryClass::Ordinary)
        .unwrap();
    let values = store.value_session(physical_scope());
    let foreign = MemoryBudget::new(4 << 20, 0).unwrap();
    for wrong_class in [false, true] {
        let source = AllocationContract {
            source: &state,
            pool: if wrong_class { &memory } else { &foreign },
            class: if wrong_class {
                MemoryClass::Recovery
            } else {
                MemoryClass::Ordinary
            },
        };
        let mut sink = store.value_session(physical_scope());
        let result = with_read_ctx(
            &roots.state[0],
            &source,
            &values,
            &memory,
            || state.take_read_error().map(state_error),
            |ctx| case.transfer_pages(&roots, ctx, &mut sink),
        );
        assert!(
            matches!(result, Err(ValueTreeError::Invalid(_))),
            "state contract wrong_class={wrong_class}"
        );
    }
}
