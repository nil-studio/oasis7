#![allow(dead_code, unused_imports)]
use oasis7_distfs::incremental_page_store::{IncrementalPageStore, PageIoBudget};
use oasis7_formal_protocol::{
    incremental_execution::{
        ExecutionFence, ExecutionParent, ExecutionTransaction, TransactionLimits,
        TransitionRecordV1, TransitionVerifier,
    },
    incremental_record_root::RecordRootRefV1,
    incremental_state::{
        StateDeltaV1, StateNamespaceV1, StateNodeWriteV1, StatePageLinksV1, StatePageWriter,
        StateRootV1, StateWriteV1,
    },
    incremental_value::{ValueIoBudget, ValueNodeWriter, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_runtime::{
    incremental_field_member::{
        MemberPayloadRefV1, MemberRecordLimitsV1, MemberRecordV1, MemberRecordWriteContext,
        SemanticKeyBudget, read_member_record_v1, write_member_record_v1,
    },
    incremental_field_overlay::WorldFieldOverlayErrorV1,
};
use oasis7_world_incremental::{
    incremental_projection::{FieldDescriptor, FieldDestination, FieldOwner, FieldShape},
    incremental_semantic_key::SemanticKeyV1,
    incremental_world_field_key::{WorldFieldKeyV1, WorldFieldRecordKindV1},
};
use std::collections::BTreeMap;

pub(super) fn field(name: &'static str) -> FieldDescriptor {
    FieldDescriptor {
        owner: FieldOwner::WorldState,
        name,
        shape: FieldShape::Map,
        destination: FieldDestination::State(StateNamespaceV1::Authorization),
    }
}

pub(super) fn semantic(token: &[u8]) -> Vec<u8> {
    let mut b = b"oasis7.iws.semantic-key.v1\0".to_vec();
    b.extend_from_slice(token);
    b
}

pub(super) fn literal_key(
    name: &str,
    ns: StateNamespaceV1,
    kind: u8,
    token: Option<&[u8]>,
) -> Vec<u8> {
    let mut b = b"oasis7.iws.world-field-key.v1\0".to_vec();
    b.push(1);
    b.extend_from_slice(&(ns as u16).to_be_bytes());
    b.push(2);
    b.push(kind);
    b.extend_from_slice(&(name.len() as u16).to_be_bytes());
    b.extend_from_slice(name.as_bytes());
    b.extend_from_slice(
        &token
            .map(|t| *blake3::hash(&semantic(t)).as_bytes())
            .unwrap_or([0; 32]),
    );
    b
}

pub(super) fn key(name: &'static str, token: &[u8]) -> WorldFieldKeyV1 {
    let key = WorldFieldKeyV1::new(
        field(name),
        WorldFieldRecordKindV1::Entry,
        Some(*blake3::hash(&semantic(token)).as_bytes()),
    )
    .unwrap();
    assert_eq!(
        key.as_bytes(),
        literal_key(name, StateNamespaceV1::Authorization, 3, Some(token))
    );
    key
}

pub(super) fn text(s: &str) -> Vec<u8> {
    let mut b = vec![1];
    b.extend_from_slice(&(s.len() as u64).to_be_bytes());
    b.extend_from_slice(s.as_bytes());
    b
}

pub(super) fn pair(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut b0 = vec![5];
    b0.extend_from_slice(a);
    b0.extend_from_slice(b);
    b0
}

pub(super) fn column(field_name: &'static str, name: &str) -> WorldFieldKeyV1 {
    key(field_name, &pair(&pair(&[0], &text("record")), &text(name)))
}

pub(super) fn padded_schema(label: &[u8]) -> [u8; 32] {
    let mut b = [0; 32];
    b[..label.len()].copy_from_slice(label);
    b
}

pub(super) fn write_member<K: SemanticKeyV1 + ?Sized>(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    physical: PageIoBudget,
    logical: ValueIoBudget,
    field_name: &'static str,
    member_key: &K,
    payload: MemberPayloadRefV1<'_>,
) -> MemberRecordV1 {
    let mut values = store.value_session(physical);
    let mut io = logical;
    write_member_record_v1(
        field(field_name),
        WorldFieldRecordKindV1::Entry,
        member_key,
        payload,
        &mut MemberRecordWriteContext {
            sink: &mut values,
            memory,
            io: &mut io,
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            },
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 4096,
                payload_bytes: 4096,
                record_bytes: 8192,
            },
            cancelled: || false,
        },
    )
    .unwrap()
}

#[derive(Clone, Copy)]
pub(super) struct MalformedOuterSpec {
    pub(super) field_name: &'static str,
    pub(super) outer_name: &'static str,
    pub(super) schema_id: [u8; 32],
}

pub(super) fn original_child(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    roots: &oasis7_formal_protocol::incremental_execution::RootSetV1,
    physical: PageIoBudget,
    logical: ValueIoBudget,
    spec: MalformedOuterSpec,
) -> (WorldFieldKeyV1, [u8; 32], StateRootV1) {
    let MalformedOuterSpec {
        field_name,
        outer_name,
        schema_id,
    } = spec;
    let state = store
        .state_session(physical.clone(), MemoryClass::Ordinary)
        .unwrap();
    let token = text(outer_name);
    let outer = key(field_name, &token);
    let root = roots
        .state
        .iter()
        .find(|r| r.namespace == StateNamespaceV1::Authorization)
        .unwrap();
    let value = root.get(outer.as_bytes(), &state).unwrap().unwrap();
    let values = store.value_session(physical);
    let mut io = logical;
    let mut out = [0; 165];
    read_member_record_v1(
        &value,
        &outer,
        &mut ValueReadContext {
            source: &values,
            memory,
            class: MemoryClass::Ordinary,
            io: &mut io,
        },
        MemberRecordLimitsV1 {
            semantic_bytes: 4096,
            payload_bytes: 165,
            record_bytes: 8192,
        },
        &mut std::io::sink(),
        &mut &mut out[..],
        &mut || false,
    )
    .unwrap();
    let reference = RecordRootRefV1::from_canonical_bytes(&out).unwrap();
    let child = reference
        .validate_binding(
            &schema_id,
            blake3::hash(&semantic(&token)).as_bytes(),
            StateNamespaceV1::Authorization,
        )
        .unwrap()
        .clone();
    (outer, value, child)
}

pub(super) fn open_state_session(
    store: &IncrementalPageStore,
    physical: PageIoBudget,
    use_read_memo: bool,
) -> oasis7_distfs::incremental_page_store::StatePageSession<'_> {
    let mut state = store
        .state_session(physical, MemoryClass::Ordinary)
        .unwrap();
    if use_read_memo && !cfg!(feature = "test_tier_full") {
        state = state.with_read_memo(256, 1 << 20).unwrap();
    }
    state
}

pub(super) fn child_changes(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    physical: PageIoBudget,
    use_read_memo: bool,
    child: StateRootV1,
    changes: Vec<(WorldFieldKeyV1, Option<[u8; 32]>)>,
) -> StateRootV1 {
    let state = open_state_session(store, physical.clone(), use_read_memo);
    let mut rows: Vec<_> = changes
        .into_iter()
        .map(|(key, after)| StateWriteV1 {
            before: child.get(key.as_bytes(), &state).unwrap(),
            key: key.as_bytes().to_vec(),
            after,
        })
        .collect();
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    let charge = memory.reserve(16 << 20, MemoryClass::Ordinary).unwrap();
    let delta = charge.retain(StateDeltaV1::build(child, rows, &state, 8 << 20).unwrap());
    let mut writer = store.value_session(physical);
    writer.put_state_pages(&delta, memory).unwrap();
    delta.after.clone()
}

pub(super) fn outer_reference(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    physical: PageIoBudget,
    logical: ValueIoBudget,
    spec: MalformedOuterSpec,
    child: StateRootV1,
) -> MemberRecordV1 {
    let MalformedOuterSpec {
        field_name,
        outer_name,
        schema_id,
    } = spec;
    let reference = RecordRootRefV1::new(
        schema_id,
        *blake3::hash(&semantic(&text(outer_name))).as_bytes(),
        child,
    )
    .unwrap();
    write_member(
        store,
        memory,
        physical,
        logical,
        field_name,
        &outer_name,
        MemberPayloadRefV1::RecordRoot(&reference),
    )
}

pub(super) fn changed_roots(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    physical: PageIoBudget,
    use_read_memo: bool,
    roots: &oasis7_formal_protocol::incremental_execution::RootSetV1,
    outer: &WorldFieldKeyV1,
    value: [u8; 32],
) -> oasis7_formal_protocol::incremental_execution::RootSetV1 {
    let state = open_state_session(store, physical.clone(), use_read_memo);
    let index = roots
        .state
        .iter()
        .position(|r| r.namespace == StateNamespaceV1::Authorization)
        .unwrap();
    let before = roots.state[index].get(outer.as_bytes(), &state).unwrap();
    let charge = memory.reserve(16 << 20, MemoryClass::Ordinary).unwrap();
    let delta = charge.retain(
        StateDeltaV1::build(
            roots.state[index].clone(),
            vec![StateWriteV1 {
                key: outer.as_bytes().to_vec(),
                before,
                after: Some(value),
            }],
            &state,
            8 << 20,
        )
        .unwrap(),
    );
    store
        .value_session(physical)
        .put_state_pages(&delta, memory)
        .unwrap();
    let mut roots = roots.clone();
    roots.state[index] = delta.after.clone();
    roots
}

pub(super) fn swapped_leaf_paths(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    physical: PageIoBudget,
    field_name: &'static str,
    child: &StateRootV1,
    col_a: &str,
    col_b: &str,
) -> StateRootV1 {
    // Both complete authenticated leaf key/value pairs remain exactly original;
    // only their sparse-tree positions are swapped. Schema/cardinality alone
    // would accept this, so the receiver must authenticate the real key paths.
    let _path_admission = memory.reserve(512 << 10, MemoryClass::Ordinary).unwrap();
    let state = store
        .state_session(physical.clone(), MemoryClass::Ordinary)
        .unwrap();
    let a = child
        .path(column(field_name, col_a).as_bytes(), &state)
        .unwrap();
    let b = child
        .path(column(field_name, col_b).as_bytes(), &state)
        .unwrap();
    let a_leaf = a.nodes.last().unwrap();
    let b_leaf = b.nodes.last().unwrap();
    assert!(matches!(
        a_leaf.verified_links().unwrap(),
        StatePageLinksV1::Value(_)
    ));
    assert!(matches!(
        b_leaf.verified_links().unwrap(),
        StatePageLinksV1::Value(_)
    ));
    let mut replaced: BTreeMap<String, String> = [
        (a_leaf.digest.clone(), b_leaf.digest.clone()),
        (b_leaf.digest.clone(), a_leaf.digest.clone()),
    ]
    .into();
    let mut branches = BTreeMap::new();
    for node in a.nodes.iter().chain(&b.nodes) {
        if let StatePageLinksV1::Branch { depth, children } = node.verified_links().unwrap() {
            branches
                .entry(node.digest.clone())
                .or_insert((depth, children, node.bytes.clone()));
        }
    }
    let mut ordered: Vec<_> = branches.into_iter().collect();
    ordered.sort_by_key(|(_, (depth, _, _))| std::cmp::Reverse(*depth));
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut io = physical;
    let mut never = || false;
    let mut writer = store
        .buffered_page_writer(&mut io, &cancel, &mut never)
        .unwrap();
    for (old, (depth, children, mut bytes)) in ordered {
        let mut changed = false;
        for (slot, kid) in children.into_iter().enumerate() {
            if let Some(new) = kid.and_then(|id| replaced.get(&id).cloned()) {
                let offset = b"oasis7.iws.state-page.v1\0".len() + 4 + 3 + slot * 32;
                bytes[offset..offset + 32]
                    .copy_from_slice(blake3::Hash::from_hex(&new).unwrap().as_bytes());
                changed = true;
            }
        }
        if changed {
            let digest = blake3::hash(&bytes);
            StateNodeWriteV1 {
                digest: digest.to_hex().to_string(),
                bytes: bytes.clone(),
            }
            .verified_links()
            .unwrap();
            let charge = memory.reserve(bytes.len(), MemoryClass::Ordinary).unwrap();
            writer
                .put_node(*digest.as_bytes(), charge.retain(bytes))
                .unwrap();
            replaced.insert(old, digest.to_hex().to_string());
        }
        assert!(depth < 256);
    }
    writer.finish().unwrap();
    let mut bad = child.clone();
    bad.node_root = replaced.remove(&child.node_root).unwrap();
    bad
}

pub(super) fn seal_and_verify_generic<'a>(
    store: &'a IncrementalPageStore,
    memory: &MemoryBudget,
    (physical, use_read_memo): (PageIoBudget, bool),
    (parent, live, limits): (&ExecutionParent, &ExecutionFence, TransactionLimits),
    outer: &WorldFieldKeyV1,
    value_root: [u8; 32],
) -> (
    oasis7_distfs::incremental_page_store::StatePageSession<'a>,
    TransitionRecordV1,
) {
    let state = open_state_session(store, physical, use_read_memo);
    let mut tx =
        ExecutionTransaction::begin(parent.clone(), [0x93; 32], &state, memory, limits).unwrap();
    tx.write(
        StateNamespaceV1::Authorization,
        outer.as_bytes(),
        Some(value_root),
    )
    .unwrap();
    let guard = tx.guard();
    let sealed = tx.seal(&guard, live, 1).unwrap();
    let generic = TransitionVerifier {
        parent,
        operation: [0x93; 32],
        source: &state,
        memory,
        class: MemoryClass::Ordinary,
        max_pending_node_bytes: 8 << 20,
    }
    .verify(&sealed.record)
    .unwrap();
    assert_eq!(generic.record.after, sealed.record.after);
    drop(generic);
    (state, sealed.record.clone())
}

pub(super) fn assert_invalid_raw<T>(raw_result: Result<T, ValueTreeError>, case: usize) {
    match raw_result {
        Err(ValueTreeError::Invalid(_)) => {}
        Err(err) => panic!("raw scenario={case}: {err:?}"),
        Ok(_) => panic!("raw scenario={case}: expected Invalid, got Ok"),
    }
}

pub(super) fn assert_invalid_typed<T>(
    typed: Result<T, WorldFieldOverlayErrorV1>,
    case: usize,
    label: &str,
) {
    assert!(
        matches!(
            typed,
            Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(_)))
        ),
        "typed scenario={case}"
    );
    eprintln!("{label} malformed scenario={case}: generic accepted, raw/typed refused");
}

pub(super) struct MalformedCaseSpec<'a> {
    pub(super) outer_spec: MalformedOuterSpec,
    pub(super) outer_key: &'a WorldFieldKeyV1,
    pub(super) roots: &'a oasis7_formal_protocol::incremental_execution::RootSetV1,
    pub(super) physical: PageIoBudget,
    pub(super) logical: ValueIoBudget,
    pub(super) memo_changed: bool,
    pub(super) memo_seal: bool,
    pub(super) limits: TransactionLimits,
    pub(super) label: &'static str,
    pub(super) parent: &'a ExecutionParent,
    pub(super) live: &'a ExecutionFence,
}

pub(super) fn verify_malformed_case<'a, R, T, FRaw, FTyped>(
    store: &'a IncrementalPageStore,
    memory: &MemoryBudget,
    bad_child: StateRootV1,
    case: usize,
    spec: &MalformedCaseSpec<'_>,
    mut raw: FRaw,
    mut typed: FTyped,
) where
    FRaw: FnMut(
        &IncrementalPageStore,
        &MemoryBudget,
        &oasis7_formal_protocol::incremental_execution::RootSetV1,
    ) -> Result<R, ValueTreeError>,
    FTyped: FnMut(
        &oasis7_distfs::incremental_page_store::StatePageSession<'a>,
        &TransitionRecordV1,
    ) -> Result<T, WorldFieldOverlayErrorV1>,
{
    let reference = outer_reference(
        store,
        memory,
        spec.physical.clone(),
        spec.logical.clone(),
        spec.outer_spec,
        bad_child,
    );
    let bad_roots = changed_roots(
        store,
        memory,
        spec.physical.clone(),
        spec.memo_changed,
        spec.roots,
        spec.outer_key,
        reference.value_root,
    );
    assert_invalid_raw(raw(store, memory, &bad_roots), case);
    let (state, record) = seal_and_verify_generic(
        store,
        memory,
        (spec.physical.clone(), spec.memo_seal),
        (spec.parent, spec.live, spec.limits),
        spec.outer_key,
        reference.value_root,
    );
    assert_invalid_typed(typed(&state, &record), case, spec.label);
}
