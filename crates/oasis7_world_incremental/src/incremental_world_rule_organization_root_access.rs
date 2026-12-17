//! Shared exact current-root resolution and publication for typed successors.
use super::*;
use crate::incremental_world_rule_parent::define_world_rule_root_access_v1;

define_world_rule_root_access_v1! {
    owner_ty: OrganizationRootKeyV1,
    record_qual_ty: OrganizationRecordQualificationV1,
    write_ref_fn: write_organization_root_reference_v1,
    pool_class_msg: "organization successor pool/class",
    requires_rules_msg: "organization successor requires rules",
    requires_record_msg: "organization successor requires record",
    root_reference_msg: "organization successor root reference",
    owner_digest_msg: "organization successor owner digest",
    root_binding_msg: "organization successor root binding",
    outer_identity_msg: "organization successor outer identity",
    validate_proof: |proof, owner, digest, root| {
        proof.validate_binding(&owner.schema(), digest, root)
    },
}
