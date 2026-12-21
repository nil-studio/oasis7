//! Physical original -> rooted Scheduler DATA row -> independent readback.
//! No FIFO/Accepted/GEN credentials are produced by this fixture.
use oasis7_agent_api::world_action::Action;
use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore, PageCompression, PageIoBudget,
    objects::{IncrementalObjectStore, ObjectIo},
};
use oasis7_formal_protocol::{
    incremental_artifacts::OriginalArtifactRefV1,
    incremental_execution::ExecutionWriteV1,
    incremental_material::OriginalObjectStreamReader,
    incremental_state::{StateDeltaV1, StateNamespaceV1, StateRootV1},
    incremental_value::{ValueNodeWriter, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_world_incremental::{
    incremental_field_member::{MemberRecordLimitsV1, MemberRecordWriteContext},
    incremental_field_read::WorldFieldReadContextV1,
    incremental_pending_action_reference::{
        PendingActionPositionV1, prepare_pending_action_references_genesis_v1,
        read_pending_action_reference_v1,
    },
    incremental_semantic_key::SemanticKeyBudget,
};
use oasis7_world_state::events::ActionEnvelope;
use std::{collections::VecDeque, sync::atomic::AtomicBool};
#[path = "support/crisis_current_pages.rs"]
mod pages;
use pages::{Pages, Writer, io};

struct Temp(std::path::PathBuf);
impl Temp {
    fn new() -> Self {
        let base = std::env::var_os("RUNNER_TEMP")
            .map(std::path::PathBuf::from)
            .and_then(|p| p.canonicalize().ok())
            .filter(|p| p.is_absolute() && p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let path = base.join(format!(
            "oasis7-pending-root-ref-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
fn object_physical() -> PageIoBudget {
    PageIoBudget {
        reads_remaining: 200_000,
        read_bytes_remaining: 64 << 20,
        writes_remaining: 200_000,
        write_bytes_remaining: 64 << 20,
    }
}
fn record_limits() -> MemberRecordLimitsV1 {
    MemberRecordLimitsV1 {
        semantic_bytes: 4096,
        payload_bytes: 4096,
        record_bytes: 1 << 20,
    }
}
fn action(id: u64) -> ActionEnvelope {
    ActionEnvelope {
        governance_authorization: None,
        committed_recipe_origin: None,
        id,
        action: Action::QueryObservation {
            agent_id: "alice".into(),
        },
    }
}

#[test]
fn scheduler_root_rows_bind_two_real_physical_originals_without_minting_fifo() {
    check_physical_rows(false, 13);
}
#[test]
fn mixed_typed_and_legacy_rows_bind_each_position_to_its_physical_original() {
    check_physical_rows(true, 13);
    check_physical_rows(true, 12);
}
fn check_physical_rows(mixed: bool, initial_cells: u64) {
    let dir = Temp::new();
    let memory = MemoryBudget::new(64 << 20, 4 << 20).unwrap();
    let page_store = IncrementalPageStore::create(
        &dir.0.join("object-pages"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let cancel = AtomicBool::new(false);
    let mut physical = object_physical();
    let mut logical = io();
    let object_store = IncrementalObjectStore::create(&page_store, &mut physical, &cancel).unwrap();
    let mut object_io = ObjectIo {
        physical: &mut physical,
        logical: &mut logical,
        class: MemoryClass::Ordinary,
        cancelled: &cancel,
    };
    let world_pages = Pages::with_limit(&memory, 8192);
    let mut world_writer = Writer(&world_pages);
    let mut second = action(21);
    second.action = Action::QueryObservation {
        agent_id: "bob".into(),
    };
    if mixed {
        second.action = Action::WorldServiceIntent {
            request: serde_json::json!({"agent_id":"bob"}),
        };
    }
    let source = VecDeque::from([action(21), second]); // same ID, distinct canonical originals
    let first_bytes = oasis7_wasm_abi::encode_canonical_cbor(&source[0]).unwrap();
    let second_bytes = oasis7_wasm_abi::encode_canonical_cbor(&source[1]).unwrap();
    assert_ne!(
        first_bytes, second_bytes,
        "the physical originals must differ"
    );
    assert_ne!(blake3::hash(&first_bytes), blake3::hash(&second_bytes));
    let mut writes: Vec<ReservedValue<ExecutionWriteV1>> = Vec::new();
    let mut io_budget = io();
    let mut key_work = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut remaining = 3;
    let mut cells = initial_cells;
    let mut prepare = |source: &_,
                       ctx: &mut _,
                       remaining: &mut _,
                       persist: &mut _,
                       sink: &mut _| {
        if mixed {
            oasis7_world_incremental::incremental_pending_action_reference::prepare_mixed_pending_action_references_genesis_v1(
                source,ctx,remaining,&mut cells,8<<20,persist,sink,
            )
        } else {
            prepare_pending_action_references_genesis_v1(source, ctx, remaining, persist, sink)
        }
    };
    let prepared = prepare(
        &source,
        &mut MemberRecordWriteContext {
            sink: &mut world_writer,
            memory: &memory,
            io: &mut io_budget,
            key_work: &mut key_work,
            limits: record_limits(),
            cancelled: || false,
        },
        &mut remaining,
        &mut |_: u64, envelope: &ActionEnvelope| {
            let bytes = oasis7_wasm_abi::encode_canonical_cbor(envelope).unwrap();
            let digest = *blake3::hash(&bytes).as_bytes();
            let mut session = object_store
                .provisional_read_write_session(&mut object_io)
                .unwrap();
            let actual = session
                .original_writer()
                .unwrap()
                .write_original(&mut bytes.as_slice(), bytes.len() as u64, digest, &memory)
                .unwrap();
            assert_eq!(actual, digest);
            let mut reread = Vec::new();
            session
                .stream_original(&digest, bytes.len() as u64, &memory, &mut reread)
                .unwrap();
            assert_eq!(reread, bytes);
            Ok(OriginalArtifactRefV1 {
                id: digest,
                byte_len: bytes.len() as u64,
            })
        },
        &mut |write| {
            writes.push(write);
            Ok(())
        },
    );
    if mixed && initial_cells < 13 {
        assert!(matches!(
            prepared,
            Err(
                oasis7_world_incremental::incremental_field_member::MemberRecordError::Value(
                    ValueTreeError::ResourceLimited("pending scalar cells")
                )
            )
        ));
        assert_eq!(writes.len(), 1, "only field metadata was emitted");
        return;
    }
    prepared.unwrap();
    assert_eq!(cells, if mixed { 0 } else { 13 });
    assert_eq!(remaining, 0);
    assert_eq!(writes.len(), 3); // metadata + 2 independent positions
    let mut mutations: Vec<_> = writes.iter().map(|x| x.mutation.clone()).collect();
    mutations.sort_by(|a, b| a.key.cmp(&b.key));
    let delta = StateDeltaV1::build(
        StateRootV1::empty(StateNamespaceV1::Scheduler).unwrap(),
        mutations,
        &world_pages,
        8 << 20,
    )
    .unwrap();
    for node in &delta.new_nodes {
        world_writer
            .put_node(
                *blake3::Hash::from_hex(&node.digest).unwrap().as_bytes(),
                memory
                    .reserve(node.bytes.len(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(node.bytes.clone()),
            )
            .unwrap();
    }
    let mut read_io = io();
    let mut read_keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let mut context = WorldFieldReadContextV1 {
        root: &delta.after,
        state: &world_pages,
        values: ValueReadContext {
            source: &world_pages,
            memory: &memory,
            class: MemoryClass::Ordinary,
            io: &mut read_io,
        },
        key_work: &mut read_keys,
        semantic_bytes: 4096,
        record_bytes: 1 << 20,
        take_state_error: || None,
        cancelled: || false,
    };
    if mixed {
        use oasis7_world_incremental::{
            incremental_field_member::{
                MemberPayloadCodecV1, WorldFieldKeyV1, read_member_record_v1,
            },
            incremental_pending_action_reference::PENDING_ACTIONS_FIELD_V1,
        };
        for (write, codec) in writes[1..].iter().zip([
            MemberPayloadCodecV1::RecordRoot,
            MemberPayloadCodecV1::FixedU64x7,
        ]) {
            let parts = WorldFieldKeyV1::from_bytes(&write.mutation.key).unwrap();
            let key =
                WorldFieldKeyV1::new(PENDING_ACTIONS_FIELD_V1, parts.kind, parts.semantic_key)
                    .unwrap();
            let info = read_member_record_v1(
                &write.mutation.after.unwrap(),
                &key,
                &mut context.values,
                record_limits(),
                &mut std::io::sink(),
                &mut std::io::sink(),
                || false,
            )
            .unwrap();
            assert_eq!(info.codec, codec);
        }
    }
    let mut rooted_ids = Vec::new();
    for ordinal in 0..2u64 {
        let row = read_pending_action_reference_v1(
            &mut context,
            PendingActionPositionV1 { era: 0, ordinal },
        )
        .unwrap()
        .unwrap();
        assert_eq!(row.action_id, 21);
        assert_eq!(row.position.ordinal, ordinal);
        rooted_ids.push(row.original.id);
        let mut physical_reader = object_store.original_reader(&mut object_io);
        let mut bytes = Vec::new();
        physical_reader
            .stream_original(&row.original.id, row.original.byte_len, &memory, &mut bytes)
            .unwrap();
        assert_eq!(blake3::hash(&bytes).as_bytes(), &row.original.id);
        assert_eq!(
            bytes,
            oasis7_wasm_abi::encode_canonical_cbor(&source[ordinal as usize]).unwrap()
        );
    }
    assert_eq!(
        rooted_ids,
        vec![
            *blake3::hash(&first_bytes).as_bytes(),
            *blake3::hash(&second_bytes).as_bytes(),
        ],
        "each ordinal resolves its own committed physical original"
    );
    assert!(
        read_pending_action_reference_v1(
            &mut context,
            PendingActionPositionV1 { era: 0, ordinal: 2 },
        )
        .unwrap()
        .is_none()
    );

    // Missing authenticated state pages must be an error, not an empty FIFO.
    for node in &delta.new_nodes {
        world_pages.remove(blake3::Hash::from_hex(&node.digest).unwrap().as_bytes());
    }
    assert!(
        read_pending_action_reference_v1(
            &mut context,
            PendingActionPositionV1 { era: 0, ordinal: 0 },
        )
        .is_err()
    );

    // Wrong namespace cannot turn an unrelated World root into Scheduler data.
    let unrelated = StateRootV1::empty(StateNamespaceV1::Business).unwrap();
    let mut wrong_io = io();
    let mut wrong_keys = SemanticKeyBudget {
        bytes_remaining: 4096,
    };
    let mut wrong = WorldFieldReadContextV1 {
        root: &unrelated,
        state: &world_pages,
        values: ValueReadContext {
            source: &world_pages,
            memory: &memory,
            class: MemoryClass::Ordinary,
            io: &mut wrong_io,
        },
        key_work: &mut wrong_keys,
        semantic_bytes: 4096,
        record_bytes: 1 << 20,
        take_state_error: || None,
        cancelled: || false,
    };
    assert!(
        read_pending_action_reference_v1(
            &mut wrong,
            PendingActionPositionV1 { era: 0, ordinal: 0 }
        )
        .is_err()
    );
}

#[test]
fn pending_original_rows_fail_closed_before_writing_unverified_reference() {
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let pages = Pages::with_limit(&memory, 1024);
    let mut writer = Writer(&pages);
    let mut io_budget = io();
    let mut key_work = SemanticKeyBudget {
        bytes_remaining: 4096,
    };
    let mut writes = Vec::new();
    let mut rows = 2;
    let error = prepare_pending_action_references_genesis_v1(
        &VecDeque::from([action(1)]),
        &mut MemberRecordWriteContext {
            sink: &mut writer,
            memory: &memory,
            io: &mut io_budget,
            key_work: &mut key_work,
            limits: record_limits(),
            cancelled: || false,
        },
        &mut rows,
        &mut |_, _| {
            Ok(OriginalArtifactRefV1 {
                id: [0; 32],
                byte_len: 1,
            })
        },
        &mut |write| {
            writes.push(write);
            Ok(())
        },
    )
    .unwrap_err();
    assert!(matches!(
        error,
        oasis7_world_incremental::incremental_field_member::MemberRecordError::Invalid(
            "pending original identity"
        )
    ));
    assert_eq!(
        writes.len(),
        1,
        "only provisional field metadata, no row receipt"
    );
    let mut io_budget = io();
    let mut key_work = SemanticKeyBudget {
        bytes_remaining: 4096,
    };
    let mut rows = 0;
    assert!(
        prepare_pending_action_references_genesis_v1(
            &VecDeque::from([action(1)]),
            &mut MemberRecordWriteContext {
                sink: &mut writer,
                memory: &memory,
                io: &mut io_budget,
                key_work: &mut key_work,
                limits: record_limits(),
                cancelled: || false,
            },
            &mut rows,
            &mut |_, _| Err(ValueTreeError::Invalid("must not be invoked")),
            &mut |_| Ok(()),
        )
        .is_err()
    );
}
