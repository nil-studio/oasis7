//! Independent historical wire corpus against the merged, budget-admitted
//! SnapshotView reader and the existing WorldService decoder.
//! No duplicate seed or generator; no execution authority or physical CAS claim.
use crate::consensus_action_payload::{
    ConsensusActionPayloadEnvelope, decode_consensus_action_payload_envelope,
};
use oasis7_agent_api::world_action::Action;
use oasis7_client_api::consensus_action_wire::{
    ConsensusPayloadBodyViewV1, decode_strict_runtime_envelope_v1,
};
use oasis7_formal_protocol::incremental_execution::{
    AuthorityBinding, ExecutionParent, ExecutionTransaction, RootSetV1, TransactionLimits,
};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{
    ValueIoBudget, ValueNodeReader, ValueNodeWriter, ValueTreeError,
};
use oasis7_proto::budgeted_cbor::DecodeError;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};
use oasis7_wasm_abi::{CanonicalCborWorkV1, encode_canonical_cbor};
use oasis7_world_state::{
    ActionEnvelope, CommittedRecipeOrigin, GameplaySubmissionOrigin,
    control_page_cbor::{
        CONTROL_PAGE_RECORDS, ControlFamilyV1, ControlPageContext, capture_pending_actions,
    },
    snapshot_view::SnapshotView,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::PathBuf,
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

fn rotation_sample(bootstrap: bool) -> Action {
    let auth = serde_json::json!({
        "schema_version":1,"world_id":"pilot","chain_id":"pilot","genesis_digest":"genesis",
        "parent_position":1,"parent_record_id":"parent","parent_state_root":"root",
        "policy_digest":"policy","controller_account_id":"controller","nonce":1,
        "valid_from_position":1,"valid_through_position":10,"signatures":{}
    });
    let mut body = serde_json::json!({
        "schema_version":1,"authorization":auth,"rotation_id":"rotation","node_id":"node",
        "expected_generation":1,"old_public_key_hex":"old","new_public_key_hex":"new",
        "decision_height":1,"activation_height":2,"target_epoch":1
    });
    let tag = if bootstrap {
        body["bootstrap_registry_digest_hex"] = "registry".into();
        body["bootstrap_public_key_hex"] = "bootstrap".into();
        "RotateGovernanceBootstrapFinalityKeyV1"
    } else {
        body["candidate_id"] = "candidate".into();
        "RotateGovernanceValidatorFinalityKeyV1"
    };
    // Structural wire examples only; these are not signed or authorized.
    serde_json::from_value(serde_json::json!({
        "type":tag,"data":{"controller_account_id":"controller","body":body,
        "old_key_proof":{"schema_version":1,"role":"OldKeyAuthorization","signature_hex":"old"},
        "new_key_proof":{"schema_version":1,"role":"NewKeyPossession","signature_hex":"new"}}
    }))
    .unwrap()
}

fn legacy_samples(stem: &str, count: usize) -> Vec<Action> {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1");
    let json = std::fs::read(directory.join(format!("{stem}.json"))).unwrap();
    let ordinary = std::fs::read(directory.join(format!("{stem}.cbor"))).unwrap();
    let packed = std::fs::read(directory.join(format!("{stem}.packed.cbor"))).unwrap();
    let actions: Vec<Action> = serde_json::from_slice(&json).unwrap();
    assert_eq!(actions.len(), count);
    assert_eq!(serde_json::to_vec(&actions).unwrap(), json);
    assert_eq!(serde_cbor::to_vec(&actions).unwrap(), ordinary);
    assert_eq!(serde_cbor::ser::to_vec_packed(&actions).unwrap(), packed);
    actions
}

fn snapshot(records: &VecDeque<ActionEnvelope>, memory: &MemoryBudget) -> SnapshotView<Pages> {
    let pages = Pages::new(memory);
    let parent = parent(RootSetV1::empty("action-pilot".into(), [9; 32]).unwrap());
    let live = parent.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(parent, [6; 32], &pages, memory, limits()).unwrap();
    let mut quota = io();
    let mut context =
        ControlPageContext::new(memory, &mut quota, work(), 10_000, || false).unwrap();
    capture_pending_actions(&mut tx, &pages, &mut pages.clone(), &mut context, records).unwrap();
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &live, 1).unwrap();
    for node in &sealed.new_nodes {
        pages.insert(
            *blake3::Hash::from_hex(&node.digest).unwrap().as_bytes(),
            node.bytes.clone(),
        );
    }
    SnapshotView::new(Arc::new(sealed.record.after.clone()), Arc::new(pages)).unwrap()
}

fn verify_originals(records: &VecDeque<ActionEnvelope>) {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    {
        let snapshot = snapshot(records, &memory);
        for (index, expected) in records.iter().enumerate() {
            // Fresh bounded context per original: test each real input, not a
            // workload-dependent aggregate allowance across the fixture bank.
            let mut quota = io();
            let mut context =
                ControlPageContext::new(&memory, &mut quota, work(), 10_000, || false).unwrap();
            let page = snapshot
                .read_control_page(
                    ControlFamilyV1::PendingActions,
                    (index / CONTROL_PAGE_RECORDS) as u64,
                    &mut context,
                )
                .unwrap();
            let baseline = encode_canonical_cbor(expected).unwrap();
            let before = memory.used();
            let actual = snapshot
                .read_action_original(
                    &page,
                    index % CONTROL_PAGE_RECORDS,
                    baseline.len(),
                    &mut context,
                )
                .unwrap_or_else(|error| {
                    panic!("original {index} {:?}: {error:?}", expected.action)
                });
            assert_eq!(&*actual, expected, "original {index}");
            assert!(actual.uses_budget(&memory));
            assert_eq!(encode_canonical_cbor(&*actual).unwrap(), baseline);
            drop(actual);
            assert_eq!(memory.used(), before, "retained original {index}");
        }
    }
    assert_eq!(memory.used(), 0);
}

fn charged_network_bytes(memory: &MemoryBudget, bytes: &[u8]) -> ReservedValue<Vec<u8>> {
    let fee = memory.reserve(bytes.len(), MemoryClass::Ordinary).unwrap();
    let mut charged = Vec::new();
    charged.try_reserve_exact(bytes.len()).unwrap();
    assert_eq!(charged.capacity(), bytes.len());
    charged.extend_from_slice(bytes);
    fee.retain(charged)
}

fn verify_strict_network(expected: &ConsensusActionPayloadEnvelope, bytes: &[u8]) {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let raw = charged_network_bytes(&memory, bytes);
    let paid = decode_strict_runtime_envelope_v1(
        raw.as_slice(),
        &memory,
        &mut work(),
        &mut || false,
        128 << 20,
    )
    .unwrap();
    let actual = paid.value();
    assert_eq!(actual.version, expected.version);
    assert_eq!(
        actual.gameplay_submission_origin,
        expected.gameplay_submission_origin
    );
    assert_eq!(actual.auth, expected.auth);
    assert_eq!(actual.body.runtime_action(), expected.body.runtime_action());
    assert!(paid.uses_budget(&memory));
    assert_eq!(memory.used(), raw.reserved_bytes() + paid.reserved_bytes());
    drop(paid);
    assert_eq!(memory.used(), raw.reserved_bytes());
    drop(raw);
    assert_eq!(memory.used(), 0);
}

fn reject_strict_network(bytes: &[u8]) {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let raw = charged_network_bytes(&memory, bytes);
    assert!(matches!(
        decode_strict_runtime_envelope_v1(
            raw.as_slice(),
            &memory,
            &mut work(),
            &mut || false,
            128 << 20,
        ),
        Err(DecodeError::Invalid | DecodeError::Verify)
    ));
    assert_eq!(memory.used(), bytes.len());
    drop(raw);
    assert_eq!(memory.used(), 0);
}

#[test]
fn independent_legacy_corpus_matches_merged_snapshot_reader_and_world_service() {
    let mut actions = legacy_samples("action-all-variants-v1", 90);
    actions.extend([rotation_sample(false), rotation_sample(true)]);
    let mut seen = BTreeSet::new();
    for action in &actions {
        let value = serde_json::to_value(action).unwrap();
        assert!(seen.insert(value["type"].as_str().unwrap().to_owned()));
    }
    assert_eq!(seen.len(), 92);
    actions.extend(legacy_samples("action-optional-present-v1", 4));
    assert_eq!(actions.len(), 96);
    let mut records = VecDeque::new();
    for action in actions {
        // Existing network consumer: both bare legacy Action and explicit V1.
        let legacy = serde_cbor::to_vec(&action).unwrap();
        let decoded = decode_consensus_action_payload_envelope(&legacy).unwrap();
        assert_eq!(decoded.body.runtime_action(), Some(&action));
        reject_strict_network(&legacy);
        let v1 = ConsensusActionPayloadEnvelope::from_runtime_action(action.clone());
        let bytes = encode_canonical_cbor(&v1).unwrap();
        let decoded = decode_consensus_action_payload_envelope(&bytes).unwrap();
        assert_eq!(decoded, v1);
        verify_strict_network(&v1, &bytes);
        records.push_back(ActionEnvelope {
            id: records.len() as u64 + 1,
            action,
            governance_authorization: None,
            committed_recipe_origin: None,
        });
    }
    verify_originals(&records);
}

#[test]
fn committed_recipe_origin_survives_merged_reader_and_v2_world_service() {
    let action = Action::ScheduleRecipe {
        requester_agent_id: "builder-a".into(),
        factory_id: "factory.test".into(),
        recipe_id: "recipe.test".into(),
        plan: oasis7_wasm_abi::RecipeExecutionPlan::accepted(1, vec![], vec![], vec![], 0, 1),
        logistics_route_ids: vec![],
        logistics_path_ids: vec![],
    };
    let origin = GameplaySubmissionOrigin {
        verified_player_id: "browser-player".into(),
        public_key: "a".repeat(64),
        auth_nonce: 7,
        hosted_registration_nonce: None,
        requester_agent_id: "builder-a".into(),
        factory_id: "factory.test".into(),
        recipe_id: "recipe.test".into(),
    };
    let v2 = ConsensusActionPayloadEnvelope::from_recipe_submission(action.clone(), origin.clone());
    let bytes = encode_canonical_cbor(&v2).unwrap();
    assert_eq!(
        decode_consensus_action_payload_envelope(&bytes).unwrap(),
        v2
    );
    verify_strict_network(&v2, &bytes);
    let record = ActionEnvelope {
        id: 1,
        action,
        governance_authorization: None,
        committed_recipe_origin: Some(CommittedRecipeOrigin {
            submission: origin,
            consensus_action_id: 42,
            consensus_submitter_player_id: "browser-player".into(),
            action_payload_hash: "payload".into(),
            committed_height: 9,
            action_root: "root".into(),
        }),
    };
    verify_originals(&VecDeque::from([record]));
    let mut invalid = v2;
    invalid
        .gameplay_submission_origin
        .as_mut()
        .unwrap()
        .factory_id = "other".into();
    assert!(
        decode_consensus_action_payload_envelope(&encode_canonical_cbor(&invalid).unwrap())
            .is_err()
    );
    reject_strict_network(&encode_canonical_cbor(&invalid).unwrap());
}

#[test]
fn frozen_valid_recipe_origin_matches_both_real_consumers() {
    // Independent fixed JSON and canonical CBOR, not generated by the Action
    // seed tool. Hashes are structurally valid test metadata, not consensus
    // proofs. Keep the existing short-hash DATA-only case independently.
    let record: ActionEnvelope = serde_json::from_str(
        r#"{
  "id": 1,
  "action": {
    "type": "ScheduleRecipe",
    "data": {
      "requester_agent_id": "builder-a",
      "factory_id": "factory.test",
      "recipe_id": "recipe.test",
      "plan": {
        "accepted_batches": 1,
        "consume": [],
        "produce": [],
        "byproducts": [],
        "power_required": 0,
        "duration_ticks": 1
      },
      "logistics_route_ids": [],
      "logistics_path_ids": []
    }
  },
  "committed_recipe_origin": {
    "submission": {
      "verified_player_id": "browser-player",
      "public_key": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      "auth_nonce": 7,
      "hosted_registration_nonce": "frozen-registration",
      "requester_agent_id": "builder-a",
      "factory_id": "factory.test",
      "recipe_id": "recipe.test"
    },
    "consensus_action_id": 42,
    "consensus_submitter_player_id": "browser-player",
    "action_payload_hash": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "committed_height": 9,
    "action_root": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
  }
}"#,
    )
    .unwrap();
    let origin = record.committed_recipe_origin.as_ref().unwrap();
    assert!(origin.matches_recipe("builder-a", "factory.test", "recipe.test"));
    assert!(!origin.matches_recipe("other", "factory.test", "recipe.test"));
    let expected_original = concat!(
        "a36269640166616374696f6ea26464617461a664706c616ea667636f6e73756d65806770726f",
        "64756365806a627970726f6475637473806e6475726174696f6e5f7469636b73016e706f7765",
        "725f7265717569726564007061636365707465645f6261746368657301697265636970655f69",
        "646b7265636970652e746573746a666163746f72795f69646c666163746f72792e7465737472",
        "6c6f676973746963735f706174685f69647380727265717565737465725f6167656e745f6964",
        "696275696c6465722d61736c6f676973746963735f726f7574655f6964738064747970656e53",
        "63686564756c6552656369706577636f6d6d69747465645f7265636970655f6f726967696ea6",
        "6a7375626d697373696f6ea7697265636970655f69646b7265636970652e746573746a617574",
        "685f6e6f6e6365076a666163746f72795f69646c666163746f72792e746573746a7075626c69",
        "635f6b6579784061616161616161616161616161616161616161616161616161616161616161",
        "6161616161616161616161616161616161616161616161616161616161616161617272657175",
        "65737465725f6167656e745f6964696275696c6465722d617276657269666965645f706c6179",
        "65725f69646e62726f777365722d706c617965727819686f737465645f726567697374726174",
        "696f6e5f6e6f6e63657366726f7a656e2d726567697374726174696f6e6b616374696f6e5f72",
        "6f6f747840636363636363636363636363636363636363636363636363636363636363636363",
        "6363636363636363636363636363636363636363636363636363636363636370636f6d6d6974",
        "7465645f6865696768740973616374696f6e5f7061796c6f61645f6861736878406262626262",
        "6262626262626262626262626262626262626262626262626262626262626262626262626262",
        "62626262626262626262626262626262626262626273636f6e73656e7375735f616374696f6e",
        "5f6964182a781d636f6e73656e7375735f7375626d69747465725f706c617965725f69646e62",
        "726f777365722d706c61796572",
    );
    assert_eq!(
        hex::encode(encode_canonical_cbor(&record).unwrap()),
        expected_original
    );
    let v2 = ConsensusActionPayloadEnvelope::from_recipe_submission(
        record.action.clone(),
        origin.submission.clone(),
    );
    let expected_v2 = concat!(
        "a364626f6479a26464617461a166616374696f6ea26464617461a664706c616ea667636f6e73",
        "756d65806770726f64756365806a627970726f6475637473806e6475726174696f6e5f746963",
        "6b73016e706f7765725f7265717569726564007061636365707465645f626174636865730169",
        "7265636970655f69646b7265636970652e746573746a666163746f72795f69646c666163746f",
        "72792e74657374726c6f676973746963735f706174685f69647380727265717565737465725f",
        "6167656e745f6964696275696c6465722d61736c6f676973746963735f726f7574655f696473",
        "8064747970656e5363686564756c6552656369706564747970656e72756e74696d655f616374",
        "696f6e6776657273696f6e02781a67616d65706c61795f7375626d697373696f6e5f6f726967",
        "696ea7697265636970655f69646b7265636970652e746573746a617574685f6e6f6e6365076a",
        "666163746f72795f69646c666163746f72792e746573746a7075626c69635f6b657978406161",
        "6161616161616161616161616161616161616161616161616161616161616161616161616161",
        "616161616161616161616161616161616161616161616161727265717565737465725f616765",
        "6e745f6964696275696c6465722d617276657269666965645f706c617965725f69646e62726f",
        "777365722d706c617965727819686f737465645f726567697374726174696f6e5f6e6f6e6365",
        "7366726f7a656e2d726567697374726174696f6e",
    );
    let bytes = hex::decode(expected_v2).unwrap();
    assert_eq!(encode_canonical_cbor(&v2).unwrap(), bytes);
    assert_eq!(
        decode_consensus_action_payload_envelope(&bytes).unwrap(),
        v2
    );
    verify_strict_network(&v2, &bytes);

    // Structural matching is not authority. Bad hash shapes remain DATA
    // when read from a control page, but do not match the recipe contract.
    let mut invalid = origin.clone();
    invalid.action_payload_hash = "B".repeat(64);
    assert!(!invalid.matches_recipe("builder-a", "factory.test", "recipe.test"));
    invalid.action_payload_hash = origin.action_payload_hash.clone();
    assert_eq!(invalid.action_root.pop(), Some('c'));
    assert!(!invalid.matches_recipe("builder-a", "factory.test", "recipe.test"));

    let mut mismatched = v2;
    mismatched
        .gameplay_submission_origin
        .as_mut()
        .unwrap()
        .public_key = "A".repeat(64);
    assert!(
        decode_consensus_action_payload_envelope(&encode_canonical_cbor(&mismatched).unwrap())
            .is_err()
    );
    reject_strict_network(&encode_canonical_cbor(&mismatched).unwrap());
    verify_originals(&VecDeque::from([record]));
}
