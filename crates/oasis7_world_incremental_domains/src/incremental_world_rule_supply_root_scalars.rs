//! Exact borrowed fixed projections; dynamic members are never replaced here.
use super::*;
use crate::incremental_container_and_closed_scalars::define_closed_scalars_change_fn_v1;

pub struct SupplyScalarChangeV1<'a> {
    pub owner: SupplyRootKeyV1<'a>,
    pub qualification: &'a ReservedValue<SupplyRecordQualificationV1>,
    pub expected: SupplyRootSourceV1<'a>,
    pub after: SupplyRootSourceV1<'a>,
    pub max_current_payload_bytes: u64,
    pub max_pending_node_bytes: usize,
}

define_closed_scalars_change_fn_v1! {
    /// Only closed scalar columns are compared/replaced. Source collections may be
    /// nonempty and remain entirely outside this operation; use member setters.
    fn change_qualified_supply_scalars_v1(
        change: SupplyScalarChangeV1,
        qual: SupplyRecordQualificationV1,
        slots: 29,
        namespace: StateNamespaceV1::Authorization,
        invalid_msg: "supply scalar expected/profile",
        utf8_msg: "supply scalar UTF-8",
    ) {
        owner: owner = |c| c.owner,
        valid_owner: |c| c.expected.matches(owner) && c.after.matches(owner),
        slot_count: owner.count(),
        slot_active: |_| true,
        current: |tx, records, error| {
            access::current(owner, change.qualification, tx, records, error)
        },
        overlay_key: |i, records| owner.relative().overlay_path(owner.spec(i).path, records),
        write_slot: |i, payload, combined| {
            owner.relative().write_path(owner.spec(i).path, payload, combined)
        },
        publish: |outer, delta, combined| access::store(owner, outer, delta, combined),
        mint: |digest, after, memory| closure::from_typed(owner, digest, after, memory),
    }
}
