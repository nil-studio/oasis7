//! Original installation-target contents, never installation permission.
pub use crate::incremental_module_instance_fields::ModuleInstallTargetRefV1;
use crate::{
    incremental_field_member::*,
    incremental_field_read::WorldFieldReadContextV1,
    incremental_sparse_table::{
        SparseKeyV1, SparseTableGenesisCountersV1, SparseTableLabelsV1, SparseTableSchemaV1,
        emit_genesis_entry_v1, emit_genesis_metadata_v1, read_authenticated_entry_v1,
    },
    incremental_utf8_output::Utf8Output,
};
use oasis7_agent_api::world_action::ModuleInstallTarget;
use oasis7_formal_protocol::{
    incremental_execution::ExecutionWriteV1,
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::state::WorldState;
use std::io::Write;

/// Declarative [`SparseTableSchemaV1`] binding for `WorldState.installed_module_targets`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstalledModuleTargetsTableV1;

impl SparseTableSchemaV1 for InstalledModuleTargetsTableV1 {
    fn field_name(self) -> &'static str {
        "installed_module_targets"
    }
    fn field_shape(self) -> FieldShape {
        FieldShape::Map
    }
    fn namespace(self) -> StateNamespaceV1 {
        StateNamespaceV1::Artifacts
    }
    fn labels(self) -> SparseTableLabelsV1 {
        SparseTableLabelsV1 {
            registration: "installed targets registration",
            records_limit: "installed targets records",
            count_overflow: "installed targets count",
            missing_metadata: "installed targets missing metadata",
            overlay_pool: "installed targets overlay pool/class",
            writer_key: "installed target writer key",
        }
    }
}

/// Source and batch/index residency are caller-admitted. Discard every prefix
/// on failure; success covers only this registered field, not a whole World.
pub fn prepare_installed_module_targets_genesis_v1<
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &WorldState,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    records: &mut u64,
    sink: &mut S,
) -> Result<u64, MemberRecordError> {
    let schema = InstalledModuleTargetsTableV1;
    let descriptor = emit_genesis_metadata_v1(schema, context, records, sink)?;
    let mut count = 0u64;
    for (key, target) in &source.installed_module_targets {
        let payload = match target {
            ModuleInstallTarget::SelfAgent => MemberPayloadRefV1::Unit,
            ModuleInstallTarget::LocationInfrastructure { location_id } => {
                MemberPayloadRefV1::Text(location_id)
            }
        };
        emit_genesis_entry_v1(
            schema,
            descriptor,
            key.as_str(),
            payload,
            context,
            SparseTableGenesisCountersV1 {
                remaining_records: records,
                emitted_entries: &mut count,
            },
            sink,
        )?;
    }
    if (context.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(count)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstalledModuleTargetReadV1 {
    SelfAgent,
    LocationInfrastructure { utf8_bytes: u64 },
}
/// None is authenticated absence; SelfAgent differs from an empty location.
/// Streamed bytes remain provisional until full success and final cancellation.
/// The caller admits the query key and any retained location output.
pub fn read_installed_module_target_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    key: &str,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    max_location_bytes: u64,
    output: &mut impl Write,
) -> Result<Option<InstalledModuleTargetReadV1>, ValueTreeError> {
    read_authenticated_entry_v1(
        InstalledModuleTargetsTableV1,
        SparseKeyV1::valid(key),
        context,
        |root, key, semantic_bytes, context| {
            read_target_value(
                root,
                key,
                &mut context.values,
                MemberRecordLimitsV1 {
                    semantic_bytes: context.semantic_bytes,
                    payload_bytes: max_location_bytes,
                    record_bytes: context.record_bytes,
                },
                semantic_bytes,
                output,
                &mut context.cancelled,
            )
        },
    )
}
fn read_target_value<R: ValueNodeReader>(
    root: &[u8; 32],
    key: &WorldFieldKeyV1,
    context: &mut oasis7_formal_protocol::incremental_value::ValueReadContext<'_, R>,
    limits: MemberRecordLimitsV1,
    semantic_bytes: u64,
    output: &mut impl Write,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<InstalledModuleTargetReadV1, ValueTreeError> {
    let mut checked = Utf8Output::new(output, "installed target UTF-8");
    let result = read_member_record_v1(
        root,
        key,
        context,
        limits,
        &mut std::io::sink(),
        &mut checked,
        &mut *cancelled,
    );
    if checked.is_invalid() {
        return Err(ValueTreeError::Invalid("installed target UTF-8"));
    }
    let info = result?;
    if info.semantic_bytes != semantic_bytes {
        return Err(ValueTreeError::Invalid("installed target key length"));
    }
    let target = match info.codec {
        MemberPayloadCodecV1::Unit => InstalledModuleTargetReadV1::SelfAgent,
        MemberPayloadCodecV1::Text if checked.is_complete() => {
            InstalledModuleTargetReadV1::LocationInfrastructure {
                utf8_bytes: info.payload_bytes,
            }
        }
        MemberPayloadCodecV1::Text => {
            return Err(ValueTreeError::Invalid("installed target UTF-8"));
        }
        _ => return Err(ValueTreeError::Invalid("installed target codec")),
    };
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(target)
}
#[path = "incremental_installed_module_targets_overlay.rs"]
mod overlay;
pub use overlay::{
    InstalledModuleTargetChangeV1, change_installed_module_target_overlay_v1,
    read_installed_module_target_overlay_v1,
};
