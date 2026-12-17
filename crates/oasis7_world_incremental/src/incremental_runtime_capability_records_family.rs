//! Complete runtime_capability-owner closure over authenticated top-level roots.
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
    ValueTreeError::Invalid("runtime_capability family closure")
}
#[derive(Debug)]
pub struct RuntimeCapabilityFamilyQualificationV1 {
    roots: [u8; 32],
    counts: [u64; 3],
    class: oasis7_proto::memory_budget::MemoryClass,
}
impl RuntimeCapabilityFamilyQualificationV1 {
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
pub(super) fn index(kind: RuntimeCapabilityRecordKindV1) -> usize {
    match kind {
        RuntimeCapabilityRecordKindV1::Nonce => 0,
        RuntimeCapabilityRecordKindV1::Budget => 1,
        RuntimeCapabilityRecordKindV1::EffectLink => 2,
    }
}
define_world_field_records_family_ops_v1!(
    family: (3, RuntimeCapabilityRecordKindV1, RuntimeCapabilityFamilyQualificationV1, qualify_runtime_capability_family_v1),
    labels: ("runtime_capability family closure", genesis::FORMAT_KEY, None, "runtime_capability family cells", "runtime_capability family scan"),
    |k| k.descriptor(),
    |b| (b.owner == FieldOwner::Runtime).then(|| RuntimeCapabilityRecordKindV1::ALL.into_iter().find(|k| k.name() == b.name)).flatten(),
    |k, _owner, body, inner, cells, max| closure::body(k, &mut body, inner, cells, max),
    |roots, counts, class| RuntimeCapabilityFamilyQualificationV1 { roots, counts, class },
);

/// Preserve this exact three-family structural binding, changing resources only.
pub fn readmit_runtime_capability_family_ordinary_v1(
    source: &ReservedValue<RuntimeCapabilityFamilyQualificationV1>,
    roots: &RootSetV1,
    memory: &oasis7_proto::memory_budget::MemoryBudget,
    mut cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<RuntimeCapabilityFamilyQualificationV1>, ValueTreeError> {
    use oasis7_proto::memory_budget::MemoryClass;
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    if !source.uses_budget(memory)
        || source.reserved_bytes() < 512
        || source.class != MemoryClass::Recovery
    {
        return Err(invalid());
    }
    let _scratch = memory.reserve(128 << 10, MemoryClass::Ordinary)?;
    let digest = roots.digest().map_err(|_| invalid())?;
    source.validate_binding(&digest)?;
    let output = mint(source.roots, source.counts, memory, MemoryClass::Ordinary)?;
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(output)
}
