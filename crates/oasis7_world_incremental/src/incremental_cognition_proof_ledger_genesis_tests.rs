use super::*;
use crate::{
    incremental_field_member::MemberRecordLimitsV1,
    incremental_field_read::WorldFieldReadContextV1,
    incremental_json_records::{
        JsonPathSegmentV1, JsonReadWorkV1, JsonScalarPathReadWorkV1, JsonScalarRefV1,
        check_json_scalar_path_expected_v1, qualify_json_subtree_v1,
    },
    incremental_semantic_key::SemanticKeyBudget,
};
use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore, PageCompression, PageIoBudget,
};
use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueReadContext};
use oasis7_proto::memory_budget::MemoryBudget;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

pub(crate) struct Directory(pub(crate) PathBuf);
impl Directory {
    pub(crate) fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "oasis7-proof-ledger-genesis-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

pub(crate) fn native_source() -> Value {
    serde_json::json!({
        "schema_version": "cognition-persistence.v1",
        "cognition_journal": {"schema_version":"cognition-journal.v1", "head_seq":0, "head_digest":"", "events":[]},
        "responses": [],
        "commit_records": [{"status":"committed"}],
        "receipt_registry": [{"receipt_id":"receipt:甲"}],
        "receipt_lineage_registry": [{"receipt_id":"receipt:乙"}],
        "feedback_outbox": {}, "idempotency_index": {}, "staged_actions": {}, "scheduler_state": {}, "continuations": [],
        "recovery": null,
        "runtime_binding": null,
        "agent_delegation": {"grants":{}, "spent":{}, "decisions":{}, "receipts":{"delegate:甲":{"id":"delegation:receipt"}}, "controls":{}},
        "service_causal_proposals": {"proposal:甲":{"proposal_id":"service:proposal"}},
        "action_digests": {"commit:甲":"digest:action"},
    })
}

pub(crate) fn physical() -> PageIoBudget {
    PageIoBudget {
        reads_remaining: 4_000_000,
        read_bytes_remaining: 256 << 20,
        writes_remaining: 100_000,
        write_bytes_remaining: 256 << 20,
    }
}
pub(crate) fn logical() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 500_000,
        read_bytes_remaining: 128 << 20,
        write_bytes_remaining: 128 << 20,
    }
}
pub(crate) fn work() -> JsonWriteWorkV1 {
    JsonWriteWorkV1 {
        cells_remaining: 1000,
        json_nodes_remaining: 100,
        max_json_depth: 4,
        max_pending_node_bytes: 2 << 20,
    }
}
pub(crate) fn artifact_pages<'a, R>(
    root: &'a oasis7_formal_protocol::incremental_state::StateRootV1,
    state: &'a oasis7_distfs_incremental::incremental_page_store::StatePageSession<'a>,
    reader: &'a R,
    memory: &'a MemoryBudget,
    io: &'a mut ValueIoBudget,
    keys: &'a mut SemanticKeyBudget,
) -> WorldFieldReadContextV1<
    'a,
    oasis7_distfs_incremental::incremental_page_store::StatePageSession<'a>,
    R,
    impl FnMut() -> Option<ValueTreeError> + 'a,
    fn() -> bool,
> {
    WorldFieldReadContextV1 {
        root,
        state,
        values: ValueReadContext {
            source: reader,
            memory,
            class: MemoryClass::Ordinary,
            io,
        },
        key_work: keys,
        semantic_bytes: 4096,
        record_bytes: 8192,
        take_state_error: || {
            state
                .take_read_error()
                .map(|error| ValueTreeError::Io(std::io::Error::other(error)))
        },
        cancelled: || false,
    }
}

pub(crate) fn write_proof(
    source: &Value,
    roots: [u8; 32],
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    work: &mut JsonWriteWorkV1,
    cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<CognitionProofLedgerManifestV1>, MemberRecordError> {
    let mut sink = store.value_session(physical());
    prepare_cognition_proof_ledger_genesis_v1(
        source,
        roots,
        &mut MemberRecordWriteContext {
            sink: &mut sink,
            memory,
            io: &mut logical(),
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            },
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 4096,
                payload_bytes: 4096,
                record_bytes: 8192,
            },
            cancelled,
        },
        work,
    )
}

#[test]
fn proof_ledger_genesis_reopens_the_eight_native_detached_owner_roots() {
    use JsonPathSegmentV1::{Index, Name};
    use JsonScalarRefV1::{Null, Text};
    let directory = Directory::new();
    let path = directory.0.join("proof-pages");
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let raw = {
        let store =
            IncrementalPageStore::create(&path, memory.clone(), PageCompression::Raw).unwrap();
        let _source_fee = memory.reserve(16 << 10, MemoryClass::Ordinary).unwrap();
        let source = native_source();
        assert_proof_ledger_genesis_err(
            &CognitionEnvelopeRefV1::new(&source),
            "CognitionEnvelopeRefV1::new(&source)",
        );
        let manifest =
            write_proof(&source, [19; 32], &store, &memory, &mut work(), || false).unwrap();
        assert_eq!(manifest.wire_version, CognitionProofLedgerWireVersionV1::V3);
        assert_eq!(manifest.roots, [19; 32]);
        assert!(manifest.previous_record.is_none());
        assert!(manifest.fields.iter().all(Option::is_some));
        manifest.canonical_bytes().unwrap()
    };
    assert_eq!(memory.used(), 0);

    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let store = IncrementalPageStore::open(
        &path,
        memory.clone(),
        PageCompression::Raw,
        MemoryClass::Ordinary,
    )
    .unwrap();
    let manifest = CognitionProofLedgerManifestV1::from_canonical_bytes(&raw).unwrap();
    assert_eq!(manifest.canonical_bytes().unwrap(), raw);
    let expected: [(&[JsonPathSegmentV1<'_>], JsonScalarRefV1<'_>); 8] = [
        (&[Index(0), Name("status")], Text("committed")),
        (&[Index(0), Name("receipt_id")], Text("receipt:甲")),
        (&[Index(0), Name("receipt_id")], Text("receipt:乙")),
        (&[], Null),
        (&[], Null),
        (
            &[Name("delegate:甲"), Name("id")],
            Text("delegation:receipt"),
        ),
        (
            &[Name("proposal:甲"), Name("proposal_id")],
            Text("service:proposal"),
        ),
        (&[Name("commit:甲")], Text("digest:action")),
    ];
    let state = store
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    let reader = store.value_session(physical());
    let mut io = logical();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 1 << 21,
    };
    let mut read_work = JsonReadWorkV1 {
        cells_remaining: 300,
        json_nodes_remaining: 50,
        max_depth: 4,
        max_payload_bytes: 4096,
    };
    for (field, (path, value)) in CognitionProofLedgerFieldV1::ALL.into_iter().zip(expected) {
        let root = manifest.fields[field.index()].as_ref().unwrap();
        assert_eq!(root.namespace, StateNamespaceV1::Artifacts);
        let mut context = WorldFieldReadContextV1 {
            root,
            state: &state,
            values: ValueReadContext {
                source: &reader,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut io,
            },
            key_work: &mut keys,
            semantic_bytes: 4096,
            record_bytes: 8192,
            take_state_error: || {
                state
                    .take_read_error()
                    .map(|error| ValueTreeError::Io(std::io::Error::other(error)))
            },
            cancelled: || false,
        };
        let p = profile(field);
        let closure = qualify_json_subtree_v1(p, root, &mut context, &mut read_work).unwrap();
        if p.field.shape == FieldShape::Value {
            let mut wrong = p;
            wrong.field.shape = FieldShape::Map;
            assert_proof_ledger_genesis_err(
                &closure.validate_binding(wrong, root),
                "closure.validate_binding(wrong, root)",
            );
        }
        check_json_scalar_path_expected_v1(
            p,
            &closure,
            path,
            value,
            &mut context,
            &mut JsonScalarPathReadWorkV1 {
                cells_remaining: 40,
                json_nodes_remaining: 8,
                max_depth: 4,
            },
        )
        .unwrap();
    }
    assert_ne!(manifest.fields[3], manifest.fields[4]);
    assert_ne!(manifest.fields[6], manifest.fields[7]);
}

#[test]
fn proof_ledger_genesis_keeps_legacy_wires_and_refuses_partial_admission() {
    let directory = Directory::new();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let store = IncrementalPageStore::create(
        &directory.0.join("pages"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let _source_fee = memory.reserve(16 << 10, MemoryClass::Ordinary).unwrap();
    let mut source = native_source();
    let mut measured = work();
    let present = write_proof(&source, [19; 32], &store, &memory, &mut measured, || false).unwrap();
    let mut one_short = work();
    one_short.json_nodes_remaining -= measured.json_nodes_remaining + 1;
    assert!(matches!(
        write_proof(&source, [19; 32], &store, &memory, &mut one_short, || false),
        Err(MemberRecordError::Value(ValueTreeError::ResourceLimited(_)))
    ));
    assert!(matches!(
        write_proof(&source, [19; 32], &store, &memory, &mut work(), || true),
        Err(MemberRecordError::Value(ValueTreeError::Cancelled))
    ));
    source.as_object_mut().unwrap().remove("runtime_binding");
    let absent = write_proof(&source, [19; 32], &store, &memory, &mut work(), || false).unwrap();
    assert!(absent.fields[4].is_none());
    assert!(present.fields[4].is_some());
    source["action_digests"] = Value::Null;
    assert!(matches!(
        write_proof(&source, [19; 32], &store, &memory, &mut work(), || false),
        Err(MemberRecordError::Invalid(
            "Cognition ProofLedger service map shape"
        ))
    ));

    for (version, size, magic) in [
        (
            CognitionProofLedgerWireVersionV1::V1,
            COGNITION_PROOF_LEDGER_BYTES_V1,
            COGNITION_PROOF_LEDGER_MAGIC_V1,
        ),
        (
            CognitionProofLedgerWireVersionV1::V2,
            COGNITION_PROOF_LEDGER_BYTES_V2,
            COGNITION_PROOF_LEDGER_MAGIC_V2,
        ),
        (
            CognitionProofLedgerWireVersionV1::V3,
            COGNITION_PROOF_LEDGER_BYTES_V3,
            COGNITION_PROOF_LEDGER_MAGIC_V3,
        ),
    ] {
        let mut legacy = (*present).clone();
        legacy.wire_version = version;
        legacy.fields[version.field_count()..].fill(None);
        let mut bytes = legacy.canonical_bytes().unwrap();
        assert_eq!(bytes.len(), size);
        assert_eq!(&bytes[..magic.len()], magic);
        assert_eq!(
            CognitionProofLedgerManifestV1::from_canonical_bytes(&bytes).unwrap(),
            legacy
        );
        assert_proof_ledger_genesis_err(
            &CognitionProofLedgerManifestV1::from_canonical_bytes(&bytes[..bytes.len() - 1]),
            "CognitionProofLedgerManifestV1::from_canonical_bytes(&bytes[..bytes.l...",
        );
        bytes[magic.len() + 33] = 1;
        assert_proof_ledger_genesis_err(
            &CognitionProofLedgerManifestV1::from_canonical_bytes(&bytes),
            "CognitionProofLedgerManifestV1::from_canonical_bytes(&bytes)",
        );
    }
}

fn assert_proof_ledger_genesis_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
