//! Original target contents within one transaction; no installation authority.
use super::*;
use crate::{
    incremental_expected_bytes::Compare,
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_sparse_table::{
        SparseKeyV1, SparseOverlayMutationPlanV1, mutate_overlay_entry_v1, read_overlay_entry_v1,
    },
};
use oasis7_formal_protocol::incremental_execution::{ExecutionFence, PreparedGuard};

/// Output is provisional until whole-call success; caller admits retained bytes
/// and the original query. A read error poisons the whole shared transaction.
pub fn read_installed_module_target_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    key: &str,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    max_location_bytes: u64,
    output: &mut impl Write,
) -> Result<Option<InstalledModuleTargetReadV1>, WorldFieldOverlayErrorV1> {
    read_overlay_entry_v1(
        InstalledModuleTargetsTableV1,
        SparseKeyV1::valid(key),
        context,
        |root, key, bytes, records| {
            read_target_value(
                root,
                key,
                records.values,
                MemberRecordLimitsV1 {
                    semantic_bytes: records.semantic_bytes,
                    payload_bytes: max_location_bytes,
                    record_bytes: records.record_bytes,
                },
                bytes,
                output,
                records.cancelled,
            )
        },
    )
}
#[derive(Debug, Clone, Copy)]
pub struct InstalledModuleTargetChangeV1<'a> {
    pub key: &'a str,
    pub expected: Option<ModuleInstallTargetRefV1<'a>>,
    pub after: Option<ModuleInstallTargetRefV1<'a>>,
    pub max_current_location_bytes: u64,
}
fn expected_matches(
    expected: Option<ModuleInstallTargetRefV1<'_>>,
    current: Option<InstalledModuleTargetReadV1>,
    bytes: &Compare<'_>,
) -> bool {
    match (expected, current) {
        (None, None)
        | (
            Some(ModuleInstallTargetRefV1::SelfAgent),
            Some(InstalledModuleTargetReadV1::SelfAgent),
        ) => true,
        (
            Some(ModuleInstallTargetRefV1::LocationInfrastructure(_)),
            Some(InstalledModuleTargetReadV1::LocationInfrastructure { .. }),
        ) => bytes.is_equal(),
        _ => false,
    }
}
/// Store only the owner's final target/tombstone. Requests remain borrowed and
/// caller-admitted; this does not validate instance matching or permissions.
pub fn change_installed_module_target_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
>(
    change: InstalledModuleTargetChangeV1<'_>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<bool, WorldFieldOverlayErrorV1> {
    let InstalledModuleTargetChangeV1 {
        key,
        expected,
        after,
        max_current_location_bytes,
    } = change;
    mutate_overlay_entry_v1(
        InstalledModuleTargetsTableV1,
        SparseKeyV1::valid(key),
        context,
        write,
        guard,
        live,
        |root, key, bytes, records| {
            let expected_bytes = match expected {
                Some(ModuleInstallTargetRefV1::LocationInfrastructure(s)) => s.as_bytes(),
                _ => &[],
            };
            let mut compare = Compare::new(expected_bytes);
            let current = root
                .map(|root| {
                    read_target_value(
                        &root,
                        key,
                        records.values,
                        MemberRecordLimitsV1 {
                            semantic_bytes: records.semantic_bytes,
                            payload_bytes: max_current_location_bytes,
                            record_bytes: records.record_bytes,
                        },
                        bytes,
                        &mut compare,
                        records.cancelled,
                    )
                })
                .transpose()?;
            if !expected_matches(expected, current, &compare) {
                return Err(ValueTreeError::Invalid("installed target expected value").into());
            }
            if expected == after {
                return Ok(SparseOverlayMutationPlanV1::NoOp);
            }
            let payload = after.map(|after| match after {
                ModuleInstallTargetRefV1::SelfAgent => MemberPayloadRefV1::Unit,
                ModuleInstallTargetRefV1::LocationInfrastructure(s) => MemberPayloadRefV1::Text(s),
            });
            Ok(SparseOverlayMutationPlanV1::Write(payload))
        },
    )
}
