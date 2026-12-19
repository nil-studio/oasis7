//! Exact current factory-authority body selection after earlier writes in the
//! sole transaction. Parent-only body qualifications are never substituted.
use super::*;

crate::incremental_record_point_shared::define_qualified_record_selected_v1!(
    /// Authenticate the actual outer edge and qualify precisely its current body.
    /// The bounded body scan is over this selected record, never the family or H.
    #[allow(
        clippy::too_many_arguments,
        reason = "The genuine family, current overlay and continuous finite body-read budgets remain explicit."
    )]
    fn_name: open_factory_authority_body_overlay_v1,
    key_ty: FactoryAuthorityRecordKeyV1<'_>,
    family_qual_ty: FactoryAuthorityFamilyQualificationV1,
    record_qual_ty: FactoryAuthorityQualificationV1,
    qualify_fn: qualify_factory_authority_body_v1,
    key_kind: |key| key.kind(),
    validate_binding_before_phase: false,
    pool_error: "current factory authority family pool/class",
    owner_error: "factory authority current owner",
);
