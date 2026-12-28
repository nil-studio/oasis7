//! Original authorization MapSet identities; no permission or role authority.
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
pub enum AuthorizationMembershipV1 {
    /// Only the queried Group marker is absent; complete-family qualification is separate.
    GroupAbsent,
    MemberAbsent,
    Present,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthorizationMapSetsGenesisV1 {
    pub groups: u64,
    pub members: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthorizationMapSetFieldV1 {
    DataAccessPermissions,
    ModuleReleaseRoleBindings,
}

impl AuthorizationMapSetFieldV1 {
    pub const ALL: [Self; 2] = [Self::DataAccessPermissions, Self::ModuleReleaseRoleBindings];
    pub fn name(self) -> &'static str {
        match self {
            Self::DataAccessPermissions => "data_access_permissions",
            Self::ModuleReleaseRoleBindings => "module_release_role_bindings",
        }
    }
}

impl SparseTableSchemaV1 for AuthorizationMapSetFieldV1 {
    fn field_name(self) -> &'static str {
        self.name()
    }
    fn field_shape(self) -> FieldShape {
        FieldShape::MapSet
    }
    fn namespace(self) -> StateNamespaceV1 {
        StateNamespaceV1::Authorization
    }
    fn labels(self) -> SparseTableLabelsV1 {
        SparseTableLabelsV1 {
            registration: "authorization MapSet registration",
            records_limit: "authorization MapSet records",
            count_overflow: "authorization MapSet member count",
            missing_metadata: "authorization MapSet missing metadata",
            overlay_pool: "authorization MapSet overlay pool/class",
            writer_key: "authorization MapSet member writer key",
        }
    }
}

impl GroupedSparseTableSchemaV1 for AuthorizationMapSetFieldV1 {
    type Value = AuthorizationMembershipV1;

    fn group_absent(self) -> Self::Value {
        AuthorizationMembershipV1::GroupAbsent
    }
    fn member_absent(self) -> Self::Value {
        AuthorizationMembershipV1::MemberAbsent
    }
    fn grouped_labels(self) -> GroupedSparseTableLabelsV1 {
        GroupedSparseTableLabelsV1 {
            group_count_overflow: "authorization MapSet group count",
            orphan_key: "authorization MapSet orphan key",
            expected_value: "authorization MapSet expected value",
            missing_group: "authorization MapSet missing group",
            group_writer_key: "authorization MapSet group writer key",
        }
    }
    fn decode_present<R: ValueNodeReader, C: FnMut() -> bool>(
        self,
        root: &[u8; 32],
        member: &WorldFieldKeyV1,
        semantic_bytes: u64,
        records: &mut InventoryValueReader<'_, '_, R, C>,
    ) -> Result<Self::Value, ValueTreeError> {
        let _: [u8; 0] = records.fixed(root, member, semantic_bytes, MemberPayloadCodecV1::Unit)?;
        Ok(AuthorizationMembershipV1::Present)
    }
    fn payload_of(self, value: Self::Value) -> Option<MemberPayloadRefV1<'static>> {
        (value == AuthorizationMembershipV1::Present).then_some(MemberPayloadRefV1::Unit)
    }
}

/// Caller admits source and batch storage, discarding every prefix on error.
pub fn prepare_authorization_mapsets_genesis_v1<
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &WorldState,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    records: &mut u64,
    sink: &mut S,
) -> Result<AuthorizationMapSetsGenesisV1, MemberRecordError> {
    let mut summary = AuthorizationMapSetsGenesisV1 {
        groups: 0,
        members: 0,
    };
    for kind in AuthorizationMapSetFieldV1::ALL {
        let descriptor = emit_genesis_metadata_v1(kind, context, records, sink)?;
        let groups = match kind {
            AuthorizationMapSetFieldV1::DataAccessPermissions => &source.data_access_permissions,
            AuthorizationMapSetFieldV1::ModuleReleaseRoleBindings => {
                &source.module_release_role_bindings
            }
        };
        for (subject, members) in groups {
            emit_genesis_group_v1(
                kind,
                descriptor,
                subject.as_str(),
                context,
                SparseTableGenesisCountersV1 {
                    remaining_records: records,
                    emitted_entries: &mut summary.groups,
                },
                sink,
            )?;
            for member in members {
                emit_genesis_entry_v1(
                    kind,
                    descriptor,
                    &(subject.as_str(), member.as_str()),
                    MemberPayloadRefV1::Unit,
                    context,
                    SparseTableGenesisCountersV1 {
                        remaining_records: records,
                        emitted_entries: &mut summary.members,
                    },
                    sink,
                )?;
            }
        }
    }
    Ok(summary)
}

pub fn read_authorization_membership_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    kind: AuthorizationMapSetFieldV1,
    subject: &str,
    member: &str,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
) -> Result<AuthorizationMembershipV1, ValueTreeError> {
    read_authenticated_grouped_entry_v1(kind, subject, member, context)
}

#[path = "incremental_authorization_mapsets_overlay.rs"]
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
    fn authorization_mapsets_schema_genesis_matches_direct_golden_bytes() {
        for kind in AuthorizationMapSetFieldV1::ALL {
            let desc = kind
                .descriptor()
                .expect("registered authorization mapset descriptor");
            assert_eq!(desc.name, kind.name());
            assert_eq!(desc.shape, FieldShape::MapSet);
        }

        let mut source = WorldState::default();
        source
            .data_access_permissions
            .entry("subject-1".to_string())
            .or_default()
            .insert("reader-a".to_string());
        source
            .module_release_role_bindings
            .entry("role-approver".to_string())
            .or_default()
            .insert("agent-b".to_string());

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
            let summary = prepare_authorization_mapsets_genesis_v1(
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
                AuthorizationMapSetsGenesisV1 {
                    groups: 2,
                    members: 2
                }
            );
            assert_eq!(records, 10);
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
            for (kind, group_key, member_key) in [
                (
                    AuthorizationMapSetFieldV1::DataAccessPermissions,
                    "subject-1",
                    "reader-a",
                ),
                (
                    AuthorizationMapSetFieldV1::ModuleReleaseRoleBindings,
                    "role-approver",
                    "agent-b",
                ),
            ] {
                let desc = kind.descriptor().expect("descriptor");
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
                    group_key,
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
                    &(group_key, member_key),
                    MemberPayloadRefV1::Unit,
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
        }

        assert_eq!(generic_writes.len(), 6);
        assert_eq!(generic_writes, direct_writes);
    }
}
