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
    let memory = MemoryBudget::new(64 << 20, 1 << 20).unwrap();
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
        assert!(
            view(&pages, empty)
                .read_control_page(ControlFamilyV1::PendingEffects, 0, &mut context)
                .is_err()
        );
    }
    assert_eq!(memory.used(), 0);
}
#[test]
fn failures_poison_whole_transaction_and_continuous_context() {
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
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
        assert!(
            capture_pending_effects(
                &mut tx,
                &pages,
                &mut pages.clone(),
                &mut context,
                &effects(33, 128)
            )
            .is_err()
        );
        assert!(context.is_poisoned());
        assert!(
            capture_pending_effects(
                &mut tx,
                &pages,
                &mut pages.clone(),
                &mut context,
                &effects(1, 1)
            )
            .is_err()
        );
        let guard = tx.guard();
        assert!(matches!(
            tx.seal(&guard, &live, 1),
            Err(ExecutionError::Aborted)
        ));
    }
}
#[test]
fn snapshot_binding_pool_and_provisional_output_cannot_forge_completion() {
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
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
    assert!(
        next.stream_control_record(&page, 0, &mut context, &mut Vec::new())
            .is_err()
    );
    let foreign = MemoryBudget::new(8 << 20, 1 << 20).unwrap();
    let before = pages.reads.load(Ordering::SeqCst);
    let mut quota = io();
    let mut foreign_context =
        ControlPageContext::new(&foreign, &mut quota, work(), 100, || false).unwrap();
    assert!(
        first
            .read_control_page(ControlFamilyV1::PendingEffects, 0, &mut foreign_context)
            .is_err()
    );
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
    assert!(
        first
            .stream_control_record(&page, 0, &mut context, &mut Fails)
            .is_err()
    );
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
    let memory = MemoryBudget::new(48 << 20, 1 << 20).unwrap();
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
            assert!(
                snapshot
                    .stream_control_record(&page, 0, &mut context, &mut provisional)
                    .is_err()
            );
            assert_eq!(provisional, raw);
        } else {
            assert!(result.is_err(), "accepted damage {damage}");
        }
    }
}
#[test]
fn action_original_uses_existing_abi_and_family_isolated_namespace() {
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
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
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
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
        assert!(
            capture_pending_effects(&mut tx, &pages, &mut pages.clone(), &mut context, &records)
                .is_err(),
            "cutoff {cutoff}"
        );
        assert!(context.is_poisoned());
        let guard = tx.guard();
        assert!(
            matches!(tx.seal(&guard, &live, 1), Err(ExecutionError::Aborted)),
            "seal accepted cutoff {cutoff}"
        );
    }
}
#[test]
fn insufficient_phase_admission_and_panicking_sink_abort_before_publication() {
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
    let pages = Pages::new(&memory);
    let base = parent(RootSetV1::empty("admission".into(), [9; 32]).unwrap());
    let live = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [6; 32], &pages, &memory, limits()).unwrap();
    let mut quota = io();
    let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let before = pages.reads.load(Ordering::SeqCst);
    let held = memory
        .reserve(
            (31 << 20) - memory.used() - PHASE_BYTES + 1,
            MemoryClass::Ordinary,
        )
        .unwrap();
    assert!(
        capture_pending_effects(
            &mut tx,
            &pages,
            &mut pages.clone(),
            &mut context,
            &effects(1, 1)
        )
        .is_err()
    );
    assert_eq!(pages.reads.load(Ordering::SeqCst), before);
    assert!(pages.nodes.lock().unwrap().is_empty());
    let guard = tx.guard();
    assert!(matches!(
        tx.seal(&guard, &live, 1),
        Err(ExecutionError::Aborted)
    ));
    drop(held);
    drop(context);
    struct Panics;
    impl ValueNodeWriter for Panics {
        fn put_node(
            &mut self,
            _: [u8; 32],
            _: ReservedValue<Vec<u8>>,
        ) -> std::result::Result<(), ValueTreeError> {
            panic!("injected provisional sink panic")
        }
    }
    let base = parent(RootSetV1::empty("panic".into(), [9; 32]).unwrap());
    let live = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [7; 32], &pages, &memory, limits()).unwrap();
    let mut quota = io();
    let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ =
                capture_pending_effects(&mut tx, &pages, &mut Panics, &mut context, &effects(1, 1));
        }))
        .is_err()
    );
    assert!(context.is_poisoned());
    let guard = tx.guard();
    assert!(matches!(
        tx.seal(&guard, &live, 1),
        Err(ExecutionError::Aborted)
    ));
}
#[test]
fn recovery_source_is_zero_io_and_short_or_cancelled_output_has_exact_completion_rules() {
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
    let pages = Pages::new(&memory);
    let records = effects(1, 128);
    let roots = capture(
        &pages,
        RootSetV1::empty("reader".into(), [9; 32]).unwrap(),
        &records,
    );
    let mut recovery = pages.clone();
    recovery.class = MemoryClass::Recovery;
    let before = pages.reads.load(Ordering::SeqCst);
    let mut quota = io();
    let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    assert!(
        view(&recovery, roots.clone())
            .read_control_page(ControlFamilyV1::PendingEffects, 0, &mut context)
            .is_err()
    );
    assert_eq!(pages.reads.load(Ordering::SeqCst), before);
    struct Output<'a> {
        bytes: Vec<u8>,
        cancel: &'a std::cell::Cell<bool>,
        mode: u8,
    }
    impl Write for Output<'_> {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            if self.mode == 1 {
                return Ok(0);
            }
            if self.mode == 2 {
                return Ok(b.len() + 1);
            }
            let n = b.len().min(7);
            self.bytes.extend_from_slice(&b[..n]);
            if self.mode == 3 {
                self.cancel.set(true)
            }
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let snapshot = view(&pages, roots);
    for mode in 0..4 {
        let cancelled = std::cell::Cell::new(false);
        let mut quota = io();
        let mut context =
            ControlPageContext::new(&memory, &mut quota, work(), 100, || cancelled.get()).unwrap();
        let page = snapshot
            .read_control_page(ControlFamilyV1::PendingEffects, 0, &mut context)
            .unwrap();
        let mut output = Output {
            bytes: Vec::new(),
            cancel: &cancelled,
            mode,
        };
        let result = snapshot.stream_control_record(&page, 0, &mut context, &mut output);
        if mode == 0 {
            assert_eq!(result.unwrap().byte_len(), output.bytes.len() as u64);
            assert_eq!(
                output.bytes,
                oasis7_wasm_abi::encode_canonical_cbor(&records[0]).unwrap()
            );
        } else {
            assert!(result.is_err());
            assert!(context.is_poisoned());
        }
    }
}

#[test]
fn capture_never_heals_a_missing_current_page_or_overwrites_a_head_external_page() {
    let memory = MemoryBudget::new(48 << 20, 1 << 20).unwrap();
    let pages = Pages::new(&memory);
    let records = effects(1, 3);
    let roots = capture(
        &pages,
        RootSetV1::empty("presence".into(), [9; 32]).unwrap(),
        &records,
    );
    let family = ControlFamilyV1::PendingEffects;
    let id = roots
        .state_root(family.namespace())
        .get(&family.key(Some(0)), &pages)
        .unwrap()
        .unwrap();
    let mut results = Vec::new();
    for outside in [false, true] {
        let base = parent(roots.clone());
        let live = base.fence().unwrap();
        let mut corrupt =
            ExecutionTransaction::begin(base, [8; 32], &pages, &memory, limits()).unwrap();
        corrupt
            .write(
                family.namespace(),
                &family.key(Some(u64::from(outside))),
                outside.then_some(id),
            )
            .unwrap();
        let guard = corrupt.guard();
        let sealed = corrupt.seal(&guard, &live, 2).unwrap();
        for node in &sealed.new_nodes {
            pages.insert(
                *blake3::Hash::from_hex(&node.digest).unwrap().as_bytes(),
                node.bytes.clone(),
            );
        }
        let base = parent(sealed.record.after.clone());
        let live = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [7; 32], &pages, &memory, limits()).unwrap();
        let mut quota = io();
        let mut context =
            ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
        let accepted = capture_pending_effects(
            &mut tx,
            &pages,
            &mut pages.clone(),
            &mut context,
            &effects(if outside { 33 } else { 1 }, 3),
        )
        .is_ok();
        let guard = tx.guard();
        results.push((accepted, tx.seal(&guard, &live, 3).is_ok()));
    }
    assert_eq!(results, [(false, false), (false, false)]);
}

#[test]
fn entry_cancellation_and_unwind_are_sticky_for_both_public_read_operations() {
    fn attempt<C: FnMut() -> bool>(
        snapshot: &SnapshotView<Pages>,
        page: &ReservedValue<ControlPageData>,
        context: &mut ControlPageContext<'_, C>,
        mode: u8,
    ) -> Result<()> {
        if mode == 1 {
            snapshot
                .stream_control_record(page, 0, context, &mut Vec::new())
                .map(|_| ())
        } else {
            snapshot
                .read_control_page(ControlFamilyV1::PendingEffects, 0, context)
                .map(|_| ())
        }
    }
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
    let pages = Pages::new(&memory);
    let snapshot = view(
        &pages,
        capture(
            &pages,
            RootSetV1::empty("entry".into(), [9; 32]).unwrap(),
            &effects(1, 1),
        ),
    );
    let mut quota = io();
    let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
    let page = snapshot
        .read_control_page(ControlFamilyV1::PendingEffects, 0, &mut context)
        .unwrap();
    let mut outcomes = Vec::new();
    for mode in 0..3 {
        let first = std::cell::Cell::new(true);
        let mut quota = io();
        let mut context = ControlPageContext::new(&memory, &mut quota, work(), 100, || {
            let entry = first.replace(false);
            assert!(!(mode == 2 && entry), "injected entry callback panic");
            entry
        })
        .unwrap();
        let first_failed = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            attempt(&snapshot, &page, &mut context, mode)
        })) {
            Ok(result) => result.is_err(),
            Err(_) => true,
        };
        let retry_failed = attempt(&snapshot, &page, &mut context, mode).is_err();
        outcomes.push((first_failed, retry_failed, context.is_poisoned()));
    }
    assert_eq!(outcomes, [(true, true, true); 3]);
}
#[test]
fn capture_state_reads_use_the_same_continuous_node_and_byte_allowance() {
    let memory = MemoryBudget::new(48 << 20, 1 << 20).unwrap();
    let pages = Pages::new(&memory);
    let records = effects(1, 1);
    let roots = capture(
        &pages,
        RootSetV1::empty("state-io".into(), [9; 32]).unwrap(),
        &records,
    );
    let mut outcomes = Vec::new();
    for mode in 0..3 {
        let base = parent(roots.clone());
        let live = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [7; 32], &pages, &memory, limits()).unwrap();
        let mut quota = io();
        if mode == 0 {
            quota.nodes_remaining = 0
        }
        if mode == 1 {
            quota.read_bytes_remaining = 0
        }
        let admitted = (quota.nodes_remaining, quota.read_bytes_remaining);
        let before = (
            pages.reads.load(Ordering::SeqCst),
            pages.requested.load(Ordering::SeqCst),
        );
        let mut context =
            ControlPageContext::new(&memory, &mut quota, work(), 100, || false).unwrap();
        let accepted =
            capture_pending_effects(&mut tx, &pages, &mut pages.clone(), &mut context, &records)
                .is_ok();
        let observed = (
            pages.reads.load(Ordering::SeqCst) - before.0,
            pages.requested.load(Ordering::SeqCst) - before.1,
        );
        let charged = (
            admitted.0 - context.io.nodes_remaining,
            admitted.1 - context.io.read_bytes_remaining,
        );
        if mode != 2 {
            let guard = tx.guard();
            assert!(matches!(
                tx.seal(&guard, &live, 2),
                Err(ExecutionError::Aborted)
            ));
        }
        outcomes.push((accepted, observed, charged));
    }
    assert_eq!(
        (outcomes[0].0, outcomes[0].1),
        (false, (0, 0)),
        "{outcomes:?}"
    );
    assert_eq!(
        (outcomes[1].0, outcomes[1].1),
        (false, (0, 0)),
        "{outcomes:?}"
    );
    let (accepted, observed, charged) = outcomes[2];
    assert!(accepted && observed.0 > 0 && observed.1 > 0);
    assert!(charged.0 >= observed.0 as u64 && charged.1 >= observed.1 as u64);
}

#[test]
fn an_existing_state_workspace_survives_panic_inside_the_same_work_callback() {
    use std::cell::Cell;
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let source = Pages::new(&memory);
    let roots = RootSetV1::empty("state-work-unwind".into(), [8; 32]).unwrap();
    let mut io = ValueIoBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 1 << 30,
        write_bytes_remaining: 1 << 30,
    };
    let armed = Cell::new(false);
    let polls = Cell::new(0usize);
    let cancel = || {
        if armed.get() {
            let n = polls.get() + 1;
            polls.set(n);
            if n == 2 {
                panic!("inside State DATA work after entry check");
            }
        }
        false
    };
    let mut ctx = ControlPageContext::new(
        &memory,
        &mut io,
        CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 1 << 30,
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 4096,
        },
        1000,
        cancel,
    )
    .unwrap();
    reader::lookup(
        roots.state_root(StateNamespaceV1::Effects),
        &source,
        b"first",
        &mut ctx,
    )
    .unwrap();
    assert!(ctx.state_data.is_some());
    let baseline = memory.used();
    armed.set(true);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = reader::lookup(
            roots.state_root(StateNamespaceV1::Effects),
            &source,
            b"second",
            &mut ctx,
        );
    }));
    assert!(result.is_err());
    assert_eq!(polls.get(), 2);
    assert!(ctx.is_poisoned());
    assert!(ctx.work.is_none());
    assert!(ctx.state_data.is_some());
    assert_eq!(memory.used(), baseline);
}

#[test]
fn canonical_hash_data_uses_continuous_paid_work_and_matches_legacy() {
    let value = serde_json::json!({"z": "x".repeat(8192), "aa": [1, -2, 1.25, null]});
    let expected = oasis7_wasm_abi::canonical_hash(&value).unwrap();
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let mut io = ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    };
    {
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let baseline = memory.used();
        let result = ctx.canonical_sha256(&value).unwrap();
        assert_eq!(&**result, expected);
        assert_eq!(memory.used(), baseline + result.reserved_bytes());
    }
    assert_eq!(memory.used(), 0);
    let mut low = work();
    low.bytes_remaining = 0;
    {
        let mut ctx = ControlPageContext::new(&memory, &mut io, low, 1000, || false).unwrap();
        let baseline = memory.used();
        assert!(ctx.canonical_sha256(&value).is_err());
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
    }
    assert_eq!(memory.used(), 0);
    let cancelled = std::cell::Cell::new(false);
    {
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1000, || cancelled.get()).unwrap();
        let baseline = memory.used();
        cancelled.set(true);
        assert!(ctx.canonical_sha256(&value).is_err());
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
    }
    assert_eq!(memory.used(), 0);
}

#[test]
fn canonical_data_bytes_match_the_old_envelope_without_unpaid_vec_growth() {
    let value = oasis7_wasm_abi::ModuleCommandEnvelope {
        namespace: "ordinary".into(),
        name: "command".into(),
        schema_version: 2,
        schema_hash: "hash".repeat(16),
        payload: (0..=255).collect(),
    };
    let expected = value.encode_canonical().unwrap();
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let mut io = ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    };
    {
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let baseline = memory.used();
        let bytes = ctx.canonical_bytes(&value, expected.len()).unwrap();
        assert_eq!(&**bytes, &expected);
        assert_eq!(bytes.capacity(), expected.len());
        assert_eq!(memory.used(), baseline + bytes.reserved_bytes());
    }
    assert_eq!(memory.used(), 0);
    {
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let baseline = memory.used();
        assert!(ctx.canonical_bytes(&value, expected.len() - 1).is_err());
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
    }
    assert_eq!(memory.used(), 0);
}

#[test]
fn raw_cbor_message_keeps_declaration_order_and_paid_failure_boundaries() {
    #[derive(serde::Serialize)]
    struct Message {
        long_key: u64,
        z: Vec<u8>,
    }
    let value = Message {
        long_key: 9,
        z: (0..=255).collect(),
    };
    let expected = serde_cbor::to_vec(&value).unwrap();
    assert_ne!(
        expected,
        oasis7_wasm_abi::encode_canonical_cbor(&value).unwrap()
    );
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let mut io = ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    };
    {
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let baseline = memory.used();
        let bytes = ctx.serde_cbor_bytes(&value, expected.len()).unwrap();
        assert_eq!(&**bytes, &expected);
        assert_eq!(bytes.capacity(), expected.len());
        assert_eq!(memory.used(), baseline + bytes.reserved_bytes());
    }
    assert_eq!(memory.used(), 0);
    for short_work in [false, true] {
        let mut allowance = work();
        if short_work {
            allowance.bytes_remaining = 0;
        }
        let mut ctx = ControlPageContext::new(&memory, &mut io, allowance, 1000, || false).unwrap();
        let baseline = memory.used();
        assert!(
            ctx.serde_cbor_bytes(&value, expected.len() - usize::from(!short_work))
                .is_err()
        );
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
    }
    assert_eq!(memory.used(), 0);
}

#[test]
fn canonical_erased_cancellation_keeps_exact_stream_compare_work_and_polls() {
    use std::cell::Cell;
    let value = serde_json::json!({"long":"x".repeat(8193),"nested":[1,true,null],"empty":""});
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let old_polls = Cell::new(0usize);
    let allocator = Allocator(&memory);
    let mut original = CanonicalCborStreamContextV1::new(&allocator, work(), || {
        old_polls.set(old_polls.get() + 1);
        false
    });
    let mut expected = Vec::new();
    let expected_len = stream_canonical_cbor_v1(&value, &mut original, &mut expected)
        .unwrap()
        .encoded_bytes;
    let new_polls = Cell::new(0usize);
    let cancelled = RefCell::new(|| {
        new_polls.set(new_polls.get() + 1);
        false
    });
    let mut actual_work = Some(work());
    let mut actual = Vec::new();
    assert_eq!(
        canonical(&memory, &mut actual_work, &cancelled, &value, &mut actual).unwrap(),
        expected_len
    );
    assert_eq!(actual, expected);
    assert_eq!(new_polls.get(), old_polls.get());
    let actual_work = actual_work.unwrap();
    assert_eq!(
        (actual_work.visits_remaining, actual_work.bytes_remaining),
        (
            original.work.visits_remaining,
            original.work.bytes_remaining
        )
    );
    assert_eq!(memory.used(), 0);

    for mismatch in [false, true] {
        let mut expected = expected.clone();
        if mismatch {
            expected[0] ^= 1;
        }
        let old_polls = Cell::new(0usize);
        let mut original = CanonicalCborStreamContextV1::new(&allocator, work(), || {
            old_polls.set(old_polls.get() + 1);
            false
        });
        assert_eq!(
            compare_canonical_cbor_v1(&value, &expected, &mut original).unwrap(),
            !mismatch
        );
        let new_polls = Cell::new(0usize);
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1000, || {
            new_polls.set(new_polls.get() + 1);
            false
        })
        .unwrap();
        let baseline = memory.used();
        let before = new_polls.get();
        let result = compare(&mut ctx, &value, &expected);
        if mismatch {
            assert!(matches!(
                result,
                Err(ControlPageError::Invalid("noncanonical control bytes"))
            ));
        } else {
            result.unwrap();
        }
        assert_eq!(new_polls.get() - before, old_polls.get());
        let actual = ctx.work.as_ref().unwrap();
        assert_eq!(
            (actual.visits_remaining, actual.bytes_remaining),
            (
                original.work.visits_remaining,
                original.work.bytes_remaining
            )
        );
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn canonical_erased_compare_restores_spent_work_on_cancel_but_never_after_panic() {
    use std::cell::Cell;
    let value = serde_json::json!({"value":["same original",1,2,3]});
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&value).unwrap();
    for panic in [false, true] {
        let memory = MemoryBudget::new(4 << 20, 0).unwrap();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let armed = Cell::new(false);
        let polls = Cell::new(0);
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1000, || {
            if !armed.get() {
                return false;
            }
            let n = polls.get() + 1;
            polls.set(n);
            if n == 2 {
                assert!(!panic, "inside canonical comparison after work.take");
                return true;
            }
            false
        })
        .unwrap();
        let baseline = memory.used();
        armed.set(true);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ctx.run(|ctx| compare(ctx, &value, &bytes))
        }));
        if panic {
            assert!(result.is_err());
            assert!(ctx.work.is_none());
        } else {
            assert!(matches!(
                result,
                Ok(Err(ControlPageError::Canonical(
                    CanonicalCborStreamError::Cancelled
                )))
            ));
            assert!(ctx.work.is_some());
        }
        assert_eq!(polls.get(), 2);
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
