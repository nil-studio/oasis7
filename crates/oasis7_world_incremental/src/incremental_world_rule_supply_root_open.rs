//! A point record scope inherited from an exact already-qualified family.
use super::*;
use crate::incremental_world_rule_parent::define_world_rule_record_open_v1;

define_world_rule_record_open_v1! {
    open_fn: open_qualified_supply_record_v1,
    owner_ty: SupplyRootKeyV1,
    family_qual_ty: SupplyFamilyQualificationV1,
    record_qual_ty: SupplyRecordQualificationV1,
    inspect_fn: inspect_supply_root_v1,
    family_pool_msg: "supply open family pool",
    roots_msg: "supply open roots",
    namespace_msg: "supply open namespace",
    root_binding_msg: "supply open root binding",
    owner_digest_msg: "supply open owner digest",
}
