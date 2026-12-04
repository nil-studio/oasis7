//! Two real library consumers with a test-only shared strict sample decoder.
//! Snapshot uses an in-memory node fixture, not physical CAS or runtime authority.
use super::*;
use oasis7_client_api::consensus_action_wire::ConsensusPayloadBodyViewV1;
use oasis7_formal_protocol::incremental_execution::{
    AuthorityBinding, ExecutionParent, ExecutionTransaction, RootSetV1, TransactionLimits,
};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{
    ValueIoBudget, ValueNodeReader, ValueNodeWriter, ValueTreeError,
};
use oasis7_world_state::{
    ActionEnvelope,
    control_page_cbor::{ControlFamilyV1, ControlPageContext, capture_pending_actions},
    snapshot_view::SnapshotView,
};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

// Reuse the existing WorldState control-page fixture pattern, keeping actual
// page capture, transaction seal, root lookup, range and hash validation.
type Nodes = BTreeMap<[u8; 32], Arc<ReservedValue<Vec<u8>>>>;
#[derive(Clone)]
struct Pages {
    memory: MemoryBudget,
    class: MemoryClass,
    nodes: Arc<Mutex<Nodes>>,
    reads: Arc<AtomicUsize>,
    requested: Arc<AtomicUsize>,
    _charge: Arc<MemoryReservation>,
}
impl Pages {
    fn new(memory: &MemoryBudget) -> Self {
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
struct Node(Arc<ReservedValue<Vec<u8>>>);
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
fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 128 << 20,
        write_bytes_remaining: 128 << 20,
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 128 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}
fn parent(roots: RootSetV1) -> ExecutionParent {
    ExecutionParent {
        roots,
        commit: [4; 32],
        authority: AuthorityBinding {
            token: [5; 32],
            epoch: 7,
        },
    }
}
fn limits() -> TransactionLimits {
    TransactionLimits {
        max_reads: 128,
        max_writes: 64,
        max_facts: 8,
        max_pending_node_bytes: 16 << 20,
    }
}

fn snapshot_originals(actions: &[Action], memory: &MemoryBudget) {
    let pages = Pages::new(memory);
    let roots = RootSetV1::empty("action-pilot".into(), [9; 32]).unwrap();
    let parent = parent(roots);
    let live = parent.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(parent, [6; 32], &pages, memory, limits()).unwrap();
    let input: VecDeque<_> = actions
        .iter()
        .enumerate()
        .map(|(index, action)| ActionEnvelope {
            governance_authorization: None,
            committed_recipe_origin: None,
            id: index as u64 + 1,
            action: action.clone(),
        })
        .collect();
    let mut quota = io();
    let mut context =
        ControlPageContext::new(memory, &mut quota, work(), 10_000, || false).unwrap();
    capture_pending_actions(&mut tx, &pages, &mut pages.clone(), &mut context, &input).unwrap();
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 1).unwrap();
    for node in &sealed.new_nodes {
        pages.insert(
            *blake3::Hash::from_hex(&node.digest).unwrap().as_bytes(),
            node.bytes.clone(),
        );
    }
    let snapshot = SnapshotView::new(
        Arc::new(sealed.record.after.clone()),
        Arc::new(pages.clone()),
    )
    .unwrap();
    let page = snapshot
        .read_control_page(ControlFamilyV1::PendingActions, 0, &mut context)
        .unwrap();
    assert_eq!(page.record_count(), actions.len());
    for (slot, expected) in input.iter().enumerate() {
        let baseline = encode_canonical_cbor(expected).unwrap();
        let raw = memory
            .reserve(baseline.len(), MemoryClass::Ordinary)
            .unwrap();
        let mut bytes = vec![0; baseline.len()];
        let mut sink = bytes.as_mut_slice();
        let completion = snapshot
            .stream_control_record(&page, slot, &mut context, &mut sink)
            .unwrap();
        assert!(sink.is_empty());
        assert_eq!(completion.byte_len(), baseline.len() as u64);
        assert_eq!(completion.blake3(), *blake3::hash(&baseline).as_bytes());
        assert_eq!(bytes, baseline);

        let meter = Meter::new(memory, usize::MAX);
        let record = Record::scan(
            &bytes,
            [
                "id",
                "action",
                "governance_authorization",
                "committed_recipe_origin",
            ],
            &meter,
        )
        .unwrap();
        assert!(
            record
                .get("governance_authorization", &meter)
                .unwrap()
                .is_none()
        );
        assert!(
            record
                .get("committed_recipe_origin", &meter)
                .unwrap()
                .is_none()
        );
        let id = serde_cbor::from_slice::<u64>(record.required("id", &meter).unwrap()).unwrap();
        assert_eq!(id, expected.id);
        let retained = decode(record.required("action", &meter).unwrap(), &meter).unwrap();
        assert_eq!(*retained, expected.action);
        assert!(retained.uses_budget(memory));
        drop(retained);
        drop(bytes);
        drop(raw);
    }
}

#[test]
fn shared_strict_sample_reads_real_snapshot_and_world_service_payloads() {
    let actions = sample_actions();
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    snapshot_originals(&actions, &memory);
    assert_eq!(memory.used(), 0);
    for expected in actions {
        use crate::consensus_action_payload::{
            ConsensusActionPayloadEnvelope, decode_consensus_action_payload_envelope,
        };
        let envelope = ConsensusActionPayloadEnvelope::from_runtime_action(expected.clone());
        let bytes = encode_canonical_cbor(&envelope).unwrap();
        let legacy = decode_consensus_action_payload_envelope(&bytes).unwrap();
        assert_eq!(legacy.body.runtime_action(), Some(&expected));
        let raw = memory
            .reserve(bytes.capacity(), MemoryClass::Ordinary)
            .unwrap();
        let meter = Meter::new(&memory, usize::MAX);
        let record = Record::scan(
            &bytes,
            ["version", "gameplay_submission_origin", "auth", "body"],
            &meter,
        )
        .unwrap();
        assert_eq!(record.required("version", &meter).unwrap(), &[1]);
        assert!(
            record
                .get("gameplay_submission_origin", &meter)
                .unwrap()
                .is_none()
        );
        assert!(record.get("auth", &meter).unwrap().is_none());
        let body = Record::scan(
            record.required("body", &meter).unwrap(),
            ["type", "data"],
            &meter,
        )
        .unwrap();
        assert_eq!(
            text(body.required("type", &meter).unwrap(), &meter).unwrap(),
            "runtime_action"
        );
        let data =
            Record::scan(body.required("data", &meter).unwrap(), ["action"], &meter).unwrap();
        let retained = decode(data.required("action", &meter).unwrap(), &meter).unwrap();
        assert_eq!(*retained, expected);
        drop(retained);
        drop(bytes);
        drop(raw);
        assert_eq!(memory.used(), 0);
    }
}
