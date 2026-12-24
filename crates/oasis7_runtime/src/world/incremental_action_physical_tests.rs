use super::incremental_action_physical::*;
use super::incremental_body::BodyMutationError;
use super::*;
use oasis7_agent_api::world_action::Action;
use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore, PageCompression, PageIoBudget,
    objects::{IncrementalObjectStore, ObjectIo},
};
use oasis7_formal_protocol::incremental_material::OriginalObjectStreamReader;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Directory(std::path::PathBuf);
impl Directory {
    fn new() -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "oasis7-action-physical-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
fn physical() -> PageIoBudget {
    PageIoBudget {
        reads_remaining: 200_000,
        read_bytes_remaining: 512 << 20,
        writes_remaining: 200_000,
        write_bytes_remaining: 512 << 20,
    }
}
fn logical() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 200_000,
        read_bytes_remaining: 512 << 20,
        write_bytes_remaining: 512 << 20,
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 1 << 20,
        max_depth: 64,
        max_map_keys: 64,
        max_key_bytes: 4096,
    }
}
fn action() -> ActionEnvelope {
    ActionEnvelope {
        governance_authorization: None,
        committed_recipe_origin: None,
        id: 11,
        action: Action::QueryObservation {
            agent_id: "alice".into(),
        },
    }
}

#[test]
fn readback_digest_stops_mid_stream_on_actual_caller_cancellation() {
    let mut polls = 0;
    let mut stop = || {
        polls += 1;
        polls >= 2
    };
    let mut digest = ReadbackDigest {
        hasher: blake3::Hasher::new(),
        bytes: 0,
        limit: 6,
        cancelled: &mut stop,
        cancelled_during_readback: false,
    };
    assert_eq!(digest.write(&[1, 2, 3]).unwrap(), 3);
    assert!(
        digest
            .write(&[4, 5, 6])
            .unwrap_err()
            .to_string()
            .contains("Action original readback cancelled")
    );
    assert!(digest.cancelled_during_readback);
    assert_eq!(digest.bytes, 3, "cancelled bytes are not hashed or counted");
    assert_eq!(
        digest.hasher.finalize().as_bytes(),
        blake3::hash(&[1, 2, 3]).as_bytes(),
        "no cancelled suffix contributes to a physical original receipt"
    );
}

#[test]
fn physical_action_original_writer_rechecks_real_object_bytes_and_readonly_cannot_write() {
    let dir = Directory::new();
    let memory = MemoryBudget::new(64 << 20, 4 << 20).unwrap();
    let pages =
        IncrementalPageStore::create(&dir.0.join("pages"), memory.clone(), PageCompression::Raw)
            .unwrap();
    let cancelled = AtomicBool::new(false);
    let mut physical = physical();
    let mut logical = logical();
    let store = IncrementalObjectStore::create(&pages, &mut physical, &cancelled).unwrap();
    let mut io = ObjectIo {
        physical: &mut physical,
        logical: &mut logical,
        class: MemoryClass::Ordinary,
        cancelled: &cancelled,
    };
    let input = action();
    let expected = oasis7_wasm_abi::encode_canonical_cbor(&input).unwrap();
    {
        let mut read_only = store.original_reader(&mut io);
        assert!(matches!(
            persist_action_original_to_physical_v1(
                &input,
                &memory,
                &mut work(),
                &mut || false,
                1024,
                &mut read_only,
            ),
            Err(BodyMutationError::Invalid(
                "Action original writable session required"
            ))
        ));
    }
    let before = memory.used();
    let reference = {
        let mut session = store.provisional_read_write_session(&mut io).unwrap();
        let current = memory.used();
        let previous_work = work().bytes_remaining;
        let mut budget = work();
        let refid = persist_action_original_to_physical_v1(
            &input,
            &memory,
            &mut budget,
            &mut || false,
            1024,
            &mut session,
        )
        .unwrap();
        assert!(budget.bytes_remaining < previous_work);
        assert_eq!(refid.original_id(), *blake3::hash(&expected).as_bytes());
        assert_eq!(refid.original_bytes(), expected.len() as u64);
        assert_eq!(
            memory.used(),
            current,
            "all transient readback charges released"
        );
        let mut output = Vec::new();
        assert_eq!(
            session
                .stream_original(
                    &refid.original_id(),
                    refid.original_bytes(),
                    &memory,
                    &mut output
                )
                .unwrap(),
            refid.original_bytes()
        );
        assert_eq!(output, expected);
        refid
    };
    assert_eq!(memory.used(), before);
    let mut reread = store.original_reader(&mut io);
    let mut output = Vec::new();
    reread
        .stream_original(
            &reference.original_id(),
            reference.original_bytes(),
            &memory,
            &mut output,
        )
        .unwrap();
    assert_eq!(output, expected);
}

#[test]
fn physical_action_original_rejects_foreign_pool_and_cancel_before_publication() {
    let dir = Directory::new();
    let memory = MemoryBudget::new(64 << 20, 4 << 20).unwrap();
    let pages =
        IncrementalPageStore::create(&dir.0.join("pages"), memory.clone(), PageCompression::Raw)
            .unwrap();
    let cancelled = AtomicBool::new(false);
    let mut physical = physical();
    let mut logical = logical();
    let store = IncrementalObjectStore::create(&pages, &mut physical, &cancelled).unwrap();
    let mut io = ObjectIo {
        physical: &mut physical,
        logical: &mut logical,
        class: MemoryClass::Ordinary,
        cancelled: &cancelled,
    };
    let mut session = store.provisional_read_write_session(&mut io).unwrap();
    let before = memory.used();
    let foreign = MemoryBudget::new(8 << 20, 0).unwrap();
    assert!(matches!(
        persist_action_original_to_physical_v1(
            &action(),
            &foreign,
            &mut work(),
            &mut || false,
            1024,
            &mut session,
        ),
        Err(BodyMutationError::Invalid(
            "Action original source pool/class"
        ))
    ));
    assert!(matches!(
        persist_action_original_to_physical_v1(
            &action(),
            &memory,
            &mut work(),
            &mut || true,
            1024,
            &mut session,
        ),
        Err(BodyMutationError::Value(
            oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
        ))
    ));
    assert!(matches!(
        persist_action_original_to_physical_v1(
            &action(),
            &memory,
            &mut work(),
            &mut || false,
            1,
            &mut session,
        ),
        Err(BodyMutationError::Execution(
            oasis7_formal_protocol::incremental_execution::ExecutionError::ResourceLimited(
                "original event bytes"
            )
        ))
    ));
    assert_eq!(memory.used(), before);
}

#[test]
fn cold_pending_action_reader_consumes_real_original_and_refuses_unpaid_sources() {
    use oasis7_formal_protocol::incremental_artifacts::OriginalArtifactRefV1;
    let dir = Directory::new();
    let memory = MemoryBudget::new(64 << 20, 4 << 20).unwrap();
    let pages =
        IncrementalPageStore::create(&dir.0.join("pages"), memory.clone(), PageCompression::Raw)
            .unwrap();
    let cancelled = AtomicBool::new(false);
    let mut physical = physical();
    let mut logical = logical();
    let store = IncrementalObjectStore::create(&pages, &mut physical, &cancelled).unwrap();
    let mut io = ObjectIo {
        physical: &mut physical,
        logical: &mut logical,
        class: MemoryClass::Ordinary,
        cancelled: &cancelled,
    };
    let input = action();
    let expected = oasis7_wasm_abi::encode_canonical_cbor(&input).unwrap();
    // The original is actually written through the existing physical writer,
    // then reloaded through a separate read-only ObjectStore session.
    let receipt = {
        let mut writer = store.provisional_read_write_session(&mut io).unwrap();
        persist_action_original_to_physical_v1(
            &input,
            &memory,
            &mut work(),
            &mut || false,
            1024,
            &mut writer,
        )
        .unwrap()
    };
    let reference = OriginalArtifactRefV1 {
        id: receipt.original_id(),
        byte_len: receipt.original_bytes(),
    };
    let before = memory.used();
    let mut reader = store.original_reader(&mut io);
    let mut read_work = work();
    let previous_work = read_work.bytes_remaining;
    let data = read_pending_action_original_data_v1(
        reference,
        &memory,
        &mut read_work,
        &mut || false,
        1024,
        &mut reader,
    )
    .unwrap();
    assert_eq!(data.original(), reference);
    assert_eq!(data.as_bytes(), expected);
    assert!(data.uses_budget(&memory));
    assert!(
        memory.used() > before,
        "raw original DATA retains its caller fee"
    );
    assert!(read_work.bytes_remaining < previous_work);
    drop(data);
    assert_eq!(memory.used(), before);

    let wrong_pool = MemoryBudget::new(4 << 20, 0).unwrap();
    assert!(matches!(
        read_pending_action_original_data_v1(
            reference,
            &wrong_pool,
            &mut work(),
            &mut || false,
            1024,
            &mut reader,
        ),
        Err(BodyMutationError::Invalid(
            "pending Action original source pool/class"
        ))
    ));
    let mut tight = work();
    tight.bytes_remaining = reference.byte_len * 2 - 1;
    assert!(matches!(
        read_pending_action_original_data_v1(
            reference,
            &memory,
            &mut tight,
            &mut || false,
            1024,
            &mut reader,
        ),
        Err(BodyMutationError::Invalid(
            "pending Action original Work allowance"
        ))
    ));
    assert_eq!(tight.bytes_remaining, reference.byte_len * 2 - 1);

    assert!(matches!(
        read_pending_action_original_data_v1(
            OriginalArtifactRefV1 {
                id: [9; 32],
                byte_len: reference.byte_len,
            },
            &memory,
            &mut work(),
            &mut || false,
            1024,
            &mut reader,
        ),
        Err(BodyMutationError::Original(_) | BodyMutationError::Invalid(_))
    ));
    assert!(matches!(
        read_pending_action_original_data_v1(
            OriginalArtifactRefV1 {
                id: reference.id,
                byte_len: reference.byte_len - 1,
            },
            &memory,
            &mut work(),
            &mut || false,
            1024,
            &mut reader,
        ),
        Err(BodyMutationError::Original(_) | BodyMutationError::Invalid(_))
    ));
    assert!(matches!(
        read_pending_action_original_data_v1(
            reference,
            &memory,
            &mut work(),
            &mut || true,
            1024,
            &mut reader,
        ),
        Err(BodyMutationError::Value(
            oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
        ))
    ));
    assert_eq!(memory.used(), before);
}

#[test]
fn real_rooted_pending_action_data_joins_scheduler_merkle_and_independent_objectstore() {
    check_rooted_pending_actions(false, None);
}
#[test]
fn real_rooted_pending_scalar_records_match_actors_and_reject_swapped_original() {
    check_rooted_pending_actions(true, None);
}
#[path = "incremental_action_fixed_physical_tests.rs"]
mod fixed;
fn check_rooted_pending_actions(mixed: bool, fixed: Option<fixed::Case>) {
    use oasis7_formal_protocol::{
        incremental_artifacts::OriginalArtifactRefV1,
        incremental_execution::ExecutionWriteV1,
        incremental_state::{
            StateDeltaV1, StateNamespaceV1, StatePageWriter, StateRootV1, StateScanBudget,
        },
        incremental_value::{ValueReadContext, ValueTreeError},
    };
    use oasis7_proto::memory_budget::ReservedValue;
    use oasis7_world_incremental::{
        incremental_field_member::{MemberRecordLimitsV1, MemberRecordWriteContext},
        incremental_field_read::WorldFieldReadContextV1,
        incremental_pending_action_reference::{
            PendingActionPositionV1, prepare_mixed_pending_action_references_genesis_v1,
            prepare_pending_action_references_genesis_v1,
        },
        incremental_semantic_key::SemanticKeyBudget,
    };
    use std::collections::VecDeque;

    let dir = Directory::new();
    let memory = MemoryBudget::new(128 << 20, 16 << 20).unwrap();
    let pages =
        IncrementalPageStore::create(&dir.0.join("pages"), memory.clone(), PageCompression::Raw)
            .unwrap();
    let stop = AtomicBool::new(false);
    let mut physical_budget = physical();
    let mut logical_budget = logical();
    let objects = IncrementalObjectStore::create(&pages, &mut physical_budget, &stop).unwrap();
    let mut object_io = ObjectIo {
        physical: &mut physical_budget,
        logical: &mut logical_budget,
        class: MemoryClass::Ordinary,
        cancelled: &stop,
    };
    let mut other = action();
    other.action = Action::QueryObservation {
        agent_id: "bob".into(),
    };
    // The third Scheduler row claims id=12 but points at the genuine
    // independently persisted original for the first action (id=11).
    let wrong_id = ActionEnvelope { id: 12, ..action() };
    let mut actions = VecDeque::from([action(), other, wrong_id]);
    if mixed {
        let grant = |points| Action::GrantMetaProgress {
            operator_agent_id: " bob ".into(),
            target_agent_id: "target".into(),
            track: "science".into(),
            points,
            achievement_id: Some("earned".into()),
        };
        actions[1].action = grant(i64::MIN);
        actions.push_back(ActionEnvelope {
            action: Action::QueryObservation {
                agent_id: "other".into(),
            },
            ..action()
        });
        actions.push_back(ActionEnvelope {
            action: Action::WorldServiceIntent {
                request: serde_json::json!({"agent_id":"legacy"}),
            },
            ..action()
        });
        actions.push_back(ActionEnvelope {
            action: grant(i64::MIN + 1),
            ..action()
        });
    }
    if let Some(case) = fixed {
        actions = case.inputs();
    }
    let fixed_expected = fixed.map(|_| {
        actions
            .iter()
            .map(|row| oasis7_wasm_abi::encode_canonical_cbor(row).unwrap())
            .collect::<Vec<_>>()
    });
    let a = oasis7_wasm_abi::encode_canonical_cbor(&actions[0]).unwrap();
    let b = oasis7_wasm_abi::encode_canonical_cbor(&actions[1]).unwrap();
    assert_ne!(a, b);
    let source_ids = [*blake3::hash(&a).as_bytes(), *blake3::hash(&b).as_bytes()];
    let mut physical_work = work();
    let mut row_io = physical();
    if mixed {
        row_io.reads_remaining = 700_000;
    }
    let mut values = pages.value_session(row_io.clone());
    let mut value_io = logical();
    let mut key_work = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut rows: Vec<ReservedValue<ExecutionWriteV1>> = Vec::new();
    let row_count = actions.len() + 1;
    let mut remaining = row_count as u64;
    let mut cells = fixed.map_or(100, |case| case.cells);
    let mut prepare = |source: &_, ctx: &mut _, rows: &mut _, persist: &mut _, emit: &mut _| {
        if mixed {
            prepare_mixed_pending_action_references_genesis_v1(
                source,
                ctx,
                rows,
                &mut cells,
                4 << 20,
                persist,
                emit,
            )
        } else {
            prepare_pending_action_references_genesis_v1(source, ctx, rows, persist, emit)
        }
    };
    let prepared = prepare(
        &actions,
        &mut MemberRecordWriteContext {
            sink: &mut values,
            memory: &memory,
            io: &mut value_io,
            key_work: &mut key_work,
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 4096,
                payload_bytes: 4096,
                record_bytes: 1 << 20,
            },
            cancelled: || false,
        },
        &mut remaining,
        &mut |ordinal, row_action| {
            let swapped;
            let action = match (fixed, ordinal) {
                (Some(case), 0) if case.swap_original => {
                    swapped = case.swapped_first();
                    &swapped
                }
                (None, 2 | 3) => &actions[0], // distinct business ID or same-ID swapped actor
                (None, 5) => &actions[1],     // same actor and ID, distinct signed payload
                _ => row_action,
            };
            let mut writer = objects
                .provisional_read_write_session(&mut object_io)
                .unwrap();
            let received = persist_action_original_to_physical_v1(
                action,
                &memory,
                &mut physical_work,
                &mut || false,
                1024,
                &mut writer,
            )
            .map_err(|_| ValueTreeError::Invalid("test physical Action original"))?;
            Ok(OriginalArtifactRefV1 {
                id: received.original_id(),
                byte_len: received.original_bytes(),
            })
        },
        &mut |row| {
            assert_eq!(row.namespace, StateNamespaceV1::Scheduler);
            rows.push(row);
            Ok(())
        },
    );
    if fixed.is_some_and(|case| case.cells + 1 == case.complete_cells()) {
        use oasis7_world_incremental::incremental_field_member::MemberRecordError;
        assert!(matches!(
            prepared,
            Err(MemberRecordError::Value(ValueTreeError::ResourceLimited(
                "pending scalar cells"
            )))
        ));
        assert_eq!(
            rows.len(),
            actions.len(),
            "only metadata and the complete prefix were emitted"
        );
        assert_eq!((remaining, cells), (0, 0));
        return;
    }
    prepared.unwrap();
    if fixed.is_some() {
        assert_eq!(cells, 0);
    }
    let absent = actions.len() as u64;
    let expected = [a.as_slice(), b.as_slice()];
    drop(actions);
    assert_eq!(remaining, 0);
    assert_eq!(rows.len(), row_count);
    let mut mutations: Vec<_> = rows.iter().map(|r| r.mutation.clone()).collect();
    mutations.sort_by(|a, b| a.key.cmp(&b.key));
    let state = pages
        .state_session(physical(), MemoryClass::Ordinary)
        .unwrap();
    // StatePageWriter accepts only a caller-paid delta; the candidate's
    // physical publication must retain this Ordinary fee until the write.
    let delta_fee = memory.reserve(4 << 20, MemoryClass::Ordinary).unwrap();
    let delta = delta_fee.retain(
        StateDeltaV1::build(
            StateRootV1::empty(StateNamespaceV1::Scheduler).unwrap(),
            mutations,
            &state,
            8 << 20,
        )
        .unwrap(),
    );
    values.put_state_pages(&delta, &memory).unwrap();

    let row_cost = fixed.map(|_| {
        let remaining = values.remaining_io().unwrap();
        (
            row_io.reads_remaining - remaining.reads_remaining,
            row_io.read_bytes_remaining - remaining.read_bytes_remaining,
        )
    });
    if fixed.is_some() {
        row_io.reads_remaining = 800_000;
    }
    let state = pages
        .state_session(row_io.clone(), MemoryClass::Ordinary)
        .unwrap();
    let values = pages.value_session(physical());
    let mut state_io = logical();
    let mut state_work = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut ctx = WorldFieldReadContextV1 {
        root: &delta.after,
        state: &state,
        values: ValueReadContext {
            source: &values,
            memory: &memory,
            class: MemoryClass::Ordinary,
            io: &mut state_io,
        },
        key_work: &mut state_work,
        semantic_bytes: 4096,
        record_bytes: 1 << 20,
        take_state_error: || {
            state.take_read_error().map(|error| {
                use oasis7_distfs_incremental::incremental_page_store::PageStoreError as Page;
                match error {
                    Page::ResourceLimited(s) => ValueTreeError::ResourceLimited(s),
                    Page::Memory(e) => ValueTreeError::Memory(e),
                    Page::Io(e) => ValueTreeError::Io(e),
                    Page::Cancelled => ValueTreeError::Cancelled,
                    _ => ValueTreeError::Invalid("physical pending Scheduler page"),
                }
            })
        },
        cancelled: || false,
    };
    let mut readonly = objects.original_reader(&mut object_io);
    let before = memory.used();
    if let (Some(case), Some(expected), Some((row_reads, row_bytes))) =
        (fixed, fixed_expected, row_cost)
    {
        case.verify(&expected, &memory, |ordinal, scan, heap, mut cancel| {
            read_rooted_pending_action_record_data_v1(
                &mut ctx,
                PendingActionPositionV1 { era: 0, ordinal },
                scan,
                heap,
                &mut work(),
                &mut cancel,
                1024,
                &mut readonly,
            )
        });
        ctx.values.io.nodes_remaining = 0;
        let mut scan = StateScanBudget {
            nodes_remaining: 200_000,
            read_bytes_remaining: 512 << 20,
            leaves_remaining: 200,
        };
        assert!(matches!(
            read_rooted_pending_action_record_data_v1(
                &mut ctx,
                PendingActionPositionV1 { era: 0, ordinal: 0 },
                &mut scan,
                32 << 10,
                &mut work(),
                &mut || false,
                1024,
                &mut readonly,
            ),
            Err(BodyMutationError::Value(ValueTreeError::ResourceLimited(
                "node/IO allowance"
            )))
        ));
        let remaining = state.remaining_io().unwrap();
        let reads = row_io.reads_remaining - remaining.reads_remaining;
        let bytes = row_io.read_bytes_remaining - remaining.read_bytes_remaining;
        println!(
            "typed fixture physical reads: writer={row_reads}/{row_bytes} bytes, cold state={reads}/{bytes} bytes"
        );
        return;
    }
    let mut read_work = work();
    for ordinal in 0..2 {
        let result = read_rooted_pending_action_original_data_v1(
            &mut ctx,
            PendingActionPositionV1 { era: 0, ordinal },
            &mut read_work,
            &mut || false,
            1024,
            &mut readonly,
        )
        .unwrap()
        .unwrap();
        assert_eq!(result.reference().action_id, 11);
        assert_eq!(result.reference().position.ordinal, ordinal);
        assert_eq!(result.reference().original.id, source_ids[ordinal as usize]);
        assert_eq!(result.as_bytes(), expected[ordinal as usize]);
        assert!(result.uses_budget(&memory));
        assert!(memory.used() > before);
        drop(result);
        assert_eq!(memory.used(), before);
    }
    assert!(read_work.bytes_remaining < work().bytes_remaining);
    assert!(matches!(
        read_rooted_pending_action_original_data_v1(
            &mut ctx,
            PendingActionPositionV1 { era: 0, ordinal: 2 },
            &mut read_work,
            &mut || false,
            1024,
            &mut readonly,
        ),
        Err(BodyMutationError::Invalid(
            "rooted pending Action business ID mismatch"
        ))
    ));
    // Exactly the physical byte allowance leaves no Work for the envelope.
    let mut physical_only = work();
    physical_only.bytes_remaining = 2 * a.len() as u64;
    assert!(matches!(
        read_rooted_pending_action_original_data_v1(
            &mut ctx,
            PendingActionPositionV1 { era: 0, ordinal: 0 },
            &mut physical_only,
            &mut || false,
            1024,
            &mut readonly,
        ),
        Err(BodyMutationError::Invalid(_) | BodyMutationError::Execution(_))
    ));
    assert_eq!(physical_only.bytes_remaining, 0);
    assert_eq!(memory.used(), before);

    assert!(
        read_rooted_pending_action_original_data_v1(
            &mut ctx,
            PendingActionPositionV1 {
                era: 0,
                ordinal: absent
            },
            &mut read_work,
            &mut || false,
            1024,
            &mut readonly,
        )
        .unwrap()
        .is_none()
    );
    assert!(
        matches!(
            read_rooted_pending_action_original_data_v1(
                &mut ctx,
                PendingActionPositionV1 { era: 0, ordinal: 0 },
                &mut work(),
                &mut || false,
                1,
                &mut readonly,
            ),
            Err(BodyMutationError::Invalid(
                "pending Action original length bound"
            ))
        ),
        "a rooted locator cannot override original Work/length admission"
    );
    assert!(
        matches!(
            read_rooted_pending_action_original_data_v1(
                &mut ctx,
                PendingActionPositionV1 { era: 0, ordinal: 0 },
                &mut work(),
                &mut || true,
                1024,
                &mut readonly,
            ),
            Err(BodyMutationError::Value(
                oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
            ))
        ),
        "cancellation must not return a rooted original DATA value"
    );
    if mixed {
        use oasis7_formal_protocol::incremental_execution::ExecutionError;
        let mut scan = StateScanBudget {
            nodes_remaining: 200_000,
            read_bytes_remaining: 512 << 20,
            leaves_remaining: 200,
        };
        let mut recover = |ordinal, heap, work: &mut CanonicalCborWorkV1| {
            read_rooted_pending_action_record_data_v1(
                &mut ctx,
                PendingActionPositionV1 { era: 0, ordinal },
                &mut scan,
                heap,
                work,
                &mut || false,
                1024,
                &mut readonly,
            )
        };
        for (ordinal, actor) in ["alice", " bob "].into_iter().enumerate() {
            let before_work = read_work.bytes_remaining;
            let recovered = recover(ordinal as u64, 32 << 10, &mut read_work)
                .unwrap()
                .unwrap();
            assert_eq!(recovered.original().as_bytes(), expected[ordinal]);
            assert_eq!(recovered.actor_id(), Some(actor));
            assert_eq!(recovered.envelope().unwrap().id, 11);
            assert!(memory.used() >= before + 3 * (32 << 10));
            drop(recovered);
            if ordinal == 0 {
                let mut short = work();
                short.bytes_remaining = before_work - read_work.bytes_remaining - 1;
                assert!(matches!(
                    recover(0, 32 << 10, &mut short),
                    Err(BodyMutationError::Execution(
                        ExecutionError::ResourceLimited("encoded bytes")
                    ))
                ));
            }
            assert_eq!(memory.used(), before);
        }
        for ordinal in [3, 5] {
            assert!(matches!(
                recover(ordinal, 32 << 10, &mut read_work),
                Err(BodyMutationError::Invalid(
                    "rooted pending Action canonical mismatch"
                ))
            ));
        }
        let legacy = recover(4, 0, &mut read_work).unwrap().unwrap();
        assert!(legacy.envelope().is_none());
        assert!(legacy.actor_id().is_none());
        assert_eq!(legacy.original().reference().action_id, 11);
        drop(legacy);
        assert!(matches!(
            recover(0, 1, &mut read_work),
            Err(BodyMutationError::Value(_)
                | BodyMutationError::Invalid(_)
                | BodyMutationError::Execution(_))
        ));
        assert!(recover(absent, 0, &mut read_work).unwrap().is_none());
        let mut polls = 0;
        let mut untouched = work();
        assert!(matches!(
            read_rooted_pending_action_record_data_v1(
                &mut ctx,
                PendingActionPositionV1 { era: 0, ordinal: 0 },
                &mut scan,
                32 << 10,
                &mut untouched,
                &mut || {
                    polls += 1;
                    polls == 10
                },
                1024,
                &mut readonly,
            ),
            Err(BodyMutationError::Value(ValueTreeError::Cancelled))
        ));
        assert_eq!(untouched.bytes_remaining, work().bytes_remaining);
    }
    assert_eq!(memory.used(), before);
}
