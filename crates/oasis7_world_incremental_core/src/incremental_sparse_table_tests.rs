use super::*;
use crate::{
    incremental_field_member::{MemberRecordLimitsV1, SemanticKeyBudget},
    incremental_test_pages::{Pages, Writer, io as test_io},
    incremental_world_balances::WorldBalanceFieldV1,
    incremental_world_id_sets::WorldIdSetFieldV1,
    incremental_world_number_maps::WorldNumberMapFieldV1,
    incremental_world_text_maps::WorldTextMapFieldV1,
};
use oasis7_proto::memory_budget::MemoryBudget;

#[derive(Debug, Clone, Copy)]
struct UnregisteredSchema;
impl SparseTableSchemaV1 for UnregisteredSchema {
    fn field_name(self) -> &'static str {
        "unregistered_sparse_table_field"
    }
    fn field_shape(self) -> FieldShape {
        FieldShape::Map
    }
    fn namespace(self) -> StateNamespaceV1 {
        StateNamespaceV1::Business
    }
    fn labels(self) -> SparseTableLabelsV1 {
        SparseTableLabelsV1 {
            registration: "unregistered sparse table",
            records_limit: "unregistered records",
            count_overflow: "unregistered count",
            missing_metadata: "unregistered missing metadata",
            overlay_pool: "unregistered pool",
            writer_key: "unregistered writer key",
        }
    }
}

#[test]
fn sparse_table_descriptor_rejects_unregistered_and_matches_registered_schemas() {
    assert!(matches!(
        UnregisteredSchema.descriptor(),
        Err(ValueTreeError::Invalid("unregistered sparse table"))
    ));
    for field in WorldTextMapFieldV1::ALL {
        let desc = field.descriptor().expect("registered text map field");
        assert_eq!(desc.name, field.name());
        assert_eq!(desc.shape, FieldShape::Map);
    }
    for field in WorldIdSetFieldV1::ALL {
        let desc = field.descriptor().expect("registered id set field");
        assert_eq!(desc.name, field.name());
        assert_eq!(desc.shape, FieldShape::Set);
    }
    for field in WorldNumberMapFieldV1::ALL {
        let desc = field.descriptor().expect("registered number map field");
        assert_eq!(desc.name, field.name());
        assert_eq!(desc.shape, FieldShape::Map);
    }
    for field in WorldBalanceFieldV1::ALL {
        let desc = field.descriptor().expect("registered balance field");
        assert_eq!(desc.name, field.name());
        assert_eq!(desc.shape, FieldShape::Map);
    }
}

#[test]
fn sparse_table_genesis_matches_direct_metadata_and_member_bytes() {
    let memory = MemoryBudget::new(8 << 20, 64 << 10).expect("memory budget");
    let pages_generic = Pages::with_limit(&memory, 128);
    let pages_direct = Pages::with_limit(&memory, 128);
    let schema = WorldTextMapFieldV1::ModuleArtifactOwners;

    // 1. Emit via generic sparse-table primitives.
    let mut generic_writes: Vec<(StateNamespaceV1, Vec<u8>, Option<[u8; 32]>)> = Vec::new();
    {
        let mut writer = Writer(&pages_generic);
        let mut io = test_io();
        let mut key_work = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut ctx = MemberRecordWriteContext {
            sink: &mut writer,
            memory: &memory,
            io: &mut io,
            key_work: &mut key_work,
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 1024,
                payload_bytes: 4096,
                record_bytes: 8192,
            },
            cancelled: || false,
        };
        let mut records = 10u64;
        let mut count = 0u64;
        let mut sink = |write: ReservedValue<ExecutionWriteV1>| {
            generic_writes.push((
                write.namespace,
                write.mutation.key.clone(),
                write.mutation.after,
            ));
            Ok(())
        };
        let desc = emit_genesis_metadata_v1(schema, &mut ctx, &mut records, &mut sink)
            .expect("generic metadata emit");
        emit_genesis_entry_v1(
            schema,
            desc,
            "artifact-alpha",
            MemberPayloadRefV1::Text("owner-1"),
            &mut ctx,
            SparseTableGenesisCountersV1 {
                remaining_records: &mut records,
                emitted_entries: &mut count,
            },
            &mut sink,
        )
        .expect("generic entry emit");
        assert_eq!(count, 1);
        assert_eq!(records, 8);
    }

    // 2. Emit via direct low-level primitives for golden-byte comparison.
    let mut direct_writes: Vec<(StateNamespaceV1, Vec<u8>, Option<[u8; 32]>)> = Vec::new();
    {
        let mut writer = Writer(&pages_direct);
        let mut io = test_io();
        let mut key_work = SemanticKeyBudget {
            bytes_remaining: 1 << 20,
        };
        let mut ctx = MemberRecordWriteContext {
            sink: &mut writer,
            memory: &memory,
            io: &mut io,
            key_work: &mut key_work,
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 1024,
                payload_bytes: 4096,
                record_bytes: 8192,
            },
            cancelled: || false,
        };
        let desc = schema.descriptor().expect("descriptor");
        let metadata = write_field_metadata_v1(
            desc,
            &mut PresenceRecordWriteContext {
                sink: &mut *ctx.sink,
                memory: ctx.memory,
                io: &mut *ctx.io,
                key_work: &mut *ctx.key_work,
                limits: PresenceRecordLimitsV1 {
                    semantic_bytes: ctx.limits.semantic_bytes,
                    record_bytes: ctx.limits.record_bytes,
                },
                cancelled: &mut ctx.cancelled,
            },
        )
        .expect("direct metadata");
        let mut sink = |write: ReservedValue<ExecutionWriteV1>| {
            direct_writes.push((
                write.namespace,
                write.mutation.key.clone(),
                write.mutation.after,
            ));
            Ok(())
        };
        crate::incremental_field_write::emit(
            metadata.field_key,
            metadata.value_root,
            &mut ctx,
            &mut sink,
        )
        .expect("direct metadata emit");
        let record = write_member_record_v1(
            desc,
            WorldFieldRecordKindV1::Entry,
            "artifact-alpha",
            MemberPayloadRefV1::Text("owner-1"),
            &mut ctx,
        )
        .expect("direct entry");
        crate::incremental_field_write::emit(
            record.field_key,
            record.value_root,
            &mut ctx,
            &mut sink,
        )
        .expect("direct entry emit");
    }

    assert_eq!(generic_writes.len(), 2);
    assert_eq!(generic_writes, direct_writes);
}

#[test]
fn sparse_table_genesis_enforces_record_budget_and_cancellation() {
    let memory = MemoryBudget::new(4 << 20, 64 << 10).expect("memory budget");
    let pages = Pages::with_limit(&memory, 64);
    let schema = WorldIdSetFieldV1::RetiredFactories;
    let mut writer = Writer(&pages);
    let mut io = test_io();
    let mut key_work = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };

    // Exhausted record budget must fail before emitting metadata.
    let mut ctx = MemberRecordWriteContext {
        sink: &mut writer,
        memory: &memory,
        io: &mut io,
        key_work: &mut key_work,
        limits: MemberRecordLimitsV1 {
            semantic_bytes: 1024,
            payload_bytes: 4096,
            record_bytes: 8192,
        },
        cancelled: || false,
    };
    let mut records = 0u64;
    let err = emit_genesis_metadata_v1(schema, &mut ctx, &mut records, &mut |_| Ok(()))
        .expect_err("zero record budget must fail");
    assert!(matches!(
        err,
        MemberRecordError::Value(ValueTreeError::ResourceLimited("world ID set records"))
    ));

    // Cancelled context must fail immediately even with remaining record budget.
    let mut cancelled_ctx = MemberRecordWriteContext {
        sink: &mut writer,
        memory: &memory,
        io: &mut io,
        key_work: &mut key_work,
        limits: MemberRecordLimitsV1 {
            semantic_bytes: 1024,
            payload_bytes: 4096,
            record_bytes: 8192,
        },
        cancelled: || true,
    };
    let mut records = 5u64;
    let err = emit_genesis_metadata_v1(schema, &mut cancelled_ctx, &mut records, &mut |_| Ok(()))
        .expect_err("cancelled context must fail");
    assert!(matches!(
        err,
        MemberRecordError::Value(ValueTreeError::Cancelled)
    ));
    assert_eq!(records, 5);
}
