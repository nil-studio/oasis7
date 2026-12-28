//! Original player/public-key nonces; no signature or replay authorization.
use crate::{
    incremental_field_member::*,
    incremental_field_read::WorldFieldReadContextV1,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_sparse_table::{
        GroupedSparseTableLabelsV1, GroupedSparseTableSchemaV1, SparseTableGenesisCountersV1,
        SparseTableLabelsV1, SparseTableSchemaV1, emit_genesis_entry_v1, emit_genesis_group_v1,
        emit_genesis_metadata_v1, read_authenticated_grouped_entry_v1,
    },
};
use oasis7_formal_protocol::{
    incremental_execution::ExecutionWriteV1,
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::state::WorldState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthenticatedNonceV1 {
    /// This query's Group marker is absent; sibling members are not scanned.
    /// Authorization requires a separately qualified complete field family.
    PlayerAbsent,
    KeyAbsent,
    Value(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthenticatedNonceGenesisV1 {
    pub players: u64,
    pub keys: u64,
}

/// Declarative [`SparseTableSchemaV1`] binding for `WorldState.authenticated_collect_data_last_nonces`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthenticatedNoncesTableV1;

impl SparseTableSchemaV1 for AuthenticatedNoncesTableV1 {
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
            registration: "authenticated nonce registration",
            records_limit: "authenticated nonce records",
            count_overflow: "authenticated nonce key count",
            missing_metadata: "authenticated nonce missing metadata",
            overlay_pool: "authenticated nonce overlay pool/class",
            writer_key: "authenticated nonce member writer key",
        }
    }
}

impl GroupedSparseTableSchemaV1 for AuthenticatedNoncesTableV1 {
    type Value = AuthenticatedNonceV1;

    fn group_absent(self) -> Self::Value {
        AuthenticatedNonceV1::PlayerAbsent
    }
    fn member_absent(self) -> Self::Value {
        AuthenticatedNonceV1::KeyAbsent
    }
    fn grouped_labels(self) -> GroupedSparseTableLabelsV1 {
        GroupedSparseTableLabelsV1 {
            group_count_overflow: "authenticated nonce player count",
            orphan_key: "authenticated nonce orphan key",
            expected_value: "authenticated nonce expected value",
            missing_group: "authenticated nonce missing player",
            group_writer_key: "authenticated nonce group writer key",
        }
    }
    fn decode_present<R: ValueNodeReader, C: FnMut() -> bool>(
        self,
        root: &[u8; 32],
        member: &WorldFieldKeyV1,
        semantic_bytes: u64,
        records: &mut InventoryValueReader<'_, '_, R, C>,
    ) -> Result<Self::Value, ValueTreeError> {
        records
            .unsigned(root, member, semantic_bytes)
            .map(AuthenticatedNonceV1::Value)
    }
    fn payload_of(self, value: Self::Value) -> Option<MemberPayloadRefV1<'static>> {
        match value {
            AuthenticatedNonceV1::Value(v) => Some(MemberPayloadRefV1::U64(v)),
            _ => None,
        }
    }
}

/// Caller admits source and batch storage, discarding every prefix on error.
pub fn prepare_authenticated_nonces_genesis_v1<
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &WorldState,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    records: &mut u64,
    sink: &mut S,
) -> Result<AuthenticatedNonceGenesisV1, MemberRecordError> {
    let schema = AuthenticatedNoncesTableV1;
    let descriptor = emit_genesis_metadata_v1(schema, context, records, sink)?;
    let mut summary = AuthenticatedNonceGenesisV1 {
        players: 0,
        keys: 0,
    };
    for (player, nonces) in &source.authenticated_collect_data_last_nonces {
        emit_genesis_group_v1(
            schema,
            descriptor,
            player.as_str(),
            context,
            SparseTableGenesisCountersV1 {
                remaining_records: records,
                emitted_entries: &mut summary.players,
            },
            sink,
        )?;
        for (public_key, nonce) in nonces {
            emit_genesis_entry_v1(
                schema,
                descriptor,
                &(player.as_str(), public_key.as_str()),
                MemberPayloadRefV1::U64(*nonce),
                context,
                SparseTableGenesisCountersV1 {
                    remaining_records: records,
                    emitted_entries: &mut summary.keys,
                },
                sink,
            )?;
        }
    }
    Ok(summary)
}

pub fn read_authenticated_nonce_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    player: &str,
    public_key: &str,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
) -> Result<AuthenticatedNonceV1, ValueTreeError> {
    read_authenticated_grouped_entry_v1(AuthenticatedNoncesTableV1, player, public_key, context)
}

#[path = "incremental_authenticated_nonces_overlay.rs"]
mod overlay;
pub use overlay::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::incremental_field_presence::{
        PresenceRecordLimitsV1, PresenceRecordWriteContext, write_field_group_v1,
        write_field_metadata_v1,
    };
    use oasis7_formal_protocol::incremental_value::ValueIoBudget;
    use oasis7_proto::memory_budget::MemoryBudget;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct MapSink(BTreeMap<[u8; 32], Vec<u8>>);
    impl ValueNodeWriter for MapSink {
        fn put_node(
            &mut self,
            id: [u8; 32],
            bytes: ReservedValue<Vec<u8>>,
        ) -> Result<(), ValueTreeError> {
            self.0.insert(id, (*bytes).clone());
            Ok(())
        }
    }

    #[test]
    fn authenticated_nonces_schema_genesis_matches_direct_golden_bytes() {
        let desc = AuthenticatedNoncesTableV1
            .descriptor()
            .expect("registered authenticated nonces descriptor");
        assert_eq!(desc.name, "authenticated_collect_data_last_nonces");
        assert_eq!(desc.shape, FieldShape::NestedMap);

        let mut source = WorldState::default();
        source
            .authenticated_collect_data_last_nonces
            .entry("player-alpha".to_string())
            .or_default()
            .insert("pk-1".to_string(), 77);

        let memory = MemoryBudget::new(4 << 20, 64 << 10).expect("memory budget");
        let mut generic_writes = Vec::new();
        {
            let mut writer = MapSink::default();
            let mut io = ValueIoBudget {
                nodes_remaining: 100_000,
                read_bytes_remaining: 4 << 20,
                write_bytes_remaining: 4 << 20,
            };
            let mut key_work = SemanticKeyBudget {
                bytes_remaining: 64 << 10,
            };
            let mut ctx = MemberRecordWriteContext {
                sink: &mut writer,
                memory: &memory,
                io: &mut io,
                key_work: &mut key_work,
                limits: MemberRecordLimitsV1 {
                    semantic_bytes: 1024,
                    payload_bytes: 64,
                    record_bytes: 4096,
                },
                cancelled: || false,
            };
            let mut records = 16u64;
            let summary = prepare_authenticated_nonces_genesis_v1(
                &source,
                &mut ctx,
                &mut records,
                &mut |write| {
                    generic_writes.push((
                        write.namespace,
                        write.mutation.key.clone(),
                        write.mutation.after,
                    ));
                    Ok(())
                },
            )
            .expect("generic genesis");
            assert_eq!(
                summary,
                AuthenticatedNonceGenesisV1 {
                    players: 1,
                    keys: 1
                }
            );
            assert_eq!(records, 13);
        }

        let mut direct_writes = Vec::new();
        {
            let mut writer = MapSink::default();
            let mut io = ValueIoBudget {
                nodes_remaining: 100_000,
                read_bytes_remaining: 4 << 20,
                write_bytes_remaining: 4 << 20,
            };
            let mut key_work = SemanticKeyBudget {
                bytes_remaining: 64 << 10,
            };
            let mut ctx = MemberRecordWriteContext {
                sink: &mut writer,
                memory: &memory,
                io: &mut io,
                key_work: &mut key_work,
                limits: MemberRecordLimitsV1 {
                    semantic_bytes: 1024,
                    payload_bytes: 64,
                    record_bytes: 4096,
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
            .expect("direct metadata");
            crate::incremental_field_write::emit(
                meta.field_key,
                meta.value_root,
                &mut ctx,
                &mut sink,
            )
            .expect("emit meta");
            let group = write_field_group_v1(
                desc,
                "player-alpha",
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
            .expect("direct group");
            crate::incremental_field_write::emit(
                group.field_key,
                group.value_root,
                &mut ctx,
                &mut sink,
            )
            .expect("emit group");
            let entry = write_member_record_v1(
                desc,
                WorldFieldRecordKindV1::Entry,
                &("player-alpha", "pk-1"),
                MemberPayloadRefV1::U64(77),
                &mut ctx,
            )
            .expect("direct entry");
            crate::incremental_field_write::emit(
                entry.field_key,
                entry.value_root,
                &mut ctx,
                &mut sink,
            )
            .expect("emit entry");
        }

        assert_eq!(generic_writes.len(), 3);
        assert_eq!(generic_writes, direct_writes);
    }
}
