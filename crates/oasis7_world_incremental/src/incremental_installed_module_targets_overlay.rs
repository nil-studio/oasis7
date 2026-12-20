//! Original target contents within one transaction; no installation authority.
use super::*;
use crate::{
    incremental_expected_bytes::Compare,
    incremental_field_overlay::{
        WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1, finish_single_overlay_write,
        lookup_metadata_backed_entry, poll_combined_cancel, read_ordinary_overlay,
        resolve_with_write_cancel, validate_ordinary_write_overlay,
    },
    incremental_inventory_value_read::InventoryValueReader,
};
use oasis7_formal_protocol::incremental_execution::{
    ExecutionFence, ExecutionTransaction, PreparedGuard,
};
fn resolve<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    key: &str,
    transaction: &mut ExecutionTransaction<'_, M>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    error: &mut E,
    max_location_bytes: u64,
    output: &mut impl Write,
) -> Result<(WorldFieldKeyV1, Option<InstalledModuleTargetReadV1>), WorldFieldOverlayErrorV1> {
    let (key, bytes, root) = lookup_metadata_backed_entry(
        descriptor()?,
        "installed targets missing metadata",
        key,
        transaction,
        records,
        error,
    )?;
    let target = root
        .map(|root| {
            read_target_value(
                &root,
                &key,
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
        })
        .transpose()?;
    Ok((key, target))
}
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
    read_ordinary_overlay(
        context,
        "installed targets overlay pool/class",
        |tx, rec, err| resolve(key, tx, rec, err, max_location_bytes, output).map(|(_, t)| t),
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
    let cancelled = &mut context.cancelled;
    let error = &mut context.take_state_error;
    context.transaction.contribute(|transaction| {
        validate_ordinary_write_overlay(
            transaction,
            &context.values,
            write.memory,
            guard,
            live,
            "installed targets overlay pool/class",
        )?;
        let expected_bytes = match expected {
            Some(ModuleInstallTargetRefV1::LocationInfrastructure(s)) => s.as_bytes(),
            _ => &[],
        };
        let mut compare = Compare::new(expected_bytes);
        let (encoded, current) = resolve_with_write_cancel!(context, cancelled, write, |records| {
            resolve(
                key,
                transaction,
                &mut records,
                error,
                max_current_location_bytes,
                &mut compare,
            )?
        });
        if !expected_matches(expected, current, &compare) {
            return Err(ValueTreeError::Invalid("installed target expected value").into());
        }
        if expected == after {
            poll_combined_cancel(cancelled, &mut write.cancelled)?;
            return Ok(false);
        }
        let entry = after
            .map(|after| {
                let payload = match after {
                    ModuleInstallTargetRefV1::SelfAgent => MemberPayloadRefV1::Unit,
                    ModuleInstallTargetRefV1::LocationInfrastructure(s) => {
                        MemberPayloadRefV1::Text(s)
                    }
                };
                Ok::<_, ValueTreeError>((descriptor()?, payload))
            })
            .transpose()?;
        finish_single_overlay_write(
            transaction,
            StateNamespaceV1::Artifacts,
            key,
            entry,
            (&encoded, "installed target writer key"),
            cancelled,
            write,
        )
    })
}
