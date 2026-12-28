//! Single-position bid list mutations over the authenticated marketplace child.
//!
//! The persistent AVL maps source Vec ordinals to monotonic internal bid IDs.
//! A caller must supply the exact current RecordRootRef produced by the owner
//! qualification path. This module preserves Vec order and payload IDs; it does
//! not authorize a bid event or qualify the complete World.
use super::{
    ModuleMarketplaceFieldV1, RECORD_TREE_LABELS, SemanticKeyBuffer, append_member, bid_index,
    map_semantic_error, tree_policy,
};
use crate::{
    incremental_field_member::{
        MemberPayloadCodecV1, MemberPayloadRefV1, MemberReadProfileV1, MemberRecordError,
        MemberRecordLimitsV1, MemberRecordWriteContext, WorldFieldKeyV1,
        read_member_record_profile_v1, write_member_record_v1,
    },
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1, lookup},
    incremental_inventory_value_read::InventoryValueReader,
    incremental_projection::FieldDescriptor,
    incremental_record_tree,
    incremental_semantic_key::{
        CanonicalSemanticKeyRefV1, SemanticKeyBudget, SemanticKeyV1, hash_semantic_key_v1,
    },
    incremental_world_field_key::WorldFieldRecordKindV1,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, PreparedGuard},
    incremental_record_root::RecordRootRefV1,
    incremental_state::{MerkleNodeReader, StateNamespaceV1, StatePageWriter, StateRootV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_world_state::state::ModuleArtifactBidState;
use std::cell::RefCell;
use std::io::{self, Write};

#[path = "incremental_module_marketplace_bid_overlay_membership.rs"]
mod membership;

#[path = "incremental_module_marketplace_bid_overlay_changes.rs"]
mod changes;
struct CancellationPair<'a, C, CW> {
    context: RefCell<&'a mut C>,
    writer: RefCell<&'a mut CW>,
}

impl<C: FnMut() -> bool, CW: FnMut() -> bool> CancellationPair<'_, C, CW> {
    fn is_cancelled(&self) -> bool {
        let mut context = self.context.borrow_mut();
        if (**context)() {
            return true;
        }
        drop(context);
        let mut writer = self.writer.borrow_mut();
        (**writer)()
    }
}

const BID_RECORD_FIELDS: [&str; 6] = [
    "present",
    "order_id",
    "bidder_agent_id",
    "price_kind",
    "price_amount",
    "bid_at",
];

/// A bounded bid sequence or identity mutation.
#[derive(Debug, Clone, Copy)]
pub enum ModuleArtifactBidChangeV1<'a> {
    Insert {
        ordinal: u64,
        bid: &'a ModuleArtifactBidState,
    },
    Delete {
        ordinal: u64,
        expected_order_id: u64,
        expected_bidder_agent_id: &'a str,
    },
    DeleteMatching {
        order_id: u64,
        bidder_agent_id: &'a str,
        expected_matches: u64,
    },
    UpdateIdentity {
        ordinal: u64,
        expected_order_id: u64,
        expected_bidder_agent_id: &'a str,
        after_order_id: u64,
        after_bidder_agent_id: &'a str,
    },
}

fn member_key<K: SemanticKeyV1 + ?Sized, R: ValueNodeReader, C: FnMut() -> bool>(
    descriptor: FieldDescriptor,
    semantic_key: &K,
    values: &mut ValueReadContext<'_, R>,
    key_work: &mut SemanticKeyBudget,
    semantic_limit: u64,
    record_limit: u64,
    cancelled: &mut C,
) -> Result<(WorldFieldKeyV1, u64), ValueTreeError> {
    let buffer = SemanticKeyBuffer::encode(semantic_key)?;
    let semantic =
        CanonicalSemanticKeyRefV1::new(buffer.as_slice()).map_err(ValueTreeError::Invalid)?;
    let hashed = hash_semantic_key_v1(&semantic, values.memory, values.class, key_work, cancelled)
        .map_err(map_semantic_error)?;
    if hashed.encoded_bytes > semantic_limit || hashed.encoded_bytes > record_limit {
        return Err(ValueTreeError::ResourceLimited(
            "marketplace bid semantic key",
        ));
    }
    let key = WorldFieldKeyV1::new(
        descriptor,
        WorldFieldRecordKindV1::Entry,
        Some(hashed.digest),
    )
    .map_err(ValueTreeError::Invalid)?;
    Ok((key, hashed.encoded_bytes))
}

#[expect(
    clippy::too_many_arguments,
    reason = "Binds a typed field key to its root using the caller's shared classed read budget."
)]
fn require_member_root<R: ValueNodeReader, C: FnMut() -> bool>(
    root: &StateRootV1,
    descriptor: FieldDescriptor,
    semantic_key: &impl SemanticKeyV1,
    values: &mut ValueReadContext<'_, R>,
    key_work: &mut SemanticKeyBudget,
    semantic_limit: u64,
    record_limit: u64,
    cancelled: &mut C,
) -> Result<([u8; 32], WorldFieldKeyV1, u64), ValueTreeError> {
    let (key, semantic_bytes) = member_key(
        descriptor,
        semantic_key,
        values,
        key_work,
        semantic_limit,
        record_limit,
        &mut *cancelled,
    )?;
    let value_root =
        incremental_record_tree::get(root, &key, values, cancelled, RECORD_TREE_LABELS)?
            .ok_or(ValueTreeError::Invalid("marketplace bid field missing"))?;
    Ok((value_root, key, semantic_bytes))
}

#[expect(
    clippy::too_many_arguments,
    reason = "Compares the original borrowed text under the same key, value, and cancellation budgets."
)]
fn read_bid_text_equals<R: ValueNodeReader, C: FnMut() -> bool>(
    root: &StateRootV1,
    descriptor: FieldDescriptor,
    stable_id: u64,
    expected: &str,
    values: &mut ValueReadContext<'_, R>,
    key_work: &mut SemanticKeyBudget,
    semantic_limit: u64,
    record_limit: u64,
    cancelled: &mut C,
) -> Result<bool, ValueTreeError> {
    let semantic_key = (("bid", stable_id), "bidder_agent_id");
    let (value_root, key, semantic_bytes) = require_member_root(
        root,
        descriptor,
        &semantic_key,
        values,
        key_work,
        semantic_limit,
        record_limit,
        &mut *cancelled,
    )?;
    let mut compare = ExactBytes {
        expected: expected.as_bytes(),
        offset: 0,
        equal: true,
    };
    let info = read_member_record_profile_v1(
        &value_root,
        &key,
        values,
        MemberReadProfileV1 {
            codec: MemberPayloadCodecV1::Text,
            semantic_bytes,
            limits: MemberRecordLimitsV1 {
                semantic_bytes: semantic_limit,
                payload_bytes: record_limit,
                record_bytes: record_limit,
            },
        },
        &mut io::sink(),
        &mut compare,
        cancelled,
    )?;
    Ok(compare.equal
        && compare.offset == expected.len()
        && info.payload_bytes == expected.len() as u64)
}

struct ExactBytes<'a> {
    expected: &'a [u8],
    offset: usize,
    equal: bool,
}
impl Write for ExactBytes<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(end) = self.offset.checked_add(bytes.len()) else {
            self.equal = false;
            return Err(io::Error::other("marketplace bidder comparison overflow"));
        };
        if end > self.expected.len() || self.expected[self.offset..end] != *bytes {
            self.equal = false;
            return Err(io::Error::other("marketplace bidder mismatch"));
        }
        self.offset = end;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[path = "incremental_module_marketplace_bid_delete.rs"]
mod delete;
use delete::{delete_bid_member, delete_stable_bid};

/// Contributes provisional bid edits under a caller-validated parent record.
/// Each call authenticates the pending outer reference and exact `expected`;
/// the RootRef itself is not an opaque record or family qualification.
/// DeleteMatching removes all matches in one call; UpdateIdentity also updates
/// membership. No complete family qualification or business authority is issued.
#[expect(
    clippy::too_many_arguments,
    reason = "The transaction, authority guard, live fence, stores, and resource budgets are independent admission inputs."
)]
pub fn change_module_bid_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeReader + ValueNodeWriter + StatePageWriter,
    CW: FnMut() -> bool,
>(
    bids_key: &str,
    expected: &RecordRootRefV1,
    change: ModuleArtifactBidChangeV1<'_>,
    remaining_records: &mut u64,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<RecordRootRefV1, WorldFieldOverlayErrorV1> {
    let state_error = &mut context.take_state_error;
    context.transaction.contribute(|transaction| {
        transaction.validate_guard(guard, live)?;
        if context.values.class != MemoryClass::Ordinary
            || !transaction.uses_budget(context.values.memory)
            || !transaction.uses_budget(write.memory)
            || !context.values.memory.same_pool(write.memory)
        {
            return Err(ValueTreeError::Invalid("marketplace bid overlay pool/class").into());
        }
        let owner = ModuleMarketplaceFieldV1::ArtifactBids;
        let descriptor = owner.descriptor()?;
        let write_sink = &mut *write.sink;
        let write_memory = write.memory;
        let write_io = &mut *write.io;
        let write_key_work = &mut *write.key_work;
        let write_limits = write.limits;
        let cancellation = CancellationPair {
            context: RefCell::new(&mut context.cancelled),
            writer: RefCell::new(&mut write.cancelled),
        };
        let mut combined_cancelled = || cancellation.is_cancelled();
        let (outer_key, outer_semantic_bytes, outer_value_root) = {
            let mut records = InventoryValueReader {
                values: &mut context.values,
                key_work: context.key_work,
                semantic_bytes: context.semantic_bytes,
                record_bytes: context.record_bytes,
                cancelled: &mut combined_cancelled,
            };
            let metadata_key =
                WorldFieldKeyV1::new(descriptor, WorldFieldRecordKindV1::Metadata, None)
                    .map_err(ValueTreeError::Invalid)?;
            let metadata_root = lookup(transaction, &metadata_key, &mut records, state_error)?
                .ok_or(ValueTreeError::Invalid("marketplace bid metadata missing"))?;
            records.presence(&metadata_root, &metadata_key, 0)?;
            let (outer_key, semantic_bytes) =
                records.key(descriptor, WorldFieldRecordKindV1::Entry, bids_key)?;
            let outer_value_root = lookup(transaction, &outer_key, &mut records, state_error)?
                .ok_or(ValueTreeError::Invalid("marketplace bids record missing"))?;
            (outer_key, semantic_bytes, outer_value_root)
        };

        let binding =
            WorldFieldKeyV1::from_bytes(outer_key.as_bytes()).map_err(ValueTreeError::Invalid)?;
        let owner_digest = binding
            .semantic_key
            .ok_or(ValueTreeError::Invalid("marketplace bids owner digest"))?;
        let mut outer_bytes =
            [0; oasis7_formal_protocol::incremental_record_root::RECORD_ROOT_BYTES];
        let outer_info = read_member_record_profile_v1(
            &outer_value_root,
            &outer_key,
            &mut context.values,
            MemberReadProfileV1 {
                codec: MemberPayloadCodecV1::RecordRoot,
                semantic_bytes: outer_semantic_bytes,
                limits: MemberRecordLimitsV1 {
                    semantic_bytes: context.semantic_bytes,
                    payload_bytes: outer_bytes.len() as u64,
                    record_bytes: context.record_bytes,
                },
            },
            &mut io::sink(),
            &mut &mut outer_bytes[..],
            &mut combined_cancelled,
        )?;
        if outer_info.payload_bytes != outer_bytes.len() as u64 {
            return Err(ValueTreeError::Invalid("marketplace bids root length").into());
        }
        let actual = RecordRootRefV1::from_canonical_bytes(&outer_bytes)
            .map_err(|_| ValueTreeError::Invalid("marketplace bids root framing"))?;
        let child = actual
            .validate_binding(&owner.schema(), &owner_digest, StateNamespaceV1::Business)
            .map_err(|_| ValueTreeError::Invalid("marketplace bids root binding"))?
            .clone();
        if actual != *expected {
            return Err(ValueTreeError::Invalid("marketplace bids expected root").into());
        }
        if expected
            .validate_binding(&owner.schema(), &owner_digest, StateNamespaceV1::Business)
            .is_err()
        {
            return Err(ValueTreeError::Invalid("marketplace bids expected binding").into());
        }

        let (length, length_root) = bid_index::read_u64_member(
            &child,
            descriptor,
            "length",
            &mut context.values,
            context.key_work,
            context.semantic_bytes,
            context.record_bytes,
            &mut combined_cancelled,
        )?;
        let (next_bid_id, next_bid_id_root) = bid_index::read_u64_member(
            &child,
            descriptor,
            "next_bid_id",
            &mut context.values,
            context.key_work,
            context.semantic_bytes,
            context.record_bytes,
            &mut combined_cancelled,
        )?;
        let (sequence_root_id, sequence_root_field_root) = bid_index::read_u64_member(
            &child,
            descriptor,
            "sequence_root_id",
            &mut context.values,
            context.key_work,
            context.semantic_bytes,
            context.record_bytes,
            &mut combined_cancelled,
        )?;
        if length == 0 {
            if sequence_root_id != bid_index::NO_BID_ID {
                return Err(ValueTreeError::Invalid("marketplace empty bids root").into());
            }
        } else {
            if sequence_root_id == bid_index::NO_BID_ID {
                return Err(ValueTreeError::Invalid("marketplace nonempty bids root").into());
            }
            let summary = bid_index::read_node(
                &child,
                descriptor,
                sequence_root_id,
                &mut context.values,
                context.key_work,
                context.semantic_bytes,
                context.record_bytes,
                &mut combined_cancelled,
            )?
            .summary()?;
            if summary.size != length {
                return Err(ValueTreeError::Invalid("marketplace bids root size").into());
            }
        }

        let (updated_child, changed, new_sequence_root) = changes::apply_bid_change_arms(
            change,
            changes::BidSequenceState {
                child: &child,
                descriptor,
                length,
                length_root,
                next_bid_id,
                next_bid_id_root,
                sequence_root_id,
                sequence_root_field_root,
            },
            &mut changes::BidReadParts {
                values: &mut context.values,
                key_work: context.key_work,
                semantic_bytes: context.semantic_bytes,
                record_bytes: context.record_bytes,
            },
            &mut changes::BidWriteParts {
                sink: write_sink,
                memory: write_memory,
                io: write_io,
                key_work: write_key_work,
                limits: write_limits,
            },
            &cancellation,
            remaining_records,
        )?;
        if combined_cancelled() {
            return Err(ValueTreeError::Cancelled.into());
        }
        if !changed {
            return Ok(expected.clone());
        }
        let next_reference = RecordRootRefV1::new(owner.schema(), owner_digest, updated_child)
            .map_err(|_| ValueTreeError::Invalid("marketplace updated record root"))?;
        let outer = {
            let mut outer_output = MemberRecordWriteContext {
                sink: write_sink,
                memory: write_memory,
                io: write_io,
                key_work: write_key_work,
                limits: write_limits,
                cancelled: || cancellation.is_cancelled(),
            };
            write_member_record_v1(
                descriptor,
                WorldFieldRecordKindV1::Entry,
                bids_key,
                MemberPayloadRefV1::RecordRoot(&next_reference),
                &mut outer_output,
            )?
        };
        if outer.field_key != outer_key {
            return Err(ValueTreeError::Invalid("marketplace bids outer writer key").into());
        }
        transaction.write(
            StateNamespaceV1::Business,
            outer_key.as_bytes(),
            Some(outer.value_root),
        )?;
        if combined_cancelled() {
            return Err(ValueTreeError::Cancelled.into());
        }
        let _ = new_sequence_root;
        Ok(next_reference)
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "Preserves independent typed before/after values, stores, budgets, and cancellation checks for one scalar write."
)]
fn update_scalar<R, W, C, CW>(
    root: &mut StateRootV1,
    descriptor: FieldDescriptor,
    name: &'static str,
    current: [u8; 32],
    next: u64,
    values: &mut ValueReadContext<'_, R>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    cancelled: &mut C,
    remaining_records: &mut u64,
) -> Result<[u8; 32], ValueTreeError>
where
    R: ValueNodeReader,
    W: ValueNodeReader + ValueNodeWriter + StatePageWriter,
    C: FnMut() -> bool,
    CW: FnMut() -> bool,
{
    let member = bid_index::write_u64_member(
        root,
        descriptor,
        &name,
        Some(current),
        Some(next),
        values,
        write,
        cancelled,
        remaining_records,
    )?
    .ok_or(ValueTreeError::Invalid("marketplace scalar update root"))?;
    Ok(member)
}
