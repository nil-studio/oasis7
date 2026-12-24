//! Original map strings, not identity/account authorization or World qualification.
use crate::{
    incremental_field_member::*,
    incremental_field_read::WorldFieldReadContextV1,
    incremental_sparse_table::{
        SparseKeyV1, SparseTableGenesisCountersV1, SparseTableLabelsV1, SparseTableSchemaV1,
        emit_genesis_entry_v1, emit_genesis_metadata_v1, read_authenticated_entry_v1,
    },
    incremental_utf8_output::read_text_value,
};
use oasis7_formal_protocol::{
    incremental_execution::ExecutionWriteV1,
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::state::WorldState;
use std::io::Write;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldTextMapFieldV1 {
    ModuleArtifactOwners,
    NodeIdentityBindings,
    NodeMainTokenAccountBindings,
}
impl WorldTextMapFieldV1 {
    pub const ALL: [Self; 3] = [
        Self::ModuleArtifactOwners,
        Self::NodeIdentityBindings,
        Self::NodeMainTokenAccountBindings,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::ModuleArtifactOwners => "module_artifact_owners",
            Self::NodeIdentityBindings => "node_identity_bindings",
            Self::NodeMainTokenAccountBindings => "node_main_token_account_bindings",
        }
    }
    pub fn namespace(self) -> StateNamespaceV1 {
        match self {
            Self::ModuleArtifactOwners => StateNamespaceV1::Business,
            _ => StateNamespaceV1::Authorization,
        }
    }
}
impl SparseTableSchemaV1 for WorldTextMapFieldV1 {
    fn field_name(self) -> &'static str {
        self.name()
    }
    fn field_shape(self) -> FieldShape {
        FieldShape::Map
    }
    fn namespace(self) -> StateNamespaceV1 {
        self.namespace()
    }
    fn labels(self) -> SparseTableLabelsV1 {
        SparseTableLabelsV1 {
            registration: "world text map registration",
            records_limit: "world text map records",
            count_overflow: "world text map count",
            missing_metadata: "world text map missing metadata",
            overlay_pool: "world text map overlay pool/class",
            writer_key: "world text map writer key",
        }
    }
}
/// Caller admits source/batch storage and discards every emitted prefix on error.
pub fn prepare_world_text_maps_genesis_v1<
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &WorldState,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    records: &mut u64,
    sink: &mut S,
) -> Result<u64, MemberRecordError> {
    let mut count = 0u64;
    for field in WorldTextMapFieldV1::ALL {
        let descriptor = emit_genesis_metadata_v1(field, context, records, sink)?;
        let values = match field {
            WorldTextMapFieldV1::ModuleArtifactOwners => &source.module_artifact_owners,
            WorldTextMapFieldV1::NodeIdentityBindings => &source.node_identity_bindings,
            WorldTextMapFieldV1::NodeMainTokenAccountBindings => {
                &source.node_main_token_account_bindings
            }
        };
        for (key, value) in values {
            emit_genesis_entry_v1(
                field,
                descriptor,
                key.as_str(),
                MemberPayloadRefV1::Text(value),
                context,
                SparseTableGenesisCountersV1 {
                    remaining_records: records,
                    emitted_entries: &mut count,
                },
                sink,
            )?;
        }
    }
    Ok(count)
}
/// Stream a fully authenticated UTF-8 member without materializing it. None is
/// absence only after field Metadata authentication; Some(0) is an empty value.
/// Retained output is caller-admitted and provisional until whole-call success.
pub fn read_world_text_map_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: WorldTextMapFieldV1,
    key: &str,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    max_payload_bytes: u64,
    output: &mut impl Write,
) -> Result<Option<u64>, ValueTreeError> {
    read_authenticated_entry_v1(
        field,
        SparseKeyV1::valid(key),
        context,
        |root, key, bytes, context| {
            read_text_value(
                root,
                key,
                &mut context.values,
                MemberReadProfileV1 {
                    codec: MemberPayloadCodecV1::Text,
                    semantic_bytes: bytes,
                    limits: MemberRecordLimitsV1 {
                        semantic_bytes: context.semantic_bytes,
                        payload_bytes: max_payload_bytes,
                        record_bytes: context.record_bytes,
                    },
                },
                output,
                "world text map UTF-8",
                &mut context.cancelled,
            )
        },
    )
}
#[path = "incremental_world_text_maps_overlay.rs"]
mod overlay;
pub use overlay::{
    WorldTextMapChangeV1, change_world_text_map_overlay_v1, read_world_text_map_overlay_v1,
};
