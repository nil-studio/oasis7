//! Shared literal-key/source-Serde oracle verification helpers.
//! Never calls the visitor, schema enum, semantic encoder, ledger encoder, or member writer under test.
use oasis7_distfs_incremental::incremental_page_store::{IncrementalPageStore, PageIoBudget};
use oasis7_formal_protocol::{
    incremental_execution::RootSetV1,
    incremental_record_root::RecordRootRefV1,
    incremental_state::{StateNamespaceV1, StateScanBudget, StateScanContext},
    incremental_value::{ValueIoBudget, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_runtime::{
    incremental_field_member::{
        FieldDescriptor, FieldDestination, FieldOwner, FieldShape, MemberRecordLimitsV1,
        WorldFieldKeyV1, WorldFieldRecordKindV1, read_member_record_v1,
    },
    incremental_field_presence::{PresenceRecordLimitsV1, read_field_presence_v1},
};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) const DOMAIN: &[u8] = b"oasis7.iws.semantic-key.v1\0";

pub(super) fn text(s: &str) -> Vec<u8> {
    let mut b = vec![1];
    b.extend_from_slice(&(s.len() as u64).to_be_bytes());
    b.extend_from_slice(s.as_bytes());
    b
}

pub(super) fn pair(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = vec![5];
    out.extend_from_slice(a);
    out.extend_from_slice(b);
    out
}

pub(super) fn semantic(token: &[u8]) -> Vec<u8> {
    let mut b = DOMAIN.to_vec();
    b.extend_from_slice(token);
    b
}

pub(super) fn digest(token: &[u8]) -> [u8; 32] {
    *blake3::hash(&semantic(token)).as_bytes()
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
    b.extend_from_slice(&token.map(digest).unwrap_or([0; 32]));
    b
}

pub(super) fn owned_key(
    name: &'static str,
    ns: StateNamespaceV1,
    kind: u8,
    token: Option<&[u8]>,
) -> WorldFieldKeyV1 {
    let field = FieldDescriptor {
        owner: FieldOwner::WorldState,
        name,
        shape: FieldShape::Map,
        destination: FieldDestination::State(ns),
    };
    let key = WorldFieldKeyV1::new(
        field,
        if kind == 1 {
            WorldFieldRecordKindV1::Metadata
        } else {
            WorldFieldRecordKindV1::Entry
        },
        token.map(digest),
    )
    .unwrap();
    assert_eq!(key.as_bytes(), literal_key(name, ns, kind, token));
    key
}

pub(super) fn column(section: &str, name: &str) -> Vec<u8> {
    pair(&pair(&[0], &text(section)), &text(name))
}

pub(super) type Rows = BTreeMap<Vec<u8>, (Vec<u8>, u8, Vec<u8>)>;

pub(super) fn put(
    rows: &mut Rows,
    name: &str,
    ns: StateNamespaceV1,
    token: Vec<u8>,
    value: (u8, Vec<u8>),
) {
    let key = literal_key(name, ns, 3, Some(&token));
    assert!(
        rows.insert(key, (semantic(&token), value.0, value.1))
            .is_none()
    );
}

pub(super) fn fields<F>(
    rows: &mut Rows,
    name: &str,
    ns: StateNamespaceV1,
    section: &str,
    value: Option<&Value>,
    table: &[(&str, &str)],
    mut encode: F,
) where
    F: FnMut(&str, Option<&Value>) -> (u8, Vec<u8>),
{
    for (field, kind) in table {
        put(
            rows,
            name,
            ns,
            column(section, field),
            encode(kind, value.and_then(|v| v.get(field))),
        );
    }
}

pub(super) struct OracleCase<'a> {
    pub(super) name: &'static str,
    pub(super) schema_label: &'a str,
    pub(super) ns: StateNamespaceV1,
    pub(super) id: &'a str,
    pub(super) expected: Rows,
}

pub(super) fn verify_oracle_cases(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    roots: &RootSetV1,
    class: MemoryClass,
    scope: PageIoBudget,
    mut io: ValueIoBudget,
    cases: Vec<OracleCase<'_>>,
) {
    let state = store.state_session(scope.clone(), class).unwrap();
    let values = store.value_session(scope);
    let mut scan = StateScanBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 256 << 20,
        leaves_remaining: 10_000,
    };
    for case in cases {
        let OracleCase {
            name,
            schema_label,
            ns,
            id,
            mut expected,
        } = case;
        let token = text(id);
        let outer = literal_key(name, ns, 3, Some(&token));
        let key = owned_key(name, ns, 3, Some(&token));
        let root = roots.state.iter().find(|r| r.namespace == ns).unwrap();
        let value_root = root.get(&outer, &state).unwrap().unwrap();
        let mut sem = [0; 128];
        let mut body = [0; 165];
        let mut sem_out = std::io::Cursor::new(sem.as_mut_slice());
        let mut body_out = std::io::Cursor::new(body.as_mut_slice());
        let info = read_member_record_v1(
            &value_root,
            &key,
            &mut ValueReadContext {
                source: &values,
                memory,
                class,
                io: &mut io,
            },
            MemberRecordLimitsV1 {
                semantic_bytes: 4096,
                payload_bytes: 165,
                record_bytes: 8192,
            },
            &mut sem_out,
            &mut body_out,
            &mut || false,
        )
        .unwrap();
        assert_eq!(info.codec as u8, 10);
        assert_eq!(&sem[..info.semantic_bytes as usize], semantic(&token));
        let reference = RecordRootRefV1::from_canonical_bytes(&body).unwrap();
        let mut schema = [0; 32];
        schema[..schema_label.len()].copy_from_slice(schema_label.as_bytes());
        let child = reference
            .validate_binding(&schema, &digest(&token), ns)
            .unwrap();
        let metadata = literal_key(name, ns, 1, None);
        let mut meta_seen = false;
        StateScanContext {
            source: &state,
            memory,
            class,
            io: &mut scan,
        }
        .visit_entries(
            child,
            |entry| -> Result<(), ValueTreeError> {
                if entry.key == metadata {
                    let key = owned_key(name, ns, 1, None);
                    assert!(!meta_seen);
                    meta_seen = true;
                    read_field_presence_v1(
                        &entry.value,
                        &key,
                        &mut ValueReadContext {
                            source: &values,
                            memory,
                            class,
                            io: &mut io,
                        },
                        PresenceRecordLimitsV1 {
                            semantic_bytes: 0,
                            record_bytes: 8192,
                        },
                        &mut std::io::sink(),
                        &mut || false,
                    )
                    .unwrap();
                    return Ok(());
                }
                let (semantic, codec, payload) = expected
                    .remove(&entry.key)
                    .expect("unexpected or duplicate original row");
                let key = owned_key(name, ns, 3, Some(&semantic[DOMAIN.len()..]));
                assert_eq!(key.as_bytes(), entry.key);
                let mut semantic_out = [0; 512];
                let mut payload_out = [0; 4096];
                let mut key_cursor = std::io::Cursor::new(semantic_out.as_mut_slice());
                let mut payload_cursor = std::io::Cursor::new(payload_out.as_mut_slice());
                let info = read_member_record_v1(
                    &entry.value,
                    &key,
                    &mut ValueReadContext {
                        source: &values,
                        memory,
                        class,
                        io: &mut io,
                    },
                    MemberRecordLimitsV1 {
                        semantic_bytes: 4096,
                        payload_bytes: 4096,
                        record_bytes: 8192,
                    },
                    &mut key_cursor,
                    &mut payload_cursor,
                    &mut || false,
                )
                .unwrap();
                assert_eq!(info.codec as u8, codec, "{name}");
                assert_eq!(&semantic_out[..info.semantic_bytes as usize], semantic);
                assert_eq!(&payload_out[..info.payload_bytes as usize], payload);
                Ok(())
            },
            || false,
        )
        .unwrap();
        assert!(meta_seen);
        assert!(expected.is_empty(), "missing original rows: {name}");
    }
}
