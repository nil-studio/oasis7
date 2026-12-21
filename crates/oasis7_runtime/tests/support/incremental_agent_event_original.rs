use super::support::{original_limits as limits, whole_logical, whole_physical};
use super::*;
use oasis7_distfs_incremental::incremental_page_store::{
    PageStoreError, objects::ObjectStreamWriteError,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionTransaction},
    incremental_value::ValueTreeError,
};
use oasis7_runtime::{
    AgentEventContext, AgentEventOriginalStreamV1, AgentEventOriginalV1, BodyMutationContext,
    BodyMutationError,
};
use std::{cell::Cell, sync::atomic::Ordering};

fn recipes(path: &std::path::Path) -> usize {
    std::fs::read_dir(path.join("recipes")).unwrap().count()
}
#[test]
fn actual_original_last_flush_cancellation_and_io_quota_abort_all_outer_state() {
    for mode in 0..3 {
        let directory = Directory::new();
        let root = directory.0.join("original-final-flush");
        let (world, parent) = {
            let memory = MemoryBudget::new(32 << 20, 4 << 20).unwrap();
            let store =
                IncrementalPageStore::create(&root, memory.clone(), PageCompression::Raw).unwrap();
            fixture(&store, &memory)
        };
        let memory = MemoryBudget::new(16 << 20, 4 << 20).unwrap();
        let store = IncrementalPageStore::open(
            &root,
            memory.clone(),
            PageCompression::Raw,
            MemoryClass::Ordinary,
        )
        .unwrap();
        let state = store
            .state_session(physical(), MemoryClass::Ordinary)
            .unwrap();
        let values = store.value_session(physical());
        let mut sink = store.value_session(physical());
        let atomic = AtomicBool::new(false);
        let phase = Cell::new(false);
        let baseline = Cell::new(usize::MAX);
        let mut physical_io = physical();
        let mut logical_io = logical();
        let objects =
            IncrementalObjectStore::open(&store, MemoryClass::Ordinary, &mut physical_io, &atomic)
                .unwrap();
        if mode == 2 {
            physical_io.writes_remaining = 0;
        }
        let live = parent.fence().unwrap();
        let mut tx =
            ExecutionTransaction::begin(parent, [4; 32], &state, &memory, limits()).unwrap();
        tx.write(Ns::Business, b"successful-outer-prefix", Some([9; 32]))
            .unwrap();
        let expected = Cell::new([0; 32]);
        let result = world.contribute_iws_agent_event(
            &event(&world, 1, false),
            &mut tx,
            &mut AgentEventContext {
                values: &values,
                mutation: BodyMutationContext {
                    sink: &mut sink,
                    memory: &memory,
                    io: &mut support::logical(),
                    cancelled: || mode == 0 && phase.get() && recipes(&root) > baseline.get(),
                },
                persist_original: |original: &mut dyn AgentEventOriginalV1| {
                    expected.set(original.original_id());
                    original.persist_to(
                        &mut |stream: &mut dyn AgentEventOriginalStreamV1,
                              cancelled: &mut dyn FnMut() -> bool| {
                            let mut combined = || {
                                let stop = cancelled();
                                if mode == 1 && phase.get() && recipes(&root) > baseline.get() {
                                    atomic.store(true, Ordering::Release);
                                }
                                stop
                            };
                            objects
                                .write_object_from_stream(
                                    stream.original_bytes(),
                                    stream.original_id(),
                                    &mut ObjectIo {
                                        physical: &mut physical_io,
                                        logical: &mut logical_io,
                                        class: MemoryClass::Ordinary,
                                        cancelled: &atomic,
                                    },
                                    &mut combined,
                                    |out| {
                                        stream.write_to(out)?;
                                        baseline.set(recipes(&root));
                                        phase.set(true);
                                        Ok(())
                                    },
                                )
                                .map(|_| ())
                                .map_err(|e| match e {
                                    ObjectStreamWriteError::Producer(e) => e,
                                    ObjectStreamWriteError::Store(PageStoreError::Cancelled) => {
                                        ValueTreeError::Cancelled.into()
                                    }
                                    ObjectStreamWriteError::Store(
                                        PageStoreError::ResourceLimited(s),
                                    ) => ExecutionError::ResourceLimited(s).into(),
                                    ObjectStreamWriteError::Store(e) => {
                                        BodyMutationError::Original(Box::new(e))
                                    }
                                })
                        },
                    )
                },
                max_event_bytes: 4096,
                original_work: original_work(),
            },
        );
        if mode < 2 {
            assert!(
                phase.get() && recipes(&root) > baseline.get(),
                "must cancel after this attempt really published a new recipe"
            );
            assert!(
                matches!(
                    result,
                    Err(BodyMutationError::Value(ValueTreeError::Cancelled))
                ),
                "mode={mode} result={result:?}"
            );
            assert!(
                !root
                    .join("objects")
                    .join(hex::encode(expected.get()))
                    .exists(),
                "cancelled final pack must not publish an original locator"
            );
        } else {
            assert!(
                matches!(
                    result,
                    Err(BodyMutationError::Execution(
                        ExecutionError::ResourceLimited(_)
                    ))
                ),
                "result={result:?}"
            );
        }
        let guard = tx.guard();
        assert!(matches!(
            tx.seal(&guard, &live, 0),
            Err(ExecutionError::Aborted)
        ));
    }
}

#[test]
fn fake_completed_sink_does_not_create_a_readable_fact_original() {
    use oasis7_formal_protocol::incremental_material::OriginalObjectStreamReader;
    let directory = Directory::new();
    let root = directory.0.join("fake-original-sink");
    let (world, parent) = {
        let memory = MemoryBudget::new(32 << 20, 4 << 20).unwrap();
        let store =
            IncrementalPageStore::create(&root, memory.clone(), PageCompression::Raw).unwrap();
        fixture(&store, &memory)
    };
    let memory = MemoryBudget::new(16 << 20, 4 << 20).unwrap();
    let store = IncrementalPageStore::open(
        &root,
        memory.clone(),
        PageCompression::Raw,
        MemoryClass::Ordinary,
    )
    .unwrap();
    let state = store
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    let values = store.value_session(physical());
    let mut sink = store.value_session(physical());
    let live = parent.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(parent, [4; 32], &state, &memory, limits()).unwrap();
    world
        .contribute_iws_agent_event(
            &event(&world, 1, false),
            &mut tx,
            &mut AgentEventContext {
                values: &values,
                mutation: BodyMutationContext {
                    sink: &mut sink,
                    memory: &memory,
                    io: &mut support::logical(),
                    cancelled: || false,
                },
                persist_original: |producer: &mut dyn AgentEventOriginalV1| {
                    producer.persist_to(
                        &mut |stream: &mut dyn AgentEventOriginalStreamV1,
                              _: &mut dyn FnMut() -> bool| {
                            stream.write_to(&mut std::io::sink())
                        },
                    )
                },
                max_event_bytes: 4096,
                original_work: original_work(),
            },
        )
        .unwrap();
    let guard = tx.guard();
    let provisional = tx.seal(&guard, &live, 0).unwrap();
    assert_eq!(provisional.record.facts.len(), 1);
    let id = provisional.record.facts[0].id;
    let cancelled = AtomicBool::new(false);
    let mut physical = whole_physical();
    let mut logical = whole_logical();
    let objects =
        IncrementalObjectStore::open(&store, MemoryClass::Ordinary, &mut physical, &cancelled)
            .unwrap();
    let mut io = ObjectIo {
        physical: &mut physical,
        logical: &mut logical,
        class: MemoryClass::Ordinary,
        cancelled: &cancelled,
    };
    let result =
        objects
            .original_reader(&mut io)
            .stream_original(&id, 4096, &memory, &mut std::io::sink());
    assert!(matches!(result,Err(PageStoreError::Missing(missing)) if missing==id));
    assert!(!root.join("objects").join(hex::encode(id)).exists());
}
