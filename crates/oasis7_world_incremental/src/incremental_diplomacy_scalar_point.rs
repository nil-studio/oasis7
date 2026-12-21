//! Typed one-column updates; no unrelated fixed column or collection is scanned.
use super::*;
use crate::incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, PreparedGuard},
    incremental_state::StatePageWriter,
};
fn invalid() -> ValueTreeError {
    ValueTreeError::Invalid("diplomacy scalar column/domain")
}
#[derive(Clone, Copy)]
pub enum DiplomacyScalarValueV1<'a> {
    Text(&'a str),
    U64(u64),
    U32(u32),
    I64(i64),
    Bool(bool),
    CrisisStatus(CrisisStatus),
    ContractStatus(EconomicContractStatus),
    FulfillmentKind(EconomicContractFulfillmentKind),
    Resource(ResourceKind),
}
impl<'a> DiplomacyScalarValueV1<'a> {
    fn payload(
        self,
        column: DiplomacyScalarV1,
        kind: Kind,
    ) -> Result<MemberPayloadRefV1<'a>, ValueTreeError> {
        use DiplomacyScalarValueV1 as V;
        let payload = match (self, kind) {
            (V::Text(v), Kind::Text) => MemberPayloadRefV1::Text(v),
            (V::U64(v), Kind::U64) => MemberPayloadRefV1::U64(v),
            (V::U32(v), Kind::U32) => MemberPayloadRefV1::U64(u64::from(v)),
            (V::I64(v), Kind::I64) => MemberPayloadRefV1::I64(v),
            (V::Bool(v), Kind::Bool) => MemberPayloadRefV1::Bool(v),
            (value, Kind::Enum(labels)) => {
                let text = match (value, column) {
                    (V::CrisisStatus(v), DiplomacyScalarV1::Crisis(CrisisScalarV1::Status)) => {
                        match v {
                            CrisisStatus::Active => "active",
                            CrisisStatus::Resolved => "resolved",
                            CrisisStatus::TimedOut => "timed_out",
                        }
                    }
                    (
                        V::ContractStatus(v),
                        DiplomacyScalarV1::Contract(ContractScalarV1::Status),
                    ) => match v {
                        EconomicContractStatus::Open => "open",
                        EconomicContractStatus::Accepted => "accepted",
                        EconomicContractStatus::Settled => "settled",
                        EconomicContractStatus::Expired => "expired",
                    },
                    (
                        V::FulfillmentKind(v),
                        DiplomacyScalarV1::Contract(ContractScalarV1::FulfillmentKind),
                    ) => match v {
                        EconomicContractFulfillmentKind::AtomicExchange => "atomic_exchange",
                        EconomicContractFulfillmentKind::Service => "service",
                    },
                    (
                        V::Resource(v),
                        DiplomacyScalarV1::Contract(ContractScalarV1::SettlementKind),
                    ) => match v {
                        ResourceKind::Electricity => "electricity",
                        ResourceKind::Data => "data",
                    },
                    _ => return Err(invalid()),
                };
                if !labels.contains(&text) {
                    return Err(invalid());
                }
                MemberPayloadRefV1::Text(text)
            }
            _ => return Err(invalid()),
        };
        Ok(payload)
    }
}
pub struct DiplomacyScalarChangeV1<'a> {
    pub field: DiplomacyFieldV1,
    pub id: &'a str,
    pub column: DiplomacyScalarV1,
    pub qualification: &'a ReservedValue<DiplomacyRecordQualificationV1>,
    pub expected: Option<DiplomacyScalarValueV1<'a>>,
    pub after: Option<DiplomacyScalarValueV1<'a>>,
    pub max_current_payload_bytes: u64,
    pub max_pending_node_bytes: usize,
}
impl<'a> DiplomacyScalarChangeV1<'a> {
    fn project(
        &self,
    ) -> Result<super::members::ProjectedPathsAndPayloads<'a, 2>, WorldFieldOverlayErrorV1> {
        let spec = &profile::specs(self.field)[self.column.slot(self.field)?];
        if spec.dynamic {
            return Err(invalid().into());
        }
        let old = self
            .expected
            .map(|v| v.payload(self.column, spec.kind))
            .transpose()?;
        let new = self
            .after
            .map(|v| v.payload(self.column, spec.kind))
            .transpose()?;
        if let Some(flag) = spec.flag {
            Ok((
                [Some(profile::specs(self.field)[flag].path), Some(spec.path)],
                [Some(MemberPayloadRefV1::Bool(old.is_some())), old],
                [Some(MemberPayloadRefV1::Bool(new.is_some())), new],
            ))
        } else {
            if old.is_none() || new.is_none() {
                return Err(invalid().into());
            }
            Ok(([Some(spec.path), None], [old, None], [new, None]))
        }
    }
}
pub fn change_qualified_diplomacy_scalar_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter,
    CW: FnMut() -> bool,
>(
    change: DiplomacyScalarChangeV1<'_>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<Option<ReservedValue<DiplomacyRecordQualificationV1>>, WorldFieldOverlayErrorV1> {
    super::members::apply_qualified_diplomacy_projection_v1::<2, _, _, _, _, _, _, _>(
        super::members::DiplomacyProjectedWriteSpecV1 {
            field: change.field,
            id: change.id,
            qualification: change.qualification,
            max_current_payload_bytes: change.max_current_payload_bytes,
            max_pending_node_bytes: change.max_pending_node_bytes,
            invalid,
        },
        || change.project(),
        context,
        write,
        guard,
        live,
    )
}
