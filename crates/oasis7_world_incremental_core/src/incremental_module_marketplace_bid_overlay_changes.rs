use super::*;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::MemoryBudget;

pub(super) struct BidSequenceState<'a> {
    pub(super) child: &'a StateRootV1,
    pub(super) descriptor: FieldDescriptor,
    pub(super) length: u64,
    pub(super) length_root: [u8; 32],
    pub(super) next_bid_id: u64,
    pub(super) next_bid_id_root: [u8; 32],
    pub(super) sequence_root_id: u64,
    pub(super) sequence_root_field_root: [u8; 32],
}

pub(super) struct BidReadParts<'a, 'v, R> {
    pub(super) values: &'a mut ValueReadContext<'v, R>,
    pub(super) key_work: &'a mut SemanticKeyBudget,
    pub(super) semantic_bytes: u64,
    pub(super) record_bytes: u64,
}

pub(super) struct BidWriteParts<'a, W> {
    pub(super) sink: &'a mut W,
    pub(super) memory: &'a MemoryBudget,
    pub(super) io: &'a mut ValueIoBudget,
    pub(super) key_work: &'a mut SemanticKeyBudget,
    pub(super) limits: MemberRecordLimitsV1,
}

#[expect(
    clippy::too_many_arguments,
    reason = "Replaces one bidder payload while preserving the same field root and shared transaction budgets."
)]
fn update_bidder_member<R, W, C, CW>(
    root: &mut StateRootV1,
    descriptor: FieldDescriptor,
    stable_id: u64,
    bidder_agent_id: &str,
    values: &mut ValueReadContext<'_, R>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    cancelled: &mut C,
    remaining_records: &mut u64,
) -> Result<(), ValueTreeError>
where
    R: ValueNodeReader,
    W: ValueNodeReader + ValueNodeWriter + StatePageWriter,
    C: FnMut() -> bool,
    CW: FnMut() -> bool,
{
    membership::update_bidder_text(
        root,
        descriptor,
        stable_id,
        bidder_agent_id,
        values,
        write,
        cancelled,
        remaining_records,
    )
}

fn encode_bid(price_kind: ResourceKind) -> u64 {
    match price_kind {
        ResourceKind::Electricity => 0,
        ResourceKind::Data => 1,
    }
}

fn append_bid<W, CW>(
    root: &mut StateRootV1,
    descriptor: FieldDescriptor,
    stable_id: u64,
    bid: &ModuleArtifactBidState,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    remaining_records: &mut u64,
) -> Result<(), MemberRecordError>
where
    W: ValueNodeReader + ValueNodeWriter + StatePageWriter,
    CW: FnMut() -> bool,
{
    let values = [
        ("present", MemberPayloadRefV1::Unit),
        ("order_id", MemberPayloadRefV1::U64(bid.order_id)),
        (
            "bidder_agent_id",
            MemberPayloadRefV1::Text(&bid.bidder_agent_id),
        ),
        (
            "price_kind",
            MemberPayloadRefV1::U64(encode_bid(bid.price_kind)),
        ),
        ("price_amount", MemberPayloadRefV1::I64(bid.price_amount)),
        ("bid_at", MemberPayloadRefV1::U64(bid.bid_at)),
    ];
    for (name, payload) in values {
        let key = (("bid", stable_id), name);
        append_member(descriptor, root, &key, payload, write, remaining_records)?;
        if (write.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
    }
    Ok(())
}

pub(super) fn apply_bid_change_arms<R, W, C, CW>(
    change: ModuleArtifactBidChangeV1<'_>,
    state: BidSequenceState<'_>,
    read: &mut BidReadParts<'_, '_, R>,
    write: &mut BidWriteParts<'_, W>,
    cancellation: &CancellationPair<'_, C, CW>,
    remaining_records: &mut u64,
) -> Result<(StateRootV1, bool, u64), WorldFieldOverlayErrorV1>
where
    R: ValueNodeReader,
    W: ValueNodeReader + ValueNodeWriter + StatePageWriter,
    C: FnMut() -> bool,
    CW: FnMut() -> bool,
{
    let BidSequenceState {
        child,
        descriptor,
        length,
        length_root,
        next_bid_id,
        next_bid_id_root,
        sequence_root_id,
        sequence_root_field_root,
    } = state;
    let mut combined_cancelled = || cancellation.is_cancelled();
    let mut updated_child = child.clone();
    let mut changed = true;
    let new_sequence_root = match change {
        ModuleArtifactBidChangeV1::Insert { ordinal, bid } => {
            if ordinal > length {
                return Err(ValueTreeError::Invalid("marketplace bid insert ordinal").into());
            }
            if next_bid_id == bid_index::NO_BID_ID {
                return Err(ValueTreeError::ResourceLimited("marketplace bid IDs").into());
            }
            let next_length = length
                .checked_add(1)
                .ok_or(ValueTreeError::ResourceLimited("marketplace bid length"))?;
            let next_id = next_bid_id
                .checked_add(1)
                .ok_or(ValueTreeError::ResourceLimited("marketplace bid IDs"))?;
            let present_key = (("bid", next_bid_id), "present");
            let (present_key, _) = member_key(
                descriptor,
                &present_key,
                read.values,
                read.key_work,
                read.semantic_bytes,
                read.record_bytes,
                &mut combined_cancelled,
            )?;
            if incremental_record_tree::get(
                child,
                &present_key,
                read.values,
                &mut combined_cancelled,
                RECORD_TREE_LABELS,
            )?
            .is_some()
            {
                return Err(ValueTreeError::Invalid("marketplace bid ID already present").into());
            }
            {
                let mut bid_output = MemberRecordWriteContext {
                    sink: write.sink,
                    memory: write.memory,
                    io: write.io,
                    key_work: write.key_work,
                    limits: write.limits,
                    cancelled: || cancellation.is_cancelled(),
                };
                append_bid(
                    &mut updated_child,
                    descriptor,
                    next_bid_id,
                    bid,
                    &mut bid_output,
                    remaining_records,
                )?;
            }
            let mut index_output = MemberRecordWriteContext {
                sink: write.sink,
                memory: write.memory,
                io: write.io,
                key_work: write.key_work,
                limits: write.limits,
                cancelled: || false,
            };
            let index_root = bid_index::insert_at(
                &mut updated_child,
                descriptor,
                sequence_root_id,
                ordinal,
                next_bid_id,
                read.values,
                read.key_work,
                read.semantic_bytes,
                read.record_bytes,
                &mut index_output,
                &mut combined_cancelled,
                remaining_records,
            )?;
            let actual_size = index_root.node.summary()?.size;
            if actual_size != next_length {
                return Err(ValueTreeError::Invalid("marketplace bid insert size").into());
            }
            update_scalar(
                &mut updated_child,
                descriptor,
                "length",
                length_root,
                next_length,
                read.values,
                &mut index_output,
                &mut combined_cancelled,
                remaining_records,
            )?;
            update_scalar(
                &mut updated_child,
                descriptor,
                "next_bid_id",
                next_bid_id_root,
                next_id,
                read.values,
                &mut index_output,
                &mut combined_cancelled,
                remaining_records,
            )?;
            update_scalar(
                &mut updated_child,
                descriptor,
                "sequence_root_id",
                sequence_root_field_root,
                index_root.id,
                read.values,
                &mut index_output,
                &mut combined_cancelled,
                remaining_records,
            )?;
            let mut membership_output = MemberRecordWriteContext {
                sink: write.sink,
                memory: write.memory,
                io: write.io,
                key_work: write.key_work,
                limits: write.limits,
                cancelled: || cancellation.is_cancelled(),
            };
            membership::mutate_pair_member(
                &mut updated_child,
                descriptor,
                bid.order_id,
                &bid.bidder_agent_id,
                next_bid_id,
                true,
                read.values,
                read.key_work,
                read.semantic_bytes,
                read.record_bytes,
                &mut membership_output,
                &mut combined_cancelled,
                remaining_records,
            )?;
            index_root.id
        }
        ModuleArtifactBidChangeV1::Delete {
            ordinal,
            expected_order_id,
            expected_bidder_agent_id,
        } => {
            if ordinal >= length {
                return Err(ValueTreeError::Invalid("marketplace bid delete ordinal").into());
            }
            let stable_id = bid_index::select_ordinal(
                child,
                descriptor,
                ordinal,
                read.values,
                read.key_work,
                read.semantic_bytes,
                read.record_bytes,
                &mut combined_cancelled,
            )?;
            let (order_id, _) = bid_index::read_u64_member(
                child,
                descriptor,
                &(("bid", stable_id), "order_id"),
                read.values,
                read.key_work,
                read.semantic_bytes,
                read.record_bytes,
                &mut combined_cancelled,
            )?;
            if order_id != expected_order_id
                || !read_bid_text_equals(
                    child,
                    descriptor,
                    stable_id,
                    expected_bidder_agent_id,
                    read.values,
                    read.key_work,
                    read.semantic_bytes,
                    read.record_bytes,
                    &mut combined_cancelled,
                )?
            {
                return Err(
                    ValueTreeError::Invalid("marketplace bid delete expected value").into(),
                );
            }
            let mut delete_output = MemberRecordWriteContext {
                sink: write.sink,
                memory: write.memory,
                io: write.io,
                key_work: write.key_work,
                limits: write.limits,
                cancelled: || false,
            };
            let marker = (("bid", stable_id), "present");
            let (marker_root, marker_key, marker_semantic) = require_member_root(
                child,
                descriptor,
                &marker,
                read.values,
                read.key_work,
                read.semantic_bytes,
                read.record_bytes,
                &mut combined_cancelled,
            )?;
            let marker_info = read_member_record_profile_v1(
                &marker_root,
                &marker_key,
                read.values,
                MemberReadProfileV1 {
                    codec: MemberPayloadCodecV1::Unit,
                    semantic_bytes: marker_semantic,
                    limits: write.limits,
                },
                &mut io::sink(),
                &mut io::sink(),
                &mut combined_cancelled,
            )?;
            if marker_info.payload_bytes != 0 {
                return Err(ValueTreeError::Invalid("marketplace bid marker profile").into());
            }
            let (next_root, summary) = bid_index::delete_at(
                &mut updated_child,
                descriptor,
                sequence_root_id,
                ordinal,
                read.values,
                read.key_work,
                read.semantic_bytes,
                read.record_bytes,
                &mut delete_output,
                &mut combined_cancelled,
                remaining_records,
            )?;
            let next_length = length
                .checked_sub(1)
                .ok_or(ValueTreeError::Invalid("marketplace bid length underflow"))?;
            if summary.size != next_length
                || (next_length == 0) != (next_root == bid_index::NO_BID_ID)
            {
                return Err(ValueTreeError::Invalid("marketplace bid delete size").into());
            }
            for name in BID_RECORD_FIELDS {
                delete_bid_member(
                    &mut updated_child,
                    descriptor,
                    stable_id,
                    name,
                    read.values,
                    &mut delete_output,
                    &mut combined_cancelled,
                    remaining_records,
                )?;
            }
            update_scalar(
                &mut updated_child,
                descriptor,
                "length",
                length_root,
                next_length,
                read.values,
                &mut delete_output,
                &mut combined_cancelled,
                remaining_records,
            )?;
            update_scalar(
                &mut updated_child,
                descriptor,
                "sequence_root_id",
                sequence_root_field_root,
                next_root,
                read.values,
                &mut delete_output,
                &mut combined_cancelled,
                remaining_records,
            )?;
            let mut membership_output = MemberRecordWriteContext {
                sink: write.sink,
                memory: write.memory,
                io: write.io,
                key_work: write.key_work,
                limits: write.limits,
                cancelled: || cancellation.is_cancelled(),
            };
            membership::mutate_pair_member(
                &mut updated_child,
                descriptor,
                order_id,
                expected_bidder_agent_id,
                stable_id,
                false,
                read.values,
                read.key_work,
                read.semantic_bytes,
                read.record_bytes,
                &mut membership_output,
                &mut combined_cancelled,
                remaining_records,
            )?;
            next_root
        }
        ModuleArtifactBidChangeV1::DeleteMatching {
            order_id,
            bidder_agent_id,
            expected_matches,
        } => {
            if expected_matches > length {
                return Err(
                    ValueTreeError::Invalid("marketplace bid matching delete count").into(),
                );
            }
            let group = membership::first_pair_member_id(
                &updated_child,
                descriptor,
                order_id,
                bidder_agent_id,
                read.values,
                read.key_work,
                read.semantic_bytes,
                read.record_bytes,
                &mut combined_cancelled,
            )?;
            match group {
                None => {
                    if expected_matches != 0 {
                        return Err(ValueTreeError::Invalid(
                            "marketplace bid matching delete missing group",
                        )
                        .into());
                    }
                    changed = false;
                    sequence_root_id
                }
                Some((pair_length, _)) => {
                    if pair_length != expected_matches || expected_matches == 0 {
                        return Err(ValueTreeError::Invalid(
                            "marketplace bid matching delete expected count",
                        )
                        .into());
                    }
                    let mut remaining_matches = pair_length;
                    let mut current_length = length;
                    let mut current_length_root = length_root;
                    let mut current_sequence_root = sequence_root_id;
                    let mut current_sequence_root_field = sequence_root_field_root;
                    while remaining_matches != 0 {
                        let (observed_length, stable_id) = membership::first_pair_member_id(
                            &updated_child,
                            descriptor,
                            order_id,
                            bidder_agent_id,
                            read.values,
                            read.key_work,
                            read.semantic_bytes,
                            read.record_bytes,
                            &mut combined_cancelled,
                        )?
                        .ok_or(ValueTreeError::Invalid(
                            "marketplace bid matching delete group ended early",
                        ))?;
                        if observed_length != remaining_matches {
                            return Err(ValueTreeError::Invalid(
                                "marketplace bid matching delete group length",
                            )
                            .into());
                        }
                        let mut delete_output = MemberRecordWriteContext {
                            sink: write.sink,
                            memory: write.memory,
                            io: write.io,
                            key_work: write.key_work,
                            limits: write.limits,
                            cancelled: || cancellation.is_cancelled(),
                        };
                        let (next_root, next_length, next_length_root, next_sequence_root_field) =
                            delete_stable_bid(
                                &mut updated_child,
                                descriptor,
                                stable_id,
                                order_id,
                                bidder_agent_id,
                                current_sequence_root,
                                current_length,
                                current_length_root,
                                current_sequence_root_field,
                                read.values,
                                read.key_work,
                                &mut delete_output,
                                &mut combined_cancelled,
                                remaining_records,
                            )?;
                        let mut membership_output = MemberRecordWriteContext {
                            sink: write.sink,
                            memory: write.memory,
                            io: write.io,
                            key_work: write.key_work,
                            limits: write.limits,
                            cancelled: || cancellation.is_cancelled(),
                        };
                        membership::mutate_pair_member(
                            &mut updated_child,
                            descriptor,
                            order_id,
                            bidder_agent_id,
                            stable_id,
                            false,
                            read.values,
                            read.key_work,
                            read.semantic_bytes,
                            read.record_bytes,
                            &mut membership_output,
                            &mut combined_cancelled,
                            remaining_records,
                        )?;
                        current_length = next_length;
                        current_length_root = next_length_root;
                        current_sequence_root = next_root;
                        current_sequence_root_field = next_sequence_root_field;
                        remaining_matches -= 1;
                    }
                    if membership::first_pair_member_id(
                        &updated_child,
                        descriptor,
                        order_id,
                        bidder_agent_id,
                        read.values,
                        read.key_work,
                        read.semantic_bytes,
                        read.record_bytes,
                        &mut combined_cancelled,
                    )?
                    .is_some()
                    {
                        return Err(ValueTreeError::Invalid(
                            "marketplace bid matching delete left members",
                        )
                        .into());
                    }
                    current_sequence_root
                }
            }
        }
        ModuleArtifactBidChangeV1::UpdateIdentity {
            ordinal,
            expected_order_id,
            expected_bidder_agent_id,
            after_order_id,
            after_bidder_agent_id,
        } => {
            if ordinal >= length {
                return Err(ValueTreeError::Invalid("marketplace bid identity ordinal").into());
            }
            let stable_id = bid_index::select_ordinal(
                child,
                descriptor,
                ordinal,
                read.values,
                read.key_work,
                read.semantic_bytes,
                read.record_bytes,
                &mut combined_cancelled,
            )?;
            let (order_id, order_root) = bid_index::read_u64_member(
                child,
                descriptor,
                &(("bid", stable_id), "order_id"),
                read.values,
                read.key_work,
                read.semantic_bytes,
                read.record_bytes,
                &mut combined_cancelled,
            )?;
            if order_id != expected_order_id
                || !read_bid_text_equals(
                    child,
                    descriptor,
                    stable_id,
                    expected_bidder_agent_id,
                    read.values,
                    read.key_work,
                    read.semantic_bytes,
                    read.record_bytes,
                    &mut combined_cancelled,
                )?
            {
                return Err(
                    ValueTreeError::Invalid("marketplace bid identity expected value").into(),
                );
            }
            if after_order_id == expected_order_id
                && after_bidder_agent_id.as_bytes() == expected_bidder_agent_id.as_bytes()
            {
                changed = false;
                sequence_root_id
            } else {
                let mut identity_output = MemberRecordWriteContext {
                    sink: write.sink,
                    memory: write.memory,
                    io: write.io,
                    key_work: write.key_work,
                    limits: write.limits,
                    cancelled: || cancellation.is_cancelled(),
                };
                bid_index::write_u64_member(
                    &mut updated_child,
                    descriptor,
                    &(("bid", stable_id), "order_id"),
                    Some(order_root),
                    Some(after_order_id),
                    read.values,
                    &mut identity_output,
                    &mut combined_cancelled,
                    remaining_records,
                )?
                .ok_or(ValueTreeError::Invalid(
                    "marketplace identity order update root",
                ))?;
                update_bidder_member(
                    &mut updated_child,
                    descriptor,
                    stable_id,
                    after_bidder_agent_id,
                    read.values,
                    &mut identity_output,
                    &mut combined_cancelled,
                    remaining_records,
                )?;
                membership::mutate_pair_member(
                    &mut updated_child,
                    descriptor,
                    expected_order_id,
                    expected_bidder_agent_id,
                    stable_id,
                    false,
                    read.values,
                    read.key_work,
                    read.semantic_bytes,
                    read.record_bytes,
                    &mut identity_output,
                    &mut combined_cancelled,
                    remaining_records,
                )?;
                membership::mutate_pair_member(
                    &mut updated_child,
                    descriptor,
                    after_order_id,
                    after_bidder_agent_id,
                    stable_id,
                    true,
                    read.values,
                    read.key_work,
                    read.semantic_bytes,
                    read.record_bytes,
                    &mut identity_output,
                    &mut combined_cancelled,
                    remaining_records,
                )?;
                sequence_root_id
            }
        }
    };
    Ok((updated_child, changed, new_sequence_root))
}
