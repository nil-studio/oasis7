//! Exact borrowed fixed projections; dynamic members are never replaced here.
use super::*;
pub(super) use crate::incremental_container_and_closed_scalars::closed_scalar_equal_v1 as equal;
use crate::{
    incremental_container_and_closed_scalars::{
        define_closed_scalars_change_fn_v1, verify_expected_closed_scalar_v1,
    },
    incremental_inventory_value_read::InventoryValueReader,
    incremental_world_field_key::WorldFieldKeyV1,
};

pub(super) fn expected<R: ValueNodeReader, C: FnMut() -> bool>(
    payload: MemberPayloadRefV1<'_>,
    value: &[u8; 32],
    key: &(WorldFieldKeyV1, u64),
    records: &mut InventoryValueReader<'_, '_, R, C>,
    max: u64,
) -> Result<(), ValueTreeError> {
    verify_expected_closed_scalar_v1(
        payload,
        value,
        key,
        records,
        max,
        "diplomacy scalar expected/profile",
        "diplomacy scalar UTF-8",
    )
}

pub struct DiplomacyScalarsChangeV1<'a> {
    pub id: &'a str,
    pub qualification: &'a ReservedValue<DiplomacyRecordQualificationV1>,
    pub expected: DiplomacySourceV1<'a>,
    pub after: DiplomacySourceV1<'a>,
    pub max_current_payload_bytes: u64,
    pub max_pending_node_bytes: usize,
}

define_closed_scalars_change_fn_v1! {
    /// Full expected projection: this operation streams every closed scalar (O(S)).
    /// Use change_qualified_diplomacy_scalar_v1 for ordinary point edits.
    /// Only closed scalar columns are compared/replaced. Source collections may be
    /// nonempty and remain entirely outside this operation; use member setters.
    fn change_qualified_diplomacy_scalars_v1(
        change: DiplomacyScalarsChangeV1,
        qual: DiplomacyRecordQualificationV1,
        slots: 32,
        namespace: StateNamespaceV1::Business,
        invalid_msg: "diplomacy scalar expected/profile",
        utf8_msg: "diplomacy scalar UTF-8",
    ) {
        owner: field = |c| c.expected.field(),
        valid_owner: |c| c.after.field() == field,
        slot_count: profile::specs(field).len(),
        slot_active: |i| !profile::specs(field)[i].dynamic,
        current: |tx, records, error| {
            access::current(field, change.id, change.qualification, tx, records, error)
        },
        overlay_key: |i, records| profile::specs(field)[i].path.overlay(field, records),
        write_slot: |i, payload, combined| {
            profile::specs(field)[i].path.write(field, payload, combined)
        },
        publish: |outer, delta, combined| access::publish(field, change.id, outer, delta, combined),
        mint: |digest, after, memory| access::mint(field, digest, after, memory, MemoryClass::Ordinary),
    }
}
