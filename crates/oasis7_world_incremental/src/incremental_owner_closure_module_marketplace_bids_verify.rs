use super::*;

pub(in super::super) fn validate_bids<M, V, C>(
    child: &StateRootV1,
    reader: &StateScanReader<'_, M, C>,
    field: FieldDescriptor,
    values: &mut ValueReadContext<'_, V>,
    key_work: &mut SemanticKeyBudget,
    max_value_bytes: u64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), WorldStateOwnerError>
where
    M: MerkleNodeReader,
    V: ValueNodeReader,
    C: FnMut() -> bool,
{
    let length = read_bid_length(
        child,
        reader,
        field,
        values,
        key_work,
        max_value_bytes,
        cancelled,
    )?;
    let next_bid_id = read_bid_scalar(
        child,
        reader,
        field,
        "next_bid_id",
        values,
        key_work,
        max_value_bytes,
        cancelled,
    )?;
    let sequence_root_id = read_bid_scalar(
        child,
        reader,
        field,
        "sequence_root_id",
        values,
        key_work,
        max_value_bytes,
        cancelled,
    )?;
    if next_bid_id < length {
        return Err(WorldStateOwnerError::Invalid("module bids next ID"));
    }
    let base_expected_leaves = length
        .checked_mul(7)
        .and_then(|count| count.checked_add(3))
        .ok_or(WorldStateOwnerError::Invalid(
            "module bids leaf count overflow",
        ))?;
    if (length == 0) != (sequence_root_id == NO_BID_ID)
        || (sequence_root_id != NO_BID_ID && sequence_root_id >= next_bid_id)
    {
        return Err(WorldStateOwnerError::Invalid("module bid AVL root ID"));
    }

    let mut scalar_mask = 0u8;
    let mut index_nodes = 0u64;
    let mut bid_fields = 0u64;
    let mut primary_membership_checks = 0u64;
    let mut group_count = 0u64;
    let mut group_memberships = 0u64;
    let mut roots = 0u64;
    let mut root_summary = None;
    let scanned =
        reader
            .visit_entries(child, |entry| {
                let (semantic, value) = super::super::read_child_member(
                    entry,
                    field,
                    values,
                    max_value_bytes,
                    cancelled,
                )?;
                match semantic {
                    ChildSemantic::Field("length") if value == ChildValue::U64(length) => {
                        scalar_mask |= 1;
                        Ok(())
                    }
                    ChildSemantic::Field("next_bid_id")
                        if value == ChildValue::U64(next_bid_id) =>
                    {
                        scalar_mask |= 2;
                        Ok(())
                    }
                    ChildSemantic::Field("sequence_root_id")
                        if value == ChildValue::U64(sequence_root_id) =>
                    {
                        scalar_mask |= 4;
                        Ok(())
                    }
                    ChildSemantic::BidGroup(digest) => {
                        let ChildValue::BidGroupRoot(reference_bytes) = value else {
                            return Err(WorldStateOwnerError::Invalid(
                                "module bid group reference type",
                            ));
                        };
                        let group_length = validate_bid_group(
                            child,
                            reader,
                            field,
                            digest,
                            reference_bytes,
                            next_bid_id,
                            values,
                            key_work,
                            max_value_bytes,
                            cancelled,
                        )?;
                        group_count = group_count.checked_add(1).ok_or(
                            WorldStateOwnerError::ResourceLimited("module bid group count"),
                        )?;
                        group_memberships = group_memberships.checked_add(group_length).ok_or(
                            WorldStateOwnerError::ResourceLimited(
                                "module bid group membership count",
                            ),
                        )?;
                        Ok(())
                    }
                    ChildSemantic::Field(_) => Err(WorldStateOwnerError::Invalid(
                        "module bids unexpected scalar child",
                    )),
                    ChildSemantic::Bid {
                        bid_id,
                        field: "index_node",
                    } => {
                        let ChildValue::BidIndexNode(node) = value else {
                            return Err(WorldStateOwnerError::Invalid("module bid AVL field type"));
                        };
                        index_nodes = index_nodes.checked_add(1).ok_or(
                            WorldStateOwnerError::ResourceLimited("module bid AVL node count"),
                        )?;
                        let summary = validate_bid_node_links(
                            child,
                            reader,
                            field,
                            bid_id,
                            node,
                            sequence_root_id,
                            length,
                            next_bid_id,
                            values,
                            key_work,
                            max_value_bytes,
                            cancelled,
                        )?;
                        if bid_id == sequence_root_id {
                            roots = roots.checked_add(1).ok_or(
                                WorldStateOwnerError::ResourceLimited("module bid AVL root count"),
                            )?;
                            root_summary = Some(summary);
                        } else if node.parent_id == NO_BID_ID {
                            return Err(WorldStateOwnerError::Invalid(
                                "module bid AVL unexpected root",
                            ));
                        }
                        Ok(())
                    }
                    ChildSemantic::Bid {
                        bid_id,
                        field: "present",
                    } => {
                        if bid_id >= next_bid_id || value != ChildValue::Unit {
                            return Err(WorldStateOwnerError::Invalid(
                                "module bid membership source marker",
                            ));
                        }
                        let order_id = match super::super::read_bid_member(
                            child,
                            reader,
                            field,
                            bid_id,
                            "order_id",
                            values,
                            key_work,
                            max_value_bytes,
                            cancelled,
                        )? {
                            ChildValue::U64(order_id) => order_id,
                            _ => {
                                return Err(WorldStateOwnerError::Invalid(
                                    "module bid membership order type",
                                ));
                            }
                        };
                        let digest = super::super::read_bid_text_digest(
                            child,
                            reader,
                            field,
                            &(("bid", bid_id), "bidder_agent_id"),
                            ChildSemantic::Bid {
                                bid_id,
                                field: "bidder_agent_id",
                            },
                            order_id,
                            values,
                            key_work,
                            max_value_bytes,
                            cancelled,
                        )?;
                        let group = load_group(
                            child,
                            field,
                            &digest,
                            values,
                            key_work,
                            max_value_bytes,
                            max_value_bytes,
                            cancelled,
                        )
                        .map_err(WorldStateOwnerError::Value)?
                        .ok_or(WorldStateOwnerError::Invalid(
                            "module bid group for primary member missing",
                        ))?;
                        let group_length = read_bid_scalar(
                            &group.child,
                            reader,
                            field,
                            "length",
                            values,
                            key_work,
                            max_value_bytes,
                            cancelled,
                        )?;
                        let group_root_id = read_bid_scalar(
                            &group.child,
                            reader,
                            field,
                            "sequence_root_id",
                            values,
                            key_work,
                            max_value_bytes,
                            cancelled,
                        )?;
                        let (rank, found) =
                            crate::incremental_module_marketplace::bid_index::rank_of_id(
                                &group.child,
                                field,
                                group_root_id,
                                group_length,
                                bid_id,
                                values,
                                key_work,
                                max_value_bytes,
                                max_value_bytes,
                                cancelled,
                            )
                            .map_err(WorldStateOwnerError::Value)?;
                        if !found
                            || crate::incremental_module_marketplace::bid_index::select_ordinal(
                                &group.child,
                                field,
                                rank,
                                values,
                                key_work,
                                max_value_bytes,
                                max_value_bytes,
                                cancelled,
                            )
                            .map_err(WorldStateOwnerError::Value)?
                                != bid_id
                        {
                            return Err(WorldStateOwnerError::Invalid(
                                "module bid missing from membership index",
                            ));
                        }
                        primary_membership_checks = primary_membership_checks
                            .checked_add(1)
                            .ok_or(WorldStateOwnerError::ResourceLimited(
                                "module bid membership checks",
                            ))?;
                        bid_fields = bid_fields.checked_add(1).ok_or(
                            WorldStateOwnerError::ResourceLimited("module bid field count"),
                        )?;
                        Ok(())
                    }
                    ChildSemantic::Bid {
                        bid_id,
                        field: name,
                    } => {
                        if bid_id >= next_bid_id {
                            return Err(WorldStateOwnerError::Invalid("module bid ID range"));
                        }
                        let valid = match (name, value) {
                            ("present", ChildValue::Unit)
                            | ("order_id" | "bid_at", ChildValue::U64(_))
                            | ("bidder_agent_id", ChildValue::Text)
                            | ("price_amount", ChildValue::I64(_)) => true,
                            ("price_kind", ChildValue::U64(kind)) => kind <= 1,
                            _ => false,
                        };
                        if !valid {
                            return Err(WorldStateOwnerError::Invalid("module bid field profile"));
                        }
                        bid_fields = bid_fields.checked_add(1).ok_or(
                            WorldStateOwnerError::ResourceLimited("module bid field count"),
                        )?;
                        Ok(())
                    }
                }
            })
            .map_err(super::super::map_scan_error)?;

    let expected_bid_fields =
        length
            .checked_mul(6)
            .ok_or(WorldStateOwnerError::ResourceLimited(
                "module bid field count",
            ))?;
    let expected_leaves =
        base_expected_leaves
            .checked_add(group_count)
            .ok_or(WorldStateOwnerError::Invalid(
                "module bids leaf count overflow",
            ))?;
    if scanned != expected_leaves
        || scalar_mask != 0b111
        || index_nodes != length
        || bid_fields != expected_bid_fields
        || primary_membership_checks != length
        || group_memberships != length
    {
        return Err(WorldStateOwnerError::Invalid("module bids record closure"));
    }
    if length == 0 {
        if roots != 0 || root_summary.is_some() {
            return Err(WorldStateOwnerError::Invalid("module bid empty AVL root"));
        }
    } else if roots != 1 || root_summary.is_none_or(|summary| summary.size != length) {
        return Err(WorldStateOwnerError::Invalid(
            "module bid AVL reachability/count",
        ));
    }
    Ok(())
}
