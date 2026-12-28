use super::*;
use oasis7_agent_api::{world_action::ResourceKind, world_entity::ModuleVisualAnchor};

pub(super) fn append_visual<
    W: ValueNodeReader + ValueNodeWriter + StatePageWriter,
    C: FnMut() -> bool,
>(
    descriptor: FieldDescriptor,
    value: &oasis7_agent_api::world_entity::ModuleVisualEntity,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    remaining: &mut u64,
) -> Result<StateRootV1, MemberRecordError> {
    let mut root = empty_child()?;
    append_member(
        descriptor,
        &mut root,
        "entity_id",
        MemberPayloadRefV1::Text(&value.entity_id),
        context,
        remaining,
    )?;
    append_member(
        descriptor,
        &mut root,
        "module_id",
        MemberPayloadRefV1::Text(&value.module_id),
        context,
        remaining,
    )?;
    append_member(
        descriptor,
        &mut root,
        "kind",
        MemberPayloadRefV1::Text(&value.kind),
        context,
        remaining,
    )?;
    append_member(
        descriptor,
        &mut root,
        "label_present",
        MemberPayloadRefV1::Bool(value.label.is_some()),
        context,
        remaining,
    )?;
    if let Some(label) = &value.label {
        append_member(
            descriptor,
            &mut root,
            "label_text",
            MemberPayloadRefV1::Text(label),
            context,
            remaining,
        )?;
    }
    match &value.anchor {
        ModuleVisualAnchor::Agent { agent_id } => {
            append_member(
                descriptor,
                &mut root,
                "anchor_kind",
                MemberPayloadRefV1::U64(0),
                context,
                remaining,
            )?;
            append_member(
                descriptor,
                &mut root,
                "anchor_agent_id",
                MemberPayloadRefV1::Text(agent_id),
                context,
                remaining,
            )?;
        }
        ModuleVisualAnchor::Location { location_id } => {
            append_member(
                descriptor,
                &mut root,
                "anchor_kind",
                MemberPayloadRefV1::U64(1),
                context,
                remaining,
            )?;
            append_member(
                descriptor,
                &mut root,
                "anchor_location_id",
                MemberPayloadRefV1::Text(location_id),
                context,
                remaining,
            )?;
        }
        ModuleVisualAnchor::Absolute { pos } => {
            append_member(
                descriptor,
                &mut root,
                "anchor_kind",
                MemberPayloadRefV1::U64(2),
                context,
                remaining,
            )?;
            append_member(
                descriptor,
                &mut root,
                "anchor_x_cm",
                MemberPayloadRefV1::I64(pos.x_cm),
                context,
                remaining,
            )?;
            append_member(
                descriptor,
                &mut root,
                "anchor_y_cm",
                MemberPayloadRefV1::I64(pos.y_cm),
                context,
                remaining,
            )?;
            append_member(
                descriptor,
                &mut root,
                "anchor_z_cm",
                MemberPayloadRefV1::I64(pos.z_cm),
                context,
                remaining,
            )?;
        }
    }
    Ok(root)
}

pub(super) fn append_listing<
    W: ValueNodeReader + ValueNodeWriter + StatePageWriter,
    C: FnMut() -> bool,
>(
    descriptor: FieldDescriptor,
    value: &ModuleArtifactListingState,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    remaining: &mut u64,
) -> Result<StateRootV1, MemberRecordError> {
    let mut root = empty_child()?;
    append_member(
        descriptor,
        &mut root,
        "order_id",
        MemberPayloadRefV1::U64(value.order_id),
        context,
        remaining,
    )?;
    append_member(
        descriptor,
        &mut root,
        "seller_agent_id",
        MemberPayloadRefV1::Text(&value.seller_agent_id),
        context,
        remaining,
    )?;
    append_member(
        descriptor,
        &mut root,
        "price_kind",
        MemberPayloadRefV1::U64(resource_kind(value.price_kind)),
        context,
        remaining,
    )?;
    append_member(
        descriptor,
        &mut root,
        "price_amount",
        MemberPayloadRefV1::I64(value.price_amount),
        context,
        remaining,
    )?;
    append_member(
        descriptor,
        &mut root,
        "listed_at",
        MemberPayloadRefV1::U64(value.listed_at),
        context,
        remaining,
    )?;
    Ok(root)
}

pub(super) fn append_bids<
    W: ValueNodeReader + ValueNodeWriter + StatePageWriter,
    C: FnMut() -> bool,
>(
    descriptor: FieldDescriptor,
    values: &[ModuleArtifactBidState],
    context: &mut MemberRecordWriteContext<'_, W, C>,
    remaining: &mut u64,
) -> Result<StateRootV1, MemberRecordError> {
    let mut root = empty_child()?;
    let length = u64::try_from(values.len())
        .map_err(|_| MemberRecordError::Invalid("module bids length"))?;
    append_member(
        descriptor,
        &mut root,
        "length",
        MemberPayloadRefV1::U64(length),
        context,
        remaining,
    )?;
    append_member(
        descriptor,
        &mut root,
        "next_bid_id",
        MemberPayloadRefV1::U64(length),
        context,
        remaining,
    )?;
    for (ordinal, value) in values.iter().enumerate() {
        let ordinal =
            u64::try_from(ordinal).map_err(|_| MemberRecordError::Invalid("module bid ordinal"))?;
        // The initial stable ID is the source ordinal. Subsequent updates use
        // next_bid_id, which remains monotonic and is not the business order ID.
        let bid_id = ordinal;
        let bid = ("bid", bid_id);
        append_member(
            descriptor,
            &mut root,
            &(bid, "present"),
            MemberPayloadRefV1::Unit,
            context,
            remaining,
        )?;
        append_member(
            descriptor,
            &mut root,
            &(bid, "order_id"),
            MemberPayloadRefV1::U64(value.order_id),
            context,
            remaining,
        )?;
        append_member(
            descriptor,
            &mut root,
            &(bid, "bidder_agent_id"),
            MemberPayloadRefV1::Text(&value.bidder_agent_id),
            context,
            remaining,
        )?;
        append_member(
            descriptor,
            &mut root,
            &(bid, "price_kind"),
            MemberPayloadRefV1::U64(resource_kind(value.price_kind)),
            context,
            remaining,
        )?;
        append_member(
            descriptor,
            &mut root,
            &(bid, "price_amount"),
            MemberPayloadRefV1::I64(value.price_amount),
            context,
            remaining,
        )?;
        append_member(
            descriptor,
            &mut root,
            &(bid, "bid_at"),
            MemberPayloadRefV1::U64(value.bid_at),
            context,
            remaining,
        )?;
    }
    let (sequence_root_id, summary) = bid_index::append_balanced(
        descriptor,
        &mut root,
        0,
        length,
        bid_index::NO_BID_ID,
        context,
        remaining,
    )?;
    if summary.size != length {
        return Err(MemberRecordError::Invalid("module bid AVL genesis count"));
    }
    append_member(
        descriptor,
        &mut root,
        "sequence_root_id",
        MemberPayloadRefV1::U64(sequence_root_id),
        context,
        remaining,
    )?;
    bid_membership::append_groups(descriptor, &mut root, values, context, remaining)?;
    Ok(root)
}

fn resource_kind(kind: ResourceKind) -> u64 {
    match kind {
        ResourceKind::Electricity => 0,
        ResourceKind::Data => 1,
    }
}
