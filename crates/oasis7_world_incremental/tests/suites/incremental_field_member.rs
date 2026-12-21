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
use oasis7_world_incremental::incremental_field_member::*;
use oasis7_world_state::types::MaterialLedgerId;

#[test]
fn original_large_key_and_ledger_payload_reopen_as_separate_authenticated_ranges() {
    exercise_original_large_key_and_ledger_payload_reopen(&[PageCompression::Raw]);
}

#[test]
fn original_large_key_and_ledger_payload_reopen_as_separate_authenticated_ranges_zstd() {
    exercise_original_large_key_and_ledger_payload_reopen(&[PageCompression::Zstd]);
}

fn exercise_original_large_key_and_ledger_payload_reopen(compressions: &[PageCompression]) {
    for &compression in compressions {
        let directory = SuiteDirectory::new("field-member");
        let path = directory.0.join("pages");
        let memory = MemoryBudget::new(96 << 20, 4 << 20).unwrap();
        let repetitions = (65 << 20) / 5 + 1;
        let length = repetitions * 5;
        let source = memory
            .reserve(length + 256, MemoryClass::Ordinary)
            .unwrap()
            .retain(MaterialLedgerId::Factory("ab甲".repeat(repetitions)));
        let MaterialLedgerId::Factory(id) = &*source else {
            unreachable!()
        };
        let (record, state_root_bytes, expected_key, expected_payload) = {
            let _output = memory.reserve(8192, MemoryClass::Ordinary).unwrap();
            // Derive both oracles from frozen wire bytes, not the member writer.
            let expected_key = large_semantic_key_oracle(length, id);
            let mut payload_hash = blake3::Hasher::new();
            payload_hash.update(b"oasis7.iws.ledger-value.v1\0");
            payload_hash.update(&[3]);
            payload_hash.update(&(length as u64).to_be_bytes());
            payload_hash.update(id.as_bytes());
            let store = IncrementalPageStore::create(&path, memory.clone(), compression).unwrap();
            let mut sink = store.value_session(physical_io());
            let record = write_member_record_v1(
                FieldDescriptor {
                    owner: FieldOwner::WorldState,
                    destination: FieldDestination::State(StateNamespaceV1::Business),
                    name: "fixture.ledger",
                    shape: FieldShape::Map,
                },
                WorldFieldRecordKindV1::Entry,
                id.as_str(),
                MemberPayloadRefV1::Ledger(&source),
                &mut MemberRecordWriteContext {
                    sink: &mut sink,
                    memory: &memory,
                    io: &mut logical_io(),
                    key_work: &mut SemanticKeyBudget {
                        bytes_remaining: 128 << 20,
                    },
                    limits: MemberRecordLimitsV1 {
                        semantic_bytes: 128 << 20,
                        payload_bytes: 128 << 20,
                        record_bytes: 192 << 20,
                    },
                    cancelled: || false,
                },
            )
            .unwrap();
            let state_root_bytes = build_provisional_business_state_root(
                &store,
                &mut sink,
                &memory,
                vec![StateWriteV1 {
                    key: record.field_key.as_bytes().to_vec(),
                    before: None,
                    after: Some(record.value_root),
                }],
            );
            (
                record,
                state_root_bytes,
                expected_key,
                payload_hash.finalize(),
            )
        };
        drop(source);
        assert_eq!(memory.used(), 0);
        exercise_reopen_across_memory_classes(
            &path,
            compression,
            &state_root_bytes,
            &record.field_key,
            &record.value_root,
            |class, memory, store, value_root, _lookup_state_key| {
                let source = store.value_session(physical_io());
                let mut io = logical_io();
                let mut reader = ValueReadContext {
                    source: &source,
                    memory,
                    class,
                    io: &mut io,
                };
                let mut key = HashOutput::new();
                let mut payload = HashOutput::new();
                let info = read_member_record_v1(
                    value_root,
                    &record.field_key,
                    &mut reader,
                    MemberRecordLimitsV1 {
                        semantic_bytes: 128 << 20,
                        payload_bytes: 128 << 20,
                        record_bytes: 192 << 20,
                    },
                    &mut key,
                    &mut payload,
                    || false,
                )
                .unwrap();
                assert_eq!(info, record.info);
                assert_eq!(info.codec, MemberPayloadCodecV1::Ledger);
                assert_eq!(key.bytes, info.semantic_bytes);
                assert_eq!(payload.bytes, info.payload_bytes);
                assert_eq!(key.hash.finalize(), expected_key);
                assert_eq!(payload.hash.finalize(), expected_payload);
            },
        );
    }
}
