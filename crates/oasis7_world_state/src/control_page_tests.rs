use super::*;
use crate::{effect::EffectOrigin, snapshot_view::SnapshotView};
use oasis7_formal_protocol::incremental_execution::{
    AuthorityBinding, ExecutionParent, RootSetV1, TransactionLimits,
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

type Nodes = BTreeMap<[u8; 32], Arc<ReservedValue<Vec<u8>>>>;
#[derive(Clone)]
pub(super) struct Pages {
    pub(super) memory: MemoryBudget,
    pub(super) class: MemoryClass,
    pub(super) nodes: Arc<Mutex<Nodes>>,
    pub(super) reads: Arc<AtomicUsize>,
    pub(super) requested: Arc<AtomicUsize>,
    _charge: Arc<MemoryReservation>,
}
impl Pages {
    pub(super) fn new(memory: &MemoryBudget) -> Self {
        Self {
            memory: memory.clone(),
            class: MemoryClass::Ordinary,
            nodes: Arc::new(Mutex::new(BTreeMap::new())),
            reads: Arc::new(AtomicUsize::new(0)),
            requested: Arc::new(AtomicUsize::new(0)),
            _charge: Arc::new(memory.reserve(4 << 20, MemoryClass::Ordinary).unwrap()),
        }
    }
    fn insert(&self, id: [u8; 32], bytes: Vec<u8>) {
        let charged = self
            .memory
            .reserve(bytes.len(), MemoryClass::Ordinary)
            .unwrap()
            .retain(bytes);
        assert!(self.nodes.lock().unwrap().len() < 32_768);
        self.nodes.lock().unwrap().insert(id, Arc::new(charged));
    }
}
impl ValueNodeWriter for Pages {
    fn put_node(
        &mut self,
        id: [u8; 32],
        value: ReservedValue<Vec<u8>>,
    ) -> std::result::Result<(), ValueTreeError> {
        assert!(value.uses_budget(&self.memory));
        self.nodes.lock().unwrap().insert(id, Arc::new(value));
        Ok(())
    }
}
impl ValueNodeReader for Pages {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> std::result::Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.requested.fetch_add(max, Ordering::SeqCst);
        let node = self
            .nodes
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or(ValueTreeError::Invalid("missing test node"))?;
        if !node.uses_budget(memory) || class != MemoryClass::Ordinary || node.len() > max {
            return Err(ValueTreeError::Invalid("test pool/class/length"));
        }
        Ok(node)
    }
}
pub(super) struct Node(Arc<ReservedValue<Vec<u8>>>);
impl AsRef<[u8]> for Node {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
impl MerkleNodeReader for Pages {
    type Node = Node;
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.memory)
    }
    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(self.class)
    }
    fn read_node(&self, id: &str, max: usize) -> std::result::Result<Option<Node>, String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.requested.fetch_add(max, Ordering::SeqCst);
        let id = *blake3::Hash::from_hex(id)
            .map_err(|e| e.to_string())?
            .as_bytes();
        self.nodes
            .lock()
            .unwrap()
            .get(&id)
            .map(|n| {
                if n.len() > max {
                    Err("node limit".into())
                } else {
                    Ok(Node(n.clone()))
                }
            })
            .transpose()
    }
}
fn budget(total_mb: usize, recovery_mb: usize) -> MemoryBudget {
    MemoryBudget::new(total_mb << 20, recovery_mb << 20).unwrap()
}
fn zero_io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}
pub(super) fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 128 << 20,
        write_bytes_remaining: 128 << 20,
    }
}
pub(super) fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 128 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}
pub(super) fn effects(count: usize, size: usize) -> VecDeque<EffectIntent> {
    (0..count)
        .map(|n| EffectIntent {
            birth_era: Some(7),
            intent_id: format!("intent-{n}"),
            kind: "http".into(),
            params: serde_json::json!({"body": "x".repeat(size), "fraction": 1.25}),
            cap_ref: "actual-cap".into(),
            origin: EffectOrigin::System,
        })
        .collect()
}
pub(super) fn parent(roots: RootSetV1) -> ExecutionParent {
    ExecutionParent {
        roots,
        commit: [4; 32],
        authority: AuthorityBinding {
            token: [5; 32],
            epoch: 7,
        },
    }
}
pub(super) fn limits() -> TransactionLimits {
    TransactionLimits {
        max_reads: 128,
        max_writes: 64,
        max_facts: 8,
        max_pending_node_bytes: 16 << 20,
    }
}
fn capture(pages: &Pages, roots: RootSetV1, records: &VecDeque<EffectIntent>) -> RootSetV1 {
    let parent = parent(roots);
    let live = parent.fence().unwrap();
    let mut tx =
        ExecutionTransaction::begin(parent, [6; 32], pages, &pages.memory, limits()).unwrap();
    let mut sink = pages.clone();
    let mut quota = io();
    let mut context =
        ControlPageContext::new(&pages.memory, &mut quota, work(), 10_000, || false).unwrap();
    capture_pending_effects(&mut tx, pages, &mut sink, &mut context, records).unwrap();
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 1).unwrap();
    for node in &sealed.new_nodes {
        pages.insert(
            *blake3::Hash::from_hex(&node.digest).unwrap().as_bytes(),
            node.bytes.clone(),
        );
    }
    sealed.record.after.clone()
}
fn view(pages: &Pages, roots: RootSetV1) -> SnapshotView<Pages> {
    SnapshotView::new(Arc::new(roots), Arc::new(pages.clone())).unwrap()
}
fn read(view: &SnapshotView<Pages>, index: u64, slot: usize) -> Vec<u8> {
    let mut quota = io();
    let mut context =
        ControlPageContext::new(&view.source().memory, &mut quota, work(), 100, || false).unwrap();
    let page = view
        .read_control_page(ControlFamilyV1::PendingEffects, index, &mut context)
        .unwrap();
    let mut bytes = Vec::new();
    let receipt = view
        .stream_control_record(&page, slot, &mut context, &mut bytes)
        .unwrap();
    assert_eq!(receipt.byte_len(), bytes.len() as u64);
    assert_eq!(receipt.blake3(), *blake3::hash(&bytes).as_bytes());
    bytes
}
#[test]
fn stable_pages_preserve_large_originals_order_and_retained_snapshots() {
    let memory = budget(32, 1);
    {
        let pages = Pages::new(&memory);
        let original = effects(65, 3);
        let roots = capture(
            &pages,
            RootSetV1::empty("control".into(), [9; 32]).unwrap(),
            &original,
        );
        assert_eq!(roots.state_root(StateNamespaceV1::Effects).leaf_count, 4);
        let old = view(&pages, roots.clone());
        for (n, record) in original.iter().enumerate() {
            assert_eq!(
                read(&old, (n / 32) as u64, n % 32),
                oasis7_wasm_abi::encode_canonical_cbor(record).unwrap()
            );
        }
        let large = effects(1, 300 << 10);
        let next = capture(&pages, roots, &large);
        assert_eq!(next.state_root(StateNamespaceV1::Effects).leaf_count, 2);
        let new = view(&pages, next.clone());
        assert_eq!(
            read(&new, 0, 0),
            oasis7_wasm_abi::encode_canonical_cbor(&large[0]).unwrap()
        );
        assert_eq!(
            read(&old, 2, 0),
            oasis7_wasm_abi::encode_canonical_cbor(&original[64]).unwrap()
        );
        let empty = capture(&pages, next, &VecDeque::new());
        assert_eq!(empty.state_root(StateNamespaceV1::Effects).leaf_count, 1);
        let mut quota = io();
        let mut context =
            ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
        assert!(matches!(
            view(&pages, empty).read_control_page(ControlFamilyV1::PendingEffects, 0, &mut context),
            Err(ControlPageError::Invalid("page outside head"))
        ));
    }
    assert_eq!(memory.used(), 0);
}
#[test]
fn failures_poison_whole_transaction_and_continuous_context() {
    let memory = budget(32, 1);
    let pages = Pages::new(&memory);
    for kind in 0..4 {
        let parent = parent(RootSetV1::empty("failure".into(), [9; 32]).unwrap());
        let live = parent.fence().unwrap();
        let mut tx =
            ExecutionTransaction::begin(parent, [6; 32], &pages, &memory, limits()).unwrap();
        let mut quota = io();
        let mut work = work();
        if kind == 0 {
            work.bytes_remaining = 64;
        }
        if kind == 1 {
            quota.write_bytes_remaining = 0;
        }
        let mut calls = 0;
        let mut context = ControlPageContext::new(
            &memory,
            &mut quota,
            work,
            if kind == 2 { 1 } else { 1000 },
            || {
                calls += 1;
                kind == 3 && calls > 20
            },
        )
        .unwrap();
        let err = capture_pending_effects(
            &mut tx,
            &pages,
            &mut pages.clone(),
            &mut context,
            &effects(33, 128),
        )
        .expect_err("resource/cancellation limit must abort capture");
        assert!(matches!(
            err,
            ControlPageError::Canonical(_) | ControlPageError::Value(_)
        ));
        assert!(context.is_poisoned());
        assert!(matches!(
            capture_pending_effects(
                &mut tx,
                &pages,
                &mut pages.clone(),
                &mut context,
                &effects(1, 1),
            ),
            Err(ControlPageError::Execution(ExecutionError::Aborted))
        ));
        let guard = tx.guard();
        assert!(matches!(
            tx.seal(&guard, &live, 1),
            Err(ExecutionError::Aborted)
        ));
    }
}
#[test]
fn snapshot_binding_pool_and_provisional_output_cannot_forge_completion() {
    let memory = budget(32, 1);
    let pages = Pages::new(&memory);
    let root = capture(
        &pages,
        RootSetV1::empty("binding".into(), [9; 32]).unwrap(),
        &effects(1, 100),
    );
    let first = view(&pages, root.clone());
    let mut quota = io();
    let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let page = first
        .read_control_page(ControlFamilyV1::PendingEffects, 0, &mut context)
        .unwrap();
    let next = view(&pages, capture(&pages, root, &effects(1, 101)));
    assert!(matches!(
        next.stream_control_record(&page, 0, &mut context, &mut Vec::new()),
        Err(ControlPageError::Invalid("record snapshot/pool"))
    ));
    let foreign = budget(8, 1);
    let before = pages.reads.load(Ordering::SeqCst);
    let mut quota = io();
    let mut foreign_context =
        ControlPageContext::new(&foreign, &mut quota, work(), 100, || false).unwrap();
    assert!(matches!(
        first.read_control_page(ControlFamilyV1::PendingEffects, 0, &mut foreign_context),
        Err(ControlPageError::Invalid(_))
    ));
    assert_eq!(pages.reads.load(Ordering::SeqCst), before);
    struct Fails;
    impl Write for Fails {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("consumer failed"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut quota = io();
    let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    assert!(matches!(
        first.stream_control_record(&page, 0, &mut context, &mut Fails),
        Err(ControlPageError::Value(ValueTreeError::Io(_)))
    ));
    assert!(context.is_poisoned());
}
fn replace_page(pages: &Pages, roots: RootSetV1, bytes: &[u8]) -> RootSetV1 {
    let mut sink = pages.clone();
    let mut quota = io();
    let mut writer = ValueStreamWriter::new(
        &mut sink,
        &pages.memory,
        &mut quota,
        bytes.len() as u64,
        || false,
    )
    .unwrap();
    writer.write_all(bytes).unwrap();
    let id = writer.finish().unwrap().digest().unwrap();
    let parent = parent(roots);
    let live = parent.fence().unwrap();
    let mut tx =
        ExecutionTransaction::begin(parent, [8; 32], pages, &pages.memory, limits()).unwrap();
    tx.write(
        StateNamespaceV1::Effects,
        &ControlFamilyV1::PendingEffects.key(Some(0)),
        Some(id),
    )
    .unwrap();
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 2).unwrap();
    for node in &sealed.new_nodes {
        pages.insert(
            *blake3::Hash::from_hex(&node.digest).unwrap().as_bytes(),
            node.bytes.clone(),
        );
    }
    sealed.record.after.clone()
}
fn envelope(meta: &Metadata, data: &[u8]) -> Vec<u8> {
    let metadata = oasis7_wasm_abi::encode_canonical_cbor(meta).unwrap();
    let mut bytes = vec![0x83];
    bytes.extend(argument(0, metadata.len() as u64));
    bytes.extend(metadata);
    bytes.extend(argument(2, data.len() as u64));
    bytes.extend(data);
    bytes
}
#[test]
fn closed_metadata_and_payload_ranges_are_bound_to_actual_value_and_root() {
    let memory = budget(24, 1);
    let pages = Pages::new(&memory);
    let record = effects(1, 7);
    let raw = oasis7_wasm_abi::encode_canonical_cbor(&record[0]).unwrap();
    let roots = capture(
        &pages,
        RootSetV1::empty("malformed".into(), [9; 32]).unwrap(),
        &record,
    );
    for damage in 0..19 {
        let mut metadata = Metadata {
            version: 1,
            family: 2,
            page: 0,
            payload_len: raw.len() as u64,
            rows: vec![Row {
                slot: 0,
                offset: 0,
                len: raw.len() as u64,
                hash: *blake3::hash(&raw).as_bytes(),
            }],
        };
        match damage {
            0 => metadata.version = 2,
            1 => metadata.family = 1,
            2 => metadata.page = 1,
            3 => metadata.rows[0].slot = 1,
            4 => metadata.rows[0].offset = 1,
            5 => metadata.rows[0].len = 0,
            6 => metadata.payload_len += 1,
            7 => metadata.rows.push(Row {
                slot: 0,
                offset: 0,
                len: 1,
                hash: [0; 32],
            }),
            8 => metadata.rows[0].hash = [0; 32],
            _ => {}
        }
        let mut bytes = envelope(&metadata, &raw);
        if damage >= 14 {
            let mut meta = oasis7_wasm_abi::encode_canonical_cbor(&metadata).unwrap();
            if damage == 14 {
                assert_eq!(meta[0], 0xa5);
                meta[0] = 0xa6;
                meta.extend([0x67]);
                meta.extend(b"version");
                meta.push(1);
            } else if damage == 17 {
                assert_eq!(meta[0], 0xa5);
                meta[0] = 0xbf;
                meta.push(0xff);
            } else {
                let mut value = serde_cbor::value::to_value(&metadata).unwrap();
                let serde_cbor::Value::Map(ref mut map) = value else {
                    panic!("metadata map")
                };
                if damage == 15 {
                    map.insert(
                        serde_cbor::Value::Text("unknown".into()),
                        serde_cbor::Value::Null,
                    );
                }
                if damage == 16 {
                    map.insert(
                        serde_cbor::Value::Text("version".into()),
                        serde_cbor::Value::Float(1.0),
                    );
                }
                if damage == 18 {
                    map.insert(
                        serde_cbor::Value::Text("rows".into()),
                        serde_cbor::Value::Array(vec![
                            serde_cbor::value::to_value(
                                &metadata.rows[0]
                            )
                            .unwrap();
                            33
                        ]),
                    );
                }
                meta = oasis7_wasm_abi::encode_canonical_cbor(&value).unwrap();
            }
            bytes = vec![0x83];
            bytes.extend(argument(0, meta.len() as u64));
            bytes.extend(meta);
            bytes.extend(argument(2, raw.len() as u64));
            bytes.extend(&raw);
        }
        match damage {
            9 => {
                bytes[0] = 0x9f;
                bytes.push(0xff);
            }
            10 => {
                bytes.push(0);
            }
            11 => {
                bytes = vec![0x83, 0x1b, 0, 0, 0, 0, 0, 0, 0, 1, 0xf9, 0x3c, 0, 0x40];
            }
            12 => {
                bytes = vec![0x83, 0x19, 0x20, 0x01];
            }
            13 => {
                bytes.truncate(bytes.len() - 1);
            }
            _ => {}
        }
        let snapshot = view(&pages, replace_page(&pages, roots.clone(), &bytes));
        let mut quota = io();
        let mut context =
            ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
        let result = snapshot.read_control_page(ControlFamilyV1::PendingEffects, 0, &mut context);
        if damage == 8 {
            let page = result.unwrap();
            let mut provisional = Vec::new();
            assert!(matches!(
                snapshot.stream_control_record(&page, 0, &mut context, &mut provisional),
                Err(ControlPageError::Invalid("original bytes hash"))
            ));
            assert_eq!(provisional, raw);
        } else {
            let Err(err) = result else {
                panic!("accepted damage {damage}");
            };
            assert!(matches!(
                err,
                ControlPageError::Invalid(_)
                    | ControlPageError::Canonical(_)
                    | ControlPageError::Decode(_)
                    | ControlPageError::Value(_)
            ));
        }
    }
}
#[test]
fn action_original_uses_existing_abi_and_family_isolated_namespace() {
    let memory = budget(32, 1);
    let pages = Pages::new(&memory);
    let root = RootSetV1::empty("actions".into(), [9; 32]).unwrap();
    let parent = parent(root);
    let live = parent.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(parent, [6; 32], &pages, &memory, limits()).unwrap();
    let action = ActionEnvelope {
        governance_authorization: None,
        committed_recipe_origin: None,
        id: 938,
        action: crate::events::Action::BodyAction {
            agent_id: "actor".into(),
            kind: "real-body".into(),
            payload: serde_json::json!({"float":2.5,"body":"original"}),
        },
    };
    let mut input = VecDeque::new();
    input.push_back(action.clone());
    let mut quota = io();
    let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    capture_pending_actions(&mut tx, &pages, &mut pages.clone(), &mut context, &input).unwrap();
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 1).unwrap();
    for node in &sealed.new_nodes {
        pages.insert(
            *blake3::Hash::from_hex(&node.digest).unwrap().as_bytes(),
            node.bytes.clone(),
        );
    }
    let snapshot = view(&pages, sealed.record.after.clone());
    let page = snapshot
        .read_control_page(ControlFamilyV1::PendingActions, 0, &mut context)
        .unwrap();
    let mut bytes = Vec::new();
    snapshot
        .stream_control_record(&page, 0, &mut context, &mut bytes)
        .unwrap();
    assert_eq!(
        bytes,
        oasis7_wasm_abi::encode_canonical_cbor(&action).unwrap()
    );
    assert_eq!(
        snapshot
            .roots()
            .state_root(StateNamespaceV1::Effects)
            .leaf_count,
        0
    );
}
#[test]
fn cancellation_at_final_success_boundary_still_aborts_the_supplied_transaction() {
    use std::cell::Cell;
    let memory = budget(32, 1);
    let pages = Pages::new(&memory);
    let records = effects(1, 5);
    let mut total = 0;
    {
        let parent = parent(RootSetV1::empty("cancel".into(), [9; 32]).unwrap());
        let mut tx =
            ExecutionTransaction::begin(parent, [6; 32], &pages, &memory, limits()).unwrap();
        let mut quota = io();
        let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || {
            total += 1;
            false
        })
        .unwrap();
        capture_pending_effects(&mut tx, &pages, &mut pages.clone(), &mut context, &records)
            .unwrap();
    }
    assert!(total > 4);
    for cutoff in [1, 2, total / 2, total - 3, total - 2, total - 1, total] {
        let parent = parent(RootSetV1::empty("cancel".into(), [9; 32]).unwrap());
        let live = parent.fence().unwrap();
        let mut tx =
            ExecutionTransaction::begin(parent, [6; 32], &pages, &memory, limits()).unwrap();
        let mut quota = io();
        let calls = Cell::new(0);
        let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || {
            calls.set(calls.get() + 1);
            calls.get() >= cutoff
        })
        .unwrap();
        let err =
            capture_pending_effects(&mut tx, &pages, &mut pages.clone(), &mut context, &records)
                .expect_err(&format!("cutoff {cutoff}"));
        assert!(matches!(
            err,
            ControlPageError::Value(ValueTreeError::Cancelled)
                | ControlPageError::Canonical(_)
                | ControlPageError::State(_)
        ));
        assert!(context.is_poisoned());
        let guard = tx.guard();
        assert!(
            matches!(tx.seal(&guard, &live, 1), Err(ExecutionError::Aborted)),
            "seal accepted cutoff {cutoff}"
        );
    }
}

#[path = "control_page_recovery_and_canonical_tests.rs"]
mod recovery_and_canonical_tests;

#[test]
fn protected_budget_preserves_the_last_operation_for_a_real_queue_read() {
    let pool = MemoryBudget::new(128 << 20, 1 << 20).unwrap();
    {
        let pages = Pages::new(&pool);
        let mut q = io();
        let mut ctx = ControlPageContext::new(&pool, &mut q, work(), 3, || false).unwrap();
        let roots = bootstrap_control_queue(
            &RootSetV1::empty("queue".into(), [9; 32]).unwrap(),
            ControlQueueInput::Effects(&effects(1, 2)),
            &pages,
            &mut pages.clone(),
            &mut ctx,
        )
        .unwrap();
        let view = SnapshotView::new(Arc::new(roots.clone()), Arc::new(pages)).unwrap();
        let w = ctx.work.as_ref().unwrap();
        let mut bound = ControlBudgetFloor {
            visits: w.visits_remaining - 3,
            work_bytes: w.bytes_remaining - 4,
            ordinary_bytes: 4096,
            nodes: ctx.io.nodes_remaining,
            read_bytes: ctx.io.read_bytes_remaining,
            write_bytes: ctx.io.write_bytes_remaining,
            operations: ctx.operations,
        };
        assert_eq!(bound.operations, 1);
        let before_visits = w.visits_remaining;
        let before_bytes = w.bytes_remaining;
        let before_nodes = ctx.io.nodes_remaining;
        let before_read = ctx.io.read_bytes_remaining;
        let before_write = ctx.io.write_bytes_remaining;
        let ((), held) = ctx
            .with_protected_budget(bound, |v| v.charge_work(3, 4))
            .unwrap();
        let after_w = ctx.work.as_ref().unwrap();
        assert_eq!(after_w.visits_remaining, before_visits - 3);
        assert_eq!(after_w.bytes_remaining, before_bytes - 4);
        assert_eq!(ctx.io.nodes_remaining, before_nodes);
        assert_eq!(ctx.io.read_bytes_remaining, before_read);
        assert_eq!(ctx.io.write_bytes_remaining, before_write);
        let family = ControlFamilyV1::PendingEffects;
        assert_eq!(
            view.control_queue_info(family, &mut ctx).unwrap().records,
            1
        );
        assert_eq!(ctx.operations, 0);
        assert!(ctx.io.nodes_remaining < before_nodes);
        assert!(ctx.io.read_bytes_remaining < before_read);
        assert!(matches!(
            view.control_queue_info(family, &mut ctx),
            Err(ControlPageError::Value(ValueTreeError::ResourceLimited(_))
                | ControlPageError::Execution(_)
                | ControlPageError::Invalid(_))
        ));
        assert!(ctx.is_poisoned());
        assert_eq!(held.bytes(), 4096);
        let _ = &mut bound;
    }
    assert_eq!(pool.used(), 0);
}
