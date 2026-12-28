use super::*;
use crate::{
    incremental_delivery_cursor::DeliveryCursorTableV1,
    incremental_field_member::{MemberRecordLimitsV1, SemanticKeyBudget},
    incremental_field_presence::write_field_group_v1,
    incremental_installed_module_targets::InstalledModuleTargetsTableV1,
    incremental_test_pages::{Pages, Writer, io as test_io},
    incremental_world_balances::WorldBalanceFieldV1,
    incremental_world_id_sets::WorldIdSetFieldV1,
    incremental_world_number_maps::WorldNumberMapFieldV1,
    incremental_world_text_maps::WorldTextMapFieldV1,
    incremental_world_u64::WorldU64FieldV1,
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::state::ProductValidationDeliveryCursor;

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
    let installed_desc = InstalledModuleTargetsTableV1
        .descriptor()
        .expect("registered installed_module_targets field");
    assert_eq!(installed_desc.name, "installed_module_targets");
    assert_eq!(installed_desc.shape, FieldShape::Map);
    for field in WorldU64FieldV1::ALL {
        let desc = <WorldU64FieldV1 as SparseTableSchemaV1>::descriptor(field)
            .expect("registered world u64 field");
        assert_eq!(desc.name, field.name());
        assert_eq!(desc.shape, FieldShape::Value);
    }
    let cursor_desc = DeliveryCursorTableV1
        .descriptor()
        .expect("registered delivery cursor field");
    assert_eq!(cursor_desc.name, "product_validation_delivery_cursor");
    assert_eq!(cursor_desc.shape, FieldShape::Value);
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

#[derive(Debug, Clone, Copy)]
struct TestGroupedNonceSchema;
impl SparseTableSchemaV1 for TestGroupedNonceSchema {
    fn field_name(self) -> &'static str {
        "authenticated_collect_data_last_nonces"
    }
    fn field_shape(self) -> FieldShape {
        FieldShape::NestedMap
    }
    fn namespace(self) -> StateNamespaceV1 {
        StateNamespaceV1::Authorization
    }
    fn labels(self) -> SparseTableLabelsV1 {
        SparseTableLabelsV1 {
            registration: "test grouped registration",
            records_limit: "test grouped records",
            count_overflow: "test grouped member count",
            missing_metadata: "test grouped missing metadata",
            overlay_pool: "test grouped overlay pool/class",
            writer_key: "test grouped member writer key",
        }
    }
}
impl GroupedSparseTableSchemaV1 for TestGroupedNonceSchema {
    type Value = Option<u64>;
    fn group_absent(self) -> Self::Value {
        None
    }
    fn member_absent(self) -> Self::Value {
        None
    }
    fn grouped_labels(self) -> GroupedSparseTableLabelsV1 {
        GroupedSparseTableLabelsV1 {
            group_count_overflow: "test grouped group count",
            orphan_key: "test grouped orphan key",
            expected_value: "test grouped expected value",
            missing_group: "test grouped missing group",
            group_writer_key: "test grouped group writer key",
        }
    }
    fn decode_present<
        R: oasis7_formal_protocol::incremental_value::ValueNodeReader,
        C: FnMut() -> bool,
    >(
        self,
        root: &[u8; 32],
        member: &WorldFieldKeyV1,
        semantic_bytes: u64,
        records: &mut InventoryValueReader<'_, '_, R, C>,
    ) -> Result<Self::Value, ValueTreeError> {
        records.unsigned(root, member, semantic_bytes).map(Some)
    }
    fn payload_of(self, value: Self::Value) -> Option<MemberPayloadRefV1<'static>> {
        value.map(MemberPayloadRefV1::U64)
    }
}

#[test]
fn sparse_table_wave3_required_value_and_grouped_genesis_match_direct_golden_bytes() {
    let memory = MemoryBudget::new(16 << 20, 64 << 10).expect("memory budget");
    let pages_generic = Pages::with_limit(&memory, 256);
    let pages_direct = Pages::with_limit(&memory, 256);
    let cursor = ProductValidationDeliveryCursor {
        event_id_era: 7,
        routed_through_event_id: 42,
    };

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
        let mut records = 64u64;
        let mut sink = |write: ReservedValue<ExecutionWriteV1>| {
            generic_writes.push((
                write.namespace,
                write.mutation.key.clone(),
                write.mutation.after,
            ));
            Ok(())
        };

        for (idx, field) in WorldU64FieldV1::ALL.into_iter().enumerate() {
            emit_genesis_required_value_v1(
                field,
                MemberPayloadRefV1::U64((idx as u64) * 100 + 3),
                &mut ctx,
                &mut records,
                &mut sink,
            )
            .expect("world_u64 generic genesis");
        }
        emit_genesis_required_value_v1(
            DeliveryCursorTableV1,
            MemberPayloadRefV1::DeliveryCursor(&cursor),
            &mut ctx,
            &mut records,
            &mut sink,
        )
        .expect("delivery_cursor generic genesis");

        let installed_desc = emit_genesis_metadata_v1(
            InstalledModuleTargetsTableV1,
            &mut ctx,
            &mut records,
            &mut sink,
        )
        .expect("installed_module_targets metadata");
        let mut installed_count = 0u64;
        emit_genesis_entry_v1(
            InstalledModuleTargetsTableV1,
            installed_desc,
            "mod-inst-1",
            MemberPayloadRefV1::Text("loc-alpha"),
            &mut ctx,
            SparseTableGenesisCountersV1 {
                remaining_records: &mut records,
                emitted_entries: &mut installed_count,
            },
            &mut sink,
        )
        .expect("installed_module_targets entry");
        assert_eq!(installed_count, 1);

        let grouped_desc =
            emit_genesis_metadata_v1(TestGroupedNonceSchema, &mut ctx, &mut records, &mut sink)
                .expect("grouped metadata");
        let mut groups = 0u64;
        let mut entries = 0u64;
        emit_genesis_group_v1(
            TestGroupedNonceSchema,
            grouped_desc,
            "player-1",
            &mut ctx,
            SparseTableGenesisCountersV1 {
                remaining_records: &mut records,
                emitted_entries: &mut groups,
            },
            &mut sink,
        )
        .expect("grouped group");
        emit_genesis_entry_v1(
            TestGroupedNonceSchema,
            grouped_desc,
            &("player-1", "pk-ed25519-1"),
            MemberPayloadRefV1::U64(99),
            &mut ctx,
            SparseTableGenesisCountersV1 {
                remaining_records: &mut records,
                emitted_entries: &mut entries,
            },
            &mut sink,
        )
        .expect("grouped entry");
        assert_eq!((groups, entries), (1, 1));
        assert_eq!(records, 64 - (7 * 2 + 2 + 2 + 3));
    }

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
        let mut sink = |write: ReservedValue<ExecutionWriteV1>| {
            direct_writes.push((
                write.namespace,
                write.mutation.key.clone(),
                write.mutation.after,
            ));
            Ok(())
        };

        for (idx, field) in WorldU64FieldV1::ALL.into_iter().enumerate() {
            let desc = field.descriptor().expect("world_u64 descriptor");
            let meta = write_field_metadata_v1(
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
            .expect("direct world_u64 metadata");
            crate::incremental_field_write::emit(
                meta.field_key,
                meta.value_root,
                &mut ctx,
                &mut sink,
            )
            .expect("emit meta");
            let entry = write_member_record_v1(
                desc,
                WorldFieldRecordKindV1::Entry,
                &(),
                MemberPayloadRefV1::U64((idx as u64) * 100 + 3),
                &mut ctx,
            )
            .expect("direct world_u64 entry");
            crate::incremental_field_write::emit(
                entry.field_key,
                entry.value_root,
                &mut ctx,
                &mut sink,
            )
            .expect("emit entry");
        }

        let cursor_desc = DeliveryCursorTableV1
            .descriptor()
            .expect("cursor descriptor");
        let cursor_meta = write_field_metadata_v1(
            cursor_desc,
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
        .expect("direct cursor metadata");
        crate::incremental_field_write::emit(
            cursor_meta.field_key,
            cursor_meta.value_root,
            &mut ctx,
            &mut sink,
        )
        .expect("emit cursor meta");
        let cursor_entry = write_member_record_v1(
            cursor_desc,
            WorldFieldRecordKindV1::Entry,
            &(),
            MemberPayloadRefV1::DeliveryCursor(&cursor),
            &mut ctx,
        )
        .expect("direct cursor entry");
        crate::incremental_field_write::emit(
            cursor_entry.field_key,
            cursor_entry.value_root,
            &mut ctx,
            &mut sink,
        )
        .expect("emit cursor entry");

        let inst_desc = InstalledModuleTargetsTableV1
            .descriptor()
            .expect("installed_module_targets descriptor");
        let inst_meta = write_field_metadata_v1(
            inst_desc,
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
        .expect("direct installed_module_targets meta");
        crate::incremental_field_write::emit(
            inst_meta.field_key,
            inst_meta.value_root,
            &mut ctx,
            &mut sink,
        )
        .expect("emit installed meta");
        let inst_entry = write_member_record_v1(
            inst_desc,
            WorldFieldRecordKindV1::Entry,
            "mod-inst-1",
            MemberPayloadRefV1::Text("loc-alpha"),
            &mut ctx,
        )
        .expect("direct installed_module_targets entry");
        crate::incremental_field_write::emit(
            inst_entry.field_key,
            inst_entry.value_root,
            &mut ctx,
            &mut sink,
        )
        .expect("emit installed entry");

        let grouped_desc = TestGroupedNonceSchema
            .descriptor()
            .expect("grouped descriptor");
        let grouped_meta = write_field_metadata_v1(
            grouped_desc,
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
        .expect("direct grouped meta");
        crate::incremental_field_write::emit(
            grouped_meta.field_key,
            grouped_meta.value_root,
            &mut ctx,
            &mut sink,
        )
        .expect("emit grouped meta");
        let grouped_group = write_field_group_v1(
            grouped_desc,
            "player-1",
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
        .expect("direct grouped group");
        crate::incremental_field_write::emit(
            grouped_group.field_key,
            grouped_group.value_root,
            &mut ctx,
            &mut sink,
        )
        .expect("emit grouped group");
        let grouped_entry = write_member_record_v1(
            grouped_desc,
            WorldFieldRecordKindV1::Entry,
            &("player-1", "pk-ed25519-1"),
            MemberPayloadRefV1::U64(99),
            &mut ctx,
        )
        .expect("direct grouped entry");
        crate::incremental_field_write::emit(
            grouped_entry.field_key,
            grouped_entry.value_root,
            &mut ctx,
            &mut sink,
        )
        .expect("emit grouped entry");
    }

    assert_eq!(generic_writes.len(), 7 * 2 + 2 + 2 + 3);
    assert_eq!(generic_writes, direct_writes);
}
