use crate::overlay_suite_support::{
    HashOutput, SuiteDirectory, build_provisional_business_state_root,
    exercise_reopen_across_memory_classes, large_semantic_key_oracle, logical_io, physical_io,
};
use oasis7_distfs_incremental::incremental_page_store::{IncrementalPageStore, PageCompression};
use oasis7_formal_protocol::{
    incremental_state::{StateNamespaceV1, StateWriteV1},
    incremental_value::ValueReadContext,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_world_incremental::{
    incremental_field_member::{
        FieldDescriptor, FieldDestination, FieldOwner, FieldShape, SemanticKeyBudget,
        WorldFieldRecordKindV1,
    },
    incremental_field_presence::*,
};

#[test]
fn metadata_and_large_outer_key_reopen_from_state_root_without_member_payloads() {
    exercise_metadata_and_large_outer_key_reopen(&[PageCompression::Raw]);
}

#[test]
fn metadata_and_large_outer_key_reopen_from_state_root_without_member_payloads_zstd() {
    exercise_metadata_and_large_outer_key_reopen(&[PageCompression::Zstd]);
}

fn exercise_metadata_and_large_outer_key_reopen(compressions: &[PageCompression]) {
    for &compression in compressions {
        let directory = SuiteDirectory::new("field-presence");
        let path = directory.0.join("pages");
        let memory = MemoryBudget::new(96 << 20, 4 << 20).unwrap();
        let repetitions = (65 << 20) / 5 + 1;
        let length = repetitions * 5;
        let source = memory
            .reserve(length + 256, MemoryClass::Ordinary)
            .unwrap()
            .retain("ab甲".repeat(repetitions));
        let id = &*source;
        let (record, metadata, state_root_bytes, expected_key) = {
            let _output = memory.reserve(8192, MemoryClass::Ordinary).unwrap();
            let expected_key = large_semantic_key_oracle(length, id);
            let store = IncrementalPageStore::create(&path, memory.clone(), compression).unwrap();
            let mut sink = store.value_session(physical_io());
            let field = FieldDescriptor {
                owner: FieldOwner::WorldState,
                destination: FieldDestination::State(StateNamespaceV1::Business),
                name: "fixture.ledgers",
                shape: FieldShape::NestedMap,
            };
            let mut quota = logical_io();
            let mut key_work = SemanticKeyBudget {
                bytes_remaining: 128 << 20,
            };
            let mut context = PresenceRecordWriteContext {
                sink: &mut sink,
                memory: &memory,
                io: &mut quota,
                key_work: &mut key_work,
                limits: PresenceRecordLimitsV1 {
                    semantic_bytes: 128 << 20,
                    record_bytes: 128 << 20,
                },
                cancelled: || false,
            };
            let metadata = write_field_metadata_v1(field, &mut context).unwrap();
            let record = write_field_group_v1(field, id.as_str(), &mut context).unwrap();
            let state_root_bytes = build_provisional_business_state_root(
                &store,
                &mut sink,
                &memory,
                vec![
                    StateWriteV1 {
                        key: metadata.field_key.as_bytes().to_vec(),
                        before: None,
                        after: Some(metadata.value_root),
                    },
                    StateWriteV1 {
                        key: record.field_key.as_bytes().to_vec(),
                        before: None,
                        after: Some(record.value_root),
                    },
                ],
            );
            (record, metadata, state_root_bytes, expected_key)
        };
        drop(source);
        assert_eq!(memory.used(), 0);
        exercise_reopen_across_memory_classes(
            &path,
            compression,
            &state_root_bytes,
            &record.field_key,
            &record.value_root,
            |class, memory, store, value_root, lookup_state_key| {
                let source = store.value_session(physical_io());
                let mut io = logical_io();
                let mut reader = ValueReadContext {
                    source: &source,
                    memory,
                    class,
                    io: &mut io,
                };
                let mut key = HashOutput::new();
                let info = read_field_presence_v1(
                    value_root,
                    &record.field_key,
                    &mut reader,
                    PresenceRecordLimitsV1 {
                        semantic_bytes: 128 << 20,
                        record_bytes: 128 << 20,
                    },
                    &mut key,
                    || false,
                )
                .unwrap();
                assert_eq!(info, record.info);
                assert_eq!(info.kind, WorldFieldRecordKindV1::Group);
                assert_eq!(key.bytes, info.semantic_bytes);
                assert_eq!(key.hash.finalize(), expected_key);
                let metadata_root = lookup_state_key(&metadata.field_key);
                let mut no_key = HashOutput::new();
                let info = read_field_presence_v1(
                    &metadata_root,
                    &metadata.field_key,
                    &mut reader,
                    PresenceRecordLimitsV1 {
                        semantic_bytes: 0,
                        record_bytes: 1024,
                    },
                    &mut no_key,
                    || false,
                )
                .unwrap();
                assert_eq!(info.kind, WorldFieldRecordKindV1::Metadata);
                assert_eq!(no_key.bytes, 0);
            },
        );
    }
}
