//! Actual paid Current child reads against the indexed Cognition genesis fixture.
use super::*;
use oasis7_formal_protocol::incremental_execution::{
    ExecutionError, ExecutionParent, ExecutionTransaction, TransactionLimits,
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_runtime::{
    incremental_cognition_family::CognitionCurrentStateQualificationV1,
    incremental_cognition_json_overlay::{
        CognitionJsonPointWorkV1, CognitionJsonSubtreeChangeV1, CognitionTickOriginalsRequestV1,
        change_cognition_json_subtree_v1, read_cognition_tick_originals_v1,
    },
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_json_records::{
        JsonReadWorkV1, JsonScalarChangeWorkV1, JsonSubtreeEditV1, JsonWriteWorkV1,
    },
};

fn json_work() -> JsonReadWorkV1 {
    JsonReadWorkV1 {
        cells_remaining: 4096,
        json_nodes_remaining: 512,
        max_depth: 8,
        max_payload_bytes: 4096,
    }
}

fn request(
    current: &ReservedValue<CognitionCurrentStateQualificationV1>,
) -> CognitionTickOriginalsRequestV1<'_> {
    CognitionTickOriginalsRequestV1 {
        current,
        latest_scheduler: None,
        latest_continuations: None,
        scheduler_heap_bytes: 16 << 10,
        continuations_heap_bytes: 16 << 10,
    }
}

pub fn exercise(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    parent: &ExecutionParent,
    current: &ReservedValue<CognitionCurrentStateQualificationV1>,
) {
    let state = store
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    let values = store.value_session(physical());
    let mut writer = store.value_session(physical());
    let open_candidate = || {
        ExecutionTransaction::begin(
            ExecutionParent {
                roots: parent.roots.clone(),
                commit: parent.commit,
                authority: parent.authority,
            },
            [0x56; 32],
            &state,
            memory,
            TransactionLimits {
                max_reads: 8,
                max_writes: 2,
                max_facts: 0,
                max_pending_node_bytes: 2 << 20,
            },
        )
        .unwrap()
    };
    let live = parent.fence().unwrap();
    let mut candidate = open_candidate();
    let mut read_io = fixture::logical();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 16 << 20,
    };
    let mut overlay = WorldFieldOverlayContextV1 {
        transaction: &mut candidate,
        values: ValueReadContext {
            source: &values,
            memory,
            class: MemoryClass::Ordinary,
            io: &mut read_io,
        },
        key_work: &mut keys,
        semantic_bytes: 4096,
        record_bytes: 8192,
        take_state_error: || state.take_read_error().map(state_error),
        cancelled: || false,
    };
    let guard = overlay.transaction.guard();
    let cold = read_cognition_tick_originals_v1(
        request(current),
        &mut overlay,
        &mut json_work(),
        &guard,
        &live,
    )
    .unwrap();
    cold.validate_transaction(overlay.transaction).unwrap();
    assert_eq!(&**cold.scheduler().value(), &serde_json::json!({}));
    assert_eq!(
        &**cold.continuations().unwrap().value(),
        &serde_json::json!([null, ""])
    );
    let proof = cold.scheduler().qualification();
    drop(cold);

    let mut write_io = fixture::logical();
    let mut writer_keys = SemanticKeyBudget {
        bytes_remaining: 16 << 20,
    };
    let guard = overlay.transaction.guard();
    let staged = change_cognition_json_subtree_v1(
        CognitionJsonSubtreeChangeV1 {
            field: CognitionJsonFieldV1::SchedulerState,
            qualification: proof,
            path: &[],
            edit: JsonSubtreeEditV1::Replace {
                expected: proof.body_root(),
                after: &serde_json::Value::Null,
            },
        },
        &mut overlay,
        &mut MemberRecordWriteContext {
            sink: &mut writer,
            memory,
            io: &mut write_io,
            key_work: &mut writer_keys,
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 4096,
                payload_bytes: 4096,
                record_bytes: 8192,
            },
            cancelled: || false,
        },
        &mut CognitionJsonPointWorkV1 {
            point: JsonWriteWorkV1 {
                cells_remaining: 4096,
                json_nodes_remaining: 512,
                max_json_depth: 8,
                max_pending_node_bytes: 2 << 20,
            },
            changed: JsonScalarChangeWorkV1 {
                json: json_work(),
                paths_remaining: 128,
                max_pending_pairs: 16,
            },
        },
        &guard,
        &live,
    )
    .unwrap()
    .unwrap();
    let guard = overlay.transaction.guard();
    let latest = read_cognition_tick_originals_v1(
        CognitionTickOriginalsRequestV1 {
            latest_scheduler: Some(&staged),
            continuations_heap_bytes: 0,
            ..request(current)
        },
        &mut overlay,
        &mut json_work(),
        &guard,
        &live,
    )
    .unwrap();
    assert!(latest.scheduler().value().is_null());
    assert!(latest.continuations().is_none());
    assert_eq!(
        latest.scheduler().qualification().body_root(),
        staged.body_root()
    );

    let guard = overlay.transaction.guard();
    let stale = read_cognition_tick_originals_v1(
        request(current),
        &mut overlay,
        &mut json_work(),
        &guard,
        &live,
    );
    assert!(matches!(
        stale,
        Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(
            "effect JSON closed profile"
        )))
    ));
    assert!(matches!(
        candidate.contribute::<(), ExecutionError>(|_| panic!("stale source accepted work")),
        Err(ExecutionError::Aborted)
    ));

    let foreign = MemoryBudget::new(2 << 20, 0).unwrap();
    for case in 0..3 {
        let mut tx = open_candidate();
        let guard = tx.guard();
        let mut io = fixture::logical();
        let mut keys = SemanticKeyBudget {
            bytes_remaining: 16 << 20,
        };
        let denied = read_cognition_tick_originals_v1(
            CognitionTickOriginalsRequestV1 {
                scheduler_heap_bytes: if case == 2 { 0 } else { 16 << 10 },
                ..request(current)
            },
            &mut WorldFieldOverlayContextV1 {
                transaction: &mut tx,
                values: ValueReadContext {
                    source: &values,
                    memory: if case == 0 { &foreign } else { memory },
                    class: MemoryClass::Ordinary,
                    io: &mut io,
                },
                key_work: &mut keys,
                semantic_bytes: 4096,
                record_bytes: 8192,
                take_state_error: || state.take_read_error().map(state_error),
                cancelled: || case == 1,
            },
            &mut json_work(),
            &guard,
            &live,
        );
        assert!(match case {
            0 => matches!(
                denied,
                Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Invalid(
                    "Cognition Tick Current pool/class"
                )))
            ),
            1 => matches!(
                denied,
                Err(WorldFieldOverlayErrorV1::Value(ValueTreeError::Cancelled))
            ),
            _ => matches!(
                denied,
                Err(WorldFieldOverlayErrorV1::Value(
                    ValueTreeError::ResourceLimited("selected JSON heap")
                ))
            ),
        });
    }
    assert_eq!(foreign.used(), 0);
}
