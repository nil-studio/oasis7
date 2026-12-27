//! Complete material-owner closure over authenticated top-level roots.
//! This token covers these two families only, never the whole World live set.
use super::*;
use crate::{
    incremental_field_read::WorldFieldReadContextV1,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_world_field_records_family::define_world_field_records_family_ops_v1,
};
use oasis7_formal_protocol::{
    incremental_execution::RootSetV1,
    incremental_state::{MerkleNodeReader, StateEntryV1, StateRootV1, StateScanBudget},
    incremental_value::ValueNodeReader,
};
use oasis7_proto::memory_budget::ReservedValue;
fn invalid() -> ValueTreeError {
    ValueTreeError::Invalid("material family closure")
}
#[derive(Debug)]
pub struct MaterialFamilyQualificationV1 {
    roots: [u8; 32],
    counts: [u64; 2],
}
impl MaterialFamilyQualificationV1 {
    pub fn validate_binding(&self, roots: &[u8; 32]) -> Result<(), ValueTreeError> {
        if &self.roots == roots {
            Ok(())
        } else {
            Err(invalid())
        }
    }
    pub fn record_counts(&self) -> [u64; 2] {
        self.counts
    }
}
fn index(kind: MaterialRecordKindV1) -> usize {
    match kind {
        MaterialRecordKindV1::Profile => 0,
        MaterialRecordKindV1::Transfer => 1,
    }
}
define_world_field_records_family_ops_v1!(
    family: (2, MaterialRecordKindV1, MaterialFamilyQualificationV1, qualify_material_family_v1),
    labels: ("material family closure", RECORD_FORMAT_KEY, MaterialCellV1::Record, "material family cells", "material family scan"),
    |k| k.descriptor()?,
    |b| MaterialRecordKindV1::ALL.into_iter().find(|k| k.field_name() == b.name),
    |k, owner, body, inner, cells, max| qualify_material_body_v1(k, owner, &mut body, inner, cells, max),
    |roots, counts, _c| MaterialFamilyQualificationV1 { roots, counts },
    open: (open_qualified_material_record_v1, MaterialRecordKeyV1<'_>, MaterialRecordQualificationV1, |key| key.kind(), inspect_material_record_root_v1),
);
