//! Full fixed-root qualification for the Runtime Artifacts owner cohort.
use super::{RuntimeArtifactFieldV1 as Field, RuntimeArtifactRecordV1 as Record, key};
use crate::{
    incremental_projection::{FieldOwner, FieldShape},
    incremental_record_value_read::RecordReadLabelsV1,
    incremental_semantic_key::SemanticKeyBudget,
    incremental_world_field_key::{WorldFieldKeyV1, WorldFieldRecordKindV1},
};
use oasis7_formal_protocol::{
    incremental_execution::RootSetV1,
    incremental_state::{
        MerkleNodeReader, StateEntryV1, StateNamespaceV1, StateRootV1, StateScanBudget,
        StateScanContext, StateScanError,
    },
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use std::cell::RefCell;

#[path = "incremental_runtime_artifact_resources_family_schema.rs"]
mod schema;

pub const RUNTIME_ARTIFACT_RESOURCES_SCAN_DEPTH_V1: usize = 5;
const MAX_DEPTH: usize = RUNTIME_ARTIFACT_RESOURCES_SCAN_DEPTH_V1;
const WORLD_FIELD_DOMAIN: &[u8] = b"oasis7.iws.world-field-key.v1\0";
const RECORD_LABELS: RecordReadLabelsV1 = RecordReadLabelsV1 {
    utf8: "runtime artifact family UTF-8",
    ledger_utf8: "runtime artifact family ledger UTF-8",
    ledger_frame: "runtime artifact family ledger frame",
    boolean: "runtime artifact family boolean",
    fixed: "runtime artifact family fixed payload",
    profile: "runtime artifact family member profile",
    integer: "runtime artifact family integer range",
};

fn invalid() -> ValueTreeError {
    ValueTreeError::Invalid("runtime artifact family closure")
}

/// Caller-owned state scan budgets are disjoint by nesting depth and shared
/// across all siblings at that depth. Value IO, cells and key work remain one
/// continuous caller-owned budget for the complete family.
pub struct RuntimeArtifactResourcesReadContextV1<'a, M, R, E, C> {
    pub state: &'a M,
    pub values: ValueReadContext<'a, R>,
    pub key_work: &'a mut SemanticKeyBudget,
    pub semantic_bytes: u64,
    pub record_bytes: u64,
    pub max_payload_bytes: u64,
    pub scans: &'a mut [StateScanBudget; MAX_DEPTH],
    pub take_state_error: E,
    pub cancelled: C,
}

/// A raw bootstrap/recovery qualification of the three Runtime Artifacts
/// descriptors. It conveys no dispatch, signing, authority, or World-ready
/// capability.
#[derive(Debug)]
pub struct RuntimeArtifactResourcesQualificationV1 {
    roots: [u8; 32],
    counts: [u64; 3],
    class: MemoryClass,
}
impl RuntimeArtifactResourcesQualificationV1 {
    pub fn validate_binding(
        &self,
        roots: &[u8; 32],
        class: MemoryClass,
    ) -> Result<(), ValueTreeError> {
        if &self.roots == roots && self.class == class {
            Ok(())
        } else {
            Err(invalid())
        }
    }
    pub fn record_counts(&self) -> [u64; 3] {
        self.counts
    }
}

#[path = "incremental_runtime_artifact_resources_receiver.rs"]
mod receiver;

/// Resource-only readmission of the same recovered three-descriptor scope.
/// No original, page, history or replacement RootSet is loaded or inferred.
pub fn readmit_runtime_artifact_resources_ordinary_v1(
    source: &ReservedValue<RuntimeArtifactResourcesQualificationV1>,
    roots: &RootSetV1,
    memory: &oasis7_proto::memory_budget::MemoryBudget,
    mut cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<RuntimeArtifactResourcesQualificationV1>, ValueTreeError> {
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    let bytes = std::mem::size_of::<RuntimeArtifactResourcesQualificationV1>();
    if !source.uses_budget(memory)
        || source.reserved_bytes() < bytes
        || source.class != MemoryClass::Recovery
    {
        return Err(invalid());
    }
    let _scratch = memory.reserve(128 << 10, MemoryClass::Ordinary)?;
    source.validate_binding(
        &roots.digest().map_err(|_| invalid())?,
        MemoryClass::Recovery,
    )?;
    let output = memory.reserve(bytes, MemoryClass::Ordinary)?.retain(
        RuntimeArtifactResourcesQualificationV1 {
            roots: source.roots,
            counts: source.counts,
            class: MemoryClass::Ordinary,
        },
    );
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(output)
}
pub use receiver::{
    RuntimeArtifactResourcesPreparedTransitionV1,
    verify_runtime_artifact_resources_change_transition_v1,
    verify_runtime_artifact_resources_transition_v1,
};

#[derive(Clone, Copy)]
enum Decoded {
    Unsigned(u64),
    Bool(bool),
    Other,
}

type ReadCellResult = (
    schema::Cell,
    key::ParsedKey,
    Decoded,
    Option<(Record, StateRootV1)>,
);

#[derive(Debug, Default)]
struct DynamicProgress {
    expected: Option<u64>,
    actual: u64,
    maximum: Option<u64>,
}
#[derive(Debug)]
struct RecordProgress {
    metadata: bool,
    fixed_mask: u128,
    fixed_count: u8,
    // Optional `.value` cells are absent in the original GEN wire when
    // their mandatory `.present` cell is false.
    absent_option_value_mask: u128,
    group_mask: u8,
    dynamic: [DynamicProgress; 3],
    option_present: [Option<bool>; 3],
    option_value_seen: [bool; 3],
}
impl RecordProgress {
    fn new() -> Self {
        Self {
            metadata: false,
            fixed_mask: 0,
            fixed_count: 0,
            absent_option_value_mask: 0,
            group_mask: 0,
            dynamic: std::array::from_fn(|_| DynamicProgress::default()),
            option_present: [None; 3],
            option_value_seen: [false; 3],
        }
    }
    fn fixed(
        &mut self,
        slot: u8,
        value: Decoded,
        count_group: Option<u8>,
        option: Option<(u8, schema::OptionPart)>,
    ) -> Result<(), ValueTreeError> {
        let bit = 1u128.checked_shl(u32::from(slot)).ok_or_else(invalid)?;
        if self.fixed_mask & bit != 0 {
            return Err(invalid());
        }
        self.fixed_mask |= bit;
        self.fixed_count = self.fixed_count.checked_add(1).ok_or_else(invalid)?;
        if let Some(group) = count_group {
            let Decoded::Unsigned(value) = value else {
                return Err(invalid());
            };
            let target = self
                .dynamic
                .get_mut(usize::from(group))
                .ok_or_else(invalid)?;
            if target.expected.replace(value).is_some() {
                return Err(invalid());
            }
        }
        if let Some((id, part)) = option {
            let index = usize::from(id);
            match part {
                schema::OptionPart::Present => {
                    let Decoded::Bool(present) = value else {
                        return Err(invalid());
                    };
                    if self.option_present.get(index).is_none()
                        || self.option_present[index].replace(present).is_some()
                    {
                        return Err(invalid());
                    }
                    if !present {
                        let value_bit =
                            1u128.checked_shl(u32::from(slot) + 1).ok_or_else(invalid)?;
                        self.absent_option_value_mask |= value_bit;
                    }
                }
                schema::OptionPart::Value => {
                    if self.option_value_seen.get(index).is_none() || self.option_value_seen[index]
                    {
                        return Err(invalid());
                    }
                    self.option_value_seen[index] = true;
                }
            }
        }
        Ok(())
    }
    fn group(&mut self, id: u8) -> Result<(), ValueTreeError> {
        let bit = 1u8.checked_shl(u32::from(id)).ok_or_else(invalid)?;
        if self.group_mask & bit != 0 {
            return Err(invalid());
        }
        self.group_mask |= bit;
        Ok(())
    }
    fn dynamic(&mut self, group: u8, ordinal: Option<u64>) -> Result<(), ValueTreeError> {
        let item = self
            .dynamic
            .get_mut(usize::from(group))
            .ok_or_else(invalid)?;
        item.actual = item.actual.checked_add(1).ok_or_else(invalid)?;
        if let Some(ordinal) = ordinal {
            item.maximum = Some(item.maximum.map_or(ordinal, |old| old.max(ordinal)));
        }
        Ok(())
    }
    fn finish(&self, record: Record) -> Result<(), ValueTreeError> {
        let layout = schema::layout(record);
        let all_fixed = (1u128 << layout.fixed_fields) - 1;
        if self.absent_option_value_mask & !all_fixed != 0 {
            return Err(invalid());
        }
        let expected_fixed_mask = all_fixed & !self.absent_option_value_mask;
        if !self.metadata
            || u32::from(self.fixed_count) != expected_fixed_mask.count_ones()
            || self.fixed_mask != expected_fixed_mask
            || self.group_mask != layout.groups
        {
            return Err(invalid());
        }
        for group in 0..layout.dynamic_groups {
            let entry = &self.dynamic[usize::from(group)];
            let expected = entry.expected.ok_or_else(invalid)?;
            let ordinal = layout.ordinal_groups & (1u8 << group) != 0;
            if entry.actual != expected
                || (entry.actual == 0 && entry.maximum.is_some())
                || (ordinal && entry.actual != 0 && entry.maximum != Some(entry.actual - 1))
                || (!ordinal && entry.maximum.is_some())
            {
                return Err(invalid());
            }
        }
        for index in 0..self.option_present.len() {
            if let Some(present) = self.option_present[index] {
                if present != self.option_value_seen[index] {
                    return Err(invalid());
                }
            } else if self.option_value_seen[index] {
                return Err(invalid());
            }
        }
        Ok(())
    }
}

/// Qualify all required Artifact records and recursively validate every typed
/// child. This is an explicit bounded full scan for bootstrap/recovery, not an
/// ordinary transaction path.
pub fn qualify_runtime_artifact_resources_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    roots: &RootSetV1,
    context: &mut RuntimeArtifactResourcesReadContextV1<'_, M, R, E, C>,
    work: &mut super::genesis::RuntimeArtifactResourcesWorkV1,
) -> Result<ReservedValue<RuntimeArtifactResourcesQualificationV1>, ValueTreeError> {
    if (context.cancelled)() {
        return Err(ValueTreeError::Cancelled);
    }
    roots.validate().map_err(|_| invalid())?;
    let memory = context.values.memory;
    let class = context.values.class;
    if context.state.allocation_class() != Some(class)
        || !context
            .state
            .allocation_budget()
            .is_some_and(|pool| pool.same_pool(memory))
    {
        return Err(ValueTreeError::Invalid(
            "runtime artifact family pool/class",
        ));
    }
    let digest = roots.digest().map_err(|_| invalid())?;
    let mut metadata = [false; 3];
    let mut entries = [false; 3];
    let mut counts = [0u64; 3];
    let RuntimeArtifactResourcesReadContextV1 {
        state,
        values,
        key_work,
        semantic_bytes,
        record_bytes,
        max_payload_bytes,
        scans,
        take_state_error,
        cancelled,
    } = context;
    let cancelled = RefCell::new(cancelled);
    let (field_scan, nested_scans) = scans.split_first_mut().ok_or_else(invalid)?;
    let state = *state;
    let mut verifier = FamilyVerifier {
        state,
        values,
        key_work,
        semantic_bytes: *semantic_bytes,
        record_bytes: *record_bytes,
        max_payload_bytes: *max_payload_bytes,
        take_state_error,
        cancelled: &cancelled,
        work,
    };
    let source = verifier.state;
    let cancel_ref = verifier.cancelled;
    for root in &roots.state {
        let field_scan_result = StateScanContext {
            source,
            memory,
            class,
            io: field_scan,
        }
        .visit_entries(
            root,
            |entry| {
                verifier.spend_cell()?;
                let Some(binding) = field_binding(entry)? else {
                    return Ok(());
                };
                let Some(index) = field_index(binding.name) else {
                    return Ok(());
                };
                let field = Field::ALL[index];
                // A recognized descriptor name belongs to one exact Runtime
                // namespace. Looking only at Artifacts would let a generic
                // same-name field in another RootSet root sit beside the
                // canonical field and escape this family's closure check.
                if root.namespace != StateNamespaceV1::Artifacts
                    || binding.owner != FieldOwner::Runtime
                    || binding.namespace != StateNamespaceV1::Artifacts
                    || binding.shape != FieldShape::Value
                    || entry.namespace != root.namespace
                {
                    return Err(invalid());
                }
                let key =
                    WorldFieldKeyV1::new(field.descriptor(), binding.kind, binding.semantic_key)
                        .map_err(ValueTreeError::Invalid)?;
                if key.as_bytes() != entry.key {
                    return Err(invalid());
                }
                match binding.kind {
                    WorldFieldRecordKindV1::Metadata => {
                        if metadata[index] {
                            return Err(invalid());
                        }
                        verifier.read_presence(&entry.value, &key, 0)?;
                        metadata[index] = true;
                    }
                    WorldFieldRecordKindV1::Entry => {
                        if entries[index] {
                            return Err(invalid());
                        }
                        let (expected, semantic) =
                            verifier.key(field.descriptor(), WorldFieldRecordKindV1::Entry, &())?;
                        if expected != key {
                            return Err(invalid());
                        }
                        if semantic > verifier.semantic_bytes {
                            return Err(ValueTreeError::ResourceLimited(
                                "runtime artifact semantic key",
                            ));
                        }
                        let root = verifier.read_outer_root(field, &entry.value, &key)?;
                        match root {
                            None if field == Field::LatestChainResourceDelta => counts[index] = 0,
                            Some(root) => {
                                verifier.verify_record(field_record(field), &root, nested_scans)?;
                                counts[index] = 1;
                            }
                            None => return Err(invalid()),
                        }
                        entries[index] = true;
                    }
                    _ => return Err(invalid()),
                }
                Ok(())
            },
            || (cancel_ref.borrow_mut())(),
        );
        if let Some(error) = (verifier.take_state_error)() {
            return Err(error);
        }
        map_scan_result(field_scan_result)?;
    }
    if verifier.cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    if metadata != [true; 3] || entries != [true; 3] {
        return Err(invalid());
    }
    let charge = memory.reserve(
        std::mem::size_of::<RuntimeArtifactResourcesQualificationV1>(),
        class,
    )?;
    if verifier.cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    Ok(charge.retain(RuntimeArtifactResourcesQualificationV1 {
        roots: digest,
        counts,
        class,
    }))
}

#[path = "incremental_runtime_artifact_resources_family_verifier.rs"]
mod verifier;
use verifier::FamilyVerifier;

fn field_binding(
    entry: &StateEntryV1,
) -> Result<Option<crate::incremental_world_field_key::WorldFieldKeyRefV1<'_>>, ValueTreeError> {
    if !entry.key.starts_with(WORLD_FIELD_DOMAIN) {
        return Ok(None);
    }
    WorldFieldKeyV1::from_bytes(&entry.key)
        .map(Some)
        .map_err(ValueTreeError::Invalid)
}

fn field_index(name: &str) -> Option<usize> {
    Field::ALL.iter().position(|field| field.name() == name)
}

fn field_record(field: Field) -> Record {
    match field {
        Field::ChainResourceManifest => Record::ChainResourceManifest,
        Field::LatestChainResourceDelta => Record::ChainResourceDelta,
        Field::BuiltinReleaseManifest => Record::BuiltinReleaseManifest,
    }
}

fn map_scan_result(
    result: Result<u64, StateScanError<ValueTreeError>>,
) -> Result<(), ValueTreeError> {
    match result {
        Ok(_) => Ok(()),
        Err(StateScanError::Visitor(error)) => Err(error),
        Err(StateScanError::Memory(error)) => Err(ValueTreeError::Memory(error)),
        Err(StateScanError::Cancelled) => Err(ValueTreeError::Cancelled),
        Err(StateScanError::ResourceLimited) => Err(ValueTreeError::ResourceLimited(
            "runtime artifact state scan",
        )),
        Err(StateScanError::Invalid(_) | StateScanError::Tree(_)) => Err(invalid()),
    }
}
