//! Qualified one-column queries and edits over one shared public resolver.
use super::*;
fn invalid() -> ValueTreeError {
    ValueTreeError::Invalid("main token policy point expected/profile/binding")
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainTokenPolicyValueRefV1<'a> {
    Unit,
    U64(u64),
    U128(u128),
    Text(&'a str),
}
impl<'a> MainTokenPolicyValueRefV1<'a> {
    fn payload(self) -> MemberPayloadRefV1<'a> {
        match self {
            Self::Unit => MemberPayloadRefV1::Unit,
            Self::U64(v) => MemberPayloadRefV1::U64(v),
            Self::U128(v) => MemberPayloadRefV1::U128(v),
            Self::Text(v) => MemberPayloadRefV1::Text(v),
        }
    }
    fn validate(
        self,
        kind: MainTokenPolicyKindV1,
        cell: MainTokenPolicyCellV1,
    ) -> Result<(), ValueTreeError> {
        if cell.accepts(kind, self.payload()) {
            Ok(())
        } else {
            Err(invalid())
        }
    }
    fn text(self) -> &'a str {
        if let Self::Text(v) = self { v } else { "" }
    }
    fn matches(self, value: MainTokenPolicyValueV1) -> bool {
        match (self, value) {
            (Self::Unit, MainTokenPolicyValueV1::Unit) => true,
            (Self::U64(a), MainTokenPolicyValueV1::Unsigned(b)) => a == b,
            (Self::U128(a), MainTokenPolicyValueV1::Unsigned128(b)) => a == b,
            (Self::Text(v), MainTokenPolicyValueV1::Text { utf8_bytes }) => {
                v.len() as u64 == utf8_bytes
            }
            _ => false,
        }
    }
}
crate::incremental_record_point_shared::define_single_cell_record_point_v1!(
    key_ty: MainTokenPolicyKeyV1,
    qual_ty: MainTokenPolicyRecordQualificationV1,
    cell_ty: MainTokenPolicyCellV1,
    record_cell: MainTokenPolicyCellV1::Record,
    format_key: FORMAT,
    request_ty: MainTokenPolicyCellRequestV1,
    value_ty: MainTokenPolicyValueV1,
    value_ref_ty: MainTokenPolicyValueRefV1,
    change_ty: MainTokenPolicyCellChangeV1,
    read_fn: read_qualified_main_token_policy_cell_overlay_v1,
    change_fn: change_qualified_main_token_policy_cell_v1,
    key_kind: |key| key.kind(),
    cell_accepts: |cell, kind| cell.belongs(kind),
    write_cell: |key, cell, payload, ctx| write_cell(key.kind(), cell, payload, &mut ctx),
    write_root: |key, child, ctx| genesis::root(key, child, &mut ctx),
);
