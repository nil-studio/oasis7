//! Bounded raw/bootstrap qualification of both complete logistics field families.
use super::*;
use crate::{
    incremental_inventory_value_read::InventoryValueReader,
    incremental_record_key_read::OriginalKeyKind,
    incremental_value_read_family_qualification::{
        decode_original_key_member, define_value_read_family_ops_v1,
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
pub struct LogisticsFamilyQualificationV1 {
    pub(super) roots: [u8; 32],
    pub(super) records: [u64; 2],
}
impl LogisticsFamilyQualificationV1 {
    pub fn validate_binding(&self, roots: &[u8; 32]) -> Result<(), ValueTreeError> {
        if &self.roots != roots {
            return Err(ValueTreeError::Invalid("logistics family root binding"));
        }
        Ok(())
    }
    pub fn record_counts(&self) -> [u64; 2] {
        self.records
    }
}
/// Caller-owned continuous budgets cover all six roots and every child. The
/// state/value sources must share the admitted pool and declared read class.
pub struct LogisticsFamilyReadContextV1<'a, M, R, E, C> {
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
    ValueTreeError::Invalid("logistics family closure")
}
define_value_read_family_ops_v1!(
    family: (2, LogisticsFamilyQualificationV1, LogisticsFamilyReadContextV1, LogisticsWorkBudgetV1, LogisticsRecordKindV1, qualify_logistics_family_v1),
    labels: ("logistics family closure", LogisticsCellV1::Record, "logistics family state pool/class", "logistics outer scan"),
    |name| LogisticsRecordKindV1::ALL.into_iter().find(|k| k.field_name() == name).map(|k| (k, k.index())),
    |_k, val, key, rec, scratch| decode_original_key_member(OriginalKeyKind::Text, val, key, rec, &mut scratch),
);
