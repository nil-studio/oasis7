use super::{
    test_support::{fact_budget, limits, retain, signed_results, work},
    *,
};
use oasis7_formal_fixture_support::fixtures::incremental;
use oasis7_formal_protocol::incremental_execution::ExecutionParent;
use serde_json::json;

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
