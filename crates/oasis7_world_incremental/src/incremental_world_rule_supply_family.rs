//! Root-only bootstrap of both Supply owner families.
use super::*;
use crate::incremental_world_rule_parent::define_world_rule_family_v1;

#[path = "incremental_world_rule_supply_outer_key.rs"]
pub(super) mod outer_key;

define_world_rule_family_v1! {
    qualification_ty: SupplyFamilyQualificationV1,
    readmit_fn: readmit_supply_family_ordinary_v1,
    qualify_fn: qualify_supply_family_v1,
    qualify_body_fn: qualify_supply_body_v1,
    binding_msg: "supply family root binding",
    readmit_msg: "supply family ordinary readmission",
    closure_msg: "supply family closure",
    cells_msg: "supply family cells",
    scan_msg: "supply family scan",
    owner_index: |owner| match owner {
        SupplyRootKeyV1::Authorization(_) => 0,
        SupplyRootKeyV1::Batch(_) => 1,
    },
}
