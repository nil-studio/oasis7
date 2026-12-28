//! A point record scope inherited from an exact already-qualified family.
use super::*;
use crate::incremental_world_rule_parent::define_world_rule_record_open_v1;

define_world_rule_record_open_v1! {
    open_fn: open_qualified_organization_record_v1,
    owner_ty: OrganizationRootKeyV1,
    family_qual_ty: OrganizationFamilyQualificationV1,
    record_qual_ty: OrganizationRecordQualificationV1,
    inspect_fn: inspect_organization_root_v1,
    family_pool_msg: "organization open family pool",
    roots_msg: "organization open roots",
    namespace_msg: "organization open namespace",
    root_binding_msg: "organization open root binding",
    owner_digest_msg: "organization open owner digest",
}
