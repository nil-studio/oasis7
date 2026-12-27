//! Bounded raw/bootstrap qualification of all five complete industry field families.
use super::key_read::OuterKeyDecoder;
use super::*;
use crate::{
    incremental_inventory_value_read::InventoryValueReader,
    incremental_value_read_family_qualification::{
        decode_with_outer_key_decoder_v1, define_value_read_family_ops_v1,
    },
};
use oasis7_formal_protocol::{
    incremental_execution::RootSetV1,
    incremental_state::{MerkleNodeReader, StateRootV1, StateScanBudget},
    incremental_value::{ValueNodeReader, ValueReadContext},
};

/// A successful raw scan is integrity/schema qualification, never business or
/// chain authority. No public constructor, Clone or mutable binding is exposed.
#[derive(Debug)]
pub struct IndustryFamilyQualificationV1 {
    pub(super) roots: [u8; 32],
    pub(super) records: [u64; 5],
}
impl IndustryFamilyQualificationV1 {
    pub fn validate_binding(&self, roots: &[u8; 32]) -> Result<(), ValueTreeError> {
        if &self.roots != roots {
            return Err(ValueTreeError::Invalid("industry family root binding"));
        }
        Ok(())
    }
    pub fn record_counts(&self) -> [u64; 5] {
        self.records
    }
}
/// Caller-owned continuous budgets cover all six roots and every child. The
/// state/value sources must share the admitted pool and declared read class.
pub struct IndustryFamilyReadContextV1<'a, M, R, E, C> {
    pub state: &'a M,
    pub values: ValueReadContext<'a, R>,
    pub key_work: &'a mut SemanticKeyBudget,
    pub semantic_bytes: u64,
    pub record_bytes: u64,
    pub max_payload_bytes: u64,
    pub outer_scan: &'a mut StateScanBudget,
    pub take_state_error: E,
    pub cancelled: C,
}
fn invalid() -> ValueTreeError {
    ValueTreeError::Invalid("industry family closure")
}
define_value_read_family_ops_v1!(
    family: (5, IndustryFamilyQualificationV1, IndustryFamilyReadContextV1, IndustryWorkBudgetV1, IndustryRecordKindV1, qualify_industry_family_v1),
    labels: ("industry family closure", IndustryCellV1::Record, "industry family state pool/class", "industry outer scan"),
    |name| IndustryRecordKindV1::ALL.into_iter().find(|k| k.field_name() == name).map(|k| (k, k.index())),
    |kind, val, key, rec, scratch| decode_with_outer_key_decoder_v1!(OuterKeyDecoder: kind, val, key, rec, scratch),
);
