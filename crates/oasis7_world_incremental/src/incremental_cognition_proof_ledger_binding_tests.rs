use super::*;
use crate::{
    incremental_cognition_proof_binding::test_support::signed_results,
    incremental_cognition_proof_ledger_genesis::tests::{
        Directory, logical, native_source, physical, work, write_proof,
    },
    incremental_cognition_proof_ledger_selection::{
        CognitionProofLedgerSelectionV1, qualify_current_cognition_proof_ledger_v1,
    },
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

fn read_work() -> JsonReadWorkV1 {
    JsonReadWorkV1 {
        cells_remaining: 300,
        json_nodes_remaining: 50,
        max_depth: 4,
        max_payload_bytes: 4096,
    }
}

fn binding_request<'a>(
    accepted: &'a ReservedValue<AcceptedCognitionProofLedgerV1>,
    guard: &'a PreparedGuard,
    live: &'a ExecutionFence,
) -> CurrentProofLedgerBindingRequestV1<'a> {
    CurrentProofLedgerBindingRequestV1 {
        accepted,
        guard,
        live,
        max_heap_bytes: 64 << 10,
    }
}

#[test]
fn genuine_whole_proof_ledger_binding_preserves_absent_null_and_current_raw_data() {
    let directory = Directory::new();
    let memory = MemoryBudget::new(32 << 20, 8 << 20).unwrap();
    let setup = incremental::setup_with_memory(memory.clone());
    let store = IncrementalPageStore::create(
        &directory.0.join("pages"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let state = store
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    let reader = store.value_session(physical());
    let _originals = memory.reserve(32 << 10, MemoryClass::Ordinary).unwrap();
    for expected in [
        None,
        Some(Value::Null),
        Some(serde_json::json!({"legacy_key":"原字节", "epoch":0})),
    ] {
        let mut source = native_source();
        if let Some(value) = &expected {
            source["runtime_binding"] = value.clone();
        } else {
            source.as_object_mut().unwrap().remove("runtime_binding");
        }
        let raw = write_proof(
            &source,
            setup.roots.digest().unwrap(),
            &store,
            &memory,
            &mut work(),
            || false,
        )
        .unwrap()
        .canonical_bytes()
        .unwrap();
        signed_results(&setup, vec![raw.to_vec()], |formal, objects, _| {
            let work = FormalBoundedWorkV1::new(1 << 22, 1 << 28).unwrap();
            let mut stop = || false;
            let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);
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
                    [87; 32],
                    &state,
                    &memory,
                    TransactionLimits {
                        max_reads: 4,
                        max_writes: 4,
                        max_facts: 2,
                        max_pending_node_bytes: 2 << 20,
                    },
                )
                .unwrap()
            };
            let mut transaction = begin();
            let guard = transaction.guard();
            let effort_before = work.remaining_steps();
            let paid = read_current_cognition_proof_ledger_binding_v1(
                binding_request(&accepted, &guard, &live),
                &mut transaction,
                &mut common,
                &mut pages,
                &mut read_work(),
            )
            .unwrap();
            CurrentProofLedgerBindingV1::with_value(
                &paid,
                &mut transaction,
                &live,
                &mut common,
                |raw, _| -> Result<(), Error> {
                    assert_eq!(raw, expected.as_ref());
                    Ok(())
                },
            )
            .unwrap();
            assert!(work.remaining_steps() < effort_before);
            assert!(!work.is_child_active());

            let mut twin = begin();
            assert!(matches!(
                CurrentProofLedgerBindingV1::with_value(
                    &paid,
                    &mut twin,
                    &live,
                    &mut common,
                    |_, _| -> Result<(), Error> { panic!("a same-pool twin reached the original") }
                ),
                Err(Error::Transaction(ExecutionError::StaleGuard))
            ));
            assert!(matches!(
                twin.validate_guard(&twin.guard(), &live),
                Err(ExecutionError::Aborted)
            ));
            if expected.as_ref().is_some_and(Value::is_object) {
                let mut wrong_meter = begin();
                let guard = wrong_meter.guard();
                let bound = read_current_cognition_proof_ledger_binding_v1(
                    binding_request(&accepted, &guard, &live),
                    &mut wrong_meter,
                    &mut common,
                    &mut pages,
                    &mut read_work(),
                )
                .unwrap();
                let replacement = FormalBoundedWorkV1::new(1 << 22, 1 << 28).unwrap();
                assert!(matches!(
                    CurrentProofLedgerBindingV1::with_value(
                        &bound,
                        &mut wrong_meter,
                        &live,
                        &mut FormalBoundedContextV1::new(&memory, &replacement, &mut || false),
                        |_, _| -> Result<(), Error> {
                            panic!("a replaced Work owner reached the original")
                        },
                    ),
                    Err(Error::Value(ValueTreeError::Invalid(
                        "Cognition ProofLedger binding source pool/work"
                    )))
                ));
                assert!(matches!(
                    wrong_meter.validate_guard(&wrong_meter.guard(), &live),
                    Err(ExecutionError::Aborted)
                ));
            }
            transaction
                .append_fact(ExecutionFactRefV1 {
                    kind: ExecutionFactKindV1::Event,
                    id: [44; 32],
                })
                .unwrap();
            assert!(matches!(
                CurrentProofLedgerBindingV1::with_value(
                    &paid,
                    &mut transaction,
                    &live,
                    &mut common,
                    |_, _| -> Result<(), Error> { panic!("a changed cut reached the original") }
                ),
                Err(Error::Transaction(ExecutionError::StaleGuard))
            ));
            drop(paid);

            if expected.is_some() {
                let mut denied = begin();
                let guard = denied.guard();
                assert!(matches!(
                    read_current_cognition_proof_ledger_binding_v1(
                        binding_request(&accepted, &guard, &live),
                        &mut denied,
                        &mut common,
                        &mut pages,
                        &mut JsonReadWorkV1 {
                            json_nodes_remaining: 0,
                            ..read_work()
                        }
                    ),
                    Err(Error::Value(ValueTreeError::ResourceLimited(
                        "effect JSON closure nodes"
                    )))
                ));
                assert!(matches!(
                    denied.validate_guard(&denied.guard(), &live),
                    Err(ExecutionError::Aborted)
                ));
                assert!(!work.is_child_active());
            }
        });
    }
}
