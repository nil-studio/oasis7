//! Qualified one-column edits. Route Option edits include their presence flag.
use super::*;
use crate::incremental_ledger_value::LedgerValueKindV1;
use oasis7_world_state::MaterialLedgerId;
fn invalid() -> ValueTreeError {
    ValueTreeError::Invalid("material point column/expected/binding")
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaterialCellValueRefV1<'a> {
    Text(&'a str),
    U64(u64),
    I64(i64),
    Ledger(&'a MaterialLedgerId),
}
impl<'a> MaterialCellValueRefV1<'a> {
    fn payload(self) -> MemberPayloadRefV1<'a> {
        match self {
            Self::Text(v) => MemberPayloadRefV1::Text(v),
            Self::U64(v) => MemberPayloadRefV1::U64(v),
            Self::I64(v) => MemberPayloadRefV1::I64(v),
            Self::Ledger(v) => MemberPayloadRefV1::Ledger(v),
        }
    }
    fn validate(
        self,
        kind: MaterialRecordKindV1,
        cell: MaterialCellV1,
    ) -> Result<(), ValueTreeError> {
        if !cell.accepts(kind) {
            return Err(invalid());
        }
        let valid = match self {
            Self::Text(_) => cell.codec() == MemberPayloadCodecV1::Text,
            Self::U64(v) => cell.codec() == MemberPayloadCodecV1::U64 && v <= cell.integer_max(),
            Self::I64(_) => cell.codec() == MemberPayloadCodecV1::I64,
            Self::Ledger(_) => cell.codec() == MemberPayloadCodecV1::Ledger,
        };
        if valid { Ok(()) } else { Err(invalid()) }
    }
    fn text(self) -> &'a str {
        match self {
            Self::Text(v) => v,
            Self::Ledger(
                MaterialLedgerId::Agent(v)
                | MaterialLedgerId::Site(v)
                | MaterialLedgerId::Factory(v),
            ) => v,
            _ => "",
        }
    }
    fn matches(self, value: MaterialValueV1) -> bool {
        match (self, value) {
            (Self::Text(v), MaterialValueV1::Text { utf8_bytes }) => v.len() as u64 == utf8_bytes,
            (Self::U64(a), MaterialValueV1::Unsigned(b)) => a == b,
            (Self::I64(a), MaterialValueV1::Signed(b)) => a == b,
            (Self::Ledger(v), MaterialValueV1::Ledger(info)) => {
                let kind = match v {
                    MaterialLedgerId::World => LedgerValueKindV1::World,
                    MaterialLedgerId::Agent(_) => LedgerValueKindV1::Agent,
                    MaterialLedgerId::Site(_) => LedgerValueKindV1::Site,
                    MaterialLedgerId::Factory(_) => LedgerValueKindV1::Factory,
                };
                info.kind == kind && info.id_bytes == self.text().len() as u64
            }
            _ => false,
        }
    }
}
crate::incremental_record_point_shared::define_pair_cell_record_point_v1!(
    key_ty: MaterialRecordKeyV1,
    qual_ty: MaterialRecordQualificationV1,
    cell_ty: MaterialCellV1,
    request_ty: MaterialCellRequestV1,
    value_ref_ty: MaterialCellValueRefV1,
    change_ty: MaterialCellChangeV1,
    record_cell: MaterialCellV1::Record,
    optional_cell: MaterialCellV1::RouteId,
    format_key: RECORD_FORMAT_KEY,
    change_fn: change_qualified_material_cell_v1,
    key_kind: |key| key.kind(),
    reject_cell: |cell| matches!(cell, MaterialCellV1::Record | MaterialCellV1::RoutePresent),
    write_cell: |key, cell, payload, ctx| write_cell(key, cell, payload, &mut ctx),
);
