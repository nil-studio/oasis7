#[path = "module_output.rs"]
mod module_output;
use crate::constructions::Fixture;
use oasis7_formal_protocol::{
    incremental_execution::{
        AuthorityBinding, ExecutionParent, ExecutionTransaction, RootSetV1, TransactionLimits,
    },
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueIoBudget, ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_state::{
    control_page_cbor::{
        ActionOwnerMetadata, ControlFamilyV1, ControlPageContext, ControlPageError,
        bootstrap_indexed_actions, capture_pending_actions, capture_pending_effects,
    },
    events::ActionEnvelope,
    snapshot_view::SnapshotView,
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Clone)]
struct Source {
    memory: MemoryBudget,
    nodes: Arc<Mutex<BTreeMap<[u8; 32], Arc<ReservedValue<Vec<u8>>>>>>,
    reads: Arc<AtomicUsize>,
}
struct Node(Arc<ReservedValue<Vec<u8>>>);
impl AsRef<[u8]> for Node {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
impl MerkleNodeReader for Source {
    type Node = Node;
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.memory)
    }
    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(MemoryClass::Ordinary)
    }
    fn read_node(&self, id: &str, max: usize) -> Result<Option<Node>, String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let id = *blake3::Hash::from_hex(id).map_err(|_| "id")?.as_bytes();
        let value = self.nodes.lock().unwrap().get(&id).cloned();
        if value.as_ref().is_some_and(|v| v.len() > max) {
            return Err("length".into());
        }
        Ok(value.map(Node))
    }
}
impl ValueNodeReader for Source {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let value = self
            .nodes
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or(ValueTreeError::Invalid("missing"))?;
        if !value.uses_budget(memory) || class != MemoryClass::Ordinary || value.len() > max {
            return Err(ValueTreeError::Invalid("pool/class/length"));
        }
        Ok(value)
    }
}
impl ValueNodeWriter for Source {
    fn put_node(
        &mut self,
        id: [u8; 32],
        value: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        assert!(value.uses_budget(&self.memory));
        self.nodes.lock().unwrap().insert(id, Arc::new(value));
        Ok(())
    }
}
fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 128 << 20,
        write_bytes_remaining: 128 << 20,
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 30,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}
#[test]
fn actual_unified_json_features_gate_the_public_action_reader_before_source_or_allocation() {
    let unsupported = std::env::var_os("OASIS7_EXPECT_UNSUPPORTED_JSON_LAYOUT").is_some();
    world_event_public_reader_uses_the_actual_unified_contract(unsupported);
    module_output::exercise_contract(unsupported);
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let source = Source {
        memory: memory.clone(),
        nodes: Default::default(),
        reads: Default::default(),
    };
    let roots = RootSetV1::empty("feature-probe".into(), [9; 32]).unwrap();
    let parent = ExecutionParent {
        roots,
        commit: [4; 32],
        authority: AuthorityBinding {
            token: [5; 32],
            epoch: 7,
        },
    };
    let live = parent.fence().unwrap();
    let limits = TransactionLimits {
        max_reads: 128,
        max_writes: 64,
        max_facts: 8,
        max_pending_node_bytes: 16 << 20,
    };
    let mut tx = ExecutionTransaction::begin(parent, [6; 32], &source, &memory, limits).unwrap();
    let mut records = VecDeque::new();
    oasis7_agent_api::world_action::Action::each(|action| {
        records.push_back(ActionEnvelope {
            id: records.len() as u64,
            action,
            governance_authorization: None,
            committed_recipe_origin: None,
        })
    });
    assert!(
        records.len() >= 92,
        "all current Action variants must be exercised"
    );
    use oasis7_agent_api::world_action::{
        Action, GeoPos, ModuleSourcePackage, Observation, ObservedAgent,
    };
    let mut files = BTreeMap::new();
    for n in 0..100 {
        files.insert(format!("{}-{n:03}", "prefix".repeat(20)), vec![n as u8; 20]);
    }
    for action in [
        Action::EmitObservation {
            observation: Observation {
                time: 3,
                agent_id: "actor".into(),
                pos: GeoPos::new(1, 2, 3),
                visibility_range_cm: 5,
                visible_agents: (0..200)
                    .map(|n| ObservedAgent {
                        agent_id: format!("{}-{n}", "x".repeat(512)),
                        pos: GeoPos::new(n, 0, 0),
                        distance_cm: n,
                    })
                    .collect(),
            },
        },
        Action::CompileModuleArtifactFromSource {
            publisher_agent_id: "publisher".into(),
            module_id: "module".into(),
            source_package: ModuleSourcePackage {
                manifest_path: "manifest".into(),
                files,
            },
        },
        Action::BodyAction {
            agent_id: "actor".into(),
            kind: "body".into(),
            payload: serde_json::json!({"float":1.25,"array":[{"text":"x".repeat(4096)},null,true,-2,4]}),
        },
    ] {
        records.push_back(ActionEnvelope {
            id: records.len() as u64,
            action,
            governance_authorization: None,
            committed_recipe_origin: None,
        });
    }
    let mut sink = source.clone();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100_000, || false).unwrap();
    capture_pending_actions(&mut tx, &source, &mut sink, &mut ctx, &records).unwrap();
    let effects = VecDeque::from(
        [
            oasis7_world_state::effect::EffectOrigin::Reducer { name: "r".into() },
            oasis7_world_state::effect::EffectOrigin::Plan { name: "p".into() },
            oasis7_world_state::effect::EffectOrigin::Module {
                module_id: "m".into(),
            },
            oasis7_world_state::effect::EffectOrigin::System,
        ]
        .map(|origin| oasis7_world_state::effect::EffectIntent {
            birth_era: None,
            intent_id: "intent-7".into(),
            kind: "publish".into(),
            params: serde_json::json!({"large":"x".repeat(8192),"float":1.25}),
            cap_ref: "grant".into(),
            origin,
        }),
    );
    capture_pending_effects(&mut tx, &source, &mut sink, &mut ctx, &effects).unwrap();

    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 1).unwrap();
    for node in &sealed.new_nodes {
        let value = memory
            .reserve(node.bytes.len(), MemoryClass::Ordinary)
            .unwrap()
            .retain(node.bytes.clone());
        sink.put_node(
            *blake3::Hash::from_hex(&node.digest).unwrap().as_bytes(),
            value,
        )
        .unwrap();
    }
    let view = SnapshotView::new(
        Arc::new(sealed.record.after.clone()),
        Arc::new(source.clone()),
    )
    .unwrap();
    for (index, action) in records.iter().enumerate() {
        let page = view
            .read_control_page(
                ControlFamilyV1::PendingActions,
                (index / 32) as u64,
                &mut ctx,
            )
            .unwrap();
        let mut action_quota = io();
        let mut action_ctx =
            ControlPageContext::new(&memory, &mut action_quota, work(), 10, || false).unwrap();
        let before = memory.used();
        source.reads.store(0, Ordering::SeqCst);
        let result = view.read_action_original(&page, index % 32, 1 << 20, &mut action_ctx);
        if unsupported {
            assert!(matches!(
                result,
                Err(ControlPageError::Invalid(
                    "unsupported Action allocation contract"
                ))
            ));
            assert_eq!(source.reads.load(Ordering::SeqCst), 0);
            assert_eq!(memory.used(), before);
        } else {
            let value = result.unwrap();
            assert_eq!(&*value, action);
            assert!(source.reads.load(Ordering::SeqCst) > 0);
            drop(value);
            assert_eq!(memory.used(), before);
        }
    }
    let effect_page = view
        .read_control_page(ControlFamilyV1::PendingEffects, 0, &mut ctx)
        .unwrap();
    for (slot, wanted) in effects.iter().enumerate() {
        let mut effect_io = io();
        let mut effect_ctx =
            ControlPageContext::new(&memory, &mut effect_io, work(), 10, || false).unwrap();
        let before = memory.used();
        source.reads.store(0, Ordering::SeqCst);
        let result = view.read_effect_original(&effect_page, slot, 1 << 20, &mut effect_ctx);
        if unsupported {
            assert!(matches!(
                result,
                Err(ControlPageError::Invalid(
                    "unsupported Action allocation contract"
                ))
            ));
            assert_eq!(source.reads.load(Ordering::SeqCst), 0);
        } else {
            assert_eq!(&*result.unwrap(), wanted);
            assert!(source.reads.load(Ordering::SeqCst) > 0);
        }
        assert_eq!(memory.used(), before);
    }
    if unsupported {
        for populated in [false, true] {
            let cold_memory = MemoryBudget::new(32 << 20, 0).unwrap();
            let cold_source = Source {
                memory: cold_memory.clone(),
                nodes: Default::default(),
                reads: Default::default(),
            };
            let actions = if populated {
                VecDeque::from([records[0].clone()])
            } else {
                VecDeque::new()
            };
            let mut quota = io();
            let mut bootstrap_ctx =
                ControlPageContext::new(&cold_memory, &mut quota, work(), 100_000, || false)
                    .unwrap();
            let roots = bootstrap_indexed_actions(
                &RootSetV1::empty("cold-feature-probe".into(), [8; 32]).unwrap(),
                &actions,
                ActionOwnerMetadata {
                    next_id: 1,
                    era: 0,
                    evicted: 0,
                },
                &cold_source,
                &mut cold_source.clone(),
                &mut bootstrap_ctx,
            )
            .unwrap();
            let cold = SnapshotView::new(Arc::new((*roots).clone()), Arc::new(cold_source.clone()))
                .unwrap();
            let mut read_quota = io();
            let mut read_ctx =
                ControlPageContext::new(&cold_memory, &mut read_quota, work(), 100_000, || false)
                    .unwrap();
            let before = cold_memory.used();
            cold_source.reads.store(0, Ordering::SeqCst);
            let result = cold.indexed_action_snapshot(&mut read_ctx, 1 << 20);
            assert!(
                matches!(
                    &result,
                    Err(ControlPageError::Invalid(
                        "unsupported Action allocation contract"
                    ))
                ),
                "cold snapshot gate, populated={populated}: {}",
                match &result {
                    Ok(value) => format!("Ok({} records)", value.len()),
                    Err(error) => format!("{error:?}"),
                }
            );
            assert_eq!(cold_source.reads.load(Ordering::SeqCst), 0);
            assert_eq!(cold_memory.used(), before);
        }
    }
    if !unsupported {
        let page = view
            .read_control_page(ControlFamilyV1::PendingActions, 0, &mut ctx)
            .unwrap();
        for (slot, bound) in [(0, 0), (page.record_count(), 1 << 20)] {
            let before = memory.used();
            source.reads.store(0, Ordering::SeqCst);
            let mut quota = io();
            let mut rejected =
                ControlPageContext::new(&memory, &mut quota, work(), 10, || false).unwrap();
            assert!(
                view.read_action_original(&page, slot, bound, &mut rejected)
                    .is_err()
            );
            assert_eq!(source.reads.load(Ordering::SeqCst), 0);
            drop(rejected);
            assert_eq!(memory.used(), before);
        }
        let large_index = records.len() - 3;
        let large_page = view
            .read_control_page(
                ControlFamilyV1::PendingActions,
                (large_index / 32) as u64,
                &mut ctx,
            )
            .unwrap();
        for limit in [0, 20, 400] {
            let before = memory.used();
            let mut calls = 0;
            let mut quota = io();
            let mut cancelled = ControlPageContext::new(&memory, &mut quota, work(), 10, || {
                calls += 1;
                calls > limit
            })
            .unwrap();
            assert!(
                view.read_action_original(&large_page, large_index % 32, 1 << 20, &mut cancelled)
                    .is_err()
            );
            assert!(cancelled.is_poisoned());
            drop(cancelled);
            assert_eq!(
                memory.used(),
                before,
                "cancelled preflight/raw work must release its charges"
            );
        }
        let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut quota = io();
        let mut rejected =
            ControlPageContext::new(&foreign, &mut quota, work(), 10, || false).unwrap();
        source.reads.store(0, Ordering::SeqCst);
        assert!(
            view.read_action_original(&page, 0, 1 << 20, &mut rejected)
                .is_err()
        );
        assert_eq!(source.reads.load(Ordering::SeqCst), 0);
        drop(rejected);
        assert_eq!(foreign.used(), 0);
        let mut quota = io();
        let mut rejected =
            ControlPageContext::new(&memory, &mut quota, work(), 10, || false).unwrap();
        let before = memory.used();
        let exhausted = memory
            .reserve((32 << 20) - before, MemoryClass::Ordinary)
            .unwrap();
        assert!(
            view.read_action_original(&page, 0, 1 << 20, &mut rejected)
                .is_err()
        );
        assert_eq!(source.reads.load(Ordering::SeqCst), 0);
        drop(exhausted);
        assert_eq!(memory.used(), before);
        budget_banks::cancellation_after_a_real_owned_string_drops_the_partial_typed_value();
        budget_banks::complete_public_operation_has_an_exact_n_and_n_minus_one_admission_boundary();
        budget_banks::nonempty_string_set_splits_and_derived_enum_order_survive_the_public_reader();
    }
}
#[path = "budget_banks.rs"]
mod budget_banks;

// This runs inside the single externally counted profile test, with the same
// actual feature-unified dependency graph, rather than a simulated cfg flag.
fn world_event_public_reader_uses_the_actual_unified_contract(unsupported: bool) {
    use oasis7_world_state::{
        events::{CausedBy, DomainEvent},
        world_event::{CapabilityAuthorizationEvent, WorldEvent, WorldEventBody},
    };
    let mut bodies = Vec::new();
    WorldEventBody::each(|body| bodies.push(body));
    DomainEvent::each(|body| bodies.push(WorldEventBody::Domain(body)));
    CapabilityAuthorizationEvent::each(|body| {
        bodies.push(WorldEventBody::CapabilityAuthorization(body));
    });
    assert!(
        bodies.len() >= 140,
        "all original event families are exercised"
    );
    for (index, body) in bodies.into_iter().enumerate() {
        let original = WorldEvent {
            id: index as u64 + 1,
            time: 41,
            caused_by: Some(CausedBy::Action(99)),
            body,
        };
        // Foreign DTO bytes are only DATA here; no replay authority is granted.
        let bytes = oasis7_wasm_abi::encode_canonical_cbor(&original).unwrap();
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 10_000, || false).unwrap();
        let before = memory.used();
        let decoded = ctx.decode_world_event_original(&bytes, 4 << 20);
        if unsupported {
            assert!(matches!(
                decoded,
                Err(ControlPageError::Invalid(
                    "unsupported Action allocation contract"
                ))
            ));
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), before);
            drop(ctx);
            assert_eq!(memory.used(), 0);
            continue;
        }
        let decoded = decoded.unwrap();
        assert_eq!(decoded.value(), &original, "event {index}");
        drop(ctx);
        // The graph must survive its decoding context, then move into a paid
        // per-row journal slot without releasing its children early.
        assert!(memory.used() >= std::mem::size_of::<WorldEvent>());
        let backing = memory
            .reserve(std::mem::size_of::<WorldEvent>(), MemoryClass::Ordinary)
            .unwrap();
        let mut journal = Vec::with_capacity(1);
        let mut row = memory.reserve(0, MemoryClass::Ordinary).unwrap();
        decoded.append_into(&mut journal, &mut row).unwrap();
        assert_eq!(journal.as_slice(), &[original]);
        assert!(row.bytes() >= std::mem::size_of::<WorldEvent>());
        drop(journal);
        drop(row);
        drop(backing);
        assert_eq!(memory.used(), 0);
    }
}
