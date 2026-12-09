//! Suffix evidence starts at a genuinely accepted nonempty predecessor.
use super::*;
use oasis7_chain_runtime::incremental_cognition_history_store::prepare_cognition_journal_suffix_probes_v2;
use oasis7_proto::memory_budget::ReservedValue;

pub(super) fn assert_accepted_parent(
    request: CognitionJournalAppendParentRequestV2<'_>,
    genesis_caches: &ReservedValue<BoundPersistedCognitionHeadCachesV2>,
    first: Option<&ReservedValue<IndexedCognitionOriginalV1>>,
    digest: [u8; 32],
    memory: &MemoryBudget,
) {
    let parent = bind_cognition_journal_append_parent_v2(request, memory, || false).unwrap();
    assert_eq!(parent.sequence(), 2);
    assert_eq!(parent.records(), 2);
    assert_eq!(parent.roots_id(), request.current.roots_id());
    assert_eq!(
        parent.head_record_id(),
        request.view.occurrence().head_record_id()
    );
    assert_eq!(
        parent.head_body_id(),
        request.view.occurrence().head_body_id()
    );
    let expected = request.last.unwrap().schema().identity_status();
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
    for last in [None, first] {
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
                caches: genesis_caches,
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
}

pub(super) fn assert_nonempty_suffix(
    request: CognitionJournalAppendParentRequestV2<'_>,
    accepted: &formal::VerifiedFormalCommitV1,
    execution_parent: ExecutionParent,
    store: &IncrementalPageStore,
    objects: &IncrementalObjectStore<'_>,
    io: &mut ObjectIo<'_>,
    memory: &MemoryBudget,
) {
    let parent = bind_cognition_journal_append_parent_v2(request, memory, || false).unwrap();
    let prefix_digest = parent.last_event_digest().unwrap();
    let prefix_wire = format!("blake3:{}", blake3::Hash::from(prefix_digest).to_hex());
    let event = super::super::journal_event::event(
        "ContinuationExpired",
        3,
        0,
        &prefix_wire,
        ["agent", "session", "turn", "decision", "request"],
    );
    let mut suffix_digest = [0; 32];
    hex::decode_to_slice(
        event["event_digest"]
            .as_str()
            .unwrap()
            .strip_prefix("blake3:")
            .unwrap(),
        &mut suffix_digest,
    )
    .unwrap();
    let records = [CognitionHistoryRecordRefV1::from_original(
        CognitionHistoryFieldV1::JournalEvents,
        2,
        &event,
    )
    .unwrap()];
    let state = store
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    let values = store.value_session(physical());
    let mut writer = store.value_session(physical());
    let mut read = WorldFieldReadContextV1 {
        root: request.journal.root(),
        state: &state,
        values: ValueReadContext {
            source: &values,
            memory,
            class: MemoryClass::Ordinary,
            io: &mut logical(),
        },
        key_work: &mut SemanticKeyBudget {
            bytes_remaining: 16 << 20,
        },
        semantic_bytes: 4096,
        record_bytes: 8192,
        take_state_error: || state.take_read_error().map(state_error),
        cancelled: || false,
    };
    let mut write = MemberRecordWriteContext {
        sink: &mut writer,
        memory,
        io: &mut logical(),
        key_work: &mut SemanticKeyBudget {
            bytes_remaining: 16 << 20,
        },
        limits: MemberRecordLimitsV1 {
            semantic_bytes: 4096,
            payload_bytes: 4096,
            record_bytes: 8192,
        },
        cancelled: || false,
    };
    let open = || {
        ExecutionTransaction::begin(
            execution_parent.clone(),
            [63; 32],
            &state,
            memory,
            TransactionLimits {
                max_reads: 4,
                max_writes: 2,
                max_facts: 4,
                max_pending_node_bytes: 4 << 20,
            },
        )
        .unwrap()
    };
    let fence = execution_parent.fence().unwrap();
    let mut source = CognitionJournalFrontierReadV2 {
        memory,
        objects,
        io,
    };
    let accepted_prefix = CognitionAcceptedJournalProbeRequestV2 {
        head: accepted,
        roots: &execution_parent.roots,
        selected: request.view,
        index: request.journal,
        parent: &parent,
    };
    let prefix_checks = [
        (prefix_digest, Some(request.last.unwrap().row())),
        (suffix_digest, None),
        (*request.last.unwrap().schema().semantic().id(), None),
    ];
    accepted_probes::assert_nonempty(
        accepted_prefix,
        prefix_checks.map(|(digest, found)| (digest, found.is_some())),
        &open(),
        &mut read,
        &mut source,
    );
    accepted_probes::assert_retained_index(
        accepted_prefix,
        prefix_checks,
        &open(),
        &mut read,
        &mut write,
        &mut source,
    );
    for short in [true, false] {
        let mut tx = open();
        let append = contribute_cognition_journal_append_v1(
            CognitionJournalAppendRequestV1 {
                records: &records,
                parent_view: request.view,
                parent_current: request.current,
                parent_index: request.journal,
                guard: &tx.guard(),
                live: &fence,
            },
            &mut tx,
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
                1,
                || false,
            ),
            &mut CognitionHistoryObjectSinkV1 {
                objects,
                io: &mut *source.io,
                cancelled: || false,
            },
            &mut index_work(),
        )
        .unwrap()
        .unwrap();
        let original_id = append.rows()[0].location.original;
        let mut probes = [prefix_digest, suffix_digest, original_id];
        probes.sort_unstable();
        let mut work = CognitionJournalFrontierWorkV2 {
            cbor: cbor_work(),
            head: hash_work(),
        };
        if short {
            work.cbor.key_bytes_remaining = (probes.len() as u64) * 65 - 1;
        }
        let guard = tx.guard();
        let before = memory.used();
        let result = prepare_cognition_journal_suffix_probes_v2(
            CognitionJournalFrontierRequestV2 {
                parent: &parent,
                append: &append,
                guard: &guard,
                live: &fence,
            },
            &probes,
            &mut tx,
            &mut source,
            &mut work,
            || false,
        );
        if short {
            assert!(matches!(
                result,
                Err(WorldFieldOverlayErrorV1::Value(
                    ValueTreeError::ResourceLimited("Cognition Journal probe work")
                ))
            ));
            assert!(matches!(
                tx.validate_guard(&guard, &fence),
                Err(ExecutionError::Aborted)
            ));
            assert_eq!(memory.used(), before);
            continue;
        }
        let result = result.unwrap();
        assert_eq!(result.frontier().records(), 3);
        assert_eq!(result.frontier().last_event_digest(), suffix_digest);
        for (ordinal, digest) in probes.into_iter().enumerate() {
            assert_eq!(
                result
                    .suffix_match(ordinal, &tx, &fence, &mut work.cbor, || false)
                    .unwrap(),
                Some((digest, digest == suffix_digest))
            );
        }
        assert_eq!(
            result
                .suffix_match(probes.len(), &tx, &fence, &mut work.cbor, || false)
                .unwrap(),
            None
        );
        assert!(matches!(
            result.suffix_match(0, &open(), &fence, &mut work.cbor, || false),
            Err(WorldFieldOverlayErrorV1::Execution(
                ExecutionError::StaleGuard
            ))
        ));
        assert!(matches!(
            result.suffix_match(0, &tx, &fence, &mut work.cbor, || true),
            Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Cancelled))
        ));
        let mut foreign_fence = fence;
        foreign_fence.parent_commit[0] ^= 1;
        assert!(matches!(
            result.suffix_match(0, &tx, &foreign_fence, &mut work.cbor, || false),
            Err(WorldFieldOverlayErrorV1::Execution(
                ExecutionError::ParentConflict
            ))
        ));
        drop(result);
        let mut late = CognitionJournalFrontierWorkV2 {
            cbor: cbor_work(),
            head: hash_work(),
        };
        late.head.hash_nodes_remaining -= work.head.hash_nodes_remaining + 1;
        let before = memory.used();
        let failed_late = prepare_cognition_journal_suffix_probes_v2(
            CognitionJournalFrontierRequestV2 {
                parent: &parent,
                append: &append,
                guard: &guard,
                live: &fence,
            },
            &probes,
            &mut tx,
            &mut source,
            &mut late,
            || false,
        );
        assert!(matches!(
            failed_late,
            Err(WorldFieldOverlayErrorV1::Value(
                ValueTreeError::ResourceLimited("cognition head hash nodes")
            ))
        ));
        assert!(matches!(
            tx.validate_guard(&guard, &fence),
            Err(ExecutionError::Aborted)
        ));
        assert_eq!(memory.used(), before);
    }
    assert_eq!(parent.records(), 2);
    assert_eq!(parent.last_event_digest(), Some(prefix_digest));
}
