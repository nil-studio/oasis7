//! Root-only bootstrap of both Organization owner families.
use super::*;
use crate::incremental_world_rule_parent::define_world_rule_family_v1;

#[path = "incremental_world_rule_organization_outer_key.rs"]
pub(super) mod outer_key;

define_world_rule_family_v1! {
    qualification_ty: OrganizationFamilyQualificationV1,
    readmit_fn: readmit_organization_family_ordinary_v1,
    qualify_fn: qualify_organization_family_v1,
    qualify_body_fn: qualify_organization_body_v1,
    binding_msg: "organization family root binding",
    readmit_msg: "organization family ordinary readmission",
    closure_msg: "organization family closure",
    cells_msg: "organization family cells",
    scan_msg: "organization family scan",
    owner_index: |owner| match owner {
        OrganizationRootKeyV1::Case(_) => 0,
        OrganizationRootKeyV1::Estate(_) => 1,
    },
}
