//! Authenticate the parent and store the unchanged binding from a real seal.
use super::signed::{core_budget, facts, put};
use super::*;
use oasis7_chain_runtime::incremental_cognition_history_store::persist_carried_cognition_proof_binding_result_v1;
use oasis7_formal_fixture_support::fixtures::incremental;
use oasis7_formal_protocol::{
    controlled_authority::formal::{
        self,
        bounded_cbor_data::CborDataLimitsV1,
        bounded_context::{FormalBoundedContextV1, FormalBoundedWorkV1},
    },
    incremental_execution::{
        ExecutionFactKindV1, ExecutionParent, ExecutionTransaction, RootSetV1,
        SealWithFinalFactError, TransactionLimits,
    },
    incremental_material::{CoreRequest, verify_commit_core, verify_fact_originals},
    incremental_state::StateNamespaceV1,
    incremental_value::ValueNodeWriter,
};
use oasis7_world_incremental::{
    incremental_cognition_fields::CognitionEnvelopeRefV1,
    incremental_cognition_proof_binding::{
        CognitionProofBindingCarryRequestV1, CognitionProofBindingErrorV1,
        CognitionProofBindingRequestV1, prepare_cognition_proof_binding_original_v1,
        qualify_cognition_proof_binding_v1,
    },
};
use serde_json::{Value, json};

fn envelope(binding: Option<Value>) -> Value {
    let mut value = json!({
        "schema_version":"cognition-persistence.v1",
        "cognition_journal":{"schema_version":"cognition-journal.v1","head_seq":0,"head_digest":"","events":[]},
        "responses":[],"commit_records":[],"receipt_registry":[],"receipt_lineage_registry":[],
        "feedback_outbox":{},"idempotency_index":{},"staged_actions":{},"scheduler_state":null,
        "continuations":[],"recovery":null,
    });
    if let Some(binding) = binding {
        value["runtime_binding"] = binding;
    }
    value
}

#[test]
fn frozen_ordinary_seal_carries_exact_signed_binding_into_the_physical_original_store() {
    for (index, raw) in [None, Some(Value::Null), Some(json!({"reorg_epoch": 7}))]
        .into_iter()
        .enumerate()
    {
        let dir = Directory::new();
        let memory = MemoryBudget::new(48 << 20, 4 << 20).unwrap();
        let store = IncrementalPageStore::create(
            &dir.0.join("proof-carry"),
            memory.clone(),
            PageCompression::Raw,
        )
        .unwrap();
        let cancelled = AtomicBool::new(false);
        let mut physical_io = physical();
        let mut logical_io = logical();
        let objects = IncrementalObjectStore::create(&store, &mut physical_io, &cancelled).unwrap();
        let mut io = ObjectIo {
            physical: &mut physical_io,
            logical: &mut logical_io,
            class: MemoryClass::Ordinary,
            cancelled: &cancelled,
        };
        let limits = CborDataLimitsV1 {
            max_wire_bytes: 1 << 20,
            max_graph_bytes: 1 << 20,
            max_depth: 32,
        };
        let work = FormalBoundedWorkV1::new(1 << 28, 1 << 28).unwrap();
        let mut stop = || false;
        let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);
        let parent_config = incremental::genesis_config([4; 32]);
        let scope = parent_config.scope().unwrap();
        let roots = RootSetV1::empty(scope.world_id, scope.genesis_config).unwrap();
        let value = envelope(raw.clone());
        let source = CognitionEnvelopeRefV1::new(&value).unwrap();
        let genesis_original =
            prepare_cognition_proof_binding_original_v1(&roots, Some(source), &limits, &mut common)
                .unwrap();
        put(&objects, genesis_original.bytes(), &mut io);
        let setup = incremental::setup_with_config_state_and_facts(
            memory.clone(),
            parent_config,
            roots.state.clone(),
            incremental::FixtureExecutionArtifactRefsV1 {
                manifest: [21; 32],
                wasm: [22; 32],
                rules: [23; 32],
                policy: [24; 32],
            },
            &[genesis_original.fact()],
        );
        let (originals, catalog) = incremental::core_objects(&setup, &setup.history);
        for bytes in originals.iter() {
            put(&objects, bytes, &mut io);
        }
        let mut no_stop = || false;
        let mut buffered = store
            .buffered_page_writer(io.physical, &cancelled, &mut no_stop)
            .unwrap();
        for node in &catalog.new_nodes {
            let fee = memory
                .reserve(node.bytes.capacity() + 128, MemoryClass::Ordinary)
                .unwrap();
            buffered
                .put_node(
                    *blake3::hash(&node.bytes).as_bytes(),
                    fee.retain(node.bytes.clone()),
                )
                .unwrap();
        }
        buffered.finish().unwrap();
        let candidate = formal::verify_formal_candidate(
            &formal::SignedCanonicalCandidateV1 {
                record: setup.proof.decision.record.clone(),
                writer_signature_hex: setup.proof.decision.writer_signature_hex.clone(),
            },
            None,
            &setup.authority,
            None,
            None,
            formal::FormalCompletionBranchV1::Normal,
        )
        .unwrap();
        let state = store
            .state_session(physical(), MemoryClass::Ordinary)
            .unwrap();
        let core = verify_commit_core(
            &CoreRequest {
                candidate: &candidate,
                original_authority: &setup.authority,
                parent: None,
                max_pending_node_bytes: 4 << 20,
            },
            &mut objects.original_reader(&mut io),
            &state,
            &memory,
            &mut core_budget(),
            || false,
        )
        .unwrap();
        let observed = verify_fact_originals(
            &core,
            &mut objects.original_reader(&mut io),
            &memory,
            &mut facts(),
            || false,
        )
        .unwrap();
        let accepted = qualify_cognition_proof_binding_v1(
            &CognitionProofBindingRequestV1 {
                head: &setup.commit,
                candidate: &candidate,
                core: &core,
                originals: &observed,
            },
            &mut objects.original_reader(&mut io),
            &mut facts(),
            &limits,
            &mut common,
        )
        .unwrap();
        let parent = ExecutionParent {
            commit: accepted.occurrence().head_body_id(),
            roots,
            authority: setup.history.body.authority,
        };
        let live = parent.fence().unwrap();
        assert_eq!(
            accepted.binding_for_parent(&live, &memory).unwrap(),
            raw.as_ref()
        );
        let open = |operator| {
            let mut tx = ExecutionTransaction::begin(
                parent.clone(),
                [operator; 32],
                &state,
                &memory,
                TransactionLimits {
                    max_reads: 2,
                    max_writes: 2,
                    max_facts: 2,
                    max_pending_node_bytes: 1 << 20,
                },
            )
            .unwrap();
            tx.write(
                StateNamespaceV1::Business,
                b"ordinary-change",
                Some([71; 32]),
            )
            .unwrap();
            tx
        };
        let tx = open(25 + index as u8);
        let guard = tx.guard();
        let sealed = tx
            .seal_with_final_fact(
                &guard,
                &live,
                1,
                || false,
                |after| {
                    persist_carried_cognition_proof_binding_result_v1(
                        CognitionProofBindingCarryRequestV1 {
                            source: &accepted,
                            live: &live,
                            parent: &parent.roots,
                            after,
                        },
                        &limits,
                        &mut common,
                        &objects,
                        &mut io,
                    )
                },
            )
            .unwrap();
        assert_ne!(sealed.record.after.state[0], parent.roots.state[0]);
        let expected = prepare_cognition_proof_binding_original_v1(
            &sealed.record.after,
            Some(source),
            &limits,
            &mut common,
        )
        .unwrap();
        let [fact] = sealed.record.facts.as_slice() else {
            panic!("ordinary carry must append one final Result");
        };
        assert_eq!(fact.kind, ExecutionFactKindV1::Result);
        assert_eq!(*fact, expected.fact());
        assert_ne!(fact.id, genesis_original.fact().id);
        let stored = objects.read_object_owned(&fact.id, 4096, &mut io).unwrap();
        assert_eq!(stored.as_slice(), expected.bytes());

        let mut wrong = live;
        wrong.parent_commit[0] ^= 1;
        for (source_fence, cancel) in [(&wrong, false), (&live, true)] {
            let tx = open(50);
            let guard = tx.guard();
            let mut stop = || cancel;
            let mut writer = FormalBoundedContextV1::new(&memory, &work, &mut stop);
            let result = tx.seal_with_final_fact(
                &guard,
                &live,
                1,
                || false,
                |after| {
                    persist_carried_cognition_proof_binding_result_v1(
                        CognitionProofBindingCarryRequestV1 {
                            source: &accepted,
                            live: source_fence,
                            parent: &parent.roots,
                            after,
                        },
                        &limits,
                        &mut writer,
                        &objects,
                        &mut io,
                    )
                },
            );
            if cancel {
                assert!(matches!(
                    result,
                    Err(SealWithFinalFactError::Producer(
                        CognitionProofBindingErrorV1::Work(_)
                    ))
                ));
            } else {
                assert!(matches!(
                    result,
                    Err(SealWithFinalFactError::Producer(
                        CognitionProofBindingErrorV1::Value(ValueTreeError::Invalid(
                            "Cognition ProofLedger binding parent/pool"
                        ))
                    ))
                ));
            }
        }
    }
}
