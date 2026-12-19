//! Exact current agent-authority body selection after earlier writes in the
//! sole transaction. Parent-only body qualifications are never substituted.
use super::*;

crate::incremental_record_point_shared::define_qualified_record_selected_v1!(
    /// Authenticate the actual outer edge and qualify precisely its current body.
    /// The bounded body scan is over this selected record, never the family or H.
    #[expect(
        clippy::too_many_arguments,
        reason = "Family, original state, one transaction, caller-owned finite work and explicit guard/fence are independent safety controls."
    )]
    fn_name: open_agent_authority_body_overlay_v1,
    key_ty: AgentAuthorityRecordKeyV1<'_>,
    family_qual_ty: AgentAuthorityFamilyQualificationV1,
    record_qual_ty: AgentAuthorityRecordQualificationV1,
    qualify_fn: qualify_agent_authority_body_v1,
    key_kind: |key| key.kind,
    validate_binding_before_phase: true,
    pool_error: "current agent authority family pool/class",
    owner_error: "agent authority current owner",
);
