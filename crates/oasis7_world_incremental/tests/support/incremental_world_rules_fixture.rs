#![allow(dead_code)]
use super::*;
pub(super) fn descriptor() -> FieldDescriptor {
    FieldDescriptor {
        owner: FieldOwner::WorldState,
        name: "world_rules",
        shape: FieldShape::Value,
        destination: FieldDestination::State(Ns::Authorization),
    }
}

pub(super) fn limits() -> MemberRecordLimitsV1 {
    MemberRecordLimitsV1 {
        semantic_bytes: 1024,
        payload_bytes: 128,
        record_bytes: 8192,
    }
}
pub(super) type Rows = Vec<(Vec<u8>, [u8; 32])>;
pub(super) fn produce(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    source: &WorldState,
) -> Rows {
    let mut values = store.value_session(physical());
    let mut rows: Vec<ReservedValue<ExecutionWriteV1>> = Vec::with_capacity(8);
    let mut remaining = 8;
    let count = prepare_world_rule_effects_genesis_v1(
        source,
        &mut MemberRecordWriteContext {
            sink: &mut values,
            memory,
            io: &mut logical(),
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 8192,
            },
            limits: limits(),
            cancelled: || false,
        },
        &mut remaining,
        &mut |row| {
            assert_eq!(row.namespace, Ns::Authorization);
            assert_eq!(row.mutation.before, None);
            assert!(rows.len() < 8);
            rows.push(row);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(count as usize + 2, rows.len());
    rows.iter()
        .map(|row| (row.mutation.key.clone(), row.mutation.after.unwrap()))
        .collect()
}
pub(super) fn build(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    rows: &Rows,
) -> StateRootV1 {
    build_from(
        store,
        memory,
        &StateRootV1::empty(Ns::Authorization).unwrap(),
        &Vec::new(),
        rows,
    )
}
pub(super) fn build_from(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    parent: &StateRootV1,
    before: &Rows,
    rows: &Rows,
) -> StateRootV1 {
    let source = store
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    let work = memory.reserve(4 << 20, MemoryClass::Ordinary).unwrap();
    let before: std::collections::BTreeMap<_, _> =
        before.iter().map(|(k, v)| (k.as_slice(), *v)).collect();
    let after: std::collections::BTreeMap<_, _> =
        rows.iter().map(|(k, v)| (k.as_slice(), *v)).collect();
    let keys: std::collections::BTreeSet<_> = before.keys().chain(after.keys()).copied().collect();
    let writes = keys
        .into_iter()
        .filter_map(|key| {
            let old = before.get(key).copied();
            let new = after.get(key).copied();
            (old != new).then(|| StateWriteV1 {
                key: key.to_vec(),
                before: old,
                after: new,
            })
        })
        .collect();
    let delta = work.retain(StateDeltaV1::build(parent.clone(), writes, &source, 4 << 20).unwrap());
    assert_eq!(delta.after.leaf_count, rows.len() as u64);
    store
        .value_session(physical())
        .put_state_pages(&delta, memory)
        .unwrap();
    delta.after.clone()
}
pub(super) fn raw(store: &IncrementalPageStore, memory: &MemoryBudget, id: &[u8; 32]) -> Vec<u8> {
    let values = store.value_session(physical());
    let mut quota = logical();
    let mut reader = ValueReadContext {
        source: &values,
        memory,
        class: MemoryClass::Ordinary,
        io: &mut quota,
    };
    let root = reader.load_root(id).unwrap();
    let mut output = Vec::with_capacity(8192);
    reader
        .read_range(&root, 0, root.0.logical_len, &mut output, || false)
        .unwrap();
    output
}
pub(super) fn replace(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    rows: &Rows,
    target: &WorldFieldKeyV1,
    mutate: impl FnOnce(&mut Vec<u8>),
) -> Rows {
    let mut rows = rows.clone();
    let row = rows
        .iter_mut()
        .find(|(key, _)| key == target.as_bytes())
        .unwrap();
    let mut bytes = raw(store, memory, &row.1);
    mutate(&mut bytes);
    row.1 = write_value(
        &mut bytes.as_slice(),
        bytes.len() as u64,
        &mut store.value_session(physical()),
        memory,
        &mut logical(),
        || false,
    )
    .unwrap()
    .digest()
    .unwrap();
    rows
}

pub(super) fn state_error(error: PageStoreError) -> ValueTreeError {
    match error {
        PageStoreError::ResourceLimited(reason) => ValueTreeError::ResourceLimited(reason),
        PageStoreError::Memory(error) => ValueTreeError::Memory(error),
        PageStoreError::Cancelled => ValueTreeError::Cancelled,
        PageStoreError::Io(error) => ValueTreeError::Io(error),
        _ => ValueTreeError::Invalid("state page failure"),
    }
}

pub(super) fn authorization_roots(
    world_id: &str,
    root: &StateRootV1,
) -> oasis7_formal_protocol::incremental_execution::RootSetV1 {
    let mut roots =
        oasis7_formal_protocol::incremental_execution::RootSetV1::empty(world_id.into(), [3; 32])
            .unwrap();
    *roots
        .state
        .iter_mut()
        .find(|r| r.namespace == Ns::Authorization)
        .unwrap() = root.clone();
    roots
}

pub(super) struct FaultSink<'a, W> {
    pub(super) sink: &'a mut W,
    pub(super) written: &'a std::cell::Cell<usize>,
    pub(super) fail: bool,
    pub(super) message: &'static str,
}

impl<W: oasis7_formal_protocol::incremental_value::ValueNodeWriter>
    oasis7_formal_protocol::incremental_value::ValueNodeWriter for FaultSink<'_, W>
{
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        if self.fail && self.written.get() == 3 {
            return Err(ValueTreeError::Io(std::io::Error::other(self.message)));
        }
        self.sink.put_node(id, bytes)?;
        self.written.set(self.written.get() + 1);
        Ok(())
    }
}

pub(super) struct MissingChild<'a, M> {
    pub(super) source: &'a M,
    pub(super) digest: &'a str,
    pub(super) reached: std::cell::Cell<bool>,
}

impl<M: oasis7_formal_protocol::incremental_state::MerkleNodeReader>
    oasis7_formal_protocol::incremental_state::MerkleNodeReader for MissingChild<'_, M>
{
    type Node = M::Node;
    fn allocation_class(&self) -> Option<MemoryClass> {
        self.source.allocation_class()
    }
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        self.source.allocation_budget()
    }
    fn read_node(&self, digest: &str, max: usize) -> Result<Option<Self::Node>, String> {
        if digest == self.digest {
            self.reached.set(true);
            return Ok(None);
        }
        self.source.read_node(digest, max)
    }
}

#[allow(unused_macros)]
macro_rules! impl_world_rule_family_page_suite {
    (
        transfer_fn: $exercise_fn:ident,
        failure_test: $failure_test:ident,
        work_ty: $work_ty:ident,
        mark_fn: $mark_fn:ident,
        transfer_pages_fn: $transfer_pages_fn:ident,
        qualify_fn: $qualify_fn:ident,
        inspect_fn: $inspect_fn:ident,
        inspect_key: $inspect_key:expr,
        limit_reason: $limit_reason:literal,
        sink_failure_msg: $sink_failure_msg:literal
    ) => {
        #[cfg(feature = "test_tier_full")]
        fn $exercise_fn(
            compressions: &[oasis7_distfs_incremental::incremental_page_store::PageCompression],
        ) {
            for &compression in compressions {
                let original = Directory::new();
                let destination = Directory::new();
                let memory = MemoryBudget::new(32 << 20, 4 << 20).unwrap();
                let admission = memory.reserve(1 << 20, MemoryClass::Ordinary).unwrap();
                let store = IncrementalPageStore::create(
                    &original.0.join("pages"),
                    memory.clone(),
                    compression,
                )
                .unwrap();
                let roots = roots(&build(
                    &store,
                    &memory,
                    &produce_all(&store, &memory, &source()),
                ));
                let auth = roots
                    .state
                    .iter()
                    .find(|root| root.namespace == Ns::Authorization)
                    .unwrap();
                let target = IncrementalPageStore::create(
                    &destination.0.join("pages"),
                    memory.clone(),
                    compression,
                )
                .unwrap();
                let copied_count = {
                    let state = store
                        .state_session(physical(), MemoryClass::Ordinary)
                        .unwrap();
                    let values = store.value_session(physical());
                    let mut value_io = logical();
                    let mut keys = SemanticKeyBudget {
                        bytes_remaining: 8 << 20,
                    };
                    let mut context = WorldFieldReadContextV1 {
                        root: auth,
                        state: &state,
                        values: ValueReadContext {
                            source: &values,
                            memory: &memory,
                            class: MemoryClass::Ordinary,
                            io: &mut value_io,
                        },
                        key_work: &mut keys,
                        semantic_bytes: 1024,
                        record_bytes: 8192,
                        take_state_error: || state.take_read_error().map(state_error),
                        cancelled: || false,
                    };
                    let mut cells = 1_000_000;
                    let mut outer = scan();
                    let mut inner = scan();
                    let mut work = $work_ty {
                        outer_scan: &mut outer,
                        inner_scan: &mut inner,
                        cells: &mut cells,
                        max_payload_bytes: 165,
                        max_pages: 0,
                    };
                    assert!(matches!(
                        $mark_fn(&roots, &mut context, &mut work),
                        Err(ValueTreeError::ResourceLimited($limit_reason))
                    ));
                    work.max_pages = 32_768;
                    let mut sink = target.value_session(physical());
                    let pages =
                        $transfer_pages_fn(&roots, &mut context, &mut work, &mut sink).unwrap();
                    assert_eq!(pages.qualification().record_counts(), [1, 1]);
                    pages
                        .qualification()
                        .validate_binding(&roots.digest().unwrap())
                        .unwrap();
                    assert!(
                        pages.page_count() > auth.leaf_count as usize,
                        "actual nested state/value pages, not only outer leaves"
                    );
                    let mut readback_io = physical();
                    pages
                        .visit_pages(|id| {
                            let page = target
                                .read_page(
                                    id,
                                    64 << 10,
                                    MemoryClass::Ordinary,
                                    &mut readback_io,
                                    &std::sync::atomic::AtomicBool::new(false),
                                )
                                .unwrap();
                            assert_eq!(blake3::hash(&page).as_bytes(), id);
                            Ok::<_, ()>(())
                        })
                        .unwrap();
                    pages.page_count()
                };
                assert!(copied_count < 32_768);
                drop(target);
                drop(store);
                drop(admission);
                drop(memory);
                let cold_memory = MemoryBudget::new(8 << 20, 4 << 20).unwrap();
                let cold = IncrementalPageStore::open(
                    &destination.0.join("pages"),
                    cold_memory.clone(),
                    compression,
                    MemoryClass::Recovery,
                )
                .unwrap();
                let state = cold
                    .state_session(physical(), MemoryClass::Recovery)
                    .unwrap();
                let values = cold.value_session(physical());
                let mut value_io = logical();
                let mut keys = SemanticKeyBudget {
                    bytes_remaining: 8 << 20,
                };
                let mut context = WorldFieldReadContextV1 {
                    root: auth,
                    state: &state,
                    values: ValueReadContext {
                        source: &values,
                        memory: &cold_memory,
                        class: MemoryClass::Recovery,
                        io: &mut value_io,
                    },
                    key_work: &mut keys,
                    semantic_bytes: 1024,
                    record_bytes: 8192,
                    take_state_error: || state.take_read_error().map(state_error),
                    cancelled: || false,
                };
                let family = $qualify_fn(
                    &roots,
                    &mut context,
                    &mut scan(),
                    &mut scan(),
                    &mut 1_000_000,
                    165,
                )
                .unwrap();
                assert_eq!(family.record_counts(), [1, 1]);
                assert!(family.rules_present());
            }
        }

        #[cfg(feature = "test_tier_full")]
        #[test]
        fn $failure_test() {
            let original = Directory::new();
            let memory = MemoryBudget::new(32 << 20, 4 << 20).unwrap();
            let _source_admission = memory.reserve(1 << 20, MemoryClass::Ordinary).unwrap();
            let store = IncrementalPageStore::create(
                &original.0.join("pages"),
                memory.clone(),
                oasis7_distfs_incremental::incremental_page_store::PageCompression::Raw,
            )
            .unwrap();
            let roots = roots(&build(
                &store,
                &memory,
                &produce_all(&store, &memory, &source()),
            ));
            let auth = roots
                .state
                .iter()
                .find(|root| root.namespace == Ns::Authorization)
                .unwrap();
            let state = store
                .state_session(physical(), MemoryClass::Ordinary)
                .unwrap();
            let values = store.value_session(physical());
            let mut value_io = logical();
            let mut keys = SemanticKeyBudget {
                bytes_remaining: 8 << 20,
            };
            let mut outer = scan();
            let mut inner = scan();
            let mut cells = 1_000_000;
            let mut work = $work_ty {
                outer_scan: &mut outer,
                inner_scan: &mut inner,
                cells: &mut cells,
                max_payload_bytes: 165,
                max_pages: 32_768,
            };
            let written = std::cell::Cell::new(0);
            let cancel = std::cell::Cell::new(false);
            let child = {
                let mut context = WorldFieldReadContextV1 {
                    root: auth,
                    state: &state,
                    values: ValueReadContext {
                        source: &values,
                        memory: &memory,
                        class: MemoryClass::Ordinary,
                        io: &mut value_io,
                    },
                    key_work: &mut keys,
                    semantic_bytes: 1024,
                    record_bytes: 8192,
                    take_state_error: || state.take_read_error().map(state_error),
                    cancelled: || cancel.get() && written.get() >= 3,
                };
                for fail in [true, false] {
                    written.set(0);
                    cancel.set(!fail);
                    let directory = Directory::new();
                    let target = IncrementalPageStore::create(
                        &directory.0.join("pages"),
                        memory.clone(),
                        oasis7_distfs_incremental::incremental_page_store::PageCompression::Raw,
                    )
                    .unwrap();
                    let mut target_values = target.value_session(physical());
                    let mut sink = FaultSink {
                        sink: &mut target_values,
                        written: &written,
                        fail,
                        message: $sink_failure_msg,
                    };
                    let result = $transfer_pages_fn(&roots, &mut context, &mut work, &mut sink);
                    if fail {
                        assert!(matches!(result, Err(ValueTreeError::Io(_))));
                    } else {
                        assert!(matches!(result, Err(ValueTreeError::Cancelled)));
                    }
                    assert_eq!(
                        written.get(),
                        3,
                        "three actual successful puts precede failure/cancellation"
                    );
                    assert!(
                        std::fs::read_dir(directory.0.join("pages/recipes"))
                            .unwrap()
                            .next()
                            .is_some(),
                        "a physical prefix exists, yet no completed collection escaped"
                    );
                }
                cancel.set(false);
                $inspect_fn($inspect_key, &mut context)
                    .unwrap()
                    .expect("actual authenticated child reference")
            };
            let missing = MissingChild {
                source: &state,
                digest: &child.node_root,
                reached: std::cell::Cell::new(false),
            };
            let mut context = WorldFieldReadContextV1 {
                root: auth,
                state: &missing,
                values: ValueReadContext {
                    source: &values,
                    memory: &memory,
                    class: MemoryClass::Ordinary,
                    io: &mut value_io,
                },
                key_work: &mut keys,
                semantic_bytes: 1024,
                record_bytes: 8192,
                take_state_error: || state.take_read_error().map(state_error),
                cancelled: || false,
            };
            assert!(matches!(
                $mark_fn(&roots, &mut context, &mut work),
                Err(ValueTreeError::Invalid(_))
            ));
            assert!(
                missing.reached.get(),
                "the actual typed child edge was traversed"
            );
        }
    };
}
#[allow(unused_imports)]
pub(super) use impl_world_rule_family_page_suite;
