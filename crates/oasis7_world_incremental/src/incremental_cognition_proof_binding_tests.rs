use super::*;
use oasis7_formal_fixture_support::fixtures::{self as fixture, incremental};
use oasis7_formal_protocol::{
    controlled_authority::{formal, replicated_protocol::ArtifactRole},
    incremental_execution::ExecutionParent,
    incremental_history::{CatalogRootV1, HeaderPreparation},
    incremental_material::{
        CoreBudget, CoreRequest, OriginalObjectStreamReader, verify_commit_core,
        verify_fact_originals,
    },
    incremental_state::MerkleNodeReader,
};
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};

type Bytes = Arc<ReservedValue<Vec<u8>>>;

struct Objects {
    memory: MemoryBudget,
    data: BTreeMap<[u8; 32], Bytes>,
}
impl OriginalObjectReader for Objects {
    type Error = io::Error;

    fn allocation_budget(&self) -> &MemoryBudget {
        &self.memory
    }
    fn allocation_class(&self) -> MemoryClass {
        MemoryClass::Ordinary
    }

    fn read_original(
        &mut self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
    ) -> io::Result<Bytes> {
        let bytes = self.data.get(id).ok_or(io::ErrorKind::NotFound)?;
        if bytes.len() > max || !memory.same_pool(&self.memory) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(bytes.clone())
    }
}
impl OriginalObjectStreamReader for Objects {
    fn stream_original(
        &mut self,
        id: &[u8; 32],
        max: u64,
        memory: &MemoryBudget,
        sink: &mut dyn Write,
    ) -> io::Result<u64> {
        let bytes = self.read_original(id, usize::try_from(max).unwrap_or(usize::MAX), memory)?;
        for chunk in bytes.chunks(VALUE_CHUNK_BYTES) {
            sink.write_all(chunk)?;
        }
        Ok(bytes.len() as u64)
    }
}

struct Page(Bytes);
impl AsRef<[u8]> for Page {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}
struct Pages {
    memory: MemoryBudget,
    data: BTreeMap<String, Bytes>,
}
impl MerkleNodeReader for Pages {
    type Node = Page;

    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.memory)
    }
    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(MemoryClass::Ordinary)
    }
    fn read_node(&self, id: &str, max: usize) -> std::result::Result<Option<Self::Node>, String> {
        let node = self.data.get(id).ok_or("test catalog page missing")?;
        if node.len() > max {
            return Err("test catalog page allowance".into());
        }
        Ok(Some(Page(node.clone())))
    }
}

fn retain(memory: &MemoryBudget, bytes: Vec<u8>) -> Bytes {
    Arc::new(
        memory
            .reserve(bytes.capacity() + 64, MemoryClass::Ordinary)
            .unwrap()
            .retain(bytes),
    )
}

fn raw_cognition(binding: Option<Value>) -> Value {
    let mut data = json!({
        "schema_version":"cognition-persistence.v1",
        "cognition_journal":{"schema_version":"cognition-journal.v1","head_seq":0,"head_digest":"","events":[]},
        "responses":[],"commit_records":[],"receipt_registry":[],"receipt_lineage_registry":[],
        "feedback_outbox":{},"idempotency_index":{},"staged_actions":{},"scheduler_state":null,
        "continuations":[],"recovery":null
    });
    if let Some(binding) = binding {
        data["runtime_binding"] = binding;
    }
    data
}

fn limits() -> CborDataLimitsV1 {
    CborDataLimitsV1 {
        max_wire_bytes: 1 << 20,
        max_graph_bytes: 16 << 20,
        max_depth: 32,
    }
}

fn work() -> FormalBoundedWorkV1 {
    FormalBoundedWorkV1::new(1 << 30, 1 << 30).unwrap()
}

fn wire(roots: &RootSetV1, binding: Option<Value>, memory: &MemoryBudget) -> Vec<u8> {
    let data = raw_cognition(binding);
    let work = work();
    let mut stop = || false;
    let mut ctx = FormalBoundedContextV1::new(memory, &work, &mut stop);
    let original = prepare_cognition_proof_binding_original_v1(
        roots,
        Some(CognitionEnvelopeRefV1::new(&data).unwrap()),
        &limits(),
        &mut ctx,
    )
    .unwrap();
    assert_eq!(
        original.fact().id,
        *blake3::hash(original.bytes()).as_bytes()
    );
    original.bytes().to_vec()
}

fn signed_results(
    s: &incremental::Setup,
    values: Vec<Vec<u8>>,
    test: impl FnOnce(&CognitionProofBindingRequestV1<'_>, &mut Objects, &[[u8; 32]]),
) {
    let memory = &s.memory;
    let ids = values
        .iter()
        .map(|bytes| *blake3::hash(bytes).as_bytes())
        .collect::<Vec<_>>();
    let mut facts = vec![s.history.facts.facts[0]];
    facts.extend(ids.iter().map(|&id| ExecutionFactRefV1 {
        kind: ExecutionFactKindV1::Result,
        id,
    }));
    let history = HeaderPreparation {
        config: &s.config,
        catalog: &CatalogRootV1::empty(s.config.scope().unwrap()).unwrap(),
        roots: &s.roots,
        parent: None,
        parent_history: None,
        transition: None,
        genesis_facts: &facts,
        operation: s.history.body.operation,
        authority: s.history.body.authority,
        execution_environment: s.config.execution_environment,
        checkpoint: true,
    }
    .prepare(memory)
    .unwrap();
    let mut record = s.commit.record().clone();
    record.artifact_roots.insert(
        ArtifactRole::IncrementalCommitBody,
        hex::encode(history.body.digest().unwrap()),
    );
    record.artifact_roots.insert(
        ArtifactRole::IncrementalHistoryPrefix,
        hex::encode(history.prefix.digest().unwrap()),
    );
    let proof = fixture::proof(
        record,
        &s.authority,
        formal::FormalCompletionBranchV1::Normal,
        None,
        None,
        4,
        5,
        6,
    );
    let head = formal::verify_formal_qualified(&proof, &s.authority, None, None).unwrap();
    let signed = formal::SignedCanonicalCandidateV1 {
        record: proof.decision.record.clone(),
        writer_signature_hex: fixture::sign(
            formal::canonical_candidate_signing_bytes(&proof.decision.record).unwrap(),
            4,
        ),
    };
    let candidate = formal::verify_formal_candidate(
        &signed,
        None,
        &s.authority,
        None,
        None,
        formal::FormalCompletionBranchV1::Normal,
    )
    .unwrap();
    let (originals, catalog) = incremental::core_objects(s, &history);
    let mut objects = Objects {
        memory: memory.clone(),
        data: originals
            .iter()
            .map(|bytes| (*blake3::hash(bytes).as_bytes(), bytes.clone()))
            .collect(),
    };
    objects.data.extend(
        ids.iter()
            .copied()
            .zip(values.into_iter().map(|bytes| retain(memory, bytes))),
    );
    let pages = Pages {
        memory: memory.clone(),
        data: catalog
            .new_nodes
            .iter()
            .map(|node| (node.digest.clone(), retain(memory, node.bytes.clone())))
            .collect(),
    };
    let core = verify_commit_core(
        &CoreRequest {
            candidate: &candidate,
            original_authority: &s.authority,
            parent: None,
            max_pending_node_bytes: 4 << 20,
        },
        &mut objects,
        &pages,
        memory,
        &mut CoreBudget {
            objects_remaining: 32,
            original_bytes_remaining: 2 << 20,
            new_pages_remaining: 4096,
            merkle_reads_remaining: 10_000,
        },
        || false,
    )
    .unwrap();
    let observed =
        verify_fact_originals(&core, &mut objects, memory, &mut fact_budget(), || false).unwrap();
    test(
        &CognitionProofBindingRequestV1 {
            head: &head,
            candidate: &candidate,
            core: &core,
            originals: &observed,
        },
        &mut objects,
        &ids,
    );
}

fn fact_budget() -> FactBudget {
    FactBudget {
        facts_remaining: 16,
        original_bytes_remaining: 2 << 20,
        max_fact_bytes: 1 << 20,
    }
}

#[test]
fn actual_signed_proof_binding_preserves_absent_null_and_original_raw_fields() {
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let s = incremental::setup_with_memory(memory.clone());
    let raw = json!({"world_id":"原world", "extension":[null, true, 18446744073709551615u64]});
    for binding in [None, Some(Value::Null), Some(raw)] {
        let original = wire(&s.roots, binding.clone(), &memory);
        assert_eq!(
            &original[HEADER..],
            binding
                .as_ref()
                .map(|value| oasis7_wasm_abi::encode_canonical_cbor(value).unwrap())
                .unwrap_or_default(),
        );
        assert_eq!(original[PRESENCE], u8::from(binding.is_some()));
        signed_results(
            &s,
            vec![original, b"an unrelated current Result".to_vec()],
            |request, objects, ids| {
                let work = work();
                let mut stop = || false;
                let mut ctx = FormalBoundedContextV1::new(&memory, &work, &mut stop);
                let proof = qualify_cognition_proof_binding_v1(
                    request,
                    objects,
                    &mut fact_budget(),
                    &limits(),
                    &mut ctx,
                )
                .unwrap();
                assert_eq!(proof.occurrence().location().original, ids[0]);
                assert_eq!(
                    proof.occurrence().head_record_id(),
                    request.head.verified_record_id()
                );
                let mut fence = ExecutionParent {
                    commit: proof.occurrence().head_body_id(),
                    roots: s.roots.clone(),
                    authority: s.history.body.authority,
                }
                .fence()
                .unwrap();
                assert_eq!(
                    proof.binding_for_parent(&fence, &memory).unwrap(),
                    binding.as_ref()
                );
                let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
                assert!(proof.binding_for_parent(&fence, &foreign).is_err());
                fence.parent_commit[0] ^= 1;
                assert!(proof.binding_for_parent(&fence, &memory).is_err());
            },
        );
    }
}

#[test]
fn proof_binding_refuses_ambiguous_bad_and_unpaid_signed_originals() {
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let s = incremental::setup_with_memory(memory.clone());
    let present = wire(&s.roots, Some(json!(1)), &memory);
    let absent = wire(&s.roots, None, &memory);
    let mut wrong_roots = present.clone();
    wrong_roots[MAGIC.len()] ^= 1;
    let mut noncanonical = present[..HEADER].to_vec();
    noncanonical.extend([0x18, 0x01]);
    for (records, label) in [
        (
            vec![b"unrelated Result".to_vec()],
            "missing Cognition ProofLedger binding",
        ),
        (
            vec![present.clone(), absent],
            "duplicate Cognition ProofLedger binding",
        ),
        (
            vec![wrong_roots],
            "Cognition ProofLedger binding occurrence",
        ),
        (vec![noncanonical], INVALID),
    ] {
        signed_results(&s, records, |request, objects, _| {
            let work = work();
            let mut stop = || false;
            let mut ctx = FormalBoundedContextV1::new(&memory, &work, &mut stop);
            let baseline = memory.used();
            assert!(matches!(
                qualify_cognition_proof_binding_v1(request, objects, &mut fact_budget(), &limits(), &mut ctx),
                Err(CognitionProofBindingErrorV1::Value(ValueTreeError::Invalid(error))) if error == label
            ));
            assert_eq!(memory.used(), baseline);
        });
    }
    signed_results(&s, vec![present], |request, objects, ids| {
        let work = work();
        let mut stop = || false;
        let mut ctx = FormalBoundedContextV1::new(&memory, &work, &mut stop);
        let baseline = memory.used();
        let mut short = fact_budget();
        short.facts_remaining = 0;
        assert!(matches!(
            qualify_cognition_proof_binding_v1(request, objects, &mut short, &limits(), &mut ctx),
            Err(CognitionProofBindingErrorV1::Value(
                ValueTreeError::ResourceLimited(INVALID)
            ))
        ));
        let mut cancelled = || true;
        let mut stopped = FormalBoundedContextV1::new(&memory, &work, &mut cancelled);
        assert!(matches!(
            qualify_cognition_proof_binding_v1(
                request,
                objects,
                &mut fact_budget(),
                &limits(),
                &mut stopped
            ),
            Err(CognitionProofBindingErrorV1::Work(_))
        ));
        assert_eq!(memory.used(), baseline);

        objects
            .data
            .insert(ids[0], retain(&memory, b"altered original".to_vec()));
        assert!(matches!(
            qualify_cognition_proof_binding_v1(
                request,
                objects,
                &mut fact_budget(),
                &limits(),
                &mut ctx
            ),
            Err(CognitionProofBindingErrorV1::Value(
                ValueTreeError::Invalid("Cognition ProofLedger original identity")
            ))
        ));
    });
}
