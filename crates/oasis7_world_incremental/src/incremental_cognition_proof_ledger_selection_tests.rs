use super::*;
use crate::{
    incremental_cognition_proof_binding::test_support::signed_results,
    incremental_cognition_proof_ledger_genesis::tests::{
        Directory, logical, native_source, physical, work, write_proof,
    },
    incremental_semantic_key::SemanticKeyBudget,
};
use oasis7_distfs_incremental::incremental_page_store::{IncrementalPageStore, PageCompression};
use oasis7_formal_fixture_support::fixtures::incremental;
use oasis7_formal_protocol::{
    controlled_authority::formal::bounded_context::FormalBoundedWorkV1,
    incremental_execution::ExecutionParent, incremental_state::StateNamespaceV1,
    incremental_value::ValueReadContext,
};

fn read_work() -> JsonReadWorkV1 {
    JsonReadWorkV1 {
        cells_remaining: 300,
        json_nodes_remaining: 50,
        max_depth: 4,
        max_payload_bytes: 4096,
    }
}

#[test]
fn actual_signed_proof_ledger_selects_the_unique_current_original_and_cold_fields() {
    let directory = Directory::new();
    let path = directory.0.join("pages");
    let memory = MemoryBudget::new(32 << 20, 8 << 20).unwrap();
    let setup = incremental::setup_with_memory(memory.clone());
    let raw = {
        let source = native_source();
        let store =
            IncrementalPageStore::create(&path, memory.clone(), PageCompression::Raw).unwrap();
        write_proof(
            &source,
            setup.roots.digest().unwrap(),
            &store,
            &memory,
            &mut work(),
            || false,
        )
        .unwrap()
        .canonical_bytes()
        .unwrap()
    };
    let unrelated = b"another genuine Result".to_vec();
    let expected_bytes = (raw.len() + unrelated.len()) as u64;
    signed_results(
        &setup,
        vec![unrelated, raw.to_vec()],
        |formal, objects, ids| {
            let store = IncrementalPageStore::open(
                &path,
                memory.clone(),
                PageCompression::Raw,
                MemoryClass::Ordinary,
            )
            .unwrap();
            let state = store
                .state_session(physical(), MemoryClass::Ordinary)
                .unwrap();
            let reader = store.value_session(physical());
            let mut io = logical();
            let mut keys = SemanticKeyBudget {
                bytes_remaining: 4 << 20,
            };
            let mut pages = WorldFieldReadContextV1 {
                root: setup.roots.state_root(StateNamespaceV1::Artifacts),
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
            let request = CognitionProofLedgerSelectionV1 {
                head: formal.head,
                candidate: formal.candidate,
                core: formal.core,
                originals: formal.originals,
            };
            let limits = || FactBudget {
                facts_remaining: 2,
                original_bytes_remaining: expected_bytes,
                max_fact_bytes: raw.len() as u64,
            };
            let work = FormalBoundedWorkV1::new(1 << 24, 1 << 30).unwrap();
            let mut stop = || false;
            let mut context = FormalBoundedContextV1::new(&memory, &work, &mut stop);
            let baseline = memory.used();
            let mut exact = limits();
            let mut closure_work = read_work();
            let accepted = qualify_current_cognition_proof_ledger_v1(
                &request,
                objects,
                &mut exact,
                &mut context,
                &mut pages,
                &mut closure_work,
            )
            .unwrap();
            assert_eq!(
                (exact.original_bytes_remaining, exact.facts_remaining),
                (0, 0)
            );
            assert_eq!(
                accepted.occurrence().head_record_id(),
                formal.head.verified_record_id()
            );
            assert_eq!(accepted.occurrence().location().ordinal, 2);
            assert_eq!(accepted.occurrence().location().original, ids[1]);
            let fence = ExecutionParent {
                commit: accepted.occurrence().head_body_id(),
                roots: setup.roots.clone(),
                authority: setup.history.body.authority,
            }
            .fence()
            .unwrap();
            assert_eq!(
                accepted
                    .manifest_for_parent(&fence, &memory)
                    .unwrap()
                    .canonical_bytes()
                    .unwrap(),
                raw
            );
            for field in CognitionProofLedgerFieldV1::ALL {
                let proof = accepted
                    .field_for_parent(field, &fence, &memory)
                    .unwrap()
                    .unwrap();
                assert!(proof.uses_budget(&memory));
            }
            let mut wrong_fence = fence;
            wrong_fence.parent_roots[0] ^= 1;
            assert!(
                accepted
                    .field_for_parent(
                        CognitionProofLedgerFieldV1::RuntimeBinding,
                        &wrong_fence,
                        &memory
                    )
                    .is_err()
            );
            drop(accepted);
            assert_eq!(memory.used(), baseline);

            let wrong = CognitionProofLedgerSelectionV1 {
                head: &setup.commit,
                ..request
            };
            assert!(matches!(
                qualify_current_cognition_proof_ledger_v1(
                    &wrong,
                    objects,
                    &mut limits(),
                    &mut context,
                    &mut pages,
                    &mut read_work()
                ),
                Err(ReadError::Formal(CoreError::Invalid(
                    "candidate fact accepted head"
                )))
            ));
            let mut short_original = limits();
            short_original.original_bytes_remaining -= 1;
            assert!(
                qualify_current_cognition_proof_ledger_v1(
                    &request,
                    objects,
                    &mut short_original,
                    &mut context,
                    &mut pages,
                    &mut read_work(),
                )
                .is_err()
            );
            let mut short_fields = read_work();
            short_fields.json_nodes_remaining -= closure_work.json_nodes_remaining + 1;
            assert!(matches!(
                qualify_current_cognition_proof_ledger_v1(
                    &request,
                    objects,
                    &mut limits(),
                    &mut context,
                    &mut pages,
                    &mut short_fields
                ),
                Err(ReadError::Value(ValueTreeError::ResourceLimited(_)))
            ));
            assert_eq!(memory.used(), baseline);
        },
    );
}

#[test]
fn signed_result_shape_alone_cannot_supply_duplicate_or_wrong_ledger_roots() {
    let directory = Directory::new();
    let memory = MemoryBudget::new(32 << 20, 8 << 20).unwrap();
    let setup = incremental::setup_with_memory(memory.clone());
    let store = IncrementalPageStore::create(
        &directory.0.join("pages"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let source = native_source();
    let actual = write_proof(
        &source,
        setup.roots.digest().unwrap(),
        &store,
        &memory,
        &mut work(),
        || false,
    )
    .unwrap();
    let original = actual.canonical_bytes().unwrap();
    let mut wrong_root = (*actual).clone();
    wrong_root.roots[0] ^= 1;
    let mut wrong_parent = (*actual).clone();
    wrong_parent.previous_record = Some([47; 32]);
    for (results, expected) in [
        (
            vec![original.to_vec(), original.to_vec()],
            "duplicate Cognition ProofLedger Result",
        ),
        (
            vec![wrong_root.canonical_bytes().unwrap().to_vec()],
            "Cognition ProofLedger Result roots/parent",
        ),
        (
            vec![wrong_parent.canonical_bytes().unwrap().to_vec()],
            "Cognition ProofLedger Result roots/parent",
        ),
    ] {
        signed_results(&setup, results, |formal, objects, _| {
            let state = store
                .state_session(physical(), MemoryClass::Ordinary)
                .unwrap();
            let reader = store.value_session(physical());
            let work = FormalBoundedWorkV1::new(1 << 24, 1 << 30).unwrap();
            let result = qualify_current_cognition_proof_ledger_v1(
                &CognitionProofLedgerSelectionV1 {
                    head: formal.head,
                    candidate: formal.candidate,
                    core: formal.core,
                    originals: formal.originals,
                },
                objects,
                &mut FactBudget {
                    facts_remaining: 3,
                    original_bytes_remaining: 4096,
                    max_fact_bytes: 4096,
                },
                &mut FormalBoundedContextV1::new(&memory, &work, &mut || false),
                &mut WorldFieldReadContextV1 {
                    root: setup.roots.state_root(StateNamespaceV1::Artifacts),
                    state: &state,
                    values: ValueReadContext {
                        source: &reader,
                        memory: &memory,
                        class: MemoryClass::Ordinary,
                        io: &mut logical(),
                    },
                    key_work: &mut SemanticKeyBudget { bytes_remaining: 0 },
                    semantic_bytes: 4096,
                    record_bytes: 8192,
                    take_state_error: || None,
                    cancelled: || false,
                },
                &mut JsonReadWorkV1 {
                    cells_remaining: 0,
                    ..read_work()
                },
            );
            assert!(
                matches!(result, Err(ReadError::Value(ValueTreeError::Invalid(error))) if error == expected)
            );
        });
    }
}
