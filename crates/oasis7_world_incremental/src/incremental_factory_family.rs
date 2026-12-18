//! Bounded raw/bootstrap qualification of both complete Factory field families.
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
pub struct FactoryFamilyQualificationV1 {
    pub(super) roots: [u8; 32],
    pub(super) records: [u64; 2],
}
impl FactoryFamilyQualificationV1 {
    pub fn validate_binding(&self, roots: &[u8; 32]) -> Result<(), ValueTreeError> {
        if &self.roots != roots {
            return Err(ValueTreeError::Invalid("factory family root binding"));
        }
        Ok(())
    }
    pub fn record_counts(&self) -> [u64; 2] {
        self.records
    }
}
/// Caller-owned continuous budgets cover all six roots and every child. The
/// state/value sources must share the admitted pool and declared read class.
pub struct FactoryFamilyReadContextV1<'a, M, R, E, C> {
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
    ValueTreeError::Invalid("factory family closure")
}
define_value_read_family_ops_v1!(
    family: (2, FactoryFamilyQualificationV1, FactoryFamilyReadContextV1, FactoryWorkBudgetV1, FactoryRecordKindV1, qualify_factory_family_v1),
    labels: ("factory family closure", FactoryCellV1::Record, "factory family state pool/class", "factory outer scan"),
    |name| match name { "factories" => Some((FactoryRecordKindV1::Factory, 0)), "pending_factory_builds" => Some((FactoryRecordKindV1::Build, 1)), _ => None },
    |kind, val, key, rec, scratch| decode_with_outer_key_decoder_v1!(OuterKeyDecoder<'_, _>: kind, val, key, rec, scratch),
);
