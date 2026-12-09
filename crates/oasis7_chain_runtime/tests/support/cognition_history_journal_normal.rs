//! Two real Journal events in one signed ordinary transition. This verifies
//! per-key lifecycle and index acceptance, not complete business HistoryReady.
use super::signed::{core_budget, facts, put};
use super::*;
use oasis7_chain_runtime::incremental_cognition_history_store::{
    CognitionExpiryHistorySealV2, CognitionJournalFrontierReadV2,
    CognitionJournalFrontierRequestV2, CognitionJournalFrontierWorkV2,
    contribute_cognition_journal_current_head_v2, prepare_cognition_expiry_journal_frontier_v2,
    prepare_cognition_journal_frontier_v2, seal_cognition_expiry_history_result_v2,
};
use oasis7_formal_protocol::{
    controlled_authority::formal,
    incremental_execution::{
        ExecutionError, ExecutionFactKindV1, ExecutionFactRefV1, ExecutionParent,
        ExecutionTransaction, SealWithFinalFactError, TransactionLimits, TransitionVerifier,
    },
    incremental_history::{CommitBodyV1, HeaderPreparation, HistoryPrefixV1},
    incremental_material::{FactReadContextV1, FactRequestV1, verify_fact_occurrence_v1},
    incremental_record_root::RecordRootRefV1,
    incremental_state::StateNamespaceV1,
};
use oasis7_world_incremental::{
    incremental_cognition_history_cbor::*,
    incremental_cognition_history_hash_outboard::*,
    incremental_cognition_lifecycle_index_v2::*,
    incremental_cognition_lifecycle_qualification_v2::*,
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
};
pub(super) struct JournalFrame<'a> {
    pub source: normal::Source<'a>,
    pub head: &'a formal::VerifiedFormalCommitV1,
    pub view: &'a oasis7_proto::memory_budget::ReservedValue<AcceptedCognitionHistoryViewV1>,
}
fn work() -> CognitionLifecycleWorkV2 {
    CognitionLifecycleWorkV2 {
        key_bytes_remaining: 1 << 20,
        cells_remaining: 100,
        max_pending_node_bytes: 1 << 20,
    }
}
fn index_work() -> CognitionHistoryIndexWorkV1 {
    CognitionHistoryIndexWorkV1 {
        cells_remaining: 64,
        max_pending_node_bytes: 1 << 20,
    }
}
fn hash_work() -> CognitionHeadHashWorkV1 {
    CognitionHeadHashWorkV1 {
        input_bytes_remaining: 16 << 20,
        hash_nodes_remaining: 1000000,
    }
}
fn cbor_work() -> CognitionHistoryCborWorkV1 {
    CognitionHistoryCborWorkV1 {
        bytes_remaining: 1 << 20,
        nodes_remaining: 100000,
        source_reads_remaining: 100000,
        key_bytes_remaining: 1 << 20,
        max_depth: 16,
        max_key_bytes: 4096,
    }
}
fn journal_records(events: &[serde_json::Value; 2]) -> [CognitionHistoryRecordRefV1<'_>; 2] {
    std::array::from_fn(|ordinal| {
        CognitionHistoryRecordRefV1::from_original(
            CognitionHistoryFieldV1::JournalEvents,
            ordinal as u64,
            &events[ordinal],
        )
        .unwrap()
    })
}

fn recover_parent_caches<V: oasis7_formal_protocol::incremental_value::ValueNodeReader>(
    view: &oasis7_proto::memory_budget::ReservedValue<AcceptedCognitionHistoryViewV1>,
    current: &oasis7_proto::memory_budget::ReservedValue<CognitionHistoryCurrentBindingV1>,
    read: &mut ValueReadContext<'_, V>,
) -> oasis7_proto::memory_budget::ReservedValue<BoundPersistedCognitionHeadCachesV2> {
    let mut caches = std::array::from_fn(|_| None);
    for (index, reference) in view.derived().unwrap().caches.into_iter().enumerate() {
        if let Some(id) = reference {
            caches[index] = Some(
                recover_cognition_head_cache_v1(id, read, &mut hash_work(), || false).unwrap(),
            );
        }
    }
    bind_persisted_cognition_head_caches_v2(
        caches,
        view,
        current,
        read.memory,
        &mut hash_work(),
        || false,
    )
    .unwrap()
}
pub(super) fn append_two_events(
    frame: JournalFrame<'_>,
    store: &IncrementalPageStore,
    objects: &IncrementalObjectStore<'_>,
    io: &mut ObjectIo<'_>,
) {
    let source = frame.source;
    let memory = source.memory;
    let view = frame.view;
    let _fixture = memory.reserve(1 << 20, MemoryClass::Ordinary).unwrap();
    let body_bytes = objects
        .read_object_owned(&view.occurrence().head_body_id(), 4096, io)
        .unwrap();
    let body = CommitBodyV1::from_canonical_bytes(&body_bytes).unwrap();
    let prefix_bytes = objects.read_object_owned(&body.history, 4096, io).unwrap();
    let prefix = HistoryPrefixV1::from_canonical_bytes(&prefix_bytes).unwrap();
    let state = store
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    let values = store.value_session(physical());
    let mut writer = store.value_session(physical());
    let mut read_io = logical();
    let mut read_keys = SemanticKeyBudget {
        bytes_remaining: 16 << 20,
    };
    let mut read = WorldFieldReadContextV1 {
        root: source.roots.state_root(StateNamespaceV1::Allocator),
        state: &state,
        values: ValueReadContext {
            source: &values,
            memory,
            class: MemoryClass::Ordinary,
            io: &mut read_io,
        },
        key_work: &mut read_keys,
        semantic_bytes: 4096,
        record_bytes: 8192,
        take_state_error: || state.take_read_error().map(state_error),
        cancelled: || false,
    };
    let current = enabled::qualify_current(source.roots, store, memory, MemoryClass::Ordinary);
    let parent_binding = bind_cognition_history_current_v1(
        view,
        source.roots,
        CognitionHistoryCurrentSourceV1::Enabled(&current),
        &mut read,
    )
    .unwrap();
    let parent_journal = view
        .manifest()
        .index_ref(CognitionHistoryFieldV1::JournalEvents);
    read.root = &parent_journal.root;
    let journal = qualify_cognition_history_index_v1(
        CognitionHistoryFieldV1::JournalEvents,
        parent_journal,
        &mut read,
        &mut index_work(),
        |_, _| panic!("empty genesis Journal"),
    )
    .unwrap();
    let lifecycle =
        qualify_empty_cognition_lifecycle_v2(view, &parent_binding, &journal, memory, || false)
            .unwrap();
    let genesis_caches = recover_parent_caches(view, &parent_binding, &mut read.values);
    let parent = bind_cognition_journal_append_parent_v2(
        CognitionJournalAppendParentRequestV2 {
            view,
            current: &parent_binding,
            journal: &journal,
            lifecycle: &lifecycle,
            caches: &genesis_caches,
            last: None,
        },
        memory,
        || false,
    )
    .unwrap();
    assert_eq!(parent.sequence(), 0);
    assert_eq!(parent.records(), 0);
    assert_eq!(parent.last_event_digest(), None);
    let catalog = body
        .catalog_before
        .extend(&body, &state, memory, 4 << 20)
        .unwrap();
    let execution_parent = ExecutionParent {
        roots: source.roots.clone(),
        commit: body.digest().unwrap(),
        authority: body.authority,
    };
    let fence = execution_parent.fence().unwrap();
    let verification_parent = ExecutionParent {
        roots: execution_parent.roots.clone(),
        commit: execution_parent.commit,
        authority: execution_parent.authority,
    };
    let mut tx = ExecutionTransaction::begin(
        execution_parent,
        [61; 32],
        &state,
        memory,
        TransactionLimits {
            max_reads: 4,
            max_writes: 2,
            max_facts: 4,
            max_pending_node_bytes: 4 << 20,
        },
    )
    .unwrap();
    let input = *blake3::hash(b"actual Journal delta input").as_bytes();
    put(objects, b"actual Journal delta input", io);
    tx.append_fact(ExecutionFactRefV1 {
        kind: ExecutionFactKindV1::Input,
        id: input,
    })
    .unwrap();
    let mut write_io = logical();
    let mut write_keys = SemanticKeyBudget {
        bytes_remaining: 16 << 20,
    };
    let cancel = std::cell::Cell::new(false);
    let mut write = MemberRecordWriteContext {
        sink: &mut writer,
        memory,
        io: &mut write_io,
        key_work: &mut write_keys,
        limits: MemberRecordLimitsV1 {
            semantic_bytes: 4096,
            payload_bytes: 4096,
            record_bytes: 8192,
        },
        cancelled: || cancel.get(),
    };
    let keys = ["agent", "session", "turn", "decision", "request"];
    let first = super::lifecycle_physical::event("TurnStarted", 1, 0, "", keys);
    let second = super::lifecycle_physical::event(
        "ContextCaptured",
        2,
        0,
        first["event_digest"].as_str().unwrap(),
        keys,
    );
    let events = [first, second];
    let mut life_root = lifecycle.root().clone();
    let mut life_keys = 0;
    let mut originals = CognitionHistoryWriteContextV1::new(
        memory,
        CanonicalCborWorkV1 {
            visits_remaining: 100000,
            bytes_remaining: 16 << 20,
            max_depth: 16,
            max_map_keys: 64,
            max_key_bytes: 4096,
        },
        2,
        || false,
    );
    // Reject the second original after the first actual store/fact/index
    // contribution. The same overlay can never resume or seal afterward.
    let mut malformed = events.clone();
    malformed[1]["event_digest"] = serde_json::json!(format!("blake3:{}", "0".repeat(64)));
    let mut aborted = ExecutionTransaction::begin(
        ExecutionParent {
            roots: verification_parent.roots.clone(),
            commit: verification_parent.commit,
            authority: verification_parent.authority,
        },
        [62; 32],
        &state,
        memory,
        TransactionLimits {
            max_reads: 4,
            max_writes: 2,
            max_facts: 4,
            max_pending_node_bytes: 4 << 20,
        },
    )
    .unwrap();
    let abort_guard = aborted.guard();
    let mut abort_originals = CognitionHistoryWriteContextV1::new(
        memory,
        CanonicalCborWorkV1 {
            visits_remaining: 100000,
            bytes_remaining: 16 << 20,
            max_depth: 16,
            max_map_keys: 64,
            max_key_bytes: 4096,
        },
        2,
        || false,
    );
    let attempted = contribute_cognition_journal_append_v1(
        CognitionJournalAppendRequestV1 {
            records: &journal_records(&malformed),
            parent_view: view,
            parent_current: &parent_binding,
            parent_index: &journal,
            guard: &abort_guard,
            live: &fence,
        },
        &mut aborted,
        &mut read,
        &mut write,
        &mut abort_originals,
        &mut CognitionHistoryObjectSinkV1 {
            objects,
            io,
            cancelled: || false,
        },
        &mut index_work(),
    );
    assert!(matches!(
        attempted,
        Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(
            "Cognition original semantic digest"
        )))
    ));
    assert_eq!(aborted.ordered_fact_count(), 1);
    assert!(matches!(
        aborted.contribute::<(), ExecutionError>(|_| panic!("aborted Journal accepted work")),
        Err(ExecutionError::Aborted)
    ));
    drop(aborted);

    let open_candidate = |max_writes| {
        ExecutionTransaction::begin(
            ExecutionParent {
                roots: verification_parent.roots.clone(),
                commit: verification_parent.commit,
                authority: verification_parent.authority,
            },
            [61; 32],
            &state,
            memory,
            TransactionLimits {
                max_reads: 4,
                max_writes,
                max_facts: 4,
                max_pending_node_bytes: 4 << 20,
            },
        )
        .unwrap()
    };
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    for (failure, expected, fact_count) in [
        ("borrowed order", "Cognition Journal append order", 0),
        (
            "late generator",
            "fixture refused late Journal generation",
            1,
        ),
        ("foreign pool", "Cognition generated Journal source pool", 0),
    ] {
        let mut refused = open_candidate(2);
        let guard = refused.guard();
        let mut source = CognitionHistoryWriteContextV1::new(
            memory,
            CanonicalCborWorkV1 {
                visits_remaining: 100000,
                bytes_remaining: 16 << 20,
                max_depth: 16,
                max_map_keys: 64,
                max_key_bytes: 4096,
            },
            2,
            || false,
        );
        let mut sink = CognitionHistoryObjectSinkV1 {
            objects,
            io: &mut *io,
            cancelled: || false,
        };
        let result = if failure == "borrowed order" {
            let mut records = journal_records(&events);
            records[1] = records[0];
            contribute_cognition_journal_append_v1(
                CognitionJournalAppendRequestV1 {
                    records: &records,
                    parent_view: view,
                    parent_current: &parent_binding,
                    parent_index: &journal,
                    guard: &guard,
                    live: &fence,
                },
                &mut refused,
                &mut read,
                &mut write,
                &mut source,
                &mut sink,
                &mut index_work(),
            )
        } else {
            contribute_generated_cognition_journal_append_v1(
                CognitionGeneratedJournalAppendRequestV1 {
                    count: events.len(),
                    render: |offset: usize, ordinal| {
                        assert_eq!(ordinal, offset as u64);
                        if offset == 1 {
                            assert_eq!(failure, "late generator");
                            return Err(ValueTreeError::Invalid(expected).into());
                        }
                        let pool = if failure == "foreign pool" {
                            &foreign
                        } else {
                            memory
                        };
                        Ok(pool
                            .reserve(32 << 10, MemoryClass::Ordinary)
                            .unwrap()
                            .retain(events[offset].clone()))
                    },
                    parent_view: view,
                    parent_current: &parent_binding,
                    parent_index: &journal,
                    guard: &guard,
                    live: &fence,
                },
                &mut refused,
                &mut read,
                &mut write,
                &mut source,
                &mut sink,
                &mut index_work(),
            )
        };
        assert!(matches!(
            result,
            Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(error)))
                if error == expected
        ));
        assert_eq!(refused.ordered_fact_count(), fact_count);
        assert!(matches!(
            refused.contribute::<(), ExecutionError>(|_| panic!("refused Journal accepted work")),
            Err(ExecutionError::Aborted)
        ));
        assert_eq!(journal.record_count(), 0);
        assert_eq!(parent.frontier().body_bytes(), 0);
    }

    let mut rendered = 0;
    let mut first_use = 0;
    let guard = tx.guard();
    let append = contribute_generated_cognition_journal_append_v1(
        CognitionGeneratedJournalAppendRequestV1 {
            count: events.len(),
            render: |offset: usize, ordinal| {
                assert_eq!(offset, rendered);
                assert_eq!(ordinal, offset as u64);
                rendered += 1;
                const PAID_ROW: usize = 2 << 20;
                if offset == 0 {
                    first_use = memory.used();
                } else {
                    assert!(memory.used() < first_use + PAID_ROW);
                }
                Ok(memory
                    .reserve(PAID_ROW, MemoryClass::Ordinary)
                    .unwrap()
                    .retain(events[offset].clone()))
            },
            parent_view: view,
            parent_current: &parent_binding,
            parent_index: &journal,
            guard: &guard,
            live: &fence,
        },
        &mut tx,
        &mut read,
        &mut write,
        &mut originals,
        &mut CognitionHistoryObjectSinkV1 {
            objects,
            io,
            cancelled: || false,
        },
        &mut index_work(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(rendered, 2);
    assert_eq!(append.rows().len(), 2);
    assert_eq!(append.index().record_count(), 2);
    let mut twin = open_candidate(2);
    let twin_guard = twin.guard();
    let mut frontier_source = CognitionJournalFrontierReadV2 {
        objects,
        io,
        memory,
    };
    let refused = prepare_cognition_journal_frontier_v2(
        CognitionJournalFrontierRequestV2 {
            parent: &parent,
            append: &append,
            guard: &twin_guard,
            live: &fence,
        },
        &mut twin,
        &mut frontier_source,
        &mut CognitionJournalFrontierWorkV2 {
            cbor: cbor_work(),
            head: hash_work(),
        },
        || false,
    );
    assert!(matches!(
        refused,
        Err(WorldFieldOverlayErrorV1::Execution(
            ExecutionError::StaleGuard
        ))
    ));
    assert_eq!(twin.ordered_fact_count(), 0);
    drop(twin);

    // The expiry-only witness uses this same real signed predecessor and
    // physical original store. A linked, locally valid non-expiry second row
    // cannot establish unchanged lifecycle for a mixed suffix.
    for (second_kind, stale_current) in [
        ("ContinuationExpired", false),
        ("TurnStarted", false),
        ("ContinuationExpired", true),
    ] {
        let first_expiry = super::lifecycle_physical::event("ContinuationExpired", 1, 0, "", keys);
        let second_expiry = super::lifecycle_physical::event(
            second_kind,
            2,
            0,
            first_expiry["event_digest"].as_str().unwrap(),
            keys,
        );
        let suffix = [first_expiry, second_expiry];
        let mut caught = open_candidate(2);
        let guard = caught.guard();
        let append = contribute_cognition_journal_append_v1(
            CognitionJournalAppendRequestV1 {
                records: &journal_records(&suffix),
                parent_view: view,
                parent_current: &parent_binding,
                parent_index: &journal,
                guard: &guard,
                live: &fence,
            },
            &mut caught,
            &mut read,
            &mut write,
            &mut CognitionHistoryWriteContextV1::new(
                memory,
                CanonicalCborWorkV1 {
                    visits_remaining: 100000,
                    bytes_remaining: 16 << 20,
                    max_depth: 16,
                    max_map_keys: 64,
                    max_key_bytes: 4096,
                },
                2,
                || false,
            ),
            &mut CognitionHistoryObjectSinkV1 {
                objects,
                io: &mut *frontier_source.io,
                cancelled: || false,
            },
            &mut index_work(),
        )
        .unwrap()
        .unwrap();
        let guard = caught.guard();
        let derived = prepare_cognition_expiry_journal_frontier_v2(
            CognitionJournalFrontierRequestV2 {
                parent: &parent,
                append: &append,
                guard: &guard,
                live: &fence,
            },
            &mut caught,
            &mut frontier_source,
            &mut CognitionJournalFrontierWorkV2 {
                cbor: cbor_work(),
                head: hash_work(),
            },
            || false,
        );
        if second_kind == "ContinuationExpired" {
            let derived = derived.unwrap();
            assert_eq!(derived.frontier().sequence(), 2);
            assert_eq!(derived.frontier().records(), 2);
            assert!(std::ptr::eq(
                derived.unchanged_lifecycle(&caught).unwrap(),
                &lifecycle
            ));
            let twin = open_candidate(2);
            assert!(matches!(
                derived.unchanged_lifecycle(&twin),
                Err(ExecutionError::StaleGuard)
            ));
            let current = contribute_cognition_journal_current_head_v2(
                derived.frontier(),
                &mut WorldFieldOverlayContextV1 {
                    transaction: &mut caught,
                    values: ValueReadContext {
                        source: &values,
                        memory,
                        class: MemoryClass::Ordinary,
                        io: &mut *read.values.io,
                    },
                    key_work: &mut *read.key_work,
                    semantic_bytes: 4096,
                    record_bytes: 8192,
                    take_state_error: || state.take_read_error().map(state_error),
                    cancelled: || false,
                },
                &mut write,
                &guard,
                &fence,
            )
            .unwrap();
            if stale_current {
                caught
                    .append_fact(ExecutionFactRefV1 {
                        kind: ExecutionFactKindV1::Event,
                        id: [84; 32],
                    })
                    .unwrap();
            }
            let guard = caught.guard();
            let sealed = seal_cognition_expiry_history_result_v2(
                CognitionExpiryHistorySealV2 {
                    view,
                    frontier: &derived,
                    current: &current,
                    guard: &guard,
                    live: &fence,
                    next_tick: source.roots.simulation_tick + 1,
                },
                caught,
                store,
                &mut *frontier_source.io,
                &mut hash_work(),
                || false,
            );
            if stale_current {
                assert!(matches!(
                    sealed,
                    Err(SealWithFinalFactError::Execution(
                        ExecutionError::StaleGuard
                    ))
                ));
                continue;
            }
            let sealed = sealed.unwrap();
            let result = sealed.record.facts.last().unwrap();
            assert_eq!(result.kind, ExecutionFactKindV1::Result);
            assert_eq!(sealed.record.facts.len(), 3);
            assert_eq!(
                sealed.record.facts[1].id,
                append.rows()[1].location.original
            );
            let original = objects
                .read_object_owned(
                    &result.id,
                    COGNITION_HISTORY_VIEW_V2_BYTES,
                    &mut *frontier_source.io,
                )
                .unwrap();
            let begin = COGNITION_HISTORY_VIEW_V2_MAGIC.len();
            let end = begin + COGNITION_HISTORY_VIEW_BYTES;
            assert_eq!(&original[..begin], COGNITION_HISTORY_VIEW_V2_MAGIC);
            let manifest = CognitionHistoryViewV1::from_canonical_bytes(
                &original[begin..end],
                memory,
                MemoryClass::Ordinary,
                || false,
            )
            .unwrap();
            assert_eq!(manifest.roots, sealed.record.after.digest().unwrap());
            assert_eq!(manifest.previous_view, Some(view.occurrence().location()));
            assert_eq!(manifest.revision, view.manifest().revision + 1);
            assert_eq!(&manifest.heads[0], current.head());
            assert_eq!(&manifest.heads[1..], &view.manifest().heads[1..]);
            assert_eq!(&manifest.indexes[0].root, append.index().root());
            assert_eq!(&manifest.indexes[1..], &view.manifest().indexes[1..]);
            assert_eq!(original[end], 1);
            let id: [u8; 32] = original[end + 1..end + 33].try_into().unwrap();
            let cache =
                recover_cognition_head_cache_v1(id, &mut read.values, &mut hash_work(), || false)
                    .unwrap();
            assert_eq!(
                cache.state().body_bytes(),
                derived.frontier().state().body_bytes()
            );
            let mut expected = view.derived().unwrap().clone();
            expected.caches[0] = Some(id);
            let expected =
                cognition_history_view_v2_bytes(&manifest, &expected, memory, || false).unwrap();
            assert_eq!(original.as_slice(), expected.as_slice());
        } else {
            assert!(matches!(
                derived,
                Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(
                    "Cognition Journal expiry suffix kind"
                )))
            ));
            assert!(matches!(
                caught.validate_guard(&guard, &fence),
                Err(ExecutionError::Aborted)
            ));
        }
        assert_eq!(parent.frontier().body_bytes(), 0);
    }

    // The second original has a valid own digest but a wrong predecessor.
    // Both originals enter the actual store before frontier proof rejects it.
    let mut unlinked = events.clone();
    unlinked[1]["parent_event_digest"] = serde_json::json!(format!("blake3:{}", "0".repeat(64)));
    unlinked[1].as_object_mut().unwrap().remove("event_digest");
    let digest = oasis7_world_state::cognition_recovery::cognition_digest_v1(
        "oasis7.cognition.event.v1",
        &unlinked[1],
    );
    unlinked[1]["event_digest"] = serde_json::json!(digest);
    let mut unlinked_tx = open_candidate(2);
    let guard = unlinked_tx.guard();
    let unlinked_append = contribute_cognition_journal_append_v1(
        CognitionJournalAppendRequestV1 {
            records: &journal_records(&unlinked),
            parent_view: view,
            parent_current: &parent_binding,
            parent_index: &journal,
            guard: &guard,
            live: &fence,
        },
        &mut unlinked_tx,
        &mut read,
        &mut write,
        &mut CognitionHistoryWriteContextV1::new(
            memory,
            CanonicalCborWorkV1 {
                visits_remaining: 100000,
                bytes_remaining: 16 << 20,
                max_depth: 16,
                max_map_keys: 64,
                max_key_bytes: 4096,
            },
            2,
            || false,
        ),
        &mut CognitionHistoryObjectSinkV1 {
            objects,
            io: &mut *frontier_source.io,
            cancelled: || false,
        },
        &mut index_work(),
    )
    .unwrap()
    .unwrap();
    let guard = unlinked_tx.guard();
    let refused = prepare_cognition_journal_frontier_v2(
        CognitionJournalFrontierRequestV2 {
            parent: &parent,
            append: &unlinked_append,
            guard: &guard,
            live: &fence,
        },
        &mut unlinked_tx,
        &mut frontier_source,
        &mut CognitionJournalFrontierWorkV2 {
            cbor: cbor_work(),
            head: hash_work(),
        },
        || false,
    );
    assert!(matches!(
        refused,
        Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(
            "Cognition Journal frontier sequence or parent"
        )))
    ));
    assert!(matches!(
        unlinked_tx.contribute::<(), ExecutionError>(|_| panic!("rejected frontier accepted work")),
        Err(ExecutionError::Aborted)
    ));
    assert_eq!(parent.frontier().body_bytes(), 0);
    drop(unlinked_append);
    drop(unlinked_tx);

    // The separate overlay can fund one actual Current control write.
    // Its valid originals and frontier are acquired in that exact operation.
    let mut limited = open_candidate(1);
    let guard = limited.guard();
    let limited_append = contribute_cognition_journal_append_v1(
        CognitionJournalAppendRequestV1 {
            records: &journal_records(&events),
            parent_view: view,
            parent_current: &parent_binding,
            parent_index: &journal,
            guard: &guard,
            live: &fence,
        },
        &mut limited,
        &mut read,
        &mut write,
        &mut CognitionHistoryWriteContextV1::new(
            memory,
            CanonicalCborWorkV1 {
                visits_remaining: 100000,
                bytes_remaining: 16 << 20,
                max_depth: 16,
                max_map_keys: 64,
                max_key_bytes: 4096,
            },
            2,
            || false,
        ),
        &mut CognitionHistoryObjectSinkV1 {
            objects,
            io: &mut *frontier_source.io,
            cancelled: || false,
        },
        &mut index_work(),
    )
    .unwrap()
    .unwrap();
    let guard = limited.guard();
    let limited_frontier = prepare_cognition_journal_frontier_v2(
        CognitionJournalFrontierRequestV2 {
            parent: &parent,
            append: &limited_append,
            guard: &guard,
            live: &fence,
        },
        &mut limited,
        &mut frontier_source,
        &mut CognitionJournalFrontierWorkV2 {
            cbor: cbor_work(),
            head: hash_work(),
        },
        || false,
    )
    .unwrap();
    let guard = limited.guard();
    let refused = contribute_cognition_journal_current_head_v2(
        &limited_frontier,
        &mut WorldFieldOverlayContextV1 {
            transaction: &mut limited,
            values: ValueReadContext {
                source: &values,
                memory,
                class: MemoryClass::Ordinary,
                io: &mut *read.values.io,
            },
            key_work: &mut *read.key_work,
            semantic_bytes: 4096,
            record_bytes: 8192,
            take_state_error: || state.take_read_error().map(state_error),
            cancelled: || false,
        },
        &mut write,
        &guard,
        &fence,
    );
    assert!(matches!(
        refused,
        Err(WorldFieldOverlayErrorV1::Execution(
            ExecutionError::ResourceLimited("write-set entries")
        ))
    ));
    assert!(matches!(
        limited.contribute::<(), ExecutionError>(|_| panic!("partial Current head accepted work")),
        Err(ExecutionError::Aborted)
    ));
    drop(limited_frontier);
    drop(limited_append);
    drop(limited);

    let guard = tx.guard();
    let frontier = prepare_cognition_journal_frontier_v2(
        CognitionJournalFrontierRequestV2 {
            parent: &parent,
            append: &append,
            guard: &guard,
            live: &fence,
        },
        &mut tx,
        &mut frontier_source,
        &mut CognitionJournalFrontierWorkV2 {
            cbor: cbor_work(),
            head: hash_work(),
        },
        || false,
    )
    .unwrap();
    assert_eq!(frontier.sequence(), 2);
    assert_eq!(frontier.records(), 2);
    frontier.validate_transaction(&tx).unwrap();
    for (ordinal, record) in append.rows().iter().enumerate() {
        let location = record.location;
        assert_eq!(location.ordinal, ordinal as u64 + 1);
        assert_eq!(location.height, source.roots.height + 1);
        let mut cursor = objects
            .verified_original_cursor(&location.original, record.encoded_bytes, io)
            .unwrap();
        let schema = verify_cognition_history_original_record_schema_v1(
            CognitionOriginalCborRequestV1 {
                field: CognitionHistoryFieldV1::JournalEvents,
                id: location.original,
                bytes: record.encoded_bytes,
            },
            &mut cursor,
            memory,
            MemoryClass::Ordinary,
            &mut cbor_work(),
            || false,
        )
        .unwrap();
        cursor.finish().unwrap();
        let prepared = prepare_cognition_lifecycle_append_v2(
            &life_root,
            life_keys,
            CognitionLifecycleAppendV2 {
                schema: &schema,
                keys,
                ordinal: ordinal as u64,
                location,
            },
            &mut read,
            &mut write,
            &mut work(),
        )
        .unwrap();
        life_root = prepared.root;
        life_keys = prepared.keys;
    }
    let digest = frontier.digest();
    assert_eq!(
        format!(
            "blake3:{}",
            blake3::Hash::from(frontier.last_event_digest()).to_hex()
        ),
        events[1]["event_digest"].as_str().unwrap(),
    );
    let original = oasis7_world_state::cognition_recovery::cognition_digest_v1(
        "oasis7.cognition.journal-head.v1",
        &serde_json::json!({"head_seq":2,"events":events}),
    );
    assert_eq!(
        format!("blake3:{}", blake3::Hash::from(digest).to_hex()),
        original
    );
    drop(events);
    let cache_id = persist_cognition_head_cache_v1(
        frontier.state(),
        &mut *write.sink,
        memory,
        &mut *write.io,
        &mut hash_work(),
        || false,
    )
    .unwrap();
    let guard = tx.guard();
    let current_head = contribute_cognition_journal_current_head_v2(
        &frontier,
        &mut WorldFieldOverlayContextV1 {
            transaction: &mut tx,
            values: ValueReadContext {
                source: &values,
                memory,
                class: MemoryClass::Ordinary,
                io: &mut *read.values.io,
            },
            key_work: &mut *read.key_work,
            semantic_bytes: 4096,
            record_bytes: 8192,
            take_state_error: || state.take_read_error().map(state_error),
            cancelled: || false,
        },
        &mut write,
        &guard,
        &fence,
    )
    .unwrap();
    current_head.validate_transaction(&tx).unwrap();
    let new_head = current_head.head().clone();
    drop(current_head);
    drop(frontier);
    let guard = tx.guard();
    let mut manifest_id = None;
    let sealed=tx.seal_with_final_fact(&guard,&fence,source.roots.simulation_tick+1,||false,|after|{
  let mut manifest=view.manifest().clone();manifest.roots=after.digest().unwrap();manifest.revision+=1;manifest.previous_view=Some(view.occurrence().location());manifest.heads[0]=new_head;
  let index=append.index();manifest.indexes[0].root=index.root().clone();manifest.indexes[0].records=index.record_count();let mut refs=view.derived().unwrap().clone();refs.caches[0]=Some(cache_id);refs.lifecycle=Some(RecordRootRefV1::new(lifecycle_schema(),lifecycle_owner(),life_root.clone()).unwrap());
  let fact=oasis7_chain_runtime::incremental_cognition_history_store::persist_cognition_history_view_result_v2(after,&manifest,&refs,memory,objects,io,||false)?;manifest_id=Some(fact.id);Ok::<_,ValueTreeError>(fact)
 }).unwrap();
    read.root = sealed.record.before.state_root(StateNamespaceV1::Allocator);
    let after_current =
        oasis7_world_incremental::incremental_cognition_family::accept_cognition_current_transition_v1(
            &current,
            &TransitionVerifier {
                parent: &verification_parent,
                operation: [61; 32],
                source: &state,
                memory,
                class: MemoryClass::Ordinary,
                max_pending_node_bytes: 4 << 20,
            },
            &sealed.record,
            &mut read,
            &mut oasis7_world_incremental::incremental_json_records::JsonScalarChangeWorkV1 {
                paths_remaining: 2,
                max_pending_pairs: 0,
                json: oasis7_world_incremental::incremental_json_records::JsonReadWorkV1 {
                    cells_remaining: 0,
                    json_nodes_remaining: 0,
                    max_depth: 8,
                    max_payload_bytes: 1 << 20,
                },
            },
        )
        .unwrap();
    // Core verification reopens the actual after-state; publish every prepared
    // transition page, just as the production commit sink does.
    {
        use oasis7_formal_protocol::incremental_value::ValueNodeWriter;
        let mut no_cancel = || false;
        let mut pages = store
            .buffered_page_writer(io.physical, io.cancelled, &mut no_cancel)
            .unwrap();
        for node in &sealed.new_nodes {
            let charge = memory
                .reserve(node.bytes.capacity() + 128, MemoryClass::Ordinary)
                .unwrap();
            pages
                .put_node(
                    *blake3::hash(&node.bytes).as_bytes(),
                    charge.retain(node.bytes.clone()),
                )
                .unwrap();
        }
        pages.finish().unwrap();
    }
    let history = HeaderPreparation {
        config: source.config,
        catalog: &catalog.after,
        roots: &sealed.record.after,
        parent: Some(&body),
        parent_history: Some(&prefix),
        transition: Some(&sealed.record),
        genesis_facts: &[],
        operation: [61; 32],
        authority: body.authority,
        execution_environment: source.config.execution_environment,
        checkpoint: false,
    }
    .prepare(memory)
    .unwrap();
    let (accepted, selected, extension) = super::normal_accept::accept_normal_history(
        super::normal_accept::NormalHistoryFrame {
            authority: source.authority,
            parent: frame.head,
            after: &sealed.record.after,
            history: &history,
            input,
            expected_facts: 4,
        },
        memory,
        store,
        objects,
        io,
    );
    read.root = sealed.record.after.state_root(StateNamespaceV1::Allocator);
    let binding = bind_cognition_history_current_v1(
        &selected,
        &sealed.record.after,
        CognitionHistoryCurrentSourceV1::Enabled(&after_current),
        &mut read,
    )
    .unwrap();
    let request = || CognitionLifecycleReceiverV2 {
        extension: &extension,
        parent: &lifecycle,
        before: view,
        after: &selected,
        current: &binding,
        journal: &journal,
    };
    let mut receiver =
        CognitionLifecycleReceiverBuilderV2::new(request(), memory, || false).unwrap();
    let mut poisoned =
        CognitionLifecycleReceiverBuilderV2::new(request(), memory, || false).unwrap();
    let mut cancelled =
        CognitionLifecycleReceiverBuilderV2::new(request(), memory, || false).unwrap();
    let mut first = None;
    let mut last = None;
    for ordinal in 0..2 {
        let index = append.index();
        read.root = index.root();
        let point =
            read_cognition_history_index_point_v1(index, ordinal, &mut read, &mut index_work())
                .unwrap();
        let row = point.row();
        let occurrence = verify_fact_occurrence_v1(
            &FactRequestV1 {
                kind: ExecutionFactKindV1::Event,
                head: &accepted,
                roots: &sealed.record.after,
                location: row.location,
            },
            &mut FactReadContextV1 {
                originals: &mut objects.original_reader(io),
                catalog_pages: &state,
                memory,
                class: MemoryClass::Ordinary,
                core_budget: &mut core_budget(),
                fact_budget: &mut facts(),
                cancelled: || false,
            },
        )
        .unwrap();
        let mut cursor = objects
            .verified_original_cursor(&row.location.original, row.encoded_bytes, io)
            .unwrap();
        let schema = verify_cognition_history_original_record_schema_v1(
            CognitionOriginalCborRequestV1 {
                field: CognitionHistoryFieldV1::JournalEvents,
                id: row.location.original,
                bytes: row.encoded_bytes,
            },
            &mut cursor,
            memory,
            MemoryClass::Ordinary,
            &mut cbor_work(),
            || false,
        )
        .unwrap();
        cursor.finish().unwrap();
        let joined = bind_indexed_cognition_original_v1(
            point,
            schema,
            &occurrence,
            &selected,
            memory,
            || false,
        )
        .unwrap();
        receiver
            .push(
                &joined,
                keys,
                &mut read,
                &mut write,
                &mut work(),
                &mut index_work(),
            )
            .unwrap();
        poisoned
            .push(
                &joined,
                keys,
                &mut read,
                &mut write,
                &mut work(),
                &mut index_work(),
            )
            .unwrap();
        cancelled
            .push(
                &joined,
                keys,
                &mut read,
                &mut write,
                &mut work(),
                &mut index_work(),
            )
            .unwrap();
        if ordinal == 0 {
            first = Some(joined);
        } else {
            last = Some(joined);
        }
    }
    let qualified = receiver.finish(&mut read, &mut write).unwrap();
    assert_eq!(qualified.keys(), 1);
    assert_eq!(qualified.journal_records(), 2);
    assert_eq!(qualified.root(), &life_root);
    assert!(
        poisoned
            .push(
                last.as_ref().unwrap(),
                keys,
                &mut read,
                &mut write,
                &mut work(),
                &mut index_work()
            )
            .is_err()
    );
    assert!(poisoned.finish(&mut read, &mut write).is_err());
    cancel.set(true);
    assert!(matches!(
        cancelled.finish(&mut read, &mut write),
        Err(MemberRecordError::Value(ValueTreeError::Cancelled))
    ));
    cancel.set(false);
    let accepted_ref = selected
        .manifest()
        .index_ref(CognitionHistoryFieldV1::JournalEvents);
    read.root = &accepted_ref.root;
    let accepted_index = qualify_cognition_history_index_v1(
        CognitionHistoryFieldV1::JournalEvents,
        accepted_ref,
        &mut read,
        &mut index_work(),
        |_, _| Ok(()),
    )
    .unwrap();
    let accepted_caches = recover_parent_caches(&selected, &binding, &mut read.values);
    let request = CognitionJournalAppendParentRequestV2 {
        view: &selected,
        current: &binding,
        journal: &accepted_index,
        lifecycle: &qualified,
        caches: &accepted_caches,
        last: last.as_ref(),
    };
    let parent = bind_cognition_journal_append_parent_v2(request, memory, || false).unwrap();
    assert_eq!(parent.sequence(), 2);
    assert_eq!(parent.records(), 2);
    assert_eq!(parent.roots_id(), binding.roots_id());
    assert_eq!(
        parent.head_record_id(),
        selected.occurrence().head_record_id()
    );
    assert_eq!(parent.head_body_id(), selected.occurrence().head_body_id());
    let expected = last.as_ref().unwrap().schema().identity_status();
    assert_eq!(
        CognitionOriginalIdentityStatusV1::DigestMatched(parent.last_event_digest().unwrap()),
        expected
    );
    assert_eq!(
        parent
            .frontier()
            .digest(CognitionHeadHashV1::Journal, 2, 2, &mut hash_work(), || {
                false
            })
            .unwrap(),
        digest
    );
    for last in [None, first.as_ref()] {
        assert!(matches!(
            bind_cognition_journal_append_parent_v2(
                CognitionJournalAppendParentRequestV2 { last, ..request },
                memory,
                || false
            ),
            Err(ValueTreeError::Invalid(
                "Cognition Journal append parent tail"
            ))
        ));
    }
    assert!(matches!(
        bind_cognition_journal_append_parent_v2(
            CognitionJournalAppendParentRequestV2 {
                caches: &genesis_caches,
                ..request
            },
            memory,
            || false
        ),
        Err(ValueTreeError::Invalid(
            "Cognition Journal append parent binding"
        ))
    ));
    let foreign = MemoryBudget::new(4 << 20, 0).unwrap();
    assert!(bind_cognition_journal_append_parent_v2(request, &foreign, || false).is_err());
    assert_eq!(foreign.used(), 0);
    let used = memory.used();
    let mut seen = false;
    assert!(matches!(
        bind_cognition_journal_append_parent_v2(request, memory, || std::mem::replace(
            &mut seen, true
        )),
        Err(ValueTreeError::Cancelled)
    ));
    assert_eq!(memory.used(), used);
    assert_eq!(selected.manifest().heads[0].sequence, 2);
    assert_eq!(
        selected.occurrence().location().original,
        manifest_id.unwrap()
    );
}
