//! Complete governance-owner closure over authenticated top-level roots.
//! This token covers these three families only, never the whole World live set.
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
    ValueTreeError::Invalid("governance family closure")
}
#[derive(Debug)]
pub struct GovernanceFamilyQualificationV1 {
    roots: [u8; 32],
    counts: [u64; 3],
}
impl GovernanceFamilyQualificationV1 {
    pub fn validate_binding(&self, roots: &[u8; 32]) -> Result<(), ValueTreeError> {
        if &self.roots == roots {
            Ok(())
        } else {
            Err(invalid())
        }
    }
    pub fn record_counts(&self) -> [u64; 3] {
        self.counts
    }
}
fn index(kind: GovernanceRecordKindV1) -> usize {
    match kind {
        GovernanceRecordKindV1::Identity => 0,
        GovernanceRecordKindV1::Proposal => 1,
        GovernanceRecordKindV1::Vote => 2,
    }
}
define_world_field_records_family_ops_v1!(
    family: (3, GovernanceRecordKindV1, GovernanceFamilyQualificationV1, qualify_governance_family_v1),
    labels: ("governance family closure", RECORD_FORMAT_KEY, GovernanceCellV1::Record, "governance family cells", "governance family scan"),
    |k| k.descriptor()?,
    |b| GovernanceRecordKindV1::ALL.into_iter().find(|k| k.field_name() == b.name),
    |k, owner, body, inner, cells, max| qualify_governance_body_v1(k, owner, &mut body, inner, cells, max),
    |roots, counts, _c| GovernanceFamilyQualificationV1 { roots, counts },
    open: (open_qualified_governance_record_v1, GovernanceRecordKeyV1<'_>, GovernanceRecordQualificationV1, |key| key.kind, inspect_governance_record_root_v1),
);
