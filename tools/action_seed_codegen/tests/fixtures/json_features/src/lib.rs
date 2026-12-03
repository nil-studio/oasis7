//! External consumer probe: real dependency feature unification, real public
//! SnapshotView Action API, and source reads/charges observed around that call.
#[cfg(test)]
use oasis7_world_state::events;
#[cfg(test)]
mod tests {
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
            ControlFamilyV1, ControlPageContext, ControlPageError, capture_pending_actions,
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
    trait Fixture: Sized {
        fn fixture() -> Self;
        fn each(mut f: impl FnMut(Self)) {
            f(Self::fixture());
        }
    }
    macro_rules! primitive_fixture {
        ($($t:ty=>$v:expr),*) => {$(impl Fixture for $t { fn fixture()->Self {$v} })*};
    }
    primitive_fixture!(u8=>1,u16=>1,u32=>1,u64=>1,i8=>1,i16=>1,i32=>1,i64=>1,bool=>true,f32=>1.25,f64=>1.25);
    impl Fixture for String {
        fn fixture() -> Self {
            "fixture".into()
        }
    }
    impl<T> Fixture for Option<T> {
        fn fixture() -> Self {
            None
        }
    }
    impl<T> Fixture for Vec<T> {
        fn fixture() -> Self {
            Vec::new()
        }
    }
    impl<K, V> Fixture for BTreeMap<K, V> {
        fn fixture() -> Self {
            Self::new()
        }
    }
    impl<T> Fixture for std::collections::BTreeSet<T> {
        fn fixture() -> Self {
            Self::new()
        }
    }
    impl<T: Fixture> Fixture for Box<T> {
        fn fixture() -> Self {
            Box::new(T::fixture())
        }
    }
    impl<T: Fixture, const N: usize> Fixture for [T; N] {
        fn fixture() -> Self {
            std::array::from_fn(|_| T::fixture())
        }
    }
    impl Fixture for serde_json::Value {
        fn fixture() -> Self {
            Self::Null
        }
    }
    impl Fixture for oasis7_agent_api::world_action::MaterialLedgerId {
        fn fixture() -> Self {
            Self::World
        }
    }
    // Consume the exact submitted field graph. These macros only construct
    // original public ABI values; all decoding remains the production API.
    macro_rules! variant_fixture {
        ($v:ident) => { Self::$v };
        ($v:ident {$($f:ident:($wire:literal,$ft:ty,$mode:ident $(($arg:expr))?),)*}) => {
            Self::$v {$($f:<$ft as Fixture>::fixture(),)*}
        };
    }
    macro_rules! first_fixture {
        ({$v:ident $({$($fields:tt)*})?, $($rest:tt)*}) => {
            variant_fixture!($v $({$($fields)*})?)
        };
    }
    macro_rules! decode_struct {
        ($ty:path,$name:ident {$($f:ident:($wire:literal,$ft:ty,$mode:ident $(($arg:expr))?),)*}) => {
            impl Fixture for $ty { fn fixture()->Self { Self {$($f:<$ft as Fixture>::fixture(),)*} } }
        };
    }
    macro_rules! decode_enum {
        ($ty:path,$name:ident,$kind:ident,$tag:literal,$content:literal,{$($wire:literal=>$v:ident $({$($fields:tt)*})?,)*}) => {
            impl Fixture for $ty {
                fn fixture()->Self { first_fixture!({$($v $({$($fields)*})?,)*}) }
                fn each(mut f:impl FnMut(Self)) { $(f(variant_fixture!($v $({$($fields)*})?));)* }
            }
        };
    }
    mod fixtures {
        use super::*;
        mod actions {
            include!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../../../crates/oasis7_world_state/src/action_reader/generated_actions.rs"
            ));
        }
        mod commands {
            include!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../../../crates/oasis7_world_state/src/action_reader/generated_commands.rs"
            ));
        }
        mod support {
            include!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../../../crates/oasis7_world_state/src/action_reader/generated_support.rs"
            ));
        }
        mod wasm {
            include!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../../../crates/oasis7_world_state/src/action_reader/generated_wasm.rs"
            ));
        }
    }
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
        let mut tx =
            ExecutionTransaction::begin(parent, [6; 32], &source, &memory, limits).unwrap();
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
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 100_000, || false).unwrap();
        capture_pending_actions(&mut tx, &source, &mut sink, &mut ctx, &records).unwrap();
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
                let mut cancelled =
                    ControlPageContext::new(&memory, &mut quota, work(), 10, || {
                        calls += 1;
                        calls > limit
                    })
                    .unwrap();
                assert!(
                    view.read_action_original(
                        &large_page,
                        large_index % 32,
                        1 << 20,
                        &mut cancelled
                    )
                    .is_err()
                );
                assert!(cancelled.is_poisoned());
                drop(cancelled);
                assert_eq!(
                    memory.used(),
                    before,
                    "cancelled partial typed/raw values must be dropped"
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
        }
    }
}
