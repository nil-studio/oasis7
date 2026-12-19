//! Qualified one-column edits. Optional module IDs include their presence flag.
//! Allowlist structural changes use a separate operation; members are point-editable.
use super::*;
fn invalid() -> ValueTreeError {
    ValueTreeError::Invalid("factory_authority point column/expected/binding")
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactoryAuthorityCellValueRefV1<'a> {
    Text(&'a str),
    U64(u64),
    I64(i64),
    Bool(bool),
}
impl<'a> FactoryAuthorityCellValueRefV1<'a> {
    fn payload(self) -> MemberPayloadRefV1<'a> {
        match self {
            Self::Text(v) => MemberPayloadRefV1::Text(v),
            Self::U64(v) => MemberPayloadRefV1::U64(v),
            Self::I64(v) => MemberPayloadRefV1::I64(v),
            Self::Bool(v) => MemberPayloadRefV1::Bool(v),
        }
    }
    fn validate(
        self,
        kind: FactoryAuthorityRecordKindV1,
        cell: FactoryAuthorityCellV1,
    ) -> Result<(), ValueTreeError> {
        let valid = cell.accepts(kind)
            && match self {
                Self::Text(_) => cell.codec() == MemberPayloadCodecV1::Text,
                Self::U64(v) => {
                    cell.codec() == MemberPayloadCodecV1::U64 && v <= cell.integer_max()
                }
                Self::I64(_) => cell.codec() == MemberPayloadCodecV1::I64,
                Self::Bool(_) => cell.codec() == MemberPayloadCodecV1::Bool,
            };
        if valid { Ok(()) } else { Err(invalid()) }
    }
    fn text(self) -> &'a str {
        match self {
            Self::Text(v) => v,
            _ => "",
        }
    }
    fn matches(self, value: FactoryAuthorityValueV1) -> bool {
        match (self, value) {
            (Self::Text(v), FactoryAuthorityValueV1::Text { utf8_bytes }) => {
                v.len() as u64 == utf8_bytes
            }
            (Self::U64(a), FactoryAuthorityValueV1::Unsigned(b)) => a == b,
            (Self::I64(a), FactoryAuthorityValueV1::Signed(b)) => a == b,
            (Self::Bool(a), FactoryAuthorityValueV1::Bool(b)) => a == b,
            _ => false,
        }
    }
}
crate::incremental_record_point_shared::define_pair_cell_record_point_v1!(
    key_ty: FactoryAuthorityRecordKeyV1,
    qual_ty: FactoryAuthorityQualificationV1,
    cell_ty: FactoryAuthorityCellV1,
    request_ty: FactoryAuthorityCellRequestV1,
    value_ref_ty: FactoryAuthorityCellValueRefV1,
    change_ty: FactoryAuthorityCellChangeV1,
    record_cell: FactoryAuthorityCellV1::Record,
    optional_cell: FactoryAuthorityCellV1::SourceModuleId,
    format_key: genesis::FORMAT_KEY,
    change_fn: change_qualified_factory_authority_cell_v1,
    key_kind: |key| key.kind(),
    reject_cell: |cell| matches!(
        cell,
        FactoryAuthorityCellV1::Record
            | FactoryAuthorityCellV1::SourceModulePresent
            | FactoryAuthorityCellV1::AuthorizedCount
    ),
    write_cell: |key, cell, payload, ctx| write_cell(key.kind, cell, payload, &mut ctx),
);
