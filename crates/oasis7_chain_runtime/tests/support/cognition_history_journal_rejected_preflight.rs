//! Rejected Journal append, unlinked frontier, and write-set limit preflight assertions.
use super::*;
use oasis7_distfs::incremental_page_store::StatePageSession;
use oasis7_formal_protocol::{
    incremental_execution::ExecutionFence,
    incremental_state::{MerkleNodeReader, StatePageWriter},
    incremental_value::ValueNodeReader,
};
use oasis7_proto::memory_budget::ReservedValue;

#[allow(clippy::too_many_arguments)]
pub(super) fn assert_rejected_append_preflight<M, R, E, C, W, D>(
    events: &[serde_json::Value; 2],
    verification_parent: &ExecutionParent,
    state: &M,
    memory: &MemoryBudget,
    view: &ReservedValue<AcceptedCognitionHistoryViewV1>,
    parent_binding: &ReservedValue<CognitionHistoryCurrentBindingV1>,
    journal: &ReservedValue<CognitionHistoryIndexQualificationV1>,
    parent: &ReservedValue<CognitionJournalAppendParentV2<'_>>,
    fence: &ExecutionFence,
    read: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    objects: &IncrementalObjectStore<'_>,
    io: &mut ObjectIo<'_>,
) where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter + ValueNodeReader,
    D: FnMut() -> bool,
{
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
        state,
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
            parent_current: parent_binding,
            parent_index: journal,
            guard: &abort_guard,
            live: fence,
        },
        &mut aborted,
        read,
        write,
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
            state,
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
            let mut records = journal_records(events);
            records[1] = records[0];
            contribute_cognition_journal_append_v1(
                CognitionJournalAppendRequestV1 {
                    records: &records,
                    parent_view: view,
                    parent_current: parent_binding,
                    parent_index: journal,
                    guard: &guard,
                    live: fence,
                },
                &mut refused,
                read,
                write,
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
                    parent_current: parent_binding,
                    parent_index: journal,
                    guard: &guard,
                    live: fence,
                },
                &mut refused,
                read,
                write,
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
}

#[allow(clippy::too_many_arguments)]
pub(super) fn assert_rejected_frontier_and_head_limits<R, E, C, W, D>(
    events: &[serde_json::Value; 2],
    verification_parent: &ExecutionParent,
    state: &StatePageSession<'_>,
    values: &R,
    memory: &MemoryBudget,
    view: &ReservedValue<AcceptedCognitionHistoryViewV1>,
    parent_binding: &ReservedValue<CognitionHistoryCurrentBindingV1>,
    journal: &ReservedValue<CognitionHistoryIndexQualificationV1>,
    parent: &ReservedValue<CognitionJournalAppendParentV2<'_>>,
    fence: &ExecutionFence,
    read: &mut WorldFieldReadContextV1<'_, StatePageSession<'_>, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    objects: &IncrementalObjectStore<'_>,
    frontier_source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
) where
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter + ValueNodeReader,
    D: FnMut() -> bool,
{
    let open_candidate = |max_writes| {
        ExecutionTransaction::begin(
            ExecutionParent {
                roots: verification_parent.roots.clone(),
                commit: verification_parent.commit,
                authority: verification_parent.authority,
            },
            [61; 32],
            state,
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
            parent_current: parent_binding,
            parent_index: journal,
            guard: &guard,
            live: fence,
        },
        &mut unlinked_tx,
        read,
        write,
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
            parent,
            append: &unlinked_append,
            guard: &guard,
            live: fence,
        },
        &mut unlinked_tx,
        frontier_source,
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
            records: &journal_records(events),
            parent_view: view,
            parent_current: parent_binding,
            parent_index: journal,
            guard: &guard,
            live: fence,
        },
        &mut limited,
        read,
        write,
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
            parent,
            append: &limited_append,
            guard: &guard,
            live: fence,
        },
        &mut limited,
        frontier_source,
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
                source: values,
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
        write,
        &guard,
        fence,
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
}
