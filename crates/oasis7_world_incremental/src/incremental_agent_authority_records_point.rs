//! Qualified one-column queries and edits over one shared public resolver.
use super::*;
fn invalid() -> ValueTreeError {
    ValueTreeError::Invalid("agent authority point expected/profile/binding")
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentAuthorityValueRefV1<'a> {
    Unit,
    U64(u64),
    Bool(bool),
    Text(&'a str),
}
impl<'a> AgentAuthorityValueRefV1<'a> {
    fn payload(self) -> MemberPayloadRefV1<'a> {
        match self {
            Self::Unit => MemberPayloadRefV1::Unit,
            Self::U64(v) => MemberPayloadRefV1::U64(v),
            Self::Bool(v) => MemberPayloadRefV1::Bool(v),
            Self::Text(v) => MemberPayloadRefV1::Text(v),
        }
    }
    fn validate(
        self,
        kind: AgentAuthorityRecordKindV1,
        cell: AgentAuthorityCellV1,
    ) -> Result<(), ValueTreeError> {
        if !cell.accepts(kind) {
            return Err(invalid());
        }
        let (codec, nullable) = cell.profile();
        let valid = match self {
            Self::Unit => codec == MemberPayloadCodecV1::Unit || nullable,
            Self::U64(v) => codec == MemberPayloadCodecV1::U64 && v <= cell.integer_max(),
            Self::Bool(_) => codec == MemberPayloadCodecV1::Bool,
            Self::Text(_) => codec == MemberPayloadCodecV1::Text,
        };
        if valid { Ok(()) } else { Err(invalid()) }
    }
    fn text(self) -> &'a str {
        if let Self::Text(v) = self { v } else { "" }
    }
    fn matches(self, value: AgentAuthorityValueV1) -> bool {
        match (self, value) {
            (Self::Unit, AgentAuthorityValueV1::Unit) => true,
            (Self::U64(a), AgentAuthorityValueV1::Unsigned(b)) => a == b,
            (Self::Bool(a), AgentAuthorityValueV1::Bool(b)) => a == b,
            (Self::Text(v), AgentAuthorityValueV1::Text { utf8_bytes }) => {
                v.len() as u64 == utf8_bytes
            }
            _ => false,
        }
    }
}
crate::incremental_record_point_shared::define_single_cell_record_point_v1!(
    key_ty: AgentAuthorityRecordKeyV1,
    qual_ty: AgentAuthorityRecordQualificationV1,
    cell_ty: AgentAuthorityCellV1,
    record_cell: AgentAuthorityCellV1::Record,
    format_key: RECORD_FORMAT_KEY,
    request_ty: AgentAuthorityCellRequestV1,
    value_ty: AgentAuthorityValueV1,
    value_ref_ty: AgentAuthorityValueRefV1,
    change_ty: AgentAuthorityCellChangeV1,
    read_fn: read_qualified_agent_authority_cell_overlay_v1,
    change_fn: change_qualified_agent_authority_cell_v1,
    key_kind: |key| key.kind,
    cell_accepts: |cell, kind| cell.accepts(kind),
    write_cell: |key, cell, payload, ctx| write_cell(key, cell, payload, &mut ctx),
    write_root: |key, child, ctx| genesis::write_root(key, child, &mut ctx),
);
