//! Complete main_token_policy-owner closure over authenticated top-level roots.
//! This token covers these five families only, never the whole World live set.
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
    ValueTreeError::Invalid("main_token_policy family closure")
}
#[derive(Debug)]
pub struct MainTokenPolicyFamilyQualificationV1 {
    roots: [u8; 32],
    counts: [u64; 5],
}
impl MainTokenPolicyFamilyQualificationV1 {
    pub fn validate_binding(&self, roots: &[u8; 32]) -> Result<(), ValueTreeError> {
        if &self.roots == roots {
            Ok(())
        } else {
            Err(invalid())
        }
    }
    pub fn record_counts(&self) -> [u64; 5] {
        self.counts
    }
}
fn index(kind: MainTokenPolicyKindV1) -> usize {
    match kind {
        MainTokenPolicyKindV1::Config => 0,
        MainTokenPolicyKindV1::Bucket => 1,
        MainTokenPolicyKindV1::Issuance => 2,
        MainTokenPolicyKindV1::Grant => 3,
        MainTokenPolicyKindV1::Scheduled => 4,
    }
}
define_world_field_records_family_ops_v1!(
    family: (5, MainTokenPolicyKindV1, MainTokenPolicyFamilyQualificationV1, qualify_main_token_policy_family_v1),
    labels: ("main_token_policy family closure", FORMAT, MainTokenPolicyCellV1::Record, "main_token_policy family cells", "main_token_policy family scan"),
    |k| k.descriptor()?,
    |b| MainTokenPolicyKindV1::ALL.into_iter().find(|k| k.name() == b.name),
    |k, owner, body, inner, cells, max| qualify_main_token_policy_body_v1(k, owner, &mut body, inner, cells, max),
    |roots, counts, _c| MainTokenPolicyFamilyQualificationV1 { roots, counts },
    singleton_first: true,
    open: (open_qualified_main_token_policy_record_v1, MainTokenPolicyKeyV1<'_>, MainTokenPolicyRecordQualificationV1, |key| key.kind(), inspect_main_token_policy_record_root_v1),
);
