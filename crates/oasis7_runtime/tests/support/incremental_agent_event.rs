#![allow(dead_code)]
use oasis7_agent_api::world_action::{BodyKernelView, GeoPos};
use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore, PageCompression, PageIoBudget, PageStoreError,
    objects::{IncrementalObjectStore, ObjectIo, ObjectStreamWriteError},
};
use oasis7_formal_protocol::{
    incremental_execution::{
        AuthorityBinding, ExecutionParent, ExecutionTransaction, PreparedTransition, RootSetV1,
        TransactionLimits, TransitionVerifier,
    },
    incremental_state::{StateDeltaV1, StateNamespaceV1 as Ns, StatePageWriter, StateWriteV1},
    incremental_value::{ValueIoBudget, ValueStreamWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_runtime::{
    AgentCell, AgentEventContext, AgentEventOriginalStreamV1, AgentEventOriginalV1,
    BodyMutationContext, BodyMutationError, CausedBy, DomainEvent, World, WorldEvent,
    WorldEventBody, WorldState,
    incremental_agent_genesis::AgentGenesisContext,
    incremental_event_fields::{EVENT_SEQUENCE_KEY_V1, EventSequenceV1},
};
use oasis7_world_state::AgentState;
use std::{cell::Cell, collections::BTreeMap, io::Write, sync::atomic::AtomicBool};

pub fn physical() -> PageIoBudget {
    PageIoBudget {
        reads_remaining: 100_000,
        read_bytes_remaining: 128 << 20,
        writes_remaining: 100_000,
        write_bytes_remaining: 128 << 20,
    }
}
// Complete staging+seal over packed fixture pages: measured maximum107859
// reads for the first move. Keep a finite128Ki operation /128MiB byte scope;
// production/cold memory and per-field logical control-read limits are unchanged.
pub fn state_physical() -> PageIoBudget {
    PageIoBudget {
        reads_remaining: 128 << 10,
        ..physical()
    }
}
pub fn logical() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 128 << 20,
        write_bytes_remaining: 128 << 20,
    }
}
pub fn original_work() -> oasis7_wasm_abi::CanonicalCborWorkV1 {
    oasis7_wasm_abi::CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 32,
        max_map_keys: 64,
        max_key_bytes: 1024,
    }
}
pub fn persist_original(
    original: &mut dyn AgentEventOriginalV1,
    objects: &IncrementalObjectStore<'_>,
    io: &mut ObjectIo<'_>,
) -> Result<(), BodyMutationError> {
    original.persist_to(&mut |stream: &mut dyn AgentEventOriginalStreamV1,
                              cancelled: &mut dyn FnMut() -> bool| {
        let id = stream.original_id();
        let length = stream.original_bytes();
        objects
            .write_object_from_stream(length, id, io, cancelled, |output| stream.write_to(output))
            .map(|_| ())
            .map_err(|error| match error {
                ObjectStreamWriteError::Producer(error) => error,
                ObjectStreamWriteError::Store(PageStoreError::Memory(error)) => {
                    oasis7_formal_protocol::incremental_execution::ExecutionError::Memory(error)
                        .into()
                }
                ObjectStreamWriteError::Store(PageStoreError::ResourceLimited(label)) => {
                    oasis7_formal_protocol::incremental_execution::ExecutionError::ResourceLimited(
                        label,
                    )
                    .into()
                }
                ObjectStreamWriteError::Store(PageStoreError::Cancelled) => {
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled.into()
                }
                ObjectStreamWriteError::Store(error) => {
                    BodyMutationError::Original(Box::new(error))
                }
            })
    })
}

pub struct Directory(pub std::path::PathBuf);
impl Directory {
    pub fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("oasis7-agent-event-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

pub fn fixture(store: &IncrementalPageStore, memory: &MemoryBudget) -> (World, ExecutionParent) {
    let mut state = WorldState {
        time: 11,
        ..WorldState::default()
    };
    let mut agent = AgentState::new("alice", GeoPos::new(0, 0, 0));
    agent.body_view = BodyKernelView {
        mass_kg: 10,
        radius_cm: 10,
        thrust_limit: 10,
        cross_section_cm2: 10,
    };
    state
        .agents
        .insert("alice".into(), AgentCell::new(agent, 3));
    let world = World::new_with_state(state);
    let mut fields = BTreeMap::<u8, Vec<StateWriteV1>>::new();
    let mut sink = store.value_session(physical());
    world
        .write_iws_agent_genesis_fields(
            "alice",
            &mut AgentGenesisContext {
                mutation: BodyMutationContext {
                    sink: &mut sink,
                    memory,
                    io: &mut logical(),
                    cancelled: || false,
                },
                emit: |ns, key: &[u8], id| {
                    fields.entry(ns as u8).or_default().push(StateWriteV1 {
                        key: key.to_vec(),
                        before: None,
                        after: Some(id),
                    });
                    Ok(())
                },
                mailbox_original: |_: u64, _: &DomainEvent| panic!("fixture mailbox is empty"),
                max_scalar_bytes: 4096,
            },
        )
        .unwrap();
    world
        .write_iws_clock_genesis(
            &mut BodyMutationContext {
                sink: &mut sink,
                memory,
                io: &mut logical(),
                cancelled: || false,
            },
            |key, id| {
                fields
                    .entry(Ns::Allocator as u8)
                    .or_default()
                    .push(StateWriteV1 {
                        key: key.to_vec(),
                        before: None,
                        after: Some(id),
                    });
                Ok(())
            },
        )
        .unwrap();
    {
        let (key, bytes) = (
            EVENT_SEQUENCE_KEY_V1,
            EventSequenceV1 { next: 1, era: 0 }
                .canonical_bytes()
                .to_vec(),
        );
        let mut quota = logical();
        let mut writer =
            ValueStreamWriter::new(&mut sink, memory, &mut quota, bytes.len() as u64, || false)
                .unwrap();
        writer.write_all(&bytes).unwrap();
        let id = writer.finish().unwrap().digest().unwrap();
        fields
            .entry(Ns::Allocator as u8)
            .or_default()
            .push(StateWriteV1 {
                key: key.to_vec(),
                before: None,
                after: Some(id),
            });
    }
    let mut parent = ExecutionParent {
        commit: [1; 32],
        roots: RootSetV1::empty("agent-event-physical".into(), [2; 32]).unwrap(),
        authority: AuthorityBinding {
            token: [3; 32],
            epoch: 0,
        },
    };
    let source = store
        .state_session(state_physical(), MemoryClass::Ordinary)
        .unwrap();
    let cancelled = AtomicBool::new(false);
    for (namespace, mut writes) in fields {
        // Genesis emits in field traversal order; StateDelta requires unique
        // canonical key order. This bounded fixture is the batch owner.
        writes.sort_unstable_by(|a, b| a.key.cmp(&b.key));
        assert!(writes.windows(2).all(|pair| pair[0].key != pair[1].key));
        let index = namespace as usize - 1;
        let mut charge = memory
            .reserve(
                writes.len() * (512 << 10) + (128 << 10),
                MemoryClass::Ordinary,
            )
            .unwrap();
        let delta =
            StateDeltaV1::build(parent.roots.state[index].clone(), writes, &source, 4 << 20)
                .unwrap();
        // Construction scratch is dead before physical encoding. Retain every
        // actual owned capacity instead of overlapping its conservative build
        // workspace with Zstd's independent16MiB encode workspace.
        let heap = delta_heap(&delta);
        let retained = charge.split(heap).unwrap();
        drop(charge);
        let delta = retained.retain(delta);
        sink.put_state_pages_cancelled(&delta, memory, &mut || false)
            .unwrap();
        parent.roots.state[index] = delta.after.clone();
    }
    drop(IncrementalObjectStore::create(store, &mut physical(), &cancelled).unwrap());
    (world, parent)
}

fn delta_heap(delta: &StateDeltaV1) -> usize {
    use oasis7_formal_protocol::incremental_state::{StateNodeWriteV1, StateRootV1};
    let StateDeltaV1 {
        before,
        after,
        writes,
        new_nodes,
    } = delta;
    let mut heap = std::mem::size_of::<StateDeltaV1>();
    let mut add = |n: usize| {
        heap = heap.checked_add(n).unwrap();
    };
    for root in [before, after] {
        let StateRootV1 {
            namespace: _,
            node_root,
            leaf_count: _,
        } = root;
        add(node_root.capacity());
    }
    add(writes
        .capacity()
        .checked_mul(std::mem::size_of::<StateWriteV1>())
        .unwrap());
    for write in writes {
        let StateWriteV1 {
            key,
            before: _,
            after: _,
        } = write;
        add(key.capacity());
    }
    add(new_nodes
        .capacity()
        .checked_mul(std::mem::size_of::<StateNodeWriteV1>())
        .unwrap());
    for node in new_nodes {
        let StateNodeWriteV1 { digest, bytes } = node;
        add(digest.capacity());
        add(bytes.capacity());
    }
    heap
}

pub fn event(world: &World, id: u64, movement: bool) -> WorldEvent {
    WorldEvent {
        id,
        time: 11,
        caused_by: Some(CausedBy::Action(7)),
        body: WorldEventBody::Domain(if movement {
            DomainEvent::AgentMoved {
                agent_id: "alice".into(),
                from: GeoPos::new(999, 999, 999),
                to: if id == 1 {
                    GeoPos::new(3, 4, 5)
                } else {
                    GeoPos::new(0, 7, 8)
                },
            }
        } else {
            let mut view = world.state().agents["alice"].state.body_view.clone();
            view.mass_kg += id;
            DomainEvent::BodyAttributesUpdated {
                agent_id: "alice".into(),
                view,
                reason: "physical body event".into(),
            }
        }),
    }
}

pub fn contribute(
    world: &World,
    event: &WorldEvent,
    parent: ExecutionParent,
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
) -> ReservedValue<PreparedTransition> {
    let source = store
        .state_session(state_physical(), MemoryClass::Ordinary)
        .unwrap();
    let mut sink = store.value_session(physical());
    let values = store.value_session(physical());
    let cancelled = AtomicBool::new(false);
    let mut physical_io = physical();
    let objects =
        IncrementalObjectStore::open(store, MemoryClass::Ordinary, &mut physical_io, &cancelled)
            .unwrap();
    let live = parent.fence().unwrap();
    let mut txn = ExecutionTransaction::begin(
        parent,
        [4; 32],
        &source,
        memory,
        TransactionLimits {
            max_reads: 16,
            max_writes: 16,
            max_facts: 16,
            max_pending_node_bytes: 4 << 20,
        },
    )
    .unwrap();
    let before_contribute = source.remaining_io().unwrap();
    world
        .contribute_iws_agent_event(
            event,
            &mut txn,
            &mut AgentEventContext {
                values: &values,
                mutation: BodyMutationContext {
                    sink: &mut sink,
                    memory,
                    io: &mut logical(),
                    cancelled: || false,
                },
                persist_original: |original: &mut dyn AgentEventOriginalV1| {
                    persist_original(
                        original,
                        &objects,
                        &mut ObjectIo {
                            physical: &mut physical_io,
                            logical: &mut logical(),
                            class: MemoryClass::Ordinary,
                            cancelled: &cancelled,
                        },
                    )
                },
                max_event_bytes: 1 << 20,
                original_work: original_work(),
            },
        )
        .unwrap();
    let after_contribute = source.remaining_io().unwrap();
    let guard = txn.guard();
    let sealed = txn.seal(&guard, &live, 0);
    eprintln!(
        "Agent candidate State probe event={} before={before_contribute:?} afterContribute={after_contribute:?} afterSeal={:?}",
        event.id,
        source.remaining_io()
    );
    sealed.unwrap()
}

pub fn whole_physical() -> PageIoBudget {
    PageIoBudget {
        reads_remaining: 4_000_000,
        read_bytes_remaining: 512 << 20,
        writes_remaining: 1_000_000,
        write_bytes_remaining: 512 << 20,
    }
}
pub fn whole_logical() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 512 << 20,
        write_bytes_remaining: 512 << 20,
    }
}
pub fn original_limits() -> TransactionLimits {
    TransactionLimits {
        max_reads: 16,
        max_writes: 16,
        max_facts: 4,
        max_pending_node_bytes: 4 << 20,
    }
}
struct HashOutput {
    hash: blake3::Hasher,
    length: u64,
}
impl Write for HashOutput {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.hash.update(b);
        self.length += b.len() as u64;
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
pub fn exercise_large_originals(sizes: &[usize]) {
    for &length in sizes {
        let directory = Directory::new();
        let root = directory.0.join("original-large");
        let (id, encoded) = {
            let input = MemoryBudget::new(128 << 20, 4 << 20).unwrap();
            let _input = input
                .reserve(length + (2 << 20), MemoryClass::Ordinary)
                .unwrap();
            let (world, parent) = {
                let memory = MemoryBudget::new(32 << 20, 4 << 20).unwrap();
                let store =
                    IncrementalPageStore::create(&root, memory.clone(), PageCompression::Raw)
                        .unwrap();
                fixture(&store, &memory)
            };
            let mut event = event(&world, 1, false);
            let WorldEventBody::Domain(DomainEvent::BodyAttributesUpdated { reason, .. }) =
                &mut event.body
            else {
                unreachable!()
            };
            *reason = "r".repeat(length);
            let memory = MemoryBudget::new(16 << 20, 4 << 20).unwrap();
            let store = IncrementalPageStore::open(
                &root,
                memory.clone(),
                PageCompression::Raw,
                MemoryClass::Ordinary,
            )
            .unwrap();
            let source = store
                .state_session(whole_physical(), MemoryClass::Ordinary)
                .unwrap();
            let values = store.value_session(whole_physical());
            let mut sink = store.value_session(whole_physical());
            let cancelled = AtomicBool::new(false);
            let mut physical = whole_physical();
            let mut logical = whole_logical();
            let objects = IncrementalObjectStore::open(
                &store,
                MemoryClass::Ordinary,
                &mut physical,
                &cancelled,
            )
            .unwrap();
            let live = parent.fence().unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent.clone(),
                [4; 32],
                &source,
                &memory,
                original_limits(),
            )
            .unwrap();
            let mut work = original_work();
            work.bytes_remaining = length as u64 * 3 + (1 << 20);
            let original_length = Cell::new(0);
            let before = world.state().agents["alice"].state.body_view.clone();
            world
                .contribute_iws_agent_event(
                    &event,
                    &mut tx,
                    &mut AgentEventContext {
                        values: &values,
                        mutation: BodyMutationContext {
                            sink: &mut sink,
                            memory: &memory,
                            io: &mut self::logical(),
                            cancelled: || false,
                        },
                        persist_original: |original: &mut dyn AgentEventOriginalV1| {
                            original_length.set(original.original_bytes());
                            persist_original(
                                original,
                                &objects,
                                &mut ObjectIo {
                                    physical: &mut physical,
                                    logical: &mut logical,
                                    class: MemoryClass::Ordinary,
                                    cancelled: &cancelled,
                                },
                            )
                        },
                        max_event_bytes: length + 4096,
                        original_work: work,
                    },
                )
                .unwrap();
            let guard = tx.guard();
            let prepared = tx.seal(&guard, &live, 0).unwrap();
            TransitionVerifier {
                parent: &parent,
                operation: [4; 32],
                source: &source,
                memory: &memory,
                class: MemoryClass::Ordinary,
                max_pending_node_bytes: 4 << 20,
            }
            .verify(&prepared.record)
            .unwrap();
            assert_eq!(world.state().agents["alice"].state.body_view, before);
            assert_eq!(prepared.record.facts.len(), 1);
            let id = prepared.record.facts[0].id;
            eprintln!(
                "actual Agent original input={length} encoded={} C=16MiB physical={physical:?} logical={logical:?}",
                original_length.get()
            );
            (id, original_length.get())
        };
        // No borrowed DTO, source World, previous page handle or operation pool
        // survives into this original-ID-only cold read.
        let memory = MemoryBudget::new(8 << 20, 4 << 20).unwrap();
        let store = IncrementalPageStore::open(
            &root,
            memory.clone(),
            PageCompression::Raw,
            MemoryClass::Recovery,
        )
        .unwrap();
        let cancelled = AtomicBool::new(false);
        let mut physical = whole_physical();
        let mut logical = whole_logical();
        let objects =
            IncrementalObjectStore::open(&store, MemoryClass::Recovery, &mut physical, &cancelled)
                .unwrap();
        let _output = memory.reserve(8 << 10, MemoryClass::Recovery).unwrap();
        let mut output = HashOutput {
            hash: blake3::Hasher::new(),
            length: 0,
        };
        let read = objects
            .read_object_into(
                &id,
                encoded,
                &mut output,
                &mut ObjectIo {
                    physical: &mut physical,
                    logical: &mut logical,
                    class: MemoryClass::Recovery,
                    cancelled: &cancelled,
                },
            )
            .unwrap();
        assert_eq!(read, encoded);
        assert_eq!(output.length, encoded);
        assert_eq!(*output.hash.finalize().as_bytes(), id);
    }
}
