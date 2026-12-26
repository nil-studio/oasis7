use super::*;
use crate::{
    incremental_cognition_proof_binding::test_support::signed_results,
    incremental_cognition_proof_ledger_genesis::tests::{
        Directory, logical, native_source, physical, work, write_proof,
    },
    incremental_cognition_proof_ledger_selection::{
        CognitionProofLedgerSelectionV1, qualify_current_cognition_proof_ledger_v1,
    },
    incremental_field_member::{MemberRecordLimitsV1, MemberRecordWriteContext},
    incremental_json_records::prepare_json_subtree_v1,
    incremental_semantic_key::SemanticKeyBudget,
};
use oasis7_distfs_incremental::incremental_page_store::{IncrementalPageStore, PageCompression};
use oasis7_formal_fixture_support::fixtures::incremental;
use oasis7_formal_protocol::{
    controlled_authority::formal::bounded_context::FormalBoundedWorkV1,
    incremental_execution::{
        ExecutionFactKindV1, ExecutionFactRefV1, ExecutionParent, TransactionLimits,
    },
    incremental_material::FactBudget,
    incremental_state::StateNamespaceV1,
    incremental_value::ValueReadContext,
};
use oasis7_proto::memory_budget::MemoryBudget;
use serde_json::json;
use std::cell::Cell;

fn read_work() -> JsonReadWorkV1 {
    JsonReadWorkV1 {
        cells_remaining: 2000,
        json_nodes_remaining: 500,
        max_depth: 8,
        max_payload_bytes: 4096,
    }
}

#[derive(Clone, Copy)]
enum Wire {
    Arrays,
    Empty,
    Null,
}

fn assert_signed_native_evidence_arrays_wire_case(wire: Wire) {
    let directory = Directory::new();
    let memory = MemoryBudget::new(32 << 20, 8 << 20).unwrap();
    let setup = incremental::setup_with_memory(memory.clone());
    let store = IncrementalPageStore::create(
        &directory.0.join("ordinal"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let state = store
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    let reader = store.value_session(physical());
    let _held_originals = memory.reserve(48 << 10, MemoryClass::Ordinary).unwrap();
    let marker_rows = [
        json!({"status":"committed", "receipt_id":"receipt:z"}),
        json!({"status":"prepared", "receipt_id":"receipt:a"}),
        json!({"status":"committed", "receipt_id":"receipt:m"}),
    ];
    let receipt = json!({"receipt_id":"receipt:z", "receipt_digest":"digest:z"});
    let mut source = native_source();
    {
        match wire {
            Wire::Arrays => {
                source["commit_records"] = json!(marker_rows);
                source["receipt_registry"] = json!([receipt]);
            }
            Wire::Empty | Wire::Null => {
                source["commit_records"] = json!([]);
                source["receipt_registry"] = json!([]);
            }
        }
        let native = write_proof(
            &source,
            setup.roots.digest().unwrap(),
            &store,
            &memory,
            &mut work(),
            || false,
        )
        .unwrap();
        let raw = if matches!(wire, Wire::Null) {
            // The native GEN envelope rejects null up front. Construct the
            // adversarial detached root with the real original JSON codec,
            // then sign the same canonical manifest with that member.
            let field = CognitionProofLedgerFieldV1::CommitRecords;
            let mut adversarial = (*native).clone();
            adversarial.fields[field.index()] = None;
            assert!(adversarial.canonical_bytes().is_err());
            let mut sink = store.value_session(physical());
            let null = prepare_json_subtree_v1(
                profile(field),
                &Value::Null,
                &mut MemberRecordWriteContext {
                    sink: &mut sink,
                    memory: &memory,
                    io: &mut logical(),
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
                &mut work(),
            )
            .unwrap();
            adversarial.fields[field.index()] = Some(null);
            adversarial.canonical_bytes().unwrap()
        } else {
            native.canonical_bytes().unwrap()
        };
        signed_results(&setup, vec![raw.to_vec()], |formal, objects, _| {
            let meter = FormalBoundedWorkV1::new(1 << 22, 1 << 28).unwrap();
            let cancelled = Cell::new(false);
            let mut stop = || cancelled.get();
            let mut common = FormalBoundedContextV1::new(&memory, &meter, &mut stop);
            let mut io = logical();
            let mut keys = SemanticKeyBudget {
                bytes_remaining: 32 << 20,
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
            let accepted = qualify_current_cognition_proof_ledger_v1(
                &CognitionProofLedgerSelectionV1 {
                    head: formal.head,
                    candidate: formal.candidate,
                    core: formal.core,
                    originals: formal.originals,
                },
                objects,
                &mut FactBudget {
                    facts_remaining: 1,
                    original_bytes_remaining: raw.len() as u64,
                    max_fact_bytes: raw.len() as u64,
                },
                &mut common,
                &mut pages,
                &mut read_work(),
            )
            .unwrap();
            let parent = ExecutionParent {
                roots: setup.roots.clone(),
                commit: accepted.occurrence().head_body_id(),
                authority: setup.history.body.authority,
            };
            let live = parent.fence().unwrap();
            let begin = || {
                ExecutionTransaction::begin(
                    parent.clone(),
                    [92; 32],
                    &state,
                    &memory,
                    TransactionLimits {
                        max_reads: 8,
                        max_writes: 4,
                        max_facts: 2,
                        max_pending_node_bytes: 2 << 20,
                    },
                )
                .unwrap()
            };
            let open = |guard, maximum_rows| CognitionProofLedgerArraysRequestV1 {
                accepted: &accepted,
                guard,
                live: &live,
                maximum_rows,
            };
            let row = |array, ordinal| CognitionProofLedgerArrayRowV1 {
                array,
                ordinal,
                live: &live,
                max_heap_bytes: 64 << 10,
            };
            let mut tx = begin();
            let guard = tx.guard();
            let opened = open_current_cognition_proof_ledger_arrays_v1(
                open(&guard, 4),
                &mut tx,
                &mut common,
                &mut pages,
                &mut read_work(),
            );
            if matches!(wire, Wire::Null) {
                assert!(matches!(
                    opened,
                    Err(Error::Value(ValueTreeError::Invalid(
                        "JSON root-container kind"
                    )))
                ));
                assert!(matches!(
                    tx.validate_guard(&guard, &live),
                    Err(ExecutionError::Aborted)
                ));
                return;
            }
            let arrays = opened.unwrap();
            let markers = CognitionProofLedgerArrayV1::CommitRecords;
            let receipts = CognitionProofLedgerArrayV1::ReceiptRegistry;
            if matches!(wire, Wire::Empty) {
                assert_eq!(arrays.row_count(markers), 0);
                assert_eq!(arrays.row_count(receipts), 0);
                let absent = CurrentCognitionProofLedgerArraysV1::with_row(
                    &arrays,
                    row(markers, 0),
                    &mut tx,
                    &mut common,
                    &mut pages,
                    &mut read_work(),
                    |_, _| -> Result<(), Error> { panic!("empty native array lent a row") },
                )
                .unwrap();
                assert_eq!(absent, None);
                tx.validate_guard(&guard, &live).unwrap();
                return;
            }
            assert_eq!(arrays.row_count(markers), 3);
            assert_eq!(arrays.row_count(receipts), 1);
            for (ordinal, expected) in marker_rows.iter().enumerate() {
                let actual = CurrentCognitionProofLedgerArraysV1::with_row(
                    &arrays,
                    row(markers, ordinal as u64),
                    &mut tx,
                    &mut common,
                    &mut pages,
                    &mut read_work(),
                    |raw, _| -> Result<(), Error> {
                        assert_eq!(raw, expected);
                        Ok(())
                    },
                )
                .unwrap();
                assert_eq!(actual, Some(()));
            }
            CurrentCognitionProofLedgerArraysV1::with_row(
                &arrays,
                row(receipts, 0),
                &mut tx,
                &mut common,
                &mut pages,
                &mut read_work(),
                |raw, _| -> Result<(), Error> {
                    assert_eq!(raw, &receipt);
                    Ok(())
                },
            )
            .unwrap()
            .unwrap();

            let mut capped = begin();
            let capped_guard = capped.guard();
            assert!(matches!(
                open_current_cognition_proof_ledger_arrays_v1(
                    open(&capped_guard, 3),
                    &mut capped,
                    &mut common,
                    &mut pages,
                    &mut read_work()
                ),
                Err(Error::Value(ValueTreeError::ResourceLimited(
                    "Cognition ProofLedger evidence rows"
                )))
            ));
            let mut twin = begin();
            assert!(matches!(
                CurrentCognitionProofLedgerArraysV1::with_row(
                    &arrays,
                    row(markers, 0),
                    &mut twin,
                    &mut common,
                    &mut pages,
                    &mut read_work(),
                    |_, _| -> Result<(), Error> {
                        panic!("same-pool twin borrowed native evidence")
                    }
                ),
                Err(Error::Transaction(ExecutionError::StaleGuard))
            ));
            assert!(matches!(
                twin.validate_guard(&twin.guard(), &live),
                Err(ExecutionError::Aborted)
            ));

            tx.append_fact(ExecutionFactRefV1 {
                kind: ExecutionFactKindV1::Event,
                id: [94; 32],
            })
            .unwrap();
            assert!(matches!(
                CurrentCognitionProofLedgerArraysV1::with_row(
                    &arrays,
                    row(markers, 2),
                    &mut tx,
                    &mut common,
                    &mut pages,
                    &mut read_work(),
                    |_, _| -> Result<(), Error> { panic!("changed read cut lent evidence") }
                ),
                Err(Error::Transaction(ExecutionError::StaleGuard))
            ));
            let mut short_tx = begin();
            let short_guard = short_tx.guard();
            let short_source = open_current_cognition_proof_ledger_arrays_v1(
                open(&short_guard, 4),
                &mut short_tx,
                &mut common,
                &mut pages,
                &mut read_work(),
            )
            .unwrap();
            let mut short_work = JsonReadWorkV1 {
                cells_remaining: 0,
                ..read_work()
            };
            assert!(matches!(
                CurrentCognitionProofLedgerArraysV1::with_row(
                    &short_source,
                    row(markers, 0),
                    &mut short_tx,
                    &mut common,
                    &mut pages,
                    &mut short_work,
                    |_, _| -> Result<(), Error> { panic!("short ordinal drove native evidence") }
                ),
                Err(Error::Member(MemberRecordError::Value(
                    ValueTreeError::ResourceLimited("JSON path cells")
                )))
            ));
            assert!(matches!(
                short_tx.validate_guard(&short_guard, &live),
                Err(ExecutionError::Aborted)
            ));
            assert!(!meter.is_child_active());

            let mut late_tx = begin();
            let late_guard = late_tx.guard();
            let late_source = open_current_cognition_proof_ledger_arrays_v1(
                open(&late_guard, 4),
                &mut late_tx,
                &mut common,
                &mut pages,
                &mut read_work(),
            )
            .unwrap();
            assert!(matches!(
                CurrentCognitionProofLedgerArraysV1::with_row(
                    &late_source,
                    row(receipts, 0),
                    &mut late_tx,
                    &mut common,
                    &mut pages,
                    &mut read_work(),
                    |raw, _| -> Result<(), Error> {
                        assert_eq!(raw, &receipt);
                        cancelled.set(true);
                        Ok(())
                    }
                ),
                Err(Error::Work(_))
            ));
            assert!(matches!(
                late_tx.validate_guard(&late_guard, &live),
                Err(ExecutionError::Aborted)
            ));
        });
    }
}

#[test]
fn signed_native_evidence_arrays_lend_only_matching_rows_in_original_order() {
    assert_signed_native_evidence_arrays_wire_case(Wire::Arrays);
}

#[test]
fn signed_native_evidence_empty_arrays_lend_no_rows() {
    assert_signed_native_evidence_arrays_wire_case(Wire::Empty);
}

#[test]
fn signed_native_evidence_null_root_container_is_rejected_and_aborts_guard() {
    assert_signed_native_evidence_arrays_wire_case(Wire::Null);
}
