//! Shared exact current-root resolution and publication for typed successors.
use super::*;
use crate::incremental_world_rule_parent::define_world_rule_root_access_v1;

define_world_rule_root_access_v1! {
    owner_ty: SupplyRootKeyV1,
    record_qual_ty: SupplyRecordQualificationV1,
    write_ref_fn: write_supply_root_reference_v1,
    pool_class_msg: "supply successor pool/class",
    requires_rules_msg: "supply successor requires rules",
    requires_record_msg: "supply successor requires record",
    root_reference_msg: "supply successor root reference",
    owner_digest_msg: "supply successor owner digest",
    root_binding_msg: "supply successor root binding",
    outer_identity_msg: "supply successor outer identity",
    validate_proof: |proof, owner, digest, root| proof.validate_binding(owner, digest, root),
}
