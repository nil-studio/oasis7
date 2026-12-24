//! Original single-use IDs; no settlement authority or full World qualification.
use crate::{
    incremental_field_member::*,
    incremental_field_read::WorldFieldReadContextV1,
    incremental_sparse_table::{
        SparseKeyV1, SparseTableGenesisCountersV1, SparseTableLabelsV1, SparseTableSchemaV1,
        emit_genesis_entry_v1, emit_genesis_metadata_v1, read_authenticated_entry_v1,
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
pub enum WorldIdSetFieldV1 {
    CompletedLogisticsRoutes,
    SettledLogisticsTransits,
    RetiredFactories,
    SettledFactoryBuilds,
    SettledRecipeJobs,
}
#[derive(Debug, Clone, Copy)]
pub enum WorldIdSetKeyRefV1<'a> {
    Text(&'a str),
    Action(u64),
}
impl WorldIdSetFieldV1 {
    pub const ALL: [Self; 5] = [
        Self::CompletedLogisticsRoutes,
        Self::SettledLogisticsTransits,
        Self::RetiredFactories,
        Self::SettledFactoryBuilds,
        Self::SettledRecipeJobs,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::CompletedLogisticsRoutes => "completed_logistics_route_ids",
            Self::SettledLogisticsTransits => "settled_logistics_transit_ids",
            Self::RetiredFactories => "retired_factory_ids",
            Self::SettledFactoryBuilds => "settled_factory_build_ids",
            Self::SettledRecipeJobs => "settled_recipe_job_ids",
        }
    }
    fn text(self) -> bool {
        matches!(
            self,
            Self::CompletedLogisticsRoutes | Self::RetiredFactories
        )
    }
    fn check_key(self, key: WorldIdSetKeyRefV1<'_>) -> Result<(), ValueTreeError> {
        if self.text() != matches!(key, WorldIdSetKeyRefV1::Text(_)) {
            return Err(ValueTreeError::Invalid("world ID set key type"));
        }
        Ok(())
    }
}
impl SparseTableSchemaV1 for WorldIdSetFieldV1 {
    fn field_name(self) -> &'static str {
        self.name()
    }
    fn field_shape(self) -> FieldShape {
        FieldShape::Set
    }
    fn namespace(self) -> StateNamespaceV1 {
        StateNamespaceV1::Authorization
    }
    fn labels(self) -> SparseTableLabelsV1 {
        SparseTableLabelsV1 {
            registration: "world ID set registration",
            records_limit: "world ID set records",
            count_overflow: "world ID set count",
            missing_metadata: "world ID set missing metadata",
            overlay_pool: "world ID set overlay pool/class",
            writer_key: "world ID set writer key",
        }
    }
}
/// Caller admits its source and batch/index, discarding every prefix on error.
pub fn prepare_world_id_sets_genesis_v1<
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &WorldState,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    records: &mut u64,
    sink: &mut S,
) -> Result<u64, MemberRecordError> {
    let mut entries = 0u64;
    for field in WorldIdSetFieldV1::ALL {
        let descriptor = emit_genesis_metadata_v1(field, context, records, sink)?;
        macro_rules! members {
            ($values:expr, $key_ref:expr) => {
                for key in $values {
                    emit_genesis_entry_v1(
                        field,
                        descriptor,
                        $key_ref(key),
                        MemberPayloadRefV1::Unit,
                        context,
                        SparseTableGenesisCountersV1 {
                            remaining_records: records,
                            emitted_entries: &mut entries,
                        },
                        sink,
                    )?;
                }
            };
        }
        match field {
            WorldIdSetFieldV1::CompletedLogisticsRoutes => members!(
                source
                    .completed_logistics_route_ids
                    .iter()
                    .map(String::as_str),
                |k: &str| k
            ),
            WorldIdSetFieldV1::SettledLogisticsTransits => {
                members!(source.settled_logistics_transit_ids.iter(), |k: &u64| k)
            }
            WorldIdSetFieldV1::RetiredFactories => members!(
                source.retired_factory_ids.iter().map(String::as_str),
                |k: &str| k
            ),
            WorldIdSetFieldV1::SettledFactoryBuilds => {
                members!(source.settled_factory_build_ids.iter(), |k: &u64| k)
            }
            WorldIdSetFieldV1::SettledRecipeJobs => {
                members!(source.settled_recipe_job_ids.iter(), |k: &u64| k)
            }
        }
    }
    Ok(entries)
}
pub fn world_id_set_contains_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: WorldIdSetFieldV1,
    key: WorldIdSetKeyRefV1<'_>,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
) -> Result<bool, ValueTreeError> {
    let validation = field.check_key(key);
    let decode = |root: &[u8; 32],
                  encoded: &WorldFieldKeyV1,
                  bytes: u64,
                  ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>| {
        let _: [u8; 0] = ctx
            .records()
            .fixed(root, encoded, bytes, MemberPayloadCodecV1::Unit)?;
        Ok(())
    };
    let found = match key {
        WorldIdSetKeyRefV1::Text(k) => read_authenticated_entry_v1(
            field,
            SparseKeyV1::checked(k, validation),
            context,
            decode,
        )?,
        WorldIdSetKeyRefV1::Action(k) => read_authenticated_entry_v1(
            field,
            SparseKeyV1::checked(&k, validation),
            context,
            decode,
        )?,
    };
    Ok(found.is_some())
}

#[path = "incremental_world_id_sets_overlay.rs"]
mod overlay;
pub use overlay::*;
