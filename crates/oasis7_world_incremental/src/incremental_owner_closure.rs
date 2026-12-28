//! Fail-closed WorldState owner coverage for profile-3 endpoint verification.
//!
//! Generic state/value verification proves the six trees and all referenced
//! value bytes. This layer binds structural keys to the frozen WorldState
//! registry and verifies the currently implemented scalar, set, number-map,
//! text/byte-map, installed-target, world-balance, and module-instance owner
//! families.
//! Other WorldState, Runtime, and Cognition owners remain explicit gaps; this
//! report is never a receipt or an activation token.

use crate::{
    incremental_field_member::{MemberPayloadCodecV1, WorldFieldKeyV1, WorldFieldRecordKindV1},
    incremental_field_presence::{PresenceRecordLimitsV1, read_field_presence_v1},
    incremental_projection::{FieldDestination, FieldOwner, FieldShape, WORLD_STATE_FIELDS},
    incremental_semantic_key::SEMANTIC_KEY_DOMAIN,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, RootSetV1},
    incremental_state::{
        MerkleNodeReader, STATE_ROOT_BYTES, StateNamespaceV1, StateScanBudget, StateScanContext,
        StateScanError,
    },
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryReservation, ReservedValue};
use std::{cell::RefCell, io, io::Write};

#[path = "incremental_owner_closure_report.rs"]
mod report;
pub use report::UnsupportedWorldStateOwnersV1;

/// Typed owner evidence at one exact RootSet. This is deliberately separate
/// from a World acceptance/activation token: unsupported fields remain in the
/// diagnostic and callers must keep failing closed while any remain.
pub struct WorldStateOwnerClosureV1 {
    root_set_digest: [u8; 32],
    report: UnsupportedWorldStateOwnersV1,
    families: record_families::RecordFamilyQualificationsV1,
    memory: MemoryBudget,
    _charge: MemoryReservation,
}

impl WorldStateOwnerClosureV1 {
    pub fn root_set_digest(&self) -> [u8; 32] {
        self.root_set_digest
    }

    pub fn report(&self) -> &UnsupportedWorldStateOwnersV1 {
        &self.report
    }

    pub fn uses_budget(&self, memory: &MemoryBudget) -> bool {
        self.memory.same_pool(memory)
    }
}

#[path = "incremental_owner_closure_module_instances.rs"]
mod module_instances;
#[path = "incremental_owner_closure_module_marketplace.rs"]
mod module_marketplace;
#[path = "incremental_owner_closure_record_families.rs"]
mod record_families;
#[path = "incremental_owner_closure_typed_maps.rs"]
mod typed_maps;

const OWNER_SCAN_METADATA_BYTES: usize = 4096;
const U64_SEMANTIC_BYTES: u64 = (SEMANTIC_KEY_DOMAIN.len() + 1) as u64;
const ROOT_SET_CANONICAL_MAX_BYTES: usize =
    b"oasis7.iws.root-set.v1\0".len() + 4 + 2 + 256 + 48 + 6 * STATE_ROOT_BYTES;

#[derive(Debug, Clone, Copy, Default)]
struct SeenField {
    metadata: u8,
    entries: u8,
}

#[derive(Debug)]
pub enum WorldStateOwnerError {
    Scan(String),
    RootSet(ExecutionError),
    Value(ValueTreeError),
    Memory(oasis7_proto::memory_budget::MemoryLimitExceeded),
    ResourceLimited(&'static str),
    Invalid(&'static str),
}
impl std::fmt::Display for WorldStateOwnerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Scan(error) => write!(f, "WorldState owner scan: {error}"),
            Self::RootSet(error) => write!(f, "WorldState owner RootSet: {error}"),
            Self::Value(error) => error.fmt(f),
            Self::Memory(error) => error.fmt(f),
            Self::ResourceLimited(error) => write!(f, "WorldState owner resource limited: {error}"),
            Self::Invalid(error) => write!(f, "WorldState owner closure: {error}"),
        }
    }
}
impl std::error::Error for WorldStateOwnerError {}

#[path = "incremental_owner_key_probe.rs"]
mod key_probe;
use key_probe::{OwnerKeyKind, OwnerSemanticKeyProbe};
#[path = "incremental_owner_closure_members.rs"]
mod members;
#[cfg(test)]
use crate::incremental_projection::FieldDescriptor;
#[cfg(test)]
use members::TextByteOwnerField;
use members::{
    OwnerMemberProfile, id_set_field, id_set_key_kind, number_map_field, number_map_profile,
    read_text_byte_member, read_typed_member, read_u64_entry, registered_descriptor,
    text_byte_field, u64_field,
};

/// Scan all six namespaces and bind every encountered structural key to the
/// frozen WorldState descriptor table. `verify_state_values` must already have
/// established every value-tree closure. This function adds owner typing for
/// the implemented scalar-u64, ID-set, number-map, text-map and byte-map
/// descriptors and checks required metadata/member records for the closed
/// owner families connected here. Family qualifiers run only when their
/// format markers are present; absent families remain explicit unsupported
/// fields. Partial or malformed marked families fail closed.
/// The roots scanned are taken directly from `root_set`; the returned
/// diagnostic binds their complete world/genesis/height/tick/root identity.
/// Callers must reject the incomplete report before issuing a profile-3 receipt.
pub fn verify_world_state_owner_closure_v1<S: MerkleNodeReader, V: ValueNodeReader>(
    root_set: &RootSetV1,
    state: &S,
    values: &mut ValueReadContext<'_, V>,
    state_io: &mut StateScanBudget,
    max_value_bytes: u64,
    cancelled: impl FnMut() -> bool,
) -> Result<WorldStateOwnerClosureV1, WorldStateOwnerError> {
    if state.allocation_class() != Some(values.class)
        || !state
            .allocation_budget()
            .is_some_and(|pool| pool.same_pool(values.memory))
    {
        return Err(WorldStateOwnerError::Invalid("owner source pool/class"));
    }
    let memory = values.memory;
    let root_set_charge = memory
        .reserve(ROOT_SET_CANONICAL_MAX_BYTES, values.class)
        .map_err(WorldStateOwnerError::Memory)?;
    let root_set_digest = root_set.digest().map_err(WorldStateOwnerError::RootSet)?;
    drop(root_set_charge);

    let seen_bytes = WORLD_STATE_FIELDS
        .len()
        .checked_mul(std::mem::size_of::<SeenField>())
        .ok_or(WorldStateOwnerError::Invalid("owner schema size overflow"))?;
    let schema_charge = memory
        .reserve(OWNER_SCAN_METADATA_BYTES.max(seen_bytes), values.class)
        .map_err(WorldStateOwnerError::Memory)?;
    let cancelled = RefCell::new(cancelled);
    let mut seen = Vec::with_capacity(WORLD_STATE_FIELDS.len());
    seen.resize(WORLD_STATE_FIELDS.len(), SeenField::default());
    if seen.capacity() * std::mem::size_of::<SeenField>() > schema_charge.bytes() {
        return Err(WorldStateOwnerError::Invalid("owner schema allocation"));
    }
    let mut module_instance_coverage = module_instances::Coverage::default();
    let mut unknown_owner = false;
    for root in &root_set.state {
        let mut scan = StateScanContext {
            source: state,
            memory,
            class: values.class,
            io: state_io,
        };
        let result = scan.visit_entries_with_reader(
            root,
            |entry, scan_reader| {
                if (cancelled.borrow_mut())() {
                    return Err(WorldStateOwnerError::Value(ValueTreeError::Cancelled));
                }
                if entry.namespace != root.namespace {
                    return Err(WorldStateOwnerError::Invalid(
                        "entry namespace/root mismatch",
                    ));
                }
                let parsed =
                    crate::incremental_world_field_key::WorldFieldKeyV1::from_bytes(&entry.key)
                        .map_err(WorldStateOwnerError::Invalid)?;
                if parsed.namespace != root.namespace {
                    return Err(WorldStateOwnerError::Invalid(
                        "field namespace/root mismatch",
                    ));
                }
                if module_instances::handles_name(parsed.name)
                    && module_instances::visit_entry(
                        &mut module_instance_coverage,
                        root,
                        entry,
                        scan_reader,
                        values,
                        max_value_bytes,
                        &mut || (cancelled.borrow_mut())(),
                    )?
                {
                    return Ok(());
                }
                let Some((index, field)) = registered_descriptor(
                    parsed.owner,
                    parsed.namespace,
                    parsed.shape,
                    parsed.name,
                )?
                else {
                    unknown_owner = true;
                    return Ok(());
                };
                let key = WorldFieldKeyV1::new(field, parsed.kind, parsed.semantic_key)
                    .map_err(WorldStateOwnerError::Invalid)?;
                if key.as_bytes() != entry.key.as_slice() {
                    return Err(WorldStateOwnerError::Invalid(
                        "registered field key mismatch",
                    ));
                }
                match parsed.kind {
                    WorldFieldRecordKindV1::Metadata => {
                        seen[index].metadata = seen[index].metadata.saturating_add(1);
                        read_field_presence_v1(
                            &entry.value,
                            &key,
                            values,
                            PresenceRecordLimitsV1 {
                                semantic_bytes: 0,
                                record_bytes: 512,
                            },
                            &mut io::sink(),
                            || (cancelled.borrow_mut())(),
                        )
                        .map_err(WorldStateOwnerError::Value)?;
                    }
                    WorldFieldRecordKindV1::Entry if let Some(scalar) = u64_field(field) => {
                        seen[index].entries = seen[index].entries.saturating_add(1);
                        let mut cancel_now = || (cancelled.borrow_mut())();
                        read_u64_entry(scalar, field, key, &entry.value, values, &mut cancel_now)?;
                    }
                    WorldFieldRecordKindV1::Entry if let Some(set) = id_set_field(field) => {
                        if field.owner != FieldOwner::WorldState
                            || field.shape != FieldShape::Set
                            || field.destination
                                != FieldDestination::State(StateNamespaceV1::Authorization)
                        {
                            return Err(WorldStateOwnerError::Invalid(
                                "world ID set descriptor registration",
                            ));
                        }
                        let mut cancel_now = || (cancelled.borrow_mut())();
                        read_typed_member(
                            &entry.value,
                            &key,
                            OwnerMemberProfile {
                                key_kind: id_set_key_kind(set),
                                codec: MemberPayloadCodecV1::Unit,
                                payload_bytes: 0,
                                max_record_bytes: max_value_bytes,
                            },
                            values,
                            &mut cancel_now,
                        )?;
                    }
                    WorldFieldRecordKindV1::Entry if let Some(map) = number_map_field(field) => {
                        if field.owner != FieldOwner::WorldState
                            || field.shape != FieldShape::Map
                            || field.destination != FieldDestination::State(map.namespace())
                        {
                            return Err(WorldStateOwnerError::Invalid(
                                "world number map descriptor registration",
                            ));
                        }
                        let (key_kind, codec) = number_map_profile(map);
                        let mut cancel_now = || (cancelled.borrow_mut())();
                        read_typed_member(
                            &entry.value,
                            &key,
                            OwnerMemberProfile {
                                key_kind,
                                codec,
                                payload_bytes: if codec == MemberPayloadCodecV1::U128 {
                                    16
                                } else {
                                    8
                                },
                                max_record_bytes: max_value_bytes,
                            },
                            values,
                            &mut cancel_now,
                        )?;
                    }
                    WorldFieldRecordKindV1::Entry | WorldFieldRecordKindV1::Bytes
                        if let Some(owner) = text_byte_field(field) =>
                    {
                        seen[index].entries = seen[index].entries.saturating_add(1);
                        let mut cancel_now = || (cancelled.borrow_mut())();
                        read_text_byte_member(
                            owner,
                            field,
                            &key,
                            &entry.value,
                            values,
                            max_value_bytes,
                            &mut cancel_now,
                        )?;
                    }
                    WorldFieldRecordKindV1::Entry if typed_maps::is_installed_target(field) => {
                        seen[index].entries = seen[index].entries.saturating_add(1);
                        let mut cancel_now = || (cancelled.borrow_mut())();
                        typed_maps::validate_installed_target_member(
                            field,
                            entry,
                            parsed,
                            values,
                            max_value_bytes,
                            &mut cancel_now,
                        )?;
                    }
                    WorldFieldRecordKindV1::Entry if typed_maps::is_world_balance(field) => {
                        seen[index].entries = seen[index].entries.saturating_add(1);
                        let mut cancel_now = || (cancelled.borrow_mut())();
                        typed_maps::validate_world_balance_member(
                            root,
                            field,
                            entry,
                            parsed,
                            values,
                            max_value_bytes,
                            &mut cancel_now,
                        )?;
                    }
                    WorldFieldRecordKindV1::Entry
                        if module_marketplace::field_from_descriptor(field).is_some() =>
                    {
                        seen[index].entries = seen[index].entries.saturating_add(1);
                        let mut cancel_now = || (cancelled.borrow_mut())();
                        module_marketplace::validate_member(
                            field,
                            entry,
                            parsed,
                            scan_reader,
                            values,
                            max_value_bytes,
                            &mut cancel_now,
                        )?;
                    }
                    WorldFieldRecordKindV1::Entry
                        if record_families::family_for_descriptor(field).is_some() =>
                    {
                        seen[index].entries = seen[index].entries.saturating_add(1);
                    }
                    WorldFieldRecordKindV1::Entry
                        if record_families::is_world_rules_parent(field) =>
                    {
                        seen[index].entries = seen[index].entries.saturating_add(1);
                    }
                    _ if u64_field(field).is_some()
                        || id_set_field(field).is_some()
                        || number_map_field(field).is_some()
                        || text_byte_field(field).is_some()
                        || typed_maps::is_installed_target(field)
                        || typed_maps::is_world_balance(field)
                        || module_marketplace::field_from_descriptor(field).is_some()
                        || record_families::family_for_descriptor(field).is_some()
                        || record_families::is_world_rules_parent(field) =>
                    {
                        return Err(WorldStateOwnerError::Invalid(
                            "unexpected typed owner record kind",
                        ));
                    }
                    _ => {
                        // Other owner records have bounded generic value
                        // closure, but remain untyped and are listed as
                        // unsupported below.
                    }
                }
                Ok(())
            },
            || (cancelled.borrow_mut())(),
        );
        match result {
            Ok(_) => {}
            Err(StateScanError::Visitor(error)) => return Err(error),
            Err(StateScanError::Cancelled) => {
                return Err(WorldStateOwnerError::Value(ValueTreeError::Cancelled));
            }
            Err(StateScanError::Memory(error)) => return Err(WorldStateOwnerError::Memory(error)),
            Err(StateScanError::Tree(error)) => {
                return Err(WorldStateOwnerError::Scan(error));
            }
            Err(StateScanError::Invalid(error)) => {
                return Err(WorldStateOwnerError::Invalid(error));
            }
            Err(StateScanError::ResourceLimited) => {
                return Err(WorldStateOwnerError::ResourceLimited("scan allowance"));
            }
        }
    }
    module_instances::finish(&module_instance_coverage)?;
    if (cancelled.borrow_mut())() {
        return Err(WorldStateOwnerError::Value(ValueTreeError::Cancelled));
    }
    let (family_coverage, family_qualifications) = record_families::verify_present_families(
        root_set,
        &root_set_digest,
        state,
        values,
        state_io,
        max_value_bytes,
        &cancelled,
        &seen,
        WORLD_STATE_FIELDS,
    )?;
    if (cancelled.borrow_mut())() {
        return Err(WorldStateOwnerError::Value(ValueTreeError::Cancelled));
    }

    let unsupported_capacity =
        WORLD_STATE_FIELDS
            .len()
            .checked_add(3)
            .ok_or(WorldStateOwnerError::Invalid(
                "owner diagnostic size overflow",
            ))?;
    let fields_bytes = unsupported_capacity
        .checked_mul(std::mem::size_of::<&'static str>())
        .ok_or(WorldStateOwnerError::Invalid(
            "owner diagnostic size overflow",
        ))?;
    let fields_charge = memory
        .reserve(fields_bytes, values.class)
        .map_err(WorldStateOwnerError::Memory)?;
    let mut unsupported = Vec::with_capacity(unsupported_capacity);
    if unsupported.capacity() * std::mem::size_of::<&'static str>() > fields_charge.bytes() {
        return Err(WorldStateOwnerError::Invalid("owner diagnostic allocation"));
    }

    let mut checked_u64_fields = 0u8;
    let mut checked_id_set_fields = 0u8;
    let mut checked_number_map_fields = 0u8;
    let mut checked_text_byte_fields = 0u8;
    let mut checked_installed_target_fields = 0u8;
    let mut checked_world_balance_fields = 0u8;
    let mut checked_module_marketplace_fields = 0u8;
    let mut checked_governance_fields = 0u8;
    let mut checked_factory_authority_fields = 0u8;
    let mut checked_main_token_policy_fields = 0u8;
    let mut checked_material_fields = 0u8;
    let mut checked_logistics_fields = 0u8;
    let mut checked_fixed_economy_fields = 0u8;
    let mut checked_agent_authority_fields = 0u8;
    let mut checked_reward_fields = 0u8;
    let mut checked_organization_fields = 0u8;
    let mut checked_supply_fields = 0u8;
    let mut checked_diplomacy_fields = 0u8;
    for (index, field) in WORLD_STATE_FIELDS.iter().copied().enumerate() {
        let FieldDestination::State(_) = field.destination else {
            continue;
        };
        if let Some(scalar) = u64_field(field) {
            if seen[index].metadata != 1 || seen[index].entries != 1 {
                return Err(WorldStateOwnerError::Invalid(
                    "required scalar-u64 metadata/entry missing or duplicate",
                ));
            }
            if scalar.descriptor().ok() != Some(field) {
                return Err(WorldStateOwnerError::Invalid("scalar-u64 descriptor"));
            }
            checked_u64_fields = checked_u64_fields.saturating_add(1);
        } else if let Some(set) = id_set_field(field) {
            if seen[index].metadata != 1 {
                return Err(WorldStateOwnerError::Invalid(
                    "required ID-set metadata missing or duplicate",
                ));
            }
            if field.owner != FieldOwner::WorldState
                || field.shape != FieldShape::Set
                || field.destination != FieldDestination::State(StateNamespaceV1::Authorization)
                || set.name() != field.name
            {
                return Err(WorldStateOwnerError::Invalid("ID-set descriptor"));
            }
            checked_id_set_fields = checked_id_set_fields.saturating_add(1);
        } else if let Some(map) = number_map_field(field) {
            if seen[index].metadata != 1 {
                return Err(WorldStateOwnerError::Invalid(
                    "required number-map metadata missing or duplicate",
                ));
            }
            if field.owner != FieldOwner::WorldState
                || field.shape != FieldShape::Map
                || field.destination != FieldDestination::State(map.namespace())
                || map.name() != field.name
            {
                return Err(WorldStateOwnerError::Invalid("number-map descriptor"));
            }
            checked_number_map_fields = checked_number_map_fields.saturating_add(1);
        } else if let Some(owner) = text_byte_field(field) {
            if seen[index].metadata != 1 {
                return Err(WorldStateOwnerError::Invalid(
                    "required text/bytes metadata missing or duplicate",
                ));
            }
            if !owner.descriptor_matches(field) {
                return Err(WorldStateOwnerError::Invalid("text/bytes owner descriptor"));
            }
            checked_text_byte_fields = checked_text_byte_fields.saturating_add(1);
        } else if typed_maps::is_installed_target(field) {
            if seen[index].metadata != 1 {
                return Err(WorldStateOwnerError::Invalid(
                    "required installed-target metadata missing or duplicate",
                ));
            }
            if !typed_maps::valid_installed_target_descriptor(field) {
                return Err(WorldStateOwnerError::Invalid(
                    "installed-target descriptor registration",
                ));
            }
            checked_installed_target_fields = checked_installed_target_fields.saturating_add(1);
        } else if typed_maps::is_world_balance(field) {
            if seen[index].metadata != 1 {
                return Err(WorldStateOwnerError::Invalid(
                    "required world-balance metadata missing or duplicate",
                ));
            }
            if !typed_maps::valid_world_balance_descriptor(field) {
                return Err(WorldStateOwnerError::Invalid(
                    "world-balance descriptor registration",
                ));
            }
            checked_world_balance_fields = checked_world_balance_fields.saturating_add(1);
        } else if module_marketplace::field_from_descriptor(field).is_some() {
            if seen[index].metadata != 1 {
                return Err(WorldStateOwnerError::Invalid(
                    "required module marketplace metadata missing or duplicate",
                ));
            }
            if !module_marketplace::valid_descriptor(field) {
                return Err(WorldStateOwnerError::Invalid(
                    "module marketplace descriptor registration",
                ));
            }
            checked_module_marketplace_fields = checked_module_marketplace_fields.saturating_add(1);
        } else if let Some(family) = record_families::family_for_descriptor(field) {
            if seen[index].metadata != 1 {
                return Err(WorldStateOwnerError::Invalid(
                    "required record-family metadata missing or duplicate",
                ));
            }
            match family {
                record_families::RecordFamily::Governance if family_coverage.governance => {
                    checked_governance_fields = checked_governance_fields.saturating_add(1);
                }
                record_families::RecordFamily::FactoryAuthority
                    if family_coverage.factory_authority =>
                {
                    checked_factory_authority_fields =
                        checked_factory_authority_fields.saturating_add(1);
                }
                record_families::RecordFamily::MainTokenPolicy
                    if family_coverage.main_token_policy =>
                {
                    checked_main_token_policy_fields =
                        checked_main_token_policy_fields.saturating_add(1);
                }
                record_families::RecordFamily::Material if family_coverage.material => {
                    checked_material_fields = checked_material_fields.saturating_add(1);
                }
                record_families::RecordFamily::Logistics if family_coverage.logistics => {
                    checked_logistics_fields = checked_logistics_fields.saturating_add(1);
                }
                record_families::RecordFamily::FixedEconomy if family_coverage.fixed_economy => {
                    checked_fixed_economy_fields = checked_fixed_economy_fields.saturating_add(1);
                }
                record_families::RecordFamily::AgentAuthority
                    if family_coverage.agent_authority =>
                {
                    checked_agent_authority_fields =
                        checked_agent_authority_fields.saturating_add(1);
                }
                record_families::RecordFamily::Reward if family_coverage.reward => {
                    checked_reward_fields = checked_reward_fields.saturating_add(1);
                }
                record_families::RecordFamily::Diplomacy if family_coverage.diplomacy => {
                    checked_diplomacy_fields = checked_diplomacy_fields.saturating_add(1);
                }
                _ => unsupported.push(field.name),
            }
        } else {
            if seen[index].metadata != 1 {
                return Err(WorldStateOwnerError::Invalid(
                    "required field metadata missing or duplicate",
                ));
            }
            unsupported.push(field.name);
        }
    }
    // Organization and Supply records are nested children of the single
    // `world_rules` descriptor, not top-level WorldState descriptors. Their
    // counts describe the two fully validated child maps after the parent
    // family qualifier succeeds.
    if family_coverage.organization {
        checked_organization_fields = record_families::ORGANIZATION_FIELD_COUNT;
    }
    if family_coverage.supply {
        checked_supply_fields = record_families::SUPPLY_FIELD_COUNT;
    }
    if checked_installed_target_fields != typed_maps::INSTALLED_TARGET_FIELD_COUNT
        || checked_world_balance_fields != typed_maps::WORLD_BALANCE_FIELD_COUNT
        || checked_module_marketplace_fields != module_marketplace::FIELD_COUNT
        || (family_coverage.governance
            && checked_governance_fields != record_families::GOVERNANCE_FIELD_COUNT)
        || (family_coverage.factory_authority
            && checked_factory_authority_fields != record_families::FACTORY_AUTHORITY_FIELD_COUNT)
        || (family_coverage.main_token_policy
            && checked_main_token_policy_fields != record_families::MAIN_TOKEN_POLICY_FIELD_COUNT)
        || (family_coverage.material
            && checked_material_fields != record_families::MATERIAL_FIELD_COUNT)
        || (family_coverage.logistics
            && checked_logistics_fields != record_families::LOGISTICS_FIELD_COUNT)
        || (family_coverage.fixed_economy
            && checked_fixed_economy_fields != record_families::FIXED_ECONOMY_FIELD_COUNT)
        || (family_coverage.agent_authority
            && checked_agent_authority_fields != record_families::AGENT_AUTHORITY_FIELD_COUNT)
        || (family_coverage.reward && checked_reward_fields != record_families::REWARD_FIELD_COUNT)
        || (family_coverage.organization
            && checked_organization_fields != record_families::ORGANIZATION_FIELD_COUNT)
        || (family_coverage.supply && checked_supply_fields != record_families::SUPPLY_FIELD_COUNT)
        || (family_coverage.diplomacy
            && checked_diplomacy_fields != record_families::DIPLOMACY_FIELD_COUNT)
    {
        return Err(WorldStateOwnerError::Invalid(
            "typed map owner descriptor coverage",
        ));
    }
    if unknown_owner {
        unsupported.push("unregistered-owner-key");
    }
    let checked_module_instance_fields = module_instances::FIELD_COUNT;
    // These registries are not yet joined to the WorldState descriptor table;
    // keep them explicit even if a particular root happens to contain no such
    // field. Absence is not proof of a complete Runtime/Cognition schema.
    unsupported.push("Runtime-owner-registry");
    unsupported.push("Cognition-owner-registry");
    if unsupported.len() > unsupported.capacity() {
        return Err(WorldStateOwnerError::Invalid("owner diagnostic capacity"));
    }
    let report = UnsupportedWorldStateOwnersV1 {
        root_set_digest,
        unsupported_fields: fields_charge.retain(unsupported),
        runtime_registry_missing: true,
        cognition_registry_missing: true,
        checked_u64_fields,
        checked_id_set_fields,
        checked_number_map_fields,
        checked_text_byte_fields,
        checked_installed_target_fields,
        checked_world_balance_fields,
        checked_module_instance_fields,
        checked_module_marketplace_fields,
        checked_governance_fields,
        checked_factory_authority_fields,
        checked_main_token_policy_fields,
        checked_material_fields,
        checked_logistics_fields,
        checked_fixed_economy_fields,
        checked_agent_authority_fields,
        checked_reward_fields,
        checked_organization_fields,
        checked_supply_fields,
        checked_diplomacy_fields,
    };
    drop(schema_charge);
    let closure_charge = memory
        .reserve(
            std::mem::size_of::<WorldStateOwnerClosureV1>(),
            values.class,
        )
        .map_err(WorldStateOwnerError::Memory)?;
    Ok(WorldStateOwnerClosureV1 {
        root_set_digest,
        report,
        families: family_qualifications,
        memory: memory.clone(),
        _charge: closure_charge,
    })
}

/// Compatibility diagnostic view. New endpoint code should retain the full
/// owner closure returned by `verify_world_state_owner_closure_v1` so typed
/// family qualifications cannot be discarded before changed-only dispatch.
pub fn verify_world_state_owner_coverage<S: MerkleNodeReader, V: ValueNodeReader>(
    root_set: &RootSetV1,
    state: &S,
    values: &mut ValueReadContext<'_, V>,
    state_io: &mut StateScanBudget,
    max_value_bytes: u64,
    cancelled: impl FnMut() -> bool,
) -> Result<ReservedValue<UnsupportedWorldStateOwnersV1>, WorldStateOwnerError> {
    let memory = values.memory;
    let class = values.class;
    let closure = verify_world_state_owner_closure_v1(
        root_set,
        state,
        values,
        state_io,
        max_value_bytes,
        cancelled,
    )?;
    let WorldStateOwnerClosureV1 {
        report,
        families,
        memory: _held_memory,
        _charge,
        ..
    } = closure;
    drop(families);
    drop(_held_memory);
    drop(_charge);
    let charge = memory
        .reserve(std::mem::size_of::<UnsupportedWorldStateOwnersV1>(), class)
        .map_err(WorldStateOwnerError::Memory)?;
    Ok(charge.retain(report))
}

#[cfg(test)]
#[path = "incremental_owner_closure_tests.rs"]
mod tests;
