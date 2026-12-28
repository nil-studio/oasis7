use super::{OwnerKeyKind, OwnerSemanticKeyProbe, WorldStateOwnerError};
use crate::{
    incremental_field_member::{
        MemberPayloadCodecV1, MemberRecordLimitsV1, WorldFieldKeyV1, read_member_record_v1,
    },
    incremental_module_marketplace::ModuleMarketplaceFieldV1,
    incremental_module_marketplace::bid_membership::GroupKeyV1,
    incremental_projection::{FieldDescriptor, FieldDestination, FieldOwner, FieldShape},
    incremental_semantic_key::{
        SemanticKeyBudget, SemanticKeyError, SemanticKeyRefV1, SemanticKeyV1, hash_semantic_key_v1,
        read_semantic_key_v1,
    },
    incremental_world_field_key::{
        WORLD_FIELD_KEY_MAX_BYTES, WorldFieldKeyRefV1, WorldFieldRecordKindV1,
    },
};
use oasis7_formal_protocol::{
    incremental_record_root::{RECORD_ROOT_BYTES, RecordRootRefV1},
    incremental_state::{
        MerkleNodeReader, StateEntryV1, StateNamespaceV1, StateRootV1, StateScanError,
        StateScanReader,
    },
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
use std::{
    cell::RefCell,
    io::{self, Write},
};

#[path = "incremental_owner_closure_module_marketplace_bids.rs"]
mod bids;

#[path = "incremental_owner_closure_module_marketplace_child.rs"]
mod child;
use child::{
    ChildPayloadKind, ChildSemantic, ChildValue, child_payload_kind, read_child_member,
    read_child_member_with_pair,
};
pub(super) const FIELD_COUNT: u8 = ModuleMarketplaceFieldV1::ALL.len() as u8;

const CHILD_SEMANTIC_CAPACITY: usize = 128;
const CHILD_ENTRY_KEY_WORKSPACE: usize = 512;

pub(super) fn field_from_descriptor(field: FieldDescriptor) -> Option<ModuleMarketplaceFieldV1> {
    ModuleMarketplaceFieldV1::from_name(field.name)
}

pub(super) fn valid_descriptor(field: FieldDescriptor) -> bool {
    field.owner == FieldOwner::WorldState
        && field.shape == FieldShape::Map
        && field.destination == FieldDestination::State(StateNamespaceV1::Business)
        && ModuleMarketplaceFieldV1::from_name(field.name)
            .is_some_and(|candidate| candidate.descriptor().ok() == Some(field))
}

fn map_scan_error(error: StateScanError<WorldStateOwnerError>) -> WorldStateOwnerError {
    match error {
        StateScanError::Visitor(error) => error,
        StateScanError::Tree(error) => WorldStateOwnerError::Scan(error),
        StateScanError::Memory(error) => WorldStateOwnerError::Memory(error),
        StateScanError::Invalid(error) => WorldStateOwnerError::Invalid(error),
        StateScanError::ResourceLimited => {
            WorldStateOwnerError::ResourceLimited("module marketplace child scan")
        }
        StateScanError::Cancelled => WorldStateOwnerError::Value(ValueTreeError::Cancelled),
    }
}

fn map_scan_lookup_error(error: StateScanError<String>) -> WorldStateOwnerError {
    match error {
        StateScanError::Visitor(error) | StateScanError::Tree(error) => {
            WorldStateOwnerError::Scan(error)
        }
        StateScanError::Memory(error) => WorldStateOwnerError::Memory(error),
        StateScanError::Invalid(error) => WorldStateOwnerError::Invalid(error),
        StateScanError::ResourceLimited => {
            WorldStateOwnerError::ResourceLimited("module marketplace child lookup")
        }
        StateScanError::Cancelled => WorldStateOwnerError::Value(ValueTreeError::Cancelled),
    }
}

fn make_semantic_key<K: SemanticKeyV1 + ?Sized, R: ValueNodeReader>(
    field: FieldDescriptor,
    semantic: &K,
    values: &ValueReadContext<'_, R>,
    key_work: &mut SemanticKeyBudget,
    max_value_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<WorldFieldKeyV1, WorldStateOwnerError> {
    let key = hash_semantic_key_v1(
        semantic,
        values.memory,
        values.class,
        key_work,
        &mut *cancelled,
    )
    .map_err(|error| match error {
        SemanticKeyError::Memory(error) => WorldStateOwnerError::Memory(error),
        SemanticKeyError::ResourceLimited => {
            WorldStateOwnerError::ResourceLimited("module marketplace semantic key")
        }
        SemanticKeyError::Cancelled => WorldStateOwnerError::Value(ValueTreeError::Cancelled),
        SemanticKeyError::Invalid(reason) => WorldStateOwnerError::Invalid(reason),
    })?;
    if key.encoded_bytes > max_value_bytes {
        return Err(WorldStateOwnerError::ResourceLimited(
            "module marketplace semantic key",
        ));
    }
    WorldFieldKeyV1::new(field, WorldFieldRecordKindV1::Entry, Some(key.digest))
        .map_err(WorldStateOwnerError::Invalid)
}

fn make_text_key<R: ValueNodeReader>(
    field: FieldDescriptor,
    text: &'static str,
    values: &ValueReadContext<'_, R>,
    key_work: &mut SemanticKeyBudget,
    max_value_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<WorldFieldKeyV1, WorldStateOwnerError> {
    make_semantic_key(field, text, values, key_work, max_value_bytes, cancelled)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Reads a bid member through the caller's shared scan, value and cancellation budgets."
)]
fn read_bid_member<M, R, C>(
    child: &StateRootV1,
    state_reader: &StateScanReader<'_, M, C>,
    field: FieldDescriptor,
    bid_id: u64,
    name: &'static str,
    values: &mut ValueReadContext<'_, R>,
    key_work: &mut SemanticKeyBudget,
    max_value_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<ChildValue, WorldStateOwnerError>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    C: FnMut() -> bool,
{
    let semantic = (("bid", bid_id), name);
    let key = make_semantic_key(
        field,
        &semantic,
        values,
        key_work,
        max_value_bytes,
        cancelled,
    )?;
    read_bid_value_at_key(
        child,
        state_reader,
        field,
        &key,
        ChildSemantic::Bid {
            bid_id,
            field: name,
        },
        key_work,
        values,
        max_value_bytes,
        cancelled,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Reads a scalar child while preserving the active owner's shared budgets and cancellation."
)]
fn read_bid_field<M, R, C>(
    child: &StateRootV1,
    state_reader: &StateScanReader<'_, M, C>,
    field: FieldDescriptor,
    name: &'static str,
    values: &mut ValueReadContext<'_, R>,
    key_work: &mut SemanticKeyBudget,
    max_value_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<ChildValue, WorldStateOwnerError>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    C: FnMut() -> bool,
{
    let key = make_text_key(field, name, values, key_work, max_value_bytes, cancelled)?;
    read_bid_value_at_key(
        child,
        state_reader,
        field,
        &key,
        ChildSemantic::Field(name),
        key_work,
        values,
        max_value_bytes,
        cancelled,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Authenticates one typed bid value with the caller's scan, value and cancellation context."
)]
fn read_bid_value_at_key<M, R, C>(
    child: &StateRootV1,
    state_reader: &StateScanReader<'_, M, C>,
    field: FieldDescriptor,
    key: &WorldFieldKeyV1,
    expected: ChildSemantic,
    key_work: &mut SemanticKeyBudget,
    values: &mut ValueReadContext<'_, R>,
    max_value_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<ChildValue, WorldStateOwnerError>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    C: FnMut() -> bool,
{
    read_value_at_key(
        child,
        state_reader,
        field,
        key,
        expected,
        None,
        key_work,
        values,
        max_value_bytes,
        cancelled,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Authenticates one identity text through the active scan with the pair-order digest prefix."
)]
fn read_bid_text_digest<M, R, C>(
    child: &StateRootV1,
    state_reader: &StateScanReader<'_, M, C>,
    field: FieldDescriptor,
    key: &impl SemanticKeyV1,
    expected: ChildSemantic,
    order_id: u64,
    values: &mut ValueReadContext<'_, R>,
    key_work: &mut SemanticKeyBudget,
    max_value_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<[u8; 32], WorldStateOwnerError>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    C: FnMut() -> bool,
{
    let key = make_semantic_key(field, key, values, key_work, max_value_bytes, cancelled)?;
    match read_value_at_key(
        child,
        state_reader,
        field,
        &key,
        expected,
        Some(order_id),
        key_work,
        values,
        max_value_bytes,
        cancelled,
    )? {
        ChildValue::TextPairDigest(digest) => Ok(digest),
        _ => Err(WorldStateOwnerError::Invalid(
            "module bid pair text profile",
        )),
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Authenticates one child key under shared state, value, memory and cancellation budgets."
)]
fn read_value_at_key<M, R, C>(
    child: &StateRootV1,
    state_reader: &StateScanReader<'_, M, C>,
    field: FieldDescriptor,
    key: &WorldFieldKeyV1,
    expected: ChildSemantic,
    pair_order_id: Option<u64>,
    key_work: &mut SemanticKeyBudget,
    values: &mut ValueReadContext<'_, R>,
    max_value_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<ChildValue, WorldStateOwnerError>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    C: FnMut() -> bool,
{
    let Some(value) = state_reader
        .get(child, key.as_bytes())
        .map_err(map_scan_lookup_error)?
    else {
        return Err(WorldStateOwnerError::Invalid(
            "module marketplace bid member missing",
        ));
    };
    let _entry_key = values
        .memory
        .reserve(CHILD_ENTRY_KEY_WORKSPACE, values.class)
        .map_err(WorldStateOwnerError::Memory)?;
    if key.as_bytes().len() > WORLD_FIELD_KEY_MAX_BYTES {
        return Err(WorldStateOwnerError::Invalid(
            "module marketplace bid key length",
        ));
    }
    let mut owned_key = Vec::new();
    owned_key
        .try_reserve_exact(key.as_bytes().len())
        .map_err(|_| WorldStateOwnerError::ResourceLimited("module marketplace bid key"))?;
    if owned_key.capacity() > CHILD_ENTRY_KEY_WORKSPACE {
        return Err(WorldStateOwnerError::Invalid(
            "module marketplace bid key allocation",
        ));
    }
    owned_key.extend_from_slice(key.as_bytes());
    let entry = StateEntryV1 {
        namespace: child.namespace,
        key: owned_key,
        value,
    };
    let (actual_semantic, value) = match pair_order_id {
        Some(order_id) => read_child_member_with_pair(
            &entry,
            field,
            order_id,
            key_work,
            values,
            max_value_bytes,
            cancelled,
        )?,
        None => read_child_member(&entry, field, values, max_value_bytes, cancelled)?,
    };
    if actual_semantic != expected {
        return Err(WorldStateOwnerError::Invalid(
            "module marketplace bid member identity",
        ));
    }
    Ok(value)
}

fn validate_child_entries<M, V, C, F>(
    child: &StateRootV1,
    state_reader: &StateScanReader<'_, M, C>,
    descriptor: FieldDescriptor,
    values: &mut ValueReadContext<'_, V>,
    max_value_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
    mut visit: F,
) -> Result<u64, WorldStateOwnerError>
where
    M: MerkleNodeReader,
    V: ValueNodeReader,
    C: FnMut() -> bool,
    F: FnMut(ChildSemantic, ChildValue) -> Result<(), WorldStateOwnerError>,
{
    state_reader
        .visit_entries(child, |entry| {
            let (semantic, value) =
                read_child_member(entry, descriptor, values, max_value_bytes, cancelled)?;
            visit(semantic, value)
        })
        .map_err(map_scan_error)
}

fn read_outer_child<R: ValueNodeReader>(
    owner: ModuleMarketplaceFieldV1,
    field: FieldDescriptor,
    entry: &StateEntryV1,
    parsed: WorldFieldKeyRefV1<'_>,
    values: &mut ValueReadContext<'_, R>,
    max_value_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<StateRootV1, WorldStateOwnerError> {
    let key = WorldFieldKeyV1::new(field, parsed.kind, parsed.semantic_key)
        .map_err(WorldStateOwnerError::Invalid)?;
    if key.as_bytes() != entry.key.as_slice() {
        return Err(WorldStateOwnerError::Invalid(
            "module marketplace outer field key mismatch",
        ));
    }
    let mut outer_key = OwnerSemanticKeyProbe::new(OwnerKeyKind::Text, max_value_bytes);
    let mut bytes = [0; RECORD_ROOT_BYTES];
    let info = read_member_record_v1(
        &entry.value,
        &key,
        values,
        MemberRecordLimitsV1 {
            semantic_bytes: max_value_bytes,
            payload_bytes: RECORD_ROOT_BYTES as u64,
            record_bytes: max_value_bytes,
        },
        &mut outer_key,
        &mut &mut bytes[..],
        &mut *cancelled,
    );
    if outer_key.invalid {
        return Err(WorldStateOwnerError::Invalid(
            "module marketplace outer semantic key",
        ));
    }
    let info = info.map_err(WorldStateOwnerError::Value)?;
    if !outer_key.finish() {
        return Err(WorldStateOwnerError::Invalid(
            "module marketplace outer semantic key framing",
        ));
    }
    if info.codec != MemberPayloadCodecV1::RecordRoot
        || info.payload_bytes != RECORD_ROOT_BYTES as u64
    {
        return Err(WorldStateOwnerError::Invalid(
            "module marketplace outer record-root profile",
        ));
    }
    let reference = RecordRootRefV1::from_canonical_bytes(&bytes)
        .map_err(|_| WorldStateOwnerError::Invalid("module marketplace record root"))?;
    let digest = parsed.semantic_key.ok_or(WorldStateOwnerError::Invalid(
        "module marketplace owner digest missing",
    ))?;
    let child = reference
        .validate_binding(&owner.schema(), &digest, StateNamespaceV1::Business)
        .map_err(|_| WorldStateOwnerError::Invalid("module marketplace root binding"))?
        .clone();
    Ok(child)
}

#[path = "incremental_owner_marketplace_visual.rs"]
mod visual;
use visual::validate_visual;

fn validate_listing<M, V, C>(
    child: &StateRootV1,
    reader: &StateScanReader<'_, M, C>,
    field: FieldDescriptor,
    values: &mut ValueReadContext<'_, V>,
    max_value_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), WorldStateOwnerError>
where
    M: MerkleNodeReader,
    V: ValueNodeReader,
    C: FnMut() -> bool,
{
    let mut seen = 0u8;
    validate_child_entries(
        child,
        reader,
        field,
        values,
        max_value_bytes,
        cancelled,
        |semantic, value| {
            let ChildSemantic::Field(name) = semantic else {
                return Err(WorldStateOwnerError::Invalid(
                    "module listing unexpected pair key",
                ));
            };
            let (bit, expected_kind) = match name {
                "order_id" => (1 << 0, ChildPayloadKind::U64),
                "seller_agent_id" => (1 << 1, ChildPayloadKind::Text),
                "price_kind" => (1 << 2, ChildPayloadKind::U64),
                "price_amount" => (1 << 3, ChildPayloadKind::I64),
                "listed_at" => (1 << 4, ChildPayloadKind::U64),
                _ => {
                    return Err(WorldStateOwnerError::Invalid(
                        "module listing unknown child field",
                    ));
                }
            };
            if seen & bit != 0 || child_payload_kind(name) != Some(expected_kind) {
                return Err(WorldStateOwnerError::Invalid(
                    "module listing duplicate/profile",
                ));
            }
            let valid_value = match (name, value) {
                ("order_id" | "listed_at", ChildValue::U64(_))
                | ("seller_agent_id", ChildValue::Text)
                | ("price_amount", ChildValue::I64(_)) => true,
                ("price_kind", ChildValue::U64(value)) => value <= 1,
                _ => false,
            };
            if !valid_value {
                return Err(WorldStateOwnerError::Invalid("module listing child value"));
            }
            seen |= bit;
            Ok(())
        },
    )?;
    if seen != 0b1_1111 {
        return Err(WorldStateOwnerError::Invalid(
            "module listing child closure",
        ));
    }
    Ok(())
}

pub(super) fn validate_member<M, R, C>(
    field: FieldDescriptor,
    entry: &StateEntryV1,
    parsed: WorldFieldKeyRefV1<'_>,
    state_reader: &StateScanReader<'_, M, C>,
    values: &mut ValueReadContext<'_, R>,
    max_value_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), WorldStateOwnerError>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    C: FnMut() -> bool,
{
    let Some(owner) = field_from_descriptor(field) else {
        return Err(WorldStateOwnerError::Invalid(
            "module marketplace field descriptor",
        ));
    };
    if !valid_descriptor(field)
        || parsed.owner != FieldOwner::WorldState
        || parsed.namespace != StateNamespaceV1::Business
        || parsed.shape != FieldShape::Map
        || parsed.kind != WorldFieldRecordKindV1::Entry
        || entry.namespace != StateNamespaceV1::Business
    {
        return Err(WorldStateOwnerError::Invalid(
            "module marketplace descriptor/member binding",
        ));
    }
    if !state_reader.source_matches(values.memory, values.class) {
        return Err(WorldStateOwnerError::Invalid(
            "module marketplace state/value pool binding",
        ));
    }
    let child = read_outer_child(
        owner,
        field,
        entry,
        parsed,
        values,
        max_value_bytes,
        cancelled,
    )?;
    let mut key_work = SemanticKeyBudget {
        bytes_remaining: max_value_bytes,
    };
    match owner {
        ModuleMarketplaceFieldV1::VisualEntities => validate_visual(
            &child,
            state_reader,
            field,
            values,
            max_value_bytes,
            cancelled,
        ),
        ModuleMarketplaceFieldV1::ArtifactListings => validate_listing(
            &child,
            state_reader,
            field,
            values,
            max_value_bytes,
            cancelled,
        ),
        ModuleMarketplaceFieldV1::ArtifactBids => bids::validate_bids(
            &child,
            state_reader,
            field,
            values,
            &mut key_work,
            max_value_bytes,
            cancelled,
        ),
    }
}
