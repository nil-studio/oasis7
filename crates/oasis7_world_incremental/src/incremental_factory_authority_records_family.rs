//! Complete factory_authority-owner closure over authenticated top-level roots.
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
    ValueTreeError::Invalid("factory_authority family closure")
}
#[derive(Debug)]
pub struct FactoryAuthorityFamilyQualificationV1 {
    roots: [u8; 32],
    counts: [u64; 2],
    class: oasis7_proto::memory_budget::MemoryClass,
}
impl FactoryAuthorityFamilyQualificationV1 {
    pub fn allocation_class(&self) -> oasis7_proto::memory_budget::MemoryClass {
        self.class
    }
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
fn index(kind: FactoryAuthorityRecordKindV1) -> usize {
    match kind {
        FactoryAuthorityRecordKindV1::Site => 0,
        FactoryAuthorityRecordKindV1::Power => 1,
    }
}
define_world_field_records_family_ops_v1!(
    family: (2, FactoryAuthorityRecordKindV1, FactoryAuthorityFamilyQualificationV1, qualify_factory_authority_family_v1),
    labels: ("factory_authority family closure", genesis::FORMAT_KEY, FactoryAuthorityCellV1::Record, "factory_authority family cells", "factory_authority family scan"),
    |k| k.descriptor()?,
    |b| FactoryAuthorityRecordKindV1::ALL.into_iter().find(|k| k.field_name() == b.name),
    |k, owner, body, inner, cells, max| qualify_factory_authority_body_v1(k, owner, &mut body, inner, cells, max),
    |roots, counts, class| FactoryAuthorityFamilyQualificationV1 { roots, counts, class },
    open: (open_qualified_factory_authority_record_v1, FactoryAuthorityRecordKeyV1<'_>, FactoryAuthorityQualificationV1, |key| key.kind(), inspect_factory_authority_root_v1),
);
