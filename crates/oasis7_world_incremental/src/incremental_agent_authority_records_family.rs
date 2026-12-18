//! Complete agent_authority-owner closure over authenticated top-level roots.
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
    ValueTreeError::Invalid("agent_authority family closure")
}
#[derive(Debug)]
pub struct AgentAuthorityFamilyQualificationV1 {
    roots: [u8; 32],
    counts: [u64; 3],
    class: oasis7_proto::memory_budget::MemoryClass,
}
impl AgentAuthorityFamilyQualificationV1 {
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
    pub fn record_counts(&self) -> [u64; 3] {
        self.counts
    }
}
fn index(kind: AgentAuthorityRecordKindV1) -> usize {
    match kind {
        AgentAuthorityRecordKindV1::IntentLedger => 0,
        AgentAuthorityRecordKindV1::AgentLocation => 1,
        AgentAuthorityRecordKindV1::LocationAnchor => 2,
    }
}
define_world_field_records_family_ops_v1!(
    family: (3, AgentAuthorityRecordKindV1, AgentAuthorityFamilyQualificationV1, qualify_agent_authority_family_v1),
    labels: ("agent_authority family closure", RECORD_FORMAT_KEY, AgentAuthorityCellV1::Record, "agent_authority family cells", "agent_authority family scan"),
    |k| k.descriptor()?,
    |b| AgentAuthorityRecordKindV1::ALL.into_iter().find(|k| k.field_name() == b.name),
    |k, owner, body, inner, cells, max| qualify_agent_authority_body_v1(k, owner, &mut body, inner, cells, max),
    |roots, counts, class| AgentAuthorityFamilyQualificationV1 { roots, counts, class },
    open: (open_qualified_agent_authority_record_v1, AgentAuthorityRecordKeyV1<'_>, AgentAuthorityRecordQualificationV1, |key| key.kind, inspect_agent_authority_record_root_v1),
);
